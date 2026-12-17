//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageDetailsSection.tsx (277 lines).
//! Partly ported: the section frame and the empty and DeepSeek states. The values need data the
//! GPUI model does not carry yet (WindowPaceDetail budgets and charts, sessionEquivalentForecast,
//! provider pace, quotaBurndown, DeepSeek pricing IPC), so each one is a captioned row, never hidden.
use super::*;

/// One value that is not ported yet: its label, then the caption.
fn not_ported_row(label: SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.0))
        .py(px(8.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_2))
                .child(label),
        )
        .child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(TEXT_2))
                .child("Not ported to GPUI yet."),
        )
}

impl SettingsView {
    pub(crate) fn prov_usage_details(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let entry = self.providers.providers.iter().find(|p| p.id == cli);
        let has_data = entry.is_some_and(|p| p.error.as_deref().is_none_or(str::is_empty));
        let is_deepseek = cli == "deepseek";
        // Tauri renders nothing without a live snapshot, except DeepSeek's pricing line.
        if !has_data && !is_deepseek {
            return div();
        }
        let mut rows = Vec::new();
        if has_data {
            rows.push(not_ported_row(self.t(K::PanelOnPaceBudget)).into_any_element());
            rows.push(not_ported_row("Session forecast".into()).into_any_element()); // TODO locale
            rows.push(not_ported_row("Pace bars".into()).into_any_element()); // TODO locale
            rows.push(not_ported_row("Quota burndown".into()).into_any_element()); // TODO locale
        }
        if is_deepseek {
            rows.push(not_ported_row(self.t(K::DeepSeekPricingTitle)).into_any_element());
        }
        SettingsView::group(Some(self.t(K::PanelUsageDetails)), rows, None)
    }
}
