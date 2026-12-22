//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/WayfinderGatewaySection.tsx (85 lines).
//! Ported: the URL input, Save and Enter. The URL is checked with the same per-provider validator
//! as the Tauri command, trimmed first, then saved through `update`. A failed check shows as an
//! inline error line above Save (Tauri's role="alert"); the typed text stays in the box. The line
//! clears on the next successful check. No blur-save, as in Tauri (Save and Enter only).
use super::*;

impl SettingsView {
    pub(crate) fn prov_wayfinder_gateway(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let (title, label, help) = match id {
            ProviderId::Wayfinder => (
                K::WayfinderGatewayTitle,
                K::WayfinderGatewayLabel,
                K::WayfinderGatewayHelp,
            ),
            ProviderId::Bifrost => (
                K::BifrostGatewayTitle,
                K::WayfinderGatewayLabel,
                K::BifrostGatewayHelp,
            ),
            ProviderId::Aixy => (K::AixyGatewayTitle, K::AixyGatewayLabel, K::AixyGatewayHelp),
            ProviderId::ClawRouter => (
                K::ClawRouterGatewayTitle,
                K::AixyGatewayLabel,
                K::ClawRouterGatewayHelp,
            ),
            _ => return div(),
        };
        let key = format!("gateway:{}", id.cli_name());
        let initial = self.settings.gateway_url(id).trim().to_string();

        // Same check as Tauri's set_provider_gateway_url: trim, validate per provider, then save.
        // The error text names the problem and never echoes the URL.
        let save = {
            let key = key.clone();
            std::rc::Rc::new(
                move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                    let value = this.prov_field_text(&key, cx);
                    let value = value.trim().to_string();
                    let checked = match id {
                        ProviderId::Wayfinder => {
                            codexbar::providers::wayfinder::parse_gateway_url(&value).map(|_| ())
                        }
                        ProviderId::Bifrost => {
                            codexbar::providers::bifrost::validate_gateway_url(&value)
                        }
                        ProviderId::Aixy => codexbar::providers::aixy::validate_gateway_url(&value),
                        ProviderId::ClawRouter => {
                            codexbar::providers::clawrouter::validate_gateway_url(&value)
                        }
                        _ => return,
                    };
                    if let Err(e) = checked {
                        this.prov_error_set(&key, Some(e.to_string()));
                        return;
                    }
                    this.prov_error_set(&key, None);
                    this.update(cx, |s| s.set_gateway_url(id, value));
                },
            )
        };
        let s1 = save.clone();
        let url_box = self.prov_field(
            &key,
            "".into(),
            false,
            move || initial,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let s2 = save.clone();
        let save_button = Self::button("wayfinder-gateway-save", self.t(K::Save), true)
            .on_click(cx.listener(move |this, _, _, cx| s2(this, cx)))
            .into_any_element();
        let mut footer = div().flex().flex_col().gap_2();
        if let Some(err) = self.prov_error(&key) {
            footer = footer.child(err);
        }
        let footer = footer.child(save_button).into_any_element();
        Self::group(
            Some(self.t(title)),
            vec![Self::field(
                self.t(label),
                Some(self.t(help)),
                url_box.into_any_element(),
            )],
            Some(footer),
        )
    }
}
