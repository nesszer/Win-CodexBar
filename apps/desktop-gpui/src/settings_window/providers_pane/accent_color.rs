//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/AccentColorSection.tsx.
//! Ported: effective color swatch, saved value, the hex box (#RRGGBB, saves on Enter or Save; empty
//! clears the override), and reset (shown only when an override is saved).
//! Not ported: blur-save (the shared text box has no blur event here), the inline invalid-color
//! error line (an invalid value is not saved and the text stays in the box), and the native color
//! picker (no GPUI equivalent; captioned below the box).
use super::*;

fn parse_hex_rgb(value: &str) -> Option<u32> {
    let hex = value.trim().trim_start_matches('#');
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u32::from_str_radix(hex, 16).ok()
}

/// Tauri's rule: trim, drop one leading '#', need exactly six hex digits; stored as "#RRGGBB".
fn normalize_hex(value: &str) -> Option<String> {
    let v = value.trim();
    let hex = v.strip_prefix('#').unwrap_or(v);
    if hex.len() != 6 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    Some(format!("#{}", hex.to_ascii_uppercase()))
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
        let key = format!("accent:{}", id.cli_name());
        if self.settings.accent_color(id).is_some() {
            let reset_key = key.clone();
            let reset = Self::button("accent-reset", self.t(K::ProviderAccentColorReset), false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.update(cx, |s| s.set_accent_color(id, None::<String>));
                    this.prov_field_clear(&reset_key, cx);
                    cx.notify();
                }));
            controls = controls.child(reset);
        }

        // Enter in the box and the Save button share one save: empty clears the override,
        // a valid #RRGGBB is stored uppercase and written back into the box, anything else is kept
        // in the box and not saved.
        let save = {
            let key = key.clone();
            std::rc::Rc::new(
                move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                    let text = this.prov_field_text(&key, cx);
                    let text = text.trim();
                    if text.is_empty() {
                        if this.settings.accent_color(id).is_some() {
                            this.update(cx, |s| s.set_accent_color(id, None::<String>));
                        }
                        cx.notify();
                        return;
                    }
                    let Some(hex) = normalize_hex(text) else {
                        return;
                    };
                    if this.settings.accent_color(id) != Some(hex.as_str()) {
                        this.update(cx, |s| s.set_accent_color(id, Some(hex.clone())));
                    }
                    let entry = this.providers.inputs.borrow().get(&key).cloned();
                    if let Some(e) = entry {
                        e.update(cx, |i, cx| i.set_text(hex.as_str(), cx));
                    }
                    cx.notify();
                },
            )
        };

        let saved = self.settings.accent_color(id).unwrap_or("").to_string();
        let s1 = save.clone();
        let input = self.prov_field(
            &key,
            SharedString::from(codexbar::core::brand_color(id)),
            false,
            move || saved,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let s2 = save.clone();
        let save_button = Self::button("accent-save", self.t(K::Save), true)
            .on_click(cx.listener(move |this, _, _, cx| s2(this, cx)));

        let picker = div()
            .text_size(px(12.0))
            .text_color(rgb(TEXT_2))
            .child("Native color picker: not ported to GPUI yet.");
        let body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(controls)
            .child(input)
            .child(div().flex().gap(px(8.0)).child(save_button))
            .child(picker);
        Self::group(
            Some(self.t(K::ProviderAccentColor)),
            vec![body.into_any_element()],
            Some(self.t(K::ProviderAccentColorHelper).into_any_element()),
        )
    }
}
