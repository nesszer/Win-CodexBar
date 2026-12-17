//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/CookieSection.tsx (245 lines).
//! Ported: the saved state (badge and save date only; the cookie header is never shown),
//! Remove (clears the saved header in manual_cookies.json), and the paste box: a masked
//! TextInput saved with Enter or the Save button, using set_manual_cookie's rules (trimmed,
//! non-empty, one line, at most 64 KiB). Blur-save is not supported.
//! Not ported: browser detection and import (needs the Tauri importable-store filter and the
//! cookie extractor wiring) and the inline save-error line (save errors go to stderr only).
//! Import is shown disabled with its caption, never hidden.
use super::*;
use codexbar::settings::ManualCookies;

const NOT_PORTED: &str = "Not ported to GPUI yet."; // TODO locale

/// Same limit as Tauri's commands::MAX_COOKIE_HEADER_LEN.
const MAX_COOKIE_HEADER_LEN: usize = 64 * 1024;

fn caption() -> Div {
    div()
        .text_size(px(12.0))
        .text_color(rgb(TEXT_2))
        .child(NOT_PORTED) // TODO locale
}

/// Same mapping as Tauri's cookiePlaceholder: ollama and t3chat get their own hint.
fn placeholder_key(id: ProviderId) -> K {
    match id.cli_name() {
        "ollama" => K::BrowserCookiePlaceholderOllama,
        "t3chat" => K::BrowserCookiePlaceholderCurl,
        _ => K::BrowserCookiePlaceholderDefault,
    }
}

/// Tauri's validate_single_line_secret rules, on a trimmed value. The reason never includes the value.
fn cookie_header_error(value: &str) -> Option<&'static str> {
    if value.is_empty() {
        Some("Cookie header is empty")
    } else if value.len() > MAX_COOKIE_HEADER_LEN {
        Some("Cookie header is too long")
    } else if value.contains('\r') || value.contains('\n') {
        Some("Cookie header must be a single line")
    } else {
        None
    }
}

impl SettingsView {
    pub(crate) fn prov_cookie(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri renders nothing for providers without a cookie domain.
        if id.cookie_domain().is_none() {
            return div();
        }
        let cli = id.cli_name();
        let saved = ManualCookies::load()
            .get_all_for_display()
            .into_iter()
            .find(|c| c.provider_id == cli);

        let saved_row = match saved {
            Some(entry) => {
                let badge = div()
                    .px(px(8.0))
                    .py(px(3.0))
                    .rounded(px(6.0))
                    .bg(white(0.05))
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT))
                    .child(self.t(K::BrowserCookieSavedBadge));
                let date = div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(SharedString::from(entry.saved_at));
                let remove = Self::button("cookie-remove", self.t(K::BrowserCookieRemove), false)
                    .on_click(cx.listener(move |_this, _, _, cx| {
                        let mut cookies = ManualCookies::load();
                        cookies.remove(cli);
                        if let Err(e) = cookies.save() {
                            eprintln!("settings: manual cookies save: {e}");
                        }
                        cx.notify();
                    }));
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(badge)
                    .child(date)
                    .child(remove)
            }
            None => div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_2))
                .child(self.t(K::BrowserCookieNoneSaved)),
        };

        // Import from a detected browser: shown disabled, with the caption.
        let import = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                Self::button(
                    "cookie-import",
                    self.t(K::BrowserCookieImportFromBrowser),
                    false,
                )
                .opacity(0.5),
            )
            .child(caption());

        // Paste box: masked, editable. Enter and Save share one save closure.
        let box_key = format!("cookie:{cli}");
        let kb = box_key.clone();
        let save = std::rc::Rc::new(
            move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                let value = this.prov_field_text(&kb, cx);
                let value = value.trim();
                if value.is_empty() {
                    return;
                }
                if let Some(reason) = cookie_header_error(value) {
                    eprintln!("settings: manual cookies: {reason}");
                    return;
                }
                let mut cookies = ManualCookies::load();
                cookies.set(cli, value);
                if let Err(e) = cookies.save() {
                    eprintln!("settings: manual cookies save: {e}");
                    return;
                }
                this.prov_field_clear(&kb, cx);
                cx.notify();
            },
        );
        let s1 = save.clone();
        let s2 = save.clone();
        let input = self.prov_field(
            &box_key,
            self.t(placeholder_key(id)),
            true,
            String::new,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let has_value = !input.read(cx).text().trim().is_empty();
        let paste = div().flex().flex_col().gap(px(6.0)).child(input).child(
            div().flex().flex_row().items_center().gap(px(8.0)).child(
                Self::button("cookie-save", self.t(K::BrowserCookieSave), has_value)
                    .on_click(cx.listener(move |this, _, _, cx| s2(this, cx))),
            ),
        );

        let body = div()
            .flex()
            .flex_col()
            .gap(px(12.0))
            .child(saved_row)
            .child(import)
            .child(paste);
        Self::group(
            Some(self.t(K::BrowserCookiesSectionTitle)),
            vec![body.into_any_element()],
            None,
        )
    }
}
