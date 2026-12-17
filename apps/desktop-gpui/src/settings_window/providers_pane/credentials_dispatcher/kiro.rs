//! Tauri: credentials/KiroCreds.tsx. Status needs getKiroStatus; no Rust status getter is wired yet.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_kiro(&self) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsKiroLabel).into();
        cred_section(
            title,
            vec![SettingsView::field(label, None, cred_not_ported())],
        )
    }
}
