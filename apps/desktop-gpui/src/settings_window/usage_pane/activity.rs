//! Activity (apps/desktop-tauri/src/surfaces/settings/tabs/TokenActivityGrid.tsx and lib/tokenActivity.ts).
//! Not ported yet.

use super::*;

/// State kept in `SpendState.activity`; add fields as needed.
#[derive(Default)]
pub(crate) struct ActivityState {}

impl SettingsView {
    pub(crate) fn token_activity(&self, summary: &Value, _cx: &mut Context<Self>) -> Div {
        let _ = summary;
        self.not_ported_caption("Token activity".into())
    }
}
