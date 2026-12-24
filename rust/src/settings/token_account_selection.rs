//! Whether a saved token account is active for its provider.
//!
//! An explicitly selected Automatic cookie source leaves saved cookie accounts
//! inactive. Omitting the source in configuration keeps the provider default,
//! which still preserves the selected account. API keys and OAuth tokens stay
//! independent of the cookie source. A mapped Claude config directory only names
//! local cost history, so it does not keep a cookie account active.

use super::*;
use crate::core::{
    ProviderAccountData, TokenAccount, TokenAccountKind, TokenAccountSupport, TokenInjection,
};

impl Settings {
    /// True when `account` is a saved cookie account that an explicitly
    /// selected Automatic cookie source leaves inactive.
    pub fn token_account_is_inactive(&self, id: ProviderId, account: &TokenAccount) -> bool {
        let explicit_cookie_source = self
            .provider_configs
            .get(&id)
            .and_then(|config| config.cookie_source.as_deref());
        if explicit_cookie_source != Some("auto") {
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
