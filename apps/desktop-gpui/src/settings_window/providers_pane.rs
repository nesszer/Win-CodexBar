//! Providers pane (apps/desktop-tauri/src/surfaces/settings/tabs/../providers/ (ProvidersSidebar, ProviderDetailPane and sections/)).
//! Not ported yet: shows the "not ported" group.

use super::*;

/// Per-window state for this pane; add fields as needed.
pub(crate) struct ProvidersState {}

impl ProvidersState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {}
    }
}

impl SettingsView {
    /// Runs on every render before layout. Start loads here, guarded so they
    /// run once (see usage_pane.rs `ensure_spend`).
    pub(crate) fn providers_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn providers_pane(&self, _cx: &mut Context<Self>) -> Div {
        self.not_ported()
    }
}
