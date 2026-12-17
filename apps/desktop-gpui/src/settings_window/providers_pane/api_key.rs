//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/ApiKeySection.tsx (285 lines).
//! Ported: title, status badge with the masked stored key, label, last-updated line,
//! help text, dashboard link and Remove (ApiKeys load, remove, save).
//! Edit form: masked key box and label box (shared TextInput), Save and Cancel; Enter in
//! either box saves. Not ported: the busy state and the inline save-error line.
use super::*;
use codexbar::settings::{ApiKeys, get_api_key_providers};

impl SettingsView {
    pub(crate) fn prov_api_key(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri renders nothing for providers outside the API-key list.
        let Some(info) = get_api_key_providers().into_iter().find(|p| p.id == id) else {
            return div();
        };
        let lang = self.lang();
        let cli = id.cli_name();
        let keys = ApiKeys::load();
        // Only the masked key is read here; the raw key is never rendered or logged.
        let saved = keys
            .get_all_for_display()
            .into_iter()
            .find(|k| k.provider_id == cli);
        let is_saved = saved.is_some();

        let mut rows: Vec<AnyElement> = Vec::new();
        let status = match &saved {
            Some(entry) => format!("{}  {}", self.t(K::KeySet), entry.masked_key),
            None => self.t(K::ApiKeyNotSet).to_string(),
        };
        rows.push(
            div()
                .py(px(6.0))
                .text_size(px(12.48))
                .text_color(rgb(TEXT))
                .child(status)
                .into_any_element(),
        );
        if let Some(entry) = &saved {
            if let Some(label) = entry.label.as_deref().filter(|l| !l.is_empty()) {
                rows.push(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(TEXT_2))
                        .child(label.to_string())
                        .into_any_element(),
                );
            }
            // Tauri: {t("LastUpdated")} {saved.savedAt}; the string has no placeholder.
            let updated = format!("{} {}", self.t(K::LastUpdated), entry.saved_at);
            rows.push(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(updated)
                    .into_any_element(),
            );
        }
        if let Some(help) = info.api_key_help {
            rows.push(
                div()
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .text_color(rgb(TEXT_2))
                    .child(help)
                    .into_any_element(),
            );
        }

        let mut buttons: Vec<AnyElement> = Vec::new();
        let add_label = if is_saved {
            self.t(K::ApiKeyUpdate)
        } else {
            self.t(K::AddKey)
        };
        let form_key = format!("apikey:{cli}");
        let editing = self.providers.editing.contains(&form_key);
        if !editing {
            let fk = form_key.clone();
            buttons.push(
                Self::button("api-key-add", add_label, true)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.providers.editing.insert(fk.clone());
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if is_saved {
            buttons.push(
                Self::button("api-key-remove", self.t(K::Remove), false)
                    .on_click(cx.listener(move |_, _, _, cx| {
                        let mut keys = ApiKeys::load();
                        keys.remove(cli);
                        if let Err(e) = keys.save() {
                            eprintln!("settings: api keys save: {e}");
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }
        if let Some(url) = info.dashboard_url {
            let label = format_locale(lang, K::OpenProviderDashboard, &[info.name]);
            buttons.push(
                Self::button("api-key-dashboard", label.into(), false)
                    .on_click(cx.listener(move |_, _, _, cx| cx.open_url(url)))
                    .into_any_element(),
            );
        }
        rows.push(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .children(buttons)
                .into_any_element(),
        );
        if editing {
            let key_box = format!("{form_key}:key");
            let label_box = format!("{form_key}:label");
            let saved_label = saved
                .as_ref()
                .and_then(|e| e.label.clone())
                .unwrap_or_default();
            let save = {
                let (fk, kb, lb) = (form_key.clone(), key_box.clone(), label_box.clone());
                move |this: &mut SettingsView, cx: &mut Context<SettingsView>| {
                    let key = this.prov_field_text(&kb, cx);
                    let key = key.trim();
                    if key.is_empty() {
                        return;
                    }
                    let label = this.prov_field_text(&lb, cx);
                    let label = label.trim();
                    let mut keys = ApiKeys::load();
                    keys.set(cli, key, (!label.is_empty()).then_some(label));
                    if let Err(e) = keys.save() {
                        eprintln!("settings: api keys save: {e}");
                        return;
                    }
                    this.prov_field_clear(&kb, cx);
                    this.prov_field_clear(&lb, cx);
                    this.providers.editing.remove(&fk);
                    cx.notify();
                }
            };
            let save = std::rc::Rc::new(save);
            let s1 = save.clone();
            let key_input = self.prov_field(
                &key_box,
                self.t(K::PasteApiKeyHere),
                true,
                String::new,
                move |this, _, cx| s1(this, cx),
                cx,
            );
            let s2 = save.clone();
            let label_input = self.prov_field(
                &label_box,
                self.t(K::ApiKeyLabelOptional),
                false,
                move || saved_label,
                move |this, _, cx| s2(this, cx),
                cx,
            );
            let has_key = !key_input.read(cx).text().trim().is_empty();
            let (fk, kb, lb) = (form_key.clone(), key_box.clone(), label_box.clone());
            let s3 = save.clone();
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .pt(px(6.0))
                    .child(key_input)
                    .child(label_input)
                    .child(
                        div()
                            .flex()
                            .gap(px(8.0))
                            .child(
                                Self::button("api-key-save", self.t(K::Save), has_key)
                                    .on_click(cx.listener(move |this, _, _, cx| s3(this, cx))),
                            )
                            .child(
                                Self::button("api-key-cancel", self.t(K::Cancel), false).on_click(
                                    cx.listener(move |this, _, _, cx| {
                                        this.prov_field_clear(&kb, cx);
                                        this.prov_field_clear(&lb, cx);
                                        this.providers.editing.remove(&fk);
                                        cx.notify();
                                    }),
                                ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        Self::group(Some(self.t(K::ApiKeyTitle)), rows, None)
    }
}
