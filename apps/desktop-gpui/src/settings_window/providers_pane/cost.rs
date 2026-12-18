//! Tauri: surfaces/settings/providers/sections/CostSection.tsx (54 lines).
//! Ported: the used amount, the limit (only when the seed has one) and the reset date (raw, as Tauri shows it).
//! Not ported: currency conversion; when the preferred currency differs, the used row gets a captioned note.
//! The amount is formatted here as "CODE 0.00", not with the Tauri Intl formatter.
//! Limit and reset come from model.rs provider_detail (the seed file).

use super::*;
use crate::model::provider_detail;

fn cost_not_ported() -> AnyElement {
    div()
        .text_size(px(11.0))
        .text_color(rgb(crate::theme::current().text_2))
        .child("Not ported to GPUI yet.")
        .into_any_element()
}

fn cost_text(text: String) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(crate::theme::current().text))
        .child(SharedString::from(text))
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn prov_cost(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
        let cli = id.cli_name();
        let Some(cost) = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == cli)
            .and_then(|p| p.cost.as_ref())
        else {
            return div();
        };
        let detail = provider_detail(cli);
        let preferred = self.settings.preferred_currency_code.as_str();

        let mut used = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .child(cost_text(format!(
                "{} {:.2}",
                cost.currency_code, cost.used
            )));
        if preferred != "AUTO" && preferred != cost.currency_code {
            used = used.child(cost_not_ported());
        }

        let mut rows: Vec<AnyElement> = vec![SettingsView::field(
            self.t(K::DetailCostUsed),
            None,
            used.into_any_element(),
        )];
        if let Some(limit) = detail.as_ref().and_then(|d| d.cost_limit) {
            rows.push(SettingsView::field(
                self.t(K::DetailCostLimit),
                None,
                cost_text(format!("{} {:.2}", cost.currency_code, limit)),
            ));
        }
        if let Some(resets) = detail.as_ref().and_then(|d| d.cost_resets_at.clone()) {
            rows.push(SettingsView::field(
                self.t(K::DetailCostResets),
                None,
                cost_text(resets),
            ));
        }

        SettingsView::group(Some(self.t(K::DetailCostTitle)), rows, None)
    }
}
