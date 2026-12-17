//! Provider switcher shortcuts dialog (SwitcherShortcutsDialog.tsx and
//! SwitcherShortcutsSection.tsx), opened from the General pane.
//! Not ported yet: the dialog says so.

use super::*;

impl SettingsView {
    pub(crate) fn sheet(&self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .id("switcher-sheet")
            .absolute()
            .inset_0()
            .occlude()
            .bg(gpui::rgba(0x00000080))
            .flex()
            .items_center()
            .justify_center()
            .on_click(cx.listener(|this, _, _, cx| {
                this.switcher_sheet = false;
                cx.notify();
            }))
            .child(
                div()
                    .id("switcher-dialog")
                    .w(px(420.0))
                    .bg(rgb(MENU_BG))
                    .border_1()
                    .border_color(white(0.12))
                    .rounded(px(10.0))
                    .p(px(16.0))
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .on_click(|_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight(650.0))
                            .child(self.t(K::SwitcherShortcutsTitle)),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(TEXT_2))
                            .child("Provider switcher shortcuts are not ported to GPUI yet."),
                    )
                    .child(div().flex().justify_end().child(
                        Self::button("sheet-done", "OK".into(), true).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.switcher_sheet = false;
                                cx.notify();
                            },
                        )),
                    )),
            )
            .into_any_element()
    }
}
