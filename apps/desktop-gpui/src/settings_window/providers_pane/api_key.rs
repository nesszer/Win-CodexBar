//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/ApiKeySection.tsx (285 lines).
//! Ported: title, status badge with the masked stored key, label, last-updated line,
//! help text, dashboard link and Remove (ApiKeys load, remove, save).
//! Not ported: the edit form (password and label inputs need a FocusHandle), so
//! Add/Update is rendered but captioned.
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
            let updated = format_locale(lang, K::LastUpdated, &[entry.saved_at.as_str()]);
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
        // Rendered so the control is not hidden; the edit form it opens is not ported yet.
        buttons.push(Self::button("api-key-add", add_label, true).into_any_element());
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
        // TODO locale
        rows.push(
            div()
                .py(px(4.0))
                .text_size(px(12.0))
                .text_color(rgb(TEXT_2))
                .child("Not ported to GPUI yet.")
                .into_any_element(),
        );

        Self::group(Some(self.t(K::ApiKeyTitle)), rows, None)
    }
}
