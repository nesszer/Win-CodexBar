//! Share (apps/desktop-tauri/src/surfaces/settings/tabs/Share Stats in UsageSpendTab.tsx and its helpers).
//! Not ported yet.

use super::*;

/// State kept in `SpendState.share`; add fields as needed.
#[derive(Default)]
pub(crate) struct ShareState {}

impl SettingsView {
    /// The Share Stats button.
    pub(crate) fn share_stats(&mut self, cx: &mut Context<Self>) {
        self.spend.notice = Some(Err("Share Stats is not ported to GPUI yet.".into()));
        cx.notify();
    }

    /// A dialog or sheet drawn over the whole Settings window, if open.
    pub(crate) fn share_overlay(&self, _cx: &mut Context<Self>) -> Option<AnyElement> {
        None
    }
}
