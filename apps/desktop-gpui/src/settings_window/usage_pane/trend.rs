//! Trend (apps/desktop-tauri/src/surfaces/settings/tabs/UsageSpendTrendPanel.tsx and lib/spendTrendModel.ts).
//! Not ported yet.

use super::*;

/// State kept in `SpendState.trend`; add fields as needed.
#[derive(Default)]
pub(crate) struct TrendState {}

impl SettingsView {
    pub(crate) fn trend_panel(&self, contract: &Value, _cx: &mut Context<Self>) -> Div {
        let _ = contract;
        self.not_ported_caption("Trend".into())
    }
}
