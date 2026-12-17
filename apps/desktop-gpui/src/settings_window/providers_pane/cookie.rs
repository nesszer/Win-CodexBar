//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/CookieSection.tsx (245 lines).
//! Ported: the saved state (badge and save date only; the cookie header is never shown) and
//! Remove, which clears the saved header in manual_cookies.json.
//! Not ported: browser detection and import (needs the Tauri importable-store filter and the
//! cookie extractor wiring) and pasting a header (needs a focus handle). Both are captioned,
//! never hidden: Import is shown disabled, and the paste box is read-only with Save disabled.
use super::*;
use codexbar::settings::ManualCookies;

const NOT_PORTED: &str = "Not ported to GPUI yet."; // TODO locale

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

        // Paste box: read-only placeholder, Save disabled, with the caption.
        let paste = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .child(
                div()
                    .min_h(px(58.0))
                    .p(px(8.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(white(0.08))
                    .bg(white(0.03))
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(self.t(placeholder_key(id))),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        Self::button("cookie-save", self.t(K::BrowserCookieSave), true)
                            .opacity(0.5),
                    )
                    .child(caption()),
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
