//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/QuickActionsSection.tsx (78 lines).
//! Ported: the usage dashboard and status page links, from the provider's static metadata.
//! Ported: Buy credits, when the provider supports credits and has a dashboard URL (Tauri's
//! provider_detail.rs uses the dashboard URL for credit providers).
//! Not ported: Switch account (it runs the provider login flow, which lives in files this section does not own).
//! It keeps its caption.
use super::*;

impl SettingsView {
    pub(crate) fn prov_quick_actions(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let meta = id.metadata();
        // Tauri renders nothing when the provider has no dashboard and no status page.
        if meta.dashboard_url.is_none() && meta.status_page_url.is_none() {
            return div();
        }
        let mut buttons: Vec<AnyElement> = Vec::new();
        if let Some(url) = meta.dashboard_url {
            buttons.push(
                Self::button(
                    "quick-usage-dashboard",
                    self.t(K::ActionUsageDashboard),
                    false,
                )
                .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                .into_any_element(),
            );
        }
        if let Some(url) = meta.status_page_url {
            buttons.push(
                Self::button("quick-status-page", self.t(K::ActionStatusPage), false)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                    .into_any_element(),
            );
        }
        if meta.supports_credits {
            if let Some(url) = meta.dashboard_url {
                buttons.push(
                    Self::button("quick-buy-credits", self.t(K::ActionBuyCredits), false)
                        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                        .into_any_element(),
                );
            }
        }
        let mut body: Vec<AnyElement> = vec![
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .children(buttons)
                .into_any_element(),
        ];
        if meta.dashboard_url.is_some() {
            // Switch account: not ported (see header).
            body.push(
                div()
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(self.t(K::SwitchAccountNotPorted))
                    .into_any_element(),
            );
        }
        SettingsView::group(None, body, None)
    }
}
