//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/AccentColorSection.tsx.
//! Ported: effective color swatch, saved value, and reset (shown only when an override is saved).
//! Not ported: the hex text input (needs a focus handle and blur-save, not wired in providers_pane)
//! and the native color picker (no GPUI equivalent).
use super::*;

fn parse_hex_rgb(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

impl SettingsView {
    pub(crate) fn prov_accent_color(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let effective = self.settings.effective_accent_color(id);
        let swatch_rgb = parse_hex_rgb(&effective).unwrap_or(ACCENT);
        let swatch = div()
            .flex_none()
            .size(px(16.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(white(0.1))
            .bg(rgb(swatch_rgb));
        let value = div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(swatch)
            .child(
                div()
                    .text_size(px(12.5))
                    .text_color(rgb(TEXT))
                    .child(SharedString::from(effective.clone())),
            );
        let mut controls = div().flex().items_center().gap(px(8.0)).child(value);
        if self.settings.accent_color(id).is_some() {
            let reset = Self::button("accent-reset", self.t(K::ProviderAccentColorReset), false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update(cx, |s| s.set_accent_color(id, None::<String>))
                }));
            controls = controls.child(reset);
        }
        let stub = div()
            .text_size(px(12.0))
            .text_color(rgb(TEXT_2))
            .child("Not ported to GPUI yet.");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(controls)
            .child(stub);
        Self::group(
            Some(self.t(K::ProviderAccentColor)),
            vec![body.into_any_element()],
            Some(self.t(K::ProviderAccentColorHelper).into_any_element()),
        )
    }
}
