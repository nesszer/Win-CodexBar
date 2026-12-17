//! Advanced pane (apps/desktop-tauri/src/surfaces/settings/tabs/AdvancedTab.tsx and HttpServerSection.tsx).
//! Not ported yet: shows the "not ported" group.

use super::*;

/// Per-window state for this pane; add fields as needed.
pub(crate) struct AdvancedState {}

impl AdvancedState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {}
    }
}

impl SettingsView {
    /// Runs on every render before layout. Start loads here, guarded so they
    /// run once (see usage_pane.rs `ensure_spend`).
    pub(crate) fn advanced_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn advanced_pane(&self, _cx: &mut Context<Self>) -> Div {
        self.not_ported()
    }
}
