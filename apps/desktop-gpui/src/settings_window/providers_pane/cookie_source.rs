//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/CookieSourceSection.tsx
use super::*;

/// Help text per provider and source. Mirrors a subset of Tauri's `cookie_source_options_for`.
fn cookie_help_key(provider: &str, value: &str) -> Option<K> {
    match (provider, value) {
        ("codex", "auto") => Some(K::ProviderCodexAutoImportHelp),
        ("codex", "manual") => Some(K::CookieHelpCodexManual),
        ("codex", "off") => Some(K::CookieHelpCodexOff),
        ("claude", "auto") | ("claude", "manual") => Some(K::ProviderClaudeCookiesHelp),
        ("cursor", "auto") => Some(K::ProviderCursorCookieSourceHelp),
        ("cursor", "manual") => Some(K::CookieHelpCursorManual),
        ("grok", "auto") => Some(K::CookieHelpGrokAuto),
        ("grok", "manual") => Some(K::CookieHelpGrokManual),
        ("grok", "off") => Some(K::CookieHelpGrokOff),
        ("opencode", "auto") => Some(K::CookieHelpOpenCodeAuto),
        ("opencode", "manual") => Some(K::CookieHelpOpenCodeManual),
        ("factory", "auto") => Some(K::CookieHelpFactoryAuto),
        ("factory", "manual") => Some(K::CookieHelpFactoryManual),
        _ => None,
    }
}

impl SettingsView {
    pub(crate) fn prov_cookie_source(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let values = id.cookie_source_values();
        if values.is_empty() {
            return div().hidden();
        }
        let stored = self.settings.cookie_source(id).to_string();
        let selected = if values.contains(&stored.as_str()) {
            stored
        } else {
            values[0].to_string()
        };
        let options: Vec<(String, SharedString)> = values
            .iter()
            .map(|v| (v.to_string(), self.cookie_source_label(v)))
            .collect();
        let help = cookie_help_key(id.cli_name(), &selected).map(|k| self.t(k));
        let manual_missing = selected == "manual"
            && values.contains(&"auto")
            && self.settings.manual_cookie_header(id).trim().is_empty();

        let picker = self.select(
            "cookie-source",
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
                let v = v.to_string();
                this.update(cx, move |s| s.set_cookie_source(id, v));
            },
            cx,
        );

        let mut column = div().flex().flex_col().gap_2().child(picker);
        if manual_missing {
            let use_auto = Self::button(
                "cookie-use-automatic",
                self.t(K::ProviderUseAutomaticCookies),
                false,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update(cx, move |s| s.set_cookie_source(id, "auto"));
            }));
            column = column
                .child(
                    div()
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(self.t(K::ProviderManualCookieMissing)),
                )
                .child(use_auto);
        }

        Self::group(
            None,
            vec![Self::field(
                self.t(K::ProviderCookieSource),
                help,
                column.into_any_element(),
            )],
            None,
        )
    }

    fn cookie_source_label(&self, value: &str) -> SharedString {
        match value {
            "auto" => self.t(K::Automatic),
            "manual" => self.t(K::CookieSourceManual),
            "off" => self.t(K::ProviderDisabled),
            other => SharedString::from(other.to_string()),
        }
    }
}
