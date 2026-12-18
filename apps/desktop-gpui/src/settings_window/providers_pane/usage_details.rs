//! Tauri: surfaces/settings/providers/sections/UsageDetailsSection.tsx (277 lines).
//! Partly ported: the section frame, the empty and DeepSeek states, the session forecast (sessionEquivalentForecast, shown
//! only when the seed has it) and the quota burndown's latest remaining percent (shown only when the seed has it; the chart
//! is not ported). Not ported: the on-pace budget, the pace bars and DeepSeek pricing (WindowPaceDetail budgets and charts,
//! provider pace, the DeepSeek pricing IPC). Those stay as captioned rows, never hidden.

use super::usage::fill;
use super::*;
use crate::model::{provider_detail, session_estimate};

const NOT_PORTED: &str = "Not ported to GPUI yet.";

fn not_ported_row(label: SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.0))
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
                .child(NOT_PORTED),
        )
}

/// A label over a value; the captioned note goes under it when `caption` is set.
fn value_row(label: SharedString, value: String, caption: bool) -> Div {
    let mut col = div()
        .flex()
        .flex_col()
        .gap(px(4.0))
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_2))
                .child(label),
        )
        .child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT))
                .child(SharedString::from(value)),
        );
    if caption {
        col = col.child(
            div()
                .text_size(px(11.0))
                .text_color(rgb(TEXT_2))
                .child(NOT_PORTED),
        );
    }
    col
}

impl SettingsView {
    pub(crate) fn prov_usage_details(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let entry = self.providers.providers.iter().find(|p| p.id == cli);
        let has_data = entry.is_some_and(|p| p.error.as_deref().is_none_or(str::is_empty));
        let is_deepseek = cli == "deepseek";
        if !has_data && !is_deepseek {
            return div();
        }

        let mut rows: Vec<AnyElement> = Vec::new();
        if has_data {
            let detail = provider_detail(cli);
            rows.push(not_ported_row(self.t(K::PanelOnPaceBudget)).into_any_element());
            if let Some((text, singular)) = detail
                .as_ref()
                .and_then(|d| d.session_forecast)
                .and_then(session_estimate)
            {
                let unit = if singular {
                    self.t(K::SessionQuotaLeftSingular)
                } else {
                    self.t(K::SessionQuotaLeftPlural)
                };
                let value = fill(
                    &self.t(K::SessionEquivalentEstimate),
                    &[text, unit.to_string()],
                );
                // TODO locale: "Session forecast" has no locale key yet.
                rows.push(value_row("Session forecast".into(), value, false).into_any_element());
            }
            // TODO locale: "Pace bars" has no locale key yet.
            rows.push(not_ported_row("Pace bars".into()).into_any_element());
            if let Some(left) = detail.as_ref().and_then(|d| d.burndown_remaining) {
                rows.push(
                    value_row(
                        self.t(K::BurndownChartTitle),
                        format!("{:.0}%", left.clamp(0.0, 100.0)),
                        true,
                    )
                    .into_any_element(),
                );
            }
        }
        if is_deepseek {
            rows.push(not_ported_row(self.t(K::DeepSeekPricingTitle)).into_any_element());
        }

        SettingsView::group(Some(self.t(K::PanelUsageDetails)), rows, None)
    }
}
