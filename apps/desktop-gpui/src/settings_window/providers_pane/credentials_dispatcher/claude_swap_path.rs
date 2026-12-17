//! Tauri: credentials/ClaudeSwapPathField.tsx. Shows the saved executable path. The text input
//! (save on blur or Enter) is not wired yet. `tcr` picks the claude-tcr copy instead of claude-swap.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    #[allow(dead_code)] // not dispatched yet: no call site in CredentialsDispatcher.tsx
    pub(crate) fn cred_claude_swap_path(&self, tcr: bool) -> AnyElement {
        let lang = self.lang();
        let label: SharedString = if tcr {
            "Claude TCR executable path".into() // TODO locale
        } else {
            get_text(lang, K::ClaudeSwapExecutablePath).into()
        };
        let saved = self
            .settings
            .claude_swap_executable_path()
            .trim()
            .to_string();
        let shown = if saved.is_empty() {
            "—".to_string()
        } else {
            saved
        };
        SettingsView::field(label, None, cred_value(shown))
    }
}
