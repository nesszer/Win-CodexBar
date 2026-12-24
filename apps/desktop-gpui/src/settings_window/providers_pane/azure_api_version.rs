//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/AzureApiVersionSection.tsx (94 lines).
//! The API version lives in ApiKeys (not Settings), so this loads and saves ApiKeys directly.
use super::*;
use codexbar::settings::ApiKeys;

impl SettingsView {
    pub(crate) fn prov_azure_api_version(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let saved = ApiKeys::load()
            .api_version(id.cli_name())
            .map(str::to_string);
        let selected = saved.clone().unwrap_or_default();
        let mut options: Vec<(String, SharedString)> = vec![
            (String::new(), self.t(K::AzureApiVersionDefault)),
            ("v1".to_string(), self.t(K::AzureApiVersionOpenAiCompatible)),
        ];
        if let Some(custom) = saved.filter(|v| !v.is_empty() && v != "v1") {
            options.push((custom.clone(), custom.into()));
        }
        let control = self.select(
            "azure-api-version",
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
                let value = (!v.is_empty()).then(|| v.to_string());
                let mut keys = ApiKeys::load();
                let before = keys.api_version(id.cli_name()).map(str::to_string);
                keys.set_api_version(id.cli_name(), value);
                match keys.save() {
                    Ok(()) => {
                        if keys.api_version(id.cli_name()) != before.as_deref() {
                            crate::credentials_changed(cx, id);
                        }
                    }
                    Err(e) => eprintln!("settings: api keys save: {e}"),
                }
                cx.notify();
            },
            cx,
        );
        Self::group(
            None,
            vec![Self::field(
                self.t(K::AzureApiVersionTitle),
                Some(self.t(K::AzureApiVersionHelp)),
                control,
            )],
            None,
        )
    }
}
