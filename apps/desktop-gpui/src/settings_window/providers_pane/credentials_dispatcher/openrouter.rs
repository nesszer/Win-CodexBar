//! Tauri: credentials/OpenRouterManagementCreds.tsx. Ported: the set/not-set state, the masked
//! key box (Enter or Save stores it in settings, as set_management_api_token does) and Clear.
//! The key is never shown or logged. Not ported: blur-save and the inline error line.
use super::*;
use codexbar::locale::{LocaleKey as K, get_text};

/// Tauri's validate_single_line_secret rule (commands/mod.rs), copied: that helper is private.
fn valid_secret(v: &str) -> bool {
    let t = v.trim();
    !t.is_empty() && t.len() <= 4096 && !t.contains(['\r', '\n'])
}

impl SettingsView {
    pub(crate) fn cred_openrouter(&self, cx: &mut Context<Self>) -> Div {
        let id = ProviderId::OpenRouter;
        let title: SharedString = get_text(self.lang(), K::OpenRouterManagementKeyTitle).into();
        let is_set = self.settings.management_api_token(id).is_some();
        let key = "openrouter-mgmt:openrouter".to_string();
        let save = {
            let key = key.clone();
            std::rc::Rc::new(
                move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                    let v = this.prov_field_text(&key, cx);
                    if !valid_secret(&v) {
                        return;
                    }
                    this.update(cx, |s| {
                        s.set_management_api_token(id, Some(v.trim().to_string()))
                    });
                    this.prov_field_clear(&key, cx);
                },
            )
        };
        let s1 = save.clone();
        let input = self.prov_field(
            &key,
            self.t(K::PasteApiKeyHere),
            true,
            String::new,
            move |this, _, cx| s1(this, cx),
            cx,
        );
        let can_save = valid_secret(&input.read(cx).text());
        let status = if is_set {
            self.t(K::KeySet)
        } else {
            self.t(K::ApiKeyNotSet)
        };
        let mut buttons = div().flex().gap(px(8.0)).child(
            Self::button("openrouter-mgmt-save", self.t(K::Save), can_save)
                .on_click(cx.listener(move |this, _, _, cx| save(this, cx))),
        );
        if is_set {
            buttons = buttons.child(
                Self::button("openrouter-mgmt-clear", self.t(K::Remove), false).on_click(
                    cx.listener(move |this, _, _, cx| {
                        this.update(cx, |s| s.set_management_api_token(id, None));
                    }),
                ),
            );
        }
        // TODO locale: no OpenRouterManagementKeyLabel key verified in locale_keys!.
        cred_section(
            title,
            vec![
                SettingsView::field("Management API key".into(), None, cred_value(status)),
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .py(px(6.0))
                    .child(input)
                    .child(buttons)
                    .into_any_element(),
            ],
        )
    }
}
