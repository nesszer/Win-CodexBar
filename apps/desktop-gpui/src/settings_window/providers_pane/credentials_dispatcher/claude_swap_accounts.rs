//! Tauri: credentials/ClaudeSwapAccountsSection.tsx. The account list, switch and re-authenticate
//! actions need the claude-swap account backend, which is not wired in GPUI yet.
use super::*;

impl SettingsView {
    #[allow(dead_code)] // not dispatched yet: no call site in CredentialsDispatcher.tsx
    pub(crate) fn cred_claude_swap_accounts(&self) -> Div {
        if !self.settings.claude_swap_enabled() {
            return div();
        }
        not_ported_section("ClaudeSwapAccounts")
    }
}
