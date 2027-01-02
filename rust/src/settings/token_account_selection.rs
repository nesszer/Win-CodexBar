//! Whether a saved token account is active for its provider.
//!
//! An explicitly selected Automatic cookie source leaves saved cookie accounts
//! inactive. Omitting the source in configuration keeps the provider default,
//! which still preserves the selected account. API keys and OAuth tokens stay
//! independent of the cookie source. A mapped Claude config directory only names
//! local cost history, so it does not keep a cookie account active.

use super::*;
use crate::core::{
    LockedTokenAccounts, ProviderAccountData, TokenAccount, TokenAccountError, TokenAccountId,
    TokenAccountKind, TokenAccountStore, TokenAccountSupport, TokenInjection,
};

/// What activating a saved token account did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenAccountActivation {
    /// The account was already in use.
    Unchanged,
    /// The cookie source went from Automatic back to Manual.
    SwitchedToManual,
    /// Another window or process selected or removed accounts meanwhile, so the
    /// account is not in use and the cookie source was left alone.
    SelectionChanged,
}

impl Settings {
    /// True when `account` is a saved cookie account that an explicitly
    /// selected Automatic cookie source leaves inactive.
    pub fn token_account_is_inactive(&self, id: ProviderId, account: &TokenAccount) -> bool {
        if !self.cookie_source_is_explicitly_automatic(id) {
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

    /// Selecting an inactive account switches its cookie source back to Manual.
    /// Returns whether the setting changed.
    pub fn activate_token_account(&mut self, id: ProviderId, account: &TokenAccount) -> bool {
        if self.token_account_is_inactive(id, account) {
            self.set_cookie_source(id, "manual");
            true
        } else {
            false
        }
    }

    /// [`Self::activate_token_account`] for `account_id`, but only while it is
    /// still the provider's active account: another window or the CLI may have
    /// selected or removed accounts since. Hold `accounts` until the settings
    /// are saved, so the selection can't change in between, and call it with
    /// settings loaded under [`Self::lock_writes`].
    pub fn activate_if_selected(
        &mut self,
        accounts: &LockedTokenAccounts,
        id: ProviderId,
        account_id: TokenAccountId,
    ) -> Result<TokenAccountActivation, TokenAccountError> {
        let data = accounts.load_provider(id)?;
        Ok(match data.active_account() {
            Some(account) if account.id == account_id => {
                if self.activate_token_account(id, account) {
                    TokenAccountActivation::SwitchedToManual
                } else {
                    TokenAccountActivation::Unchanged
                }
            }
            _ => TokenAccountActivation::SelectionChanged,
        })
    }

    /// Loads the settings, runs [`Self::activate_if_selected`] and saves a
    /// change.
    pub fn activate_saved_token_account(
        store: &TokenAccountStore,
        id: ProviderId,
        account_id: TokenAccountId,
    ) -> anyhow::Result<TokenAccountActivation> {
        let accounts = store.lock()?;
        let _write_guard = Self::lock_writes();
        let mut settings = Self::load();
        let activation = settings.activate_if_selected(&accounts, id, account_id)?;
        if activation == TokenAccountActivation::SwitchedToManual {
            settings.save()?;
        }
        Ok(activation)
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
        let accounts = store.lock().expect("accounts lock");
        let mut activate = |account| {
            let activation = settings.activate_if_selected(&accounts, id, account);
            (activation.unwrap(), settings.cookie_source(id).to_string())
        };
        use TokenAccountActivation::{SelectionChanged, SwitchedToManual, Unchanged};
        assert_eq!(activate(first), (SelectionChanged, "auto".to_string()));
        assert_eq!(activate(second), (SwitchedToManual, "manual".to_string()));
        assert_eq!(activate(second), (Unchanged, "manual".to_string()));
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
