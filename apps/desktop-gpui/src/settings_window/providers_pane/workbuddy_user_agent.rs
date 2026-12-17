//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/WorkBuddyUserAgentField.tsx (69 lines).
//! Shown only when the cookie source is "manual". The saved User-Agent is read-only here: the text
//! input needs a FocusHandle this view does not own, so editing is not ported. Clear is wired.
use super::*;

impl SettingsView {
    pub(crate) fn prov_workbuddy_user_agent(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        if self.settings.cookie_source(id) != "manual" {
            return div();
        }
        let saved = self.settings.manual_user_agent(id).to_string();
        let shown: SharedString = if saved.is_empty() {
            "—".into()
        } else {
            saved.clone().into()
        };
        let value = div().text_color(rgb(TEXT)).child(shown);
        let caption = div()
            .text_color(rgb(TEXT_2))
            .child("Not ported to GPUI yet."); // TODO locale
        let clear = Self::button("workbuddy-ua-clear", "Clear".into(), false) // TODO locale
            .on_click(cx.listener(move |this, _, _, cx| {
                this.update(cx, |s| s.set_manual_user_agent(id, ""));
            }));
        let control = div()
            .flex_col()
            .child(value)
            .child(caption)
            .child(clear)
            .into_any_element();
        Self::group(
            None,
            vec![Self::field(
                self.t(K::WorkBuddyUserAgentLabel),
                Some(self.t(K::WorkBuddyUserAgentHelp)),
                control,
            )],
            None,
        )
    }
}
