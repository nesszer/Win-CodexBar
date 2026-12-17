//! Tauri: credentials/ClaudeSwapPathField.tsx. An editable executable path box (shared TextInput).
//! Enter saves the trimmed text through `SettingsView::update`; an empty box clears the path.
//! Not ported: saving on blur, and reverting the box to the saved value when a save fails (here
//! the typed text stays in the box and the error goes to stderr). `tcr` picks the claude-tcr
//! copy instead of claude-swap; both boxes write the same stored field.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

impl SettingsView {
    #[allow(dead_code)] // not dispatched yet: no call site in CredentialsDispatcher.tsx
    pub(crate) fn cred_claude_swap_path(&self, tcr: bool, cx: &mut Context<Self>) -> AnyElement {
        let lang = self.lang();
        let (label_key, help_key, placeholder_key, src) = if tcr {
            (
                K::ClaudeTcrExecutablePath,
                K::ClaudeTcrExecutablePathHelp,
                K::ClaudeTcrExecutablePathPlaceholder,
                "tcr",
            )
        } else {
            (
                K::ClaudeSwapExecutablePath,
                K::ClaudeSwapExecutablePathHelp,
                K::ClaudeSwapExecutablePathPlaceholder,
                "claude-swap",
            )
        };
        let label: SharedString = get_text(lang, label_key).into();
        let help: SharedString = get_text(lang, help_key).into();
        let placeholder: SharedString = get_text(lang, placeholder_key).into();
        let saved = self
            .settings
            .claude_swap_executable_path()
            .trim()
            .to_string();
        let key = format!("claude-swap-path:claude:{src}");
        let input = self.prov_field(
            &key,
            placeholder,
            false,
            move || saved,
            |this, text: String, cx| {
                this.update(cx, |s| s.set_claude_swap_executable_path(text.trim()));
            },
            cx,
        );
        SettingsView::field(label, Some(help), input.into_any_element())
    }
}
