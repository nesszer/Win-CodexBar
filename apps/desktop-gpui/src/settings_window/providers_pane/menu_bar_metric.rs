//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/MenuBarMetricSection.tsx.
//! Ported: the metric select, in Tauri's option order, with the saved-only fallback.
//! Gaps: options come from the provider's windows only. The model has no weekly, monthlyPlan, credits,
//! tokensPerMinute or namedExtra flags, so those options are not offered. "Model" is read from the
//! Tertiary window titled "Model-specific" (model.rs).
use super::*;
use crate::model::Lane;
use codexbar::settings::MetricPreference;

fn pick_metric(this: &mut SettingsView, key: &str, cx: &mut Context<SettingsView>) {
    let Some(id) = this
        .nav
        .provider
        .as_deref()
        .and_then(ProviderId::from_cli_name)
    else {
        return;
    };
    let metric = MetricPreference::from_key(key).unwrap_or_default();
    this.update(cx, |s| s.set_provider_metric(id, metric));
}

impl SettingsView {
    pub(crate) fn prov_menu_bar_metric(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let windows = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == id.cli_name())
            .map(|p| p.windows.as_slice())
            .unwrap_or(&[]);
        let mut options: Vec<(String, SharedString)> =
            vec![("automatic".to_string(), self.t(K::Automatic))];
        if id.cli_name() != "aixy" {
            let session = windows
                .iter()
                .find(|w| w.2 == Lane::Primary)
                .map(|w| SharedString::from(w.0.clone()))
                .unwrap_or_else(|| self.t(K::ProviderSessionLabel));
            options.push(("session".to_string(), session));
            if let Some(w) = windows.iter().find(|w| w.2 == Lane::Secondary) {
                options.push(("weekly".to_string(), SharedString::from(w.0.clone())));
            }
            let has_model = windows
                .iter()
                .any(|w| w.2 == Lane::Tertiary && w.0 == "Model-specific");
            if has_model {
                options.push(("model".to_string(), self.t(K::DetailWindowModelSpecific)));
            }
            if let Some(w) = windows
                .iter()
                .find(|w| w.2 == Lane::Tertiary && w.0 != "Model-specific")
            {
                options.push(("tertiary".to_string(), SharedString::from(w.0.clone())));
            }
            let has_extra = windows.iter().any(|w| w.2 == Lane::Extra);
            if has_extra || id.cli_name() == "cursor" {
                options.push(("extraUsage".to_string(), self.t(K::ExtraUsage)));
            }
            let has_secondary = windows.iter().any(|w| w.2 == Lane::Secondary);
            if id.cli_name() == "gemini" && has_secondary {
                options.push(("average".to_string(), self.t(K::Average)));
            }
            let mut seen: Vec<&str> = Vec::new();
            for w in windows.iter().filter(|w| w.2 == Lane::Extra) {
                if let Some(eid) = w.1.extra_id.as_deref() {
                    if seen.contains(&eid) {
                        continue;
                    }
                    seen.push(eid);
                    options.push((
                        format!("extra:{eid}"),
                        SharedString::from(w.0.trim().to_string()),
                    ));
                }
            }
        }
        let selected = self.settings.get_provider_metric(id).key().into_owned();
        if !options.iter().any(|(k, _)| *k == selected) {
            let label = match selected.as_str() {
                "credits" => self.t(K::CreditsLabel),
                "extraUsage" => self.t(K::ExtraUsage),
                "monthlyPlan" => self.t(K::MetricMonthlyPlan),
                "tokensPerMinute" => self.t(K::MetricTokensPerMinute),
                other => SharedString::from(other.to_string()),
            };
            options.push((selected.clone(), label));
        }
        if options.len() <= 1 {
            return div().hidden();
        }
        let select = self.select("menu-bar-metric", options, &selected, pick_metric, cx);
        Self::group(
            Some(self.t(K::MenuBarMetric)),
            vec![select],
            Some(self.t(K::MenuBarMetricHelper).into_any_element()),
        )
    }
}
