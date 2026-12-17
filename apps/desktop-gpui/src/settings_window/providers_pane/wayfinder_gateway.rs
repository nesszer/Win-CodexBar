//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/WayfinderGatewaySection.tsx (85 lines).
//! The URL is an input in Tauri. This pane has no FocusHandle for it, so the saved URL is shown read-only,
//! and Save is dimmed because there is no draft to save.
use super::*;

impl SettingsView {
    pub(crate) fn prov_wayfinder_gateway(&self, id: ProviderId, _cx: &mut Context<Self>) -> Div {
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
        let current = self.settings.gateway_url(id).trim().to_string();
        let shown = if current.is_empty() {
            "—".to_string()
        } else {
            current
        };
        let url_box = Self::control("wayfinder-gateway-url")
            .child(SharedString::from(shown))
            .into_any_element();
        let save = Self::button("wayfinder-gateway-save", self.t(K::Save), true)
            .opacity(0.5)
            .into_any_element();
        let caption = div()
            .text_color(rgb(TEXT_2))
            .child("Not ported to GPUI yet.") // TODO locale
            .into_any_element();
        let footer = div()
            .flex()
            .items_center()
            .gap_2()
            .child(save)
            .child(caption)
            .into_any_element();
        Self::group(
            Some(self.t(title)),
            vec![Self::field(self.t(label), Some(self.t(help)), url_box)],
            Some(footer),
        )
    }
}
