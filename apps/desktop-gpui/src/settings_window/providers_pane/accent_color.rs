//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/AccentColorSection.tsx.
//! Ported: effective color swatch, saved value, the hex box (#RRGGBB; Enter, blur and Save all save;
//! empty clears the override), the inline invalid-color error (ProviderAccentColorInvalid; an invalid
//! value is not saved and the text stays in the box), reset (shown only when an override is saved),
//! and the native Windows color dialog (ChooseColorW, opened from the "Pick color" button; cancel changes
//! nothing). Off Windows the picker button does nothing.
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

/// "#RRGGBB" to a Win32 COLORREF (0x00BBGGRR).
#[cfg_attr(not(windows), allow(dead_code))]
fn hex_to_colorref(hex: &str) -> Option<u32> {
    let rgb = parse_hex_rgb(hex)?;
    let (r, g, b) = ((rgb >> 16) & 0xFF, (rgb >> 8) & 0xFF, rgb & 0xFF);
    Some(r | (g << 8) | (b << 16))
}

/// Win32 COLORREF (0x00BBGGRR) to "#RRGGBB".
#[cfg_attr(not(windows), allow(dead_code))]
fn colorref_to_hex(value: u32) -> String {
    let (r, g, b) = (value & 0xFF, (value >> 8) & 0xFF, (value >> 16) & 0xFF);
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// Opens the Windows color dialog seeded with `current`. Returns the picked "#RRGGBB", or None on cancel.
/// Must run on the UI thread; the dialog runs its own modal loop.
#[cfg(windows)]
fn pick_color_native(window: &gpui::Window, current: &str) -> Option<String> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows::Win32::Foundation::{COLORREF, HWND};
    use windows::Win32::UI::Controls::Dialogs::{
        CC_FULLOPEN, CC_RGBINIT, CHOOSECOLORW, ChooseColorW,
    };

    let hwnd = match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut core::ffi::c_void),
        _ => HWND(std::ptr::null_mut()),
    };
    let mut custom = [COLORREF(0); 16];
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(hex_to_colorref(current).unwrap_or(0)),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_RGBINIT | CC_FULLOPEN,
        ..Default::default()
    };
    let picked = unsafe { ChooseColorW(&mut cc) }.as_bool();
    if !picked {
        return None;
    }
    Some(colorref_to_hex(cc.rgbResult.0))
}

#[cfg(not(windows))]
fn pick_color_native(_window: &gpui::Window, _current: &str) -> Option<String> {
    None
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
                    this.prov_error_set(&reset_key, None);
                    cx.notify();
                }));
            controls = controls.child(reset);
        }

        // Enter, blur, Save and the native picker share one save: empty clears the override, a valid
        // #RRGGBB is stored uppercase and written back into the box, anything else shows the inline
        // error and is not saved.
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
                        this.prov_error_set(&key, None);
                        cx.notify();
                        return;
                    }
                    let Some(hex) = normalize_hex(text) else {
                        let msg = this.t(K::ProviderAccentColorInvalid).to_string();
                        this.prov_error_set(&key, Some(msg));
                        cx.notify();
                        return;
                    };
                    this.prov_error_set(&key, None);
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
        let s3 = save.clone();
        self.prov_field_on_blur(&key, move |this, _text, cx| s3(this, cx), cx);

        let s2 = save.clone();
        let save_button = Self::button("accent-save", self.t(K::Save), true)
            .on_click(cx.listener(move |this, _, _, cx| s2(this, cx)));

        // TODO locale: no existing key for "Pick color"; add AccentColorPick = Pick color… to the locale files.
        let picker_key = key.clone();
        let s4 = save.clone();
        let picker_button = Self::button("accent-picker", SharedString::from("Pick color…"), false)
            .on_click(cx.listener(move |this, _, window, cx| {
                let current = this.settings.effective_accent_color(id);
                let Some(hex) = pick_color_native(window, &current) else {
                    return;
                };
                let entry = this.providers.inputs.borrow().get(&picker_key).cloned();
                if let Some(e) = entry {
                    e.update(cx, |i, cx| i.set_text(hex.as_str(), cx));
                }
                s4(this, cx);
            }));

        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(controls)
            .child(input);
        if let Some(error) = self.prov_error(&key) {
            body = body.child(error);
        }
        let body = body.child(
            div()
                .flex()
                .gap(px(8.0))
                .child(save_button)
                .child(picker_button),
        );
        Self::group(
            Some(self.t(K::ProviderAccentColor)),
            vec![body.into_any_element()],
            Some(self.t(K::ProviderAccentColorHelper).into_any_element()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_colorref_round_trip() {
        // COLORREF is 0x00BBGGRR, so #112233 (R=0x11, G=0x22, B=0x33) is 0x00332211.
        assert_eq!(hex_to_colorref("#112233"), Some(0x0033_2211));
        assert_eq!(colorref_to_hex(0x0033_2211), "#112233");
        assert_eq!(
            colorref_to_hex(hex_to_colorref("#FF5733").unwrap()),
            "#FF5733"
        );
        assert_eq!(hex_to_colorref("#12345"), None);
        assert_eq!(hex_to_colorref("#GG0000"), None);
    }
}
