//! Tauri: credentials/GeminiCliCreds.tsx. Signed-in status needs getGeminiCliSignedIn; not wired yet.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_gemini_cli(&self) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsGeminiCliLabel).into();
        cred_section(
            title,
            vec![SettingsView::field(label, None, cred_not_ported())],
        )
    }
}
