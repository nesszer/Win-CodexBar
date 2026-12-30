//! Whether a saved token account is active for its provider.
//!
//! An explicitly selected Automatic cookie source leaves saved cookie accounts
//! inactive. Omitting the source in configuration keeps the provider default,
//! which still preserves the selected account. API keys and OAuth tokens stay
//! independent of the cookie source. A mapped Claude config directory only names
//! local cost history, so it does not keep a cookie account active.

use super::*;
use crate::core::{
    ProviderAccountData, TokenAccount, TokenAccountError, TokenAccountId, TokenAccountKind,
    TokenAccountStore, TokenAccountSupport, TokenInjection,
};

impl Settings {
    /// True when `account` is a saved cookie account left inactive by either
    /// an explicitly selected Automatic cookie source or a manual cookie
    /// chosen ahead of token accounts (such as the cookie sign-in window).
    pub fn token_account_is_inactive(&self, id: ProviderId, account: &TokenAccount) -> bool {
        if !self.cookie_source_is_explicitly_automatic(id) && !self.prefer_manual_cookie(id) {
            return false;
        }
        let Some(support) = TokenAccountSupport::for_provider(id) else {
            return false;
        };
        if !support.requires_manual_cookie_source
            && !matches!(
                support.injection,
                TokenInjection::EnvironmentOrCookie { .. }
            )
        {
            return false;
        }
        if TokenAccountSupport::account_kind(id, &account.token) != TokenAccountKind::Cookie {
            return false;
        }
        if TokenAccountSupport::env_override(id, &account.token).is_some() {
            return false;
        }
        true
    }

    /// True when Automatic was selected for `id`, not just its default.
    pub fn cookie_source_is_explicitly_automatic(&self, id: ProviderId) -> bool {
        self.provider_configs
            .get(&id)
            .and_then(|config| config.cookie_source.as_deref())
            == Some("auto")
    }

    /// The provider's active token account, unless Automatic leaves it inactive.
    pub fn selected_token_account<'a>(
        &self,
        id: ProviderId,
        data: Option<&'a ProviderAccountData>,
    ) -> Option<&'a TokenAccount> {
        data.and_then(ProviderAccountData::active_account)
            .filter(|account| !self.token_account_is_inactive(id, account))
    }

    /// Selecting an inactive account restores its Manual cookie source and
    /// clears any manual-cookie precedence. Returns whether the setting changed.
    pub fn activate_token_account(&mut self, id: ProviderId, account: &TokenAccount) -> bool {
        if self.token_account_is_inactive(id, account) {
            if self.cookie_source_is_explicitly_automatic(id) {
                self.set_cookie_source(id, "manual");
            }
            self.set_prefer_manual_cookie(id, false);
            true
        } else {
            false
        }
    }

    /// [`Self::activate_token_account`] for `account_id`, but only while `store`
    /// still has it as the provider's active account: another window or the CLI
    /// may have selected or removed accounts since. Call it with settings loaded
    /// under [`Self::lock_writes`].
    pub fn activate_if_selected(
        &mut self,
        store: &TokenAccountStore,
        id: ProviderId,
        account_id: TokenAccountId,
    ) -> Result<bool, TokenAccountError> {
        let data = store.load_provider(id)?;
        Ok(data
            .active_account()
            .filter(|account| account.id == account_id)
            .is_some_and(|account| self.activate_token_account(id, account)))
    }

    /// Loads the settings, runs [`Self::activate_if_selected`] and saves a
    /// change. Returns whether the saved settings changed.
    pub fn activate_saved_token_account(
        store: &TokenAccountStore,
        id: ProviderId,
        account_id: TokenAccountId,
    ) -> anyhow::Result<bool> {
        let _write_guard = Self::lock_writes();
        let mut settings = Self::load();
        let changed = settings.activate_if_selected(store, id, account_id)?;
        if changed {
            settings.save()?;
        }
        Ok(changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_with(account: TokenAccount) -> ProviderAccountData {
        let mut data = ProviderAccountData::new();
        data.add_account(account);
        data
    }

    #[test]
    fn omitted_cookie_source_retains_saved_account_and_explicit_selection_restores_manual() {
        let mut settings = Settings::default();
        let data = data_with(TokenAccount::new("Saved", "kimi-auth=fixture"));
        let account = data.active_account().expect("active account");

        // Kimi's provider default is Automatic, but an omitted source is not explicit.
        assert_eq!(settings.cookie_source(ProviderId::Kimi), "auto");
        assert!(!settings.token_account_is_inactive(ProviderId::Kimi, account));
        assert_eq!(
            settings
                .selected_token_account(ProviderId::Kimi, Some(&data))
                .map(|selected| selected.label.as_str()),
            Some("Saved")
        );

        settings.set_cookie_source(ProviderId::Kimi, "auto");
        assert!(settings.token_account_is_inactive(ProviderId::Kimi, account));
        assert!(
            settings
                .selected_token_account(ProviderId::Kimi, Some(&data))
                .is_none()
        );
        assert!(settings.activate_token_account(ProviderId::Kimi, account));
        assert_eq!(settings.cookie_source(ProviderId::Kimi), "manual");
        assert_eq!(
            settings
                .selected_token_account(ProviderId::Kimi, Some(&data))
                .map(|selected| selected.label.as_str()),
            Some("Saved")
        );
        assert!(!settings.activate_token_account(ProviderId::Kimi, account));
    }

    #[test]
    fn only_the_account_that_is_still_selected_restores_manual() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = TokenAccountStore::with_path(dir.path().join("token-accounts.json"));
        let id = ProviderId::Kimi;
        let mut data = data_with(TokenAccount::new("First", "kimi-auth=first"));
        data.add_account(TokenAccount::new("Second", "kimi-auth=second"));
        let (first, second) = (data.accounts[0].id, data.accounts[1].id);
        data.set_active_by_id(second);
        store.save_provider(id, &data).expect("accounts save");

        let mut settings = Settings::default();
        settings.set_cookie_source(id, "auto");
        // Something else selected the second account after the first was asked for.
        assert!(!settings.activate_if_selected(&store, id, first).unwrap());
        assert_eq!(settings.cookie_source(id), "auto");
        assert!(settings.activate_if_selected(&store, id, second).unwrap());
        assert_eq!(settings.cookie_source(id), "manual");
    }

    #[test]
    fn automatic_leaves_a_stored_claude_session_out() {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Claude, "auto");
        let data = data_with(TokenAccount::new("Saved", "sessionKey=fixture"));
        let account = data.active_account().expect("active account");

        assert!(settings.token_account_is_inactive(ProviderId::Claude, account));
        assert!(
            settings
                .selected_token_account(ProviderId::Claude, Some(&data))
                .is_none()
        );
        assert!(
            settings
                .selected_token_account(ProviderId::Claude, None)
                .is_none()
        );
    }

    #[test]
    fn prefer_manual_cookie_deactivates_ollama_token_account_until_reactivated() {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Ollama, "manual");
        let data = data_with(TokenAccount::new("Work", "__Secure-session=old-token"));
        let account = data.active_account().expect("active account");

        assert!(!settings.token_account_is_inactive(ProviderId::Ollama, account));
        assert!(
            settings
                .selected_token_account(ProviderId::Ollama, Some(&data))
                .is_some()
        );

        settings.set_prefer_manual_cookie(ProviderId::Ollama, true);
        assert!(settings.token_account_is_inactive(ProviderId::Ollama, account));
        assert!(
            settings
                .selected_token_account(ProviderId::Ollama, Some(&data))
                .is_none()
        );

        assert!(settings.activate_token_account(ProviderId::Ollama, account));
        assert!(!settings.prefer_manual_cookie(ProviderId::Ollama));
        assert_eq!(settings.cookie_source(ProviderId::Ollama), "manual");
        assert_eq!(
            settings
                .selected_token_account(ProviderId::Ollama, Some(&data))
                .map(|selected| selected.label.as_str()),
            Some("Work")
        );
        assert!(!settings.activate_token_account(ProviderId::Ollama, account));
    }

    #[test]
    fn a_mapped_cost_folder_does_not_keep_a_cookie_account_active() {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Claude, "auto");
        let mut account = TokenAccount::new("Saved", "sessionKey=fixture");
        account.claude_config_directory = Some("/synthetic/claude".to_string());

        assert!(settings.token_account_is_inactive(ProviderId::Claude, &account));
    }

    #[test]
    fn automatic_preserves_non_cookie_credentials() {
        let cases = [
            (ProviderId::Claude, "sk-ant-oat-fixture"),
            (ProviderId::OpenCodeGo, "fixture-api-key"),
            (ProviderId::Zai, "fixture-api-key"),
        ];
        for (provider, token) in cases {
            let mut settings = Settings::default();
            settings.set_cookie_source(provider, "auto");
            let data = data_with(TokenAccount::new("Active", token));

            assert!(
                !settings.token_account_is_inactive(
                    provider,
                    data.active_account().expect("active account")
                ),
                "{provider:?} {token}"
            );
            assert_eq!(
                settings
                    .selected_token_account(provider, Some(&data))
                    .map(|selected| selected.token.as_str()),
                Some(token),
                "{provider:?} {token}"
            );
        }
    }
}
