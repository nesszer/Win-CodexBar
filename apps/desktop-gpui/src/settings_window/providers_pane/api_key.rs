//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/ApiKeySection.tsx (285 lines).
//! Ported: title, status badge with the masked stored key, label, last-updated line,
//! help text, dashboard link, Remove (ApiKeys load, remove, save) and the edit form.
//! Edit form: masked key box and label box (shared TextInput), Save and Cancel; Enter in
//! either box saves. Saves and removes run on the background executor. While one is in flight
//! Add, Save, Cancel and Remove are faded and do nothing (Tauri's busy state). The inputs stay
//! editable because GPUI inputs have no disabled mode. A failed write shows as an inline error
//! line under the title (Tauri's settings-status--error) and clears on the next attempt.
use super::*;
use codexbar::settings::{ApiKeys, get_api_key_providers};

thread_local! {
    /// Providers with an ApiKeys write in flight, keyed by CLI name (Tauri's `busy`).
    static API_KEY_BUSY: std::cell::RefCell<std::collections::HashSet<&'static str>> =
        std::cell::RefCell::new(std::collections::HashSet::new());
}

fn api_key_busy(cli: &str) -> bool {
    API_KEY_BUSY.with(|b| b.borrow().contains(cli))
}

fn store_api_key(keys: &mut ApiKeys, provider: &str, key: &str, label: Option<&str>) -> bool {
    let before = keys.get(provider).map(str::to_owned);
    keys.set(provider, key, label);
    before.as_deref() != keys.get(provider)
}

fn remove_stored_api_key(keys: &mut ApiKeys, provider: &str) -> bool {
    let before = keys.get(provider).map(str::to_owned);
    keys.remove(provider);
    before.as_deref() != keys.get(provider)
}

/// Runs one ApiKeys write off the UI thread, then saves. A write for the same provider while one
/// is in flight is ignored. On success `on_ok` runs on the view; on failure the message goes to
/// the form's inline error line (key `apikey:{cli}`).
fn api_key_write(
    cx: &mut Context<SettingsView>,
    id: ProviderId,
    write: impl FnOnce(&mut ApiKeys) -> bool + Send + 'static,
    on_ok: impl FnOnce(&mut SettingsView, &mut Context<SettingsView>) + 'static,
) {
    let cli = id.cli_name();
    if !API_KEY_BUSY.with(|b| b.borrow_mut().insert(cli)) {
        return;
    }
    cx.notify();
    let fk = format!("apikey:{cli}");
    let task = cx.background_executor().spawn(async move {
        let mut keys = ApiKeys::load();
        let changed = write(&mut keys);
        keys.save().map(|()| changed).map_err(|e| e.to_string())
    });
    cx.spawn(async move |this, cx| {
        let result = task.await;
        API_KEY_BUSY.with(|b| b.borrow_mut().remove(cli));
        if matches!(result, Ok(true)) {
            // On the app, so the change counts when Settings has closed.
            cx.update(|cx| crate::credentials_changed(cx, id));
        }
        this.update(cx, move |view, cx| {
            match result {
                Ok(_) => {
                    view.prov_error_set(&fk, None);
                    on_ok(view, cx);
                }
                Err(e) => view.prov_error_set(&fk, Some(e)),
            }
            cx.notify();
        })
        .ok();
    })
    .detach();
}

impl SettingsView {
    pub(crate) fn prov_api_key(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        // Tauri renders nothing for providers outside the API-key list.
        let Some(info) = get_api_key_providers().into_iter().find(|p| p.id == id) else {
            return div().hidden();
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
        let busy = api_key_busy(cli);

        let mut rows: Vec<AnyElement> = Vec::new();
        let status = match &saved {
            Some(entry) => format!("{}  {}", self.t(K::KeySet), entry.masked_key),
            None => self.t(K::ApiKeyNotSet).to_string(),
        };
        rows.push(
            div()
                .py(px(6.0))
                .text_size(px(12.48))
                .text_color(rgb(crate::theme::current().text))
                .child(status)
                .into_any_element(),
        );
        if let Some(entry) = &saved {
            if let Some(label) = entry.label.as_deref().filter(|l| !l.is_empty()) {
                rows.push(
                    div()
                        .text_size(px(12.0))
                        .text_color(rgb(crate::theme::current().text_2))
                        .child(label.to_string())
                        .into_any_element(),
                );
            }
            // Tauri: {t("LastUpdated")} {saved.savedAt}; the string has no placeholder.
            let updated = format!("{} {}", self.t(K::LastUpdated), entry.saved_at);
            rows.push(
                div()
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
                    .child(updated)
                    .into_any_element(),
            );
        }
        if let Some(help) = info.api_key_help {
            rows.push(
                div()
                    .py(px(4.0))
                    .text_size(px(12.0))
                    .text_color(rgb(crate::theme::current().text_2))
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
            let add = Self::button("api-key-add", add_label, true);
            buttons.push(if busy {
                add.opacity(0.5).into_any_element()
            } else {
                add.on_press(cx.listener(move |this, _, _, cx| {
                    this.providers.editing.insert(fk.clone());
                    cx.notify();
                }))
                .into_any_element()
            });
        }
        if is_saved {
            let remove = Self::button("api-key-remove", self.t(K::Remove), false);
            buttons.push(if busy {
                remove.opacity(0.5).into_any_element()
            } else {
                remove
                    .on_press(cx.listener(move |_, _, _, cx| {
                        api_key_write(
                            cx,
                            id,
                            move |keys| remove_stored_api_key(keys, cli),
                            |_, _| {},
                        );
                    }))
                    .into_any_element()
            });
        }
        if let Some(url) = info.dashboard_url {
            let url = super::quick_actions::region_dashboard_url(
                id,
                codexbar::settings::Settings::load().api_region(id),
                url,
            );
            let label = format_locale(lang, K::OpenProviderDashboard, &[info.name]);
            buttons.push(
                Self::button("api-key-dashboard", label.into(), false)
                    .on_press(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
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
                    let key = key.trim().to_string();
                    if key.is_empty() {
                        return;
                    }
                    let label = this.prov_field_text(&lb, cx);
                    let label = label.trim().to_string();
                    let (kb, lb, fk) = (kb.clone(), lb.clone(), fk.clone());
                    api_key_write(
                        cx,
                        id,
                        move |keys| {
                            store_api_key(
                                keys,
                                cli,
                                &key,
                                (!label.is_empty()).then_some(label.as_str()),
                            )
                        },
                        move |view, cx| {
                            view.prov_field_clear(&kb, cx);
                            view.prov_field_clear(&lb, cx);
                            view.providers.editing.remove(&fk);
                        },
                    );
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
            let save_button = Self::button("api-key-save", self.t(K::Save), has_key);
            let save_button = if has_key && !busy {
                save_button
                    .on_press(cx.listener(move |this, _, _, cx| s3(this, cx)))
                    .into_any_element()
            } else {
                save_button.opacity(0.5).into_any_element()
            };
            let cancel = Self::button("api-key-cancel", self.t(K::Cancel), false);
            let cancel = if busy {
                cancel.opacity(0.5).into_any_element()
            } else {
                cancel
                    .on_press(cx.listener(move |this, _, _, cx| {
                        this.prov_field_clear(&kb, cx);
                        this.prov_field_clear(&lb, cx);
                        this.providers.editing.remove(&fk);
                        cx.notify();
                    }))
                    .into_any_element()
            };
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .pt(px(6.0))
                    .child(key_input)
                    .child(label_input)
                    .child(div().flex().gap(px(8.0)).child(save_button).child(cancel))
                    .into_any_element(),
            );
        }
        // Tauri shows the save/remove error under the title, above the rows.
        if let Some(err) = self.prov_error(&form_key) {
            rows.insert(0, err);
        }

        Self::group(Some(self.t(K::ApiKeyTitle)), rows, None)
    }
}

#[cfg(test)]
mod tests {
    use super::{remove_stored_api_key, store_api_key};
    use codexbar::settings::ApiKeys;

    #[test]
    fn storing_the_same_key_reports_unchanged() {
        let mut keys = ApiKeys::default();
        assert!(store_api_key(
            &mut keys,
            "openrouter",
            "sk-test",
            Some("Work")
        ));
        // A label-only change keeps the stored key value.
        assert!(!store_api_key(
            &mut keys,
            "openrouter",
            "sk-test",
            Some("Other")
        ));
        assert!(store_api_key(&mut keys, "openrouter", "sk-other", None));
        assert!(remove_stored_api_key(&mut keys, "openrouter"));
        assert!(!remove_stored_api_key(&mut keys, "openrouter"));
    }
}
