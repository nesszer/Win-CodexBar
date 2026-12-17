//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/CostSection.tsx (54 lines).
//! Ported: the used amount. Not ported: the limit and reset rows (the GPUI model has neither) and
//! currency conversion; those are captioned, never hidden. The amount is formatted here, not with
//! the Tauri Intl formatter.
use super::*;

fn cost_not_ported() -> AnyElement {
    div()
        .text_size(px(11.0))
        .text_color(rgb(TEXT_2))
        .child("Not ported to GPUI yet.")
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
        let preferred = self.settings.preferred_currency_code.as_str();
        let mut used = div().flex().flex_col().gap(px(2.0)).child(
            div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT))
                .child(format!("{} {:.2}", cost.currency_code, cost.used)),
        );
        if preferred != "AUTO" && preferred != cost.currency_code {
            used = used.child(cost_not_ported());
        }
        let rows = vec![
            SettingsView::field(self.t(K::DetailCostUsed), None, used.into_any_element()),
            SettingsView::field(self.t(K::DetailCostLimit), None, cost_not_ported()),
            SettingsView::field(self.t(K::DetailCostResets), None, cost_not_ported()),
        ];
        SettingsView::group(Some(self.t(K::DetailCostTitle)), rows, None)
    }
}
