//! Tauri: credentials/JetBrainsCreds.tsx. Shows the saved custom IDE path. Detection list, folder
//! buttons and the path input are not wired yet (no GPUI text input state for this section).
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    pub(crate) fn cred_jetbrains(&self) -> Div {
        let lang = self.lang();
        let title: SharedString = get_text(lang, K::CredentialsSectionTitle).into();
        let label: SharedString = get_text(lang, K::CredsJetBrainsLabel).into();
        let custom = self.settings.jetbrains_ide_base_path().trim().to_string();
        let shown = if custom.is_empty() {
            "—".to_string()
        } else {
            custom
        };
        cred_section(
            title,
            vec![
                SettingsView::field(label, None, cred_value(shown)),
                SettingsView::field("Detected IDEs".into(), None, cred_not_ported()),
            ],
        )
    }
}
