//! Notifications pane (apps/desktop-tauri/src/surfaces/settings/tabs/NotificationsTab.tsx).
//! Not ported yet: shows the "not ported" group.

use super::*;

/// Per-window state for this pane; add fields as needed.
pub(crate) struct NotificationsState {}

impl NotificationsState {
    pub(crate) fn new(_cx: &mut Context<SettingsView>) -> Self {
        Self {}
    }
}

impl SettingsView {
    /// Runs on every render before layout. Start loads here, guarded so they
    /// run once (see usage_pane.rs `ensure_spend`).
    pub(crate) fn notifications_ensure(&mut self, _cx: &mut Context<Self>) {}

    pub(crate) fn notifications_pane(&self, _cx: &mut Context<Self>) -> Div {
        self.not_ported()
    }
}
