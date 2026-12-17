//! About pane (apps/desktop-tauri/src/surfaces/settings/tabs/AboutTab.tsx).
//! Not ported yet: shows the "not ported" group.

use super::*;

/// Per-window state for this pane; add fields as needed.
pub(crate) struct AboutState {}

impl AboutState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {}
    }
}

impl SettingsView {
    /// Runs on every render before layout. Start loads here, guarded so they
    /// run once (see usage_pane.rs `ensure_spend`).
    pub(crate) fn about_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn about_pane(&self, _cx: &mut Context<Self>) -> Div {
        self.not_ported()
    }
}
