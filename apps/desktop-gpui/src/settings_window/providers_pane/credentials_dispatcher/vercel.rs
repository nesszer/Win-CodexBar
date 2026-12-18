//! Tauri: credentials/VercelAccessTokenCreds.tsx. Ported: the masked access-token box (Enter or
//! Save stores it with set_management_api_token, as Tauri's set_vercel_access_token does), the
//! placeholder when a token is set, Remove, and the inline error line for a rejected token. The
//! token is never shown or logged. Not ported: blur-save (Tauri has none). An empty box is a silent
//! no-op, as in Tauri, whose Save button is disabled then.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

/// Tauri's validate_single_line_secret rule with MAX_API_KEY_LEN (commands/mod.rs), copied: that
/// helper is private.
fn valid_token(v: &str) -> bool {
    let t = v.trim();
    !t.is_empty() && t.len() <= 16 * 1024 && !t.contains(['\r', '\n'])
}

// TODO locale: Tauri shows the backend's validation text here.
const INVALID_TOKEN: &str = "Enter the access token on one line, 16 KB or less.";

impl SettingsView {
    pub(crate) fn cred_vercel(&self, cx: &mut Context<Self>) -> Div {
        let id = ProviderId::Vercel;
        let title: SharedString = get_text(self.lang(), K::VercelAccessTokenTitle).into();
        let is_set = self.settings.management_api_token(id).is_some();
        let key = "vercel-token:vercel".to_string();
        let save = {
            let key = key.clone();
            std::rc::Rc::new(
                move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                    let v = this.prov_field_text(&key, cx);
                    if v.trim().is_empty() {
                        return;
                    }
                    if !valid_token(&v) {
                        this.prov_error_set(&key, Some(INVALID_TOKEN.to_string()));
                        cx.notify();
                        return;
                    }
                    this.update(cx, |s| {
                        s.set_management_api_token(id, Some(v.trim().to_string()))
                    });
                    this.prov_error_set(&key, None);
                    this.prov_field_clear(&key, cx);
                },
            )
        };
        let s1 = save.clone();
        let placeholder = if is_set {
            self.t(K::VercelAccessTokenConfigured)
        } else {
            "".into()
        };
        let input = self.prov_field(
            &key,
            placeholder,
            true,
            String::new,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let mut buttons = div().flex().gap(px(8.0)).child(
            Self::button("vercel-token-save", self.t(K::Save), true)
                .on_click(cx.listener(move |this, _, _, cx| save(this, cx))),
        );
        if is_set {
            let key_rm = key.clone();
            buttons = buttons.child(
                Self::button("vercel-token-remove", self.t(K::Remove), false).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.update(cx, |s| s.set_management_api_token(id, None));
                        this.prov_error_set(&key_rm, None);
                        this.prov_field_clear(&key_rm, cx);
                    }),
                ),
            );
        }
        let mut column = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .py(px(6.0))
            .child(input)
            .child(buttons);
        if let Some(err) = self.prov_error(&key) {
            column = column.child(err);
        }
        cred_section(
            title,
            vec![
                SettingsView::field(
                    self.t(K::VercelAccessTokenLabel),
                    None,
                    column.into_any_element(),
                ),
                cred_caption(self.t(K::VercelAccessTokenHelp)),
            ],
        )
    }
}
