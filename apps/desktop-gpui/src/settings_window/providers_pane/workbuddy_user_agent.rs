//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/WorkBuddyUserAgentField.tsx (69 lines).
//! Shown only when the cookie source is "manual". Ported: the editable User-Agent box (full width),
//! saved as typed on Enter, when focus leaves the box (Tauri's onBlur), or with the Save button
//! (Save is skipped when the value equals the saved one), and Clear (empties the box and clears
//! the saved value).
//! Not ported: nothing else in this section.
use super::*;

impl SettingsView {
    pub(crate) fn prov_workbuddy_user_agent(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        if self.settings.cookie_source(id) != "manual" {
            return div().hidden();
        }
        let box_key = format!("workbuddy-ua:{}", id.cli_name());
        let saved = self.settings.manual_user_agent(id).to_string();

        // Enter, blur and Save share one save closure.
        let kb = box_key.clone();
        let save = std::rc::Rc::new(
            move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                let value = this.prov_field_text(&kb, cx);
                if value == this.settings.manual_user_agent(id) {
                    return;
                }
                this.update(cx, move |s| s.set_manual_user_agent(id, value));
            },
        );
        let s1 = save.clone();
        let s2 = save.clone();
        let s3 = save.clone();
        let input = self.prov_field(
            &box_key,
            "".into(),
            false,
            move || saved,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        self.prov_field_on_blur(&box_key, move |this, _, cx| s3(this, cx), cx);
        let has_value = !input.read(cx).text().trim().is_empty();

        let clear_key = box_key.clone();
        let clear = Self::button("workbuddy-ua-clear", self.t(K::ShortcutClearButton), false)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.prov_field_clear(&clear_key, cx);
                this.update(cx, move |s| s.set_manual_user_agent(id, ""));
            }));
        let save_button = Self::button("workbuddy-ua-save", self.t(K::Save), has_value)
            .on_click(cx.listener(move |this, _, _, cx| s2(this, cx)));

        let control = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(input)
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(save_button)
                    .child(clear),
            )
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
