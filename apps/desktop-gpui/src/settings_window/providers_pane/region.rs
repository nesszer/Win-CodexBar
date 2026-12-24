//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/RegionSection.tsx (69 lines).
//! Empty when the provider has no API region options. A saved value that is not an option falls
//! back to the first option, as Tauri does. Busy and error state are not ported (save is sync).
use super::*;
use codexbar::providers::instantiate_provider;

impl SettingsView {
    pub(crate) fn prov_region(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let provider = instantiate_provider(id);
        if !provider.region_applies(
            self.settings.usage_source(id),
            self.settings.cookie_source(id),
        ) {
            return div().hidden();
        }
        let declared = provider.api_region_options();
        if declared.is_empty() {
            return div().hidden();
        }
        let options: Vec<(String, SharedString)> = declared
            .iter()
            .map(|opt| {
                let label = match opt.literal_label {
                    Some(label) => SharedString::from(label),
                    None => self.t(opt.label_key),
                };
                (opt.value.to_string(), label)
            })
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
            vec![Self::field(
                self.t(provider.api_region_heading()),
                None,
                control,
            )],
            None,
        )
    }
}
