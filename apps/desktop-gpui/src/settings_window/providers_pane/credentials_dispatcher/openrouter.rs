//! Tauri: credentials/OpenRouterManagementCreds.tsx. The key lives in the secret store; the
//! set/not-set state and the password input are not wired in GPUI yet. The key is never shown.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_openrouter(&self) -> Div {
        let title: SharedString = get_text(self.lang(), K::OpenRouterManagementKeyTitle).into();
        // TODO locale: no OpenRouterManagementKeyLabel key verified in locale_keys!.
        cred_section(
            title,
            vec![SettingsView::field(
                "Management API key".into(),
                None,
                cred_not_ported(),
            )],
        )
    }
}
