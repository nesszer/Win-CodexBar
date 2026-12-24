//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/RegionSection.tsx (69 lines).
//! Empty when the provider has no API region options. A saved value that is not an option falls
//! back to the first option, as Tauri does. Busy and error state are not ported (save is sync).
use super::*;
use codexbar::providers::instantiate_provider;

impl SettingsView {
    pub(crate) fn prov_region(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        if id == ProviderId::Gemini {
            // Gemini's account slot (/u/N) only applies to the web usage source.
            if self.settings.usage_source(id) != "web" || self.settings.cookie_source(id) == "off" {
                return div().hidden();
            }
            let options: Vec<(String, SharedString)> =
                std::iter::once(("auto".to_string(), self.t(K::Automatic)))
                    .chain((0..=9).map(|n| (n.to_string(), SharedString::from(format!("/u/{n}")))))
                    .collect();
            let saved = self.settings.api_region(id);
            let selected = if options.iter().any(|(v, _)| v == saved) {
                saved.to_string()
            } else {
                "auto".to_string()
            };
            let control = self.select(
                "region",
                options,
                &selected,
                |this, v, cx| {
                    let Some(id) = this
                        .nav
                        .provider
                        .as_deref()
                        .and_then(ProviderId::from_cli_name)
                    else {
                        return;
                    };
                    let region = v.to_string();
                    this.update(cx, |s| s.set_api_region(id, region));
                },
                cx,
            );
            return Self::group(
                None,
                vec![Self::field(self.t(K::Account), None, control)],
                None,
            );
        }
        let declared = instantiate_provider(id).api_region_options();
        if declared.is_empty() {
            return div().hidden();
        }
        let options: Vec<(String, SharedString)> = declared
            .iter()
            .map(|opt| (opt.value.to_string(), self.t(opt.label_key)))
            .collect();
        let saved = self.settings.api_region(id);
        let selected = if options.iter().any(|(v, _)| v == saved) {
            saved.to_string()
        } else {
            options[0].0.clone()
        };
        let control = self.select(
            "region",
            options,
            &selected,
            |this, v, cx| {
                let Some(id) = this
                    .nav
                    .provider
                    .as_deref()
                    .and_then(ProviderId::from_cli_name)
                else {
                    return;
                };
                let region = v.to_string();
                this.update(cx, |s| s.set_api_region(id, region));
            },
            cx,
        );
        Self::group(
            None,
            vec![Self::field(self.t(K::ProviderRegion), None, control)],
            None,
        )
    }
}
