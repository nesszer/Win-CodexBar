//! Tauri: credentials/VercelAccessTokenCreds.tsx. The token is write-only in Tauri too; the
//! password input is not wired in GPUI yet. The token is never shown.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_vercel(&self) -> Div {
        let title: SharedString = get_text(self.lang(), K::VercelAccessTokenTitle).into();
        // TODO locale: no VercelAccessTokenLabel key verified in locale_keys!.
        cred_section(
            title,
            vec![SettingsView::field(
                "Access token".into(),
                None,
                cred_not_ported(),
            )],
        )
    }
}
