//! Tauri: surfaces/settings/providers/sections/CostSection.tsx (54 lines).
//! Ported: the used amount and the limit (only when the seed has one), shown in the preferred currency when it differs
//! from the source currency, with Tauri's formatDisplayCurrency rule (converted amount, currency symbol, two decimals).
//! Rates come from currency_rates::current_rates(): the offline table merged with the last live fetch, which
//! currency_rates refreshes in the background once a day (Tauri: commands/currency.rs). The reset date is raw, as Tauri shows it.
//! Not ported: Intl digit rules (e.g. JPY) are not matched: amounts always get two decimals.
//! Limit and reset come from model.rs provider_detail (the seed file).

use std::collections::HashMap;

use super::*;
use crate::model::provider_detail;

fn cost_text(text: String) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(crate::theme::current().text))
        .child(SharedString::from(text))
        .into_any_element()
}

/// Tauri formatDisplayCurrency for one amount. `preferred` is already normalized ("AUTO" or a supported code).
/// AUTO, or the same code as the source, shows the source amount as "CODE 0.00". Otherwise the amount is converted
/// with the live-or-offline rates and shown with the currency symbol; when no rate exists the source amount is shown.
fn cost_amount(amount: f64, source: &str, preferred: &str) -> String {
    cost_amount_with_rates(
        amount,
        source,
        preferred,
        &crate::currency_rates::current_rates(),
    )
}

fn cost_amount_with_rates(
    amount: f64,
    source: &str,
    preferred: &str,
    rates: &HashMap<String, f64>,
) -> String {
    let source_text = format!("{source} {amount:.2}");
    if preferred == "AUTO" || preferred == source || !amount.is_finite() {
        return source_text;
    }
    let Some(converted) = codexbar::currency::convert_amount(amount, source, preferred, rates)
    else {
        return source_text;
    };
    match codexbar::currency::CURRENCIES
        .iter()
        .find(|c| c.code == preferred)
    {
        Some(info) => format!("{}{converted:.2}", info.symbol),
        None => format!("{preferred} {converted:.2}"),
    }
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
            return div().hidden();
        };
        let detail = provider_detail(cli);
        let preferred = codexbar::currency::normalize_preferred_currency(
            &self.settings.preferred_currency_code,
        );

        let mut rows: Vec<AnyElement> = vec![SettingsView::field(
            self.t(K::DetailCostUsed),
            None,
            cost_text(cost_amount(cost.used, &cost.currency_code, &preferred)),
        )];
        if let Some(limit) = detail.as_ref().and_then(|d| d.cost_limit) {
            rows.push(SettingsView::field(
                self.t(K::DetailCostLimit),
                None,
                cost_text(cost_amount(limit, &cost.currency_code, &preferred)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cost_amount_keeps_source_text_for_auto_and_same_currency() {
        assert_eq!(cost_amount(12.5, "USD", "AUTO"), "USD 12.50");
        assert_eq!(cost_amount(12.5, "USD", "USD"), "USD 12.50");
    }

    #[test]
    fn cost_amount_converts_with_symbol_and_falls_back_without_rate() {
        let rates = HashMap::from([("USD".to_string(), 1.0), ("EUR".to_string(), 0.5)]);
        let symbol = codexbar::currency::CURRENCIES
            .iter()
            .find(|c| c.code == "EUR")
            .unwrap()
            .symbol;
        assert_eq!(
            cost_amount_with_rates(10.0, "USD", "EUR", &rates),
            format!("{symbol}20.00")
        );
        assert_eq!(
            cost_amount_with_rates(10.0, "XXX", "EUR", &rates),
            "XXX 10.00"
        );
    }

    #[test]
    fn cost_amount_uses_the_offline_table_when_no_live_rates_exist() {
        let rates = codexbar::currency::sanitize_rates(&codexbar::currency::fallback_rates());
        let expected = codexbar::currency::convert_amount(10.0, "USD", "EUR", &rates).unwrap();
        assert!(
            cost_amount_with_rates(10.0, "USD", "EUR", &rates).ends_with(&format!("{expected:.2}"))
        );
    }
}
