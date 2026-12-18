//! Tauri: PaceDetailsChart (find it under apps/desktop-tauri/src with grep). Slot for the pace chart.
use super::*;

impl SettingsView {
    #[allow(dead_code)]
    pub(crate) fn prov_pace_chart(&self, _id: ProviderId, _cx: &mut Context<Self>) -> Div {
        div()
    }
}
