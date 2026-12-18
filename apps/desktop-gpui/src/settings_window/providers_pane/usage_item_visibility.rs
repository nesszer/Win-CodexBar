//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageItemVisibilitySection.tsx.
//! Ported: one checkbox per visible window (primary, secondary, model-specific, tertiary, extra-<id>), hidden ids saved through `hidden_usage_item_ids`, and the restore-defaults button (disabled when nothing is hidden).
//! Not ported: the not-fetched helper. GPUI lists only windows present in the snapshot, so no row is ever unavailable (Tauri's placeholder rows for unavailable lanes have no GPUI counterpart).
//! Not ported: the cost-summary helper. Tauri gates only the Claude Extra usage row (`section:claude-extra-usage`), and GPUI's list has no row with that id (suspected: section rows are Tauri-only). Labels are raw window titles: no GPUI `localizeWindowLabel` equivalent exists yet, so the title text is not translated.
use super::*;
use crate::model::Lane;

impl SettingsView {
    pub(crate) fn prov_usage_item_visibility(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        // (key, label). Keys match Tauri lib/usageItemVisibility.ts so both apps share settings.
        let mut items: Vec<(String, String)> = Vec::new();
        if let Some(provider) = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == id.cli_name())
        {
            for (title, w, lane) in &provider.windows {
                let key = match lane {
                    Lane::Primary => "primary".to_string(),
                    Lane::Secondary => "secondary".to_string(),
                    Lane::Tertiary if title == "Model-specific" => "model-specific".to_string(),
                    Lane::Tertiary => "tertiary".to_string(),
                    Lane::Extra => match w.extra_id.as_deref() {
                        Some(e) => format!("extra-{e}"),
                        None => continue,
                    },
                };
                if !items.iter().any(|(k, _)| *k == key) {
                    items.push((key, title.clone()));
                }
            }
        }
        if items.is_empty() {
            return div();
        }
        let hidden = self.settings.hidden_usage_item_ids(id);
        let mut list = div().flex().flex_col().gap(px(2.0));
        for (n, (key, title)) in items.iter().enumerate() {
            let visible = !hidden.contains(key);
            let check = div()
                .flex_none()
                .size(px(14.0))
                .rounded(px(3.0))
                .border_1()
                .flex()
                .items_center()
                .justify_center();
            let check = if visible {
                check
                    .bg(rgb(pal.accent))
                    .border_color(rgb(pal.accent))
                    .child(div().size(px(6.0)).rounded(px(1.0)).bg(rgb(pal.ink)))
            } else {
                check.border_color(rgb(pal.text_2))
            };
            let row = div()
                .id(SharedString::from(format!(
                    "usage-item-{}-{n}",
                    id.cli_name()
                )))
                .flex()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .text_size(px(12.5))
                .text_color(rgb(pal.text))
                .child(check)
                .child(SharedString::from(title.clone()))
                .on_click(cx.listener({
                    let title = key.clone();
                    move |this, _, _, cx| {
                        let title = title.clone();
                        this.update(cx, move |s| {
                            let mut ids = s.hidden_usage_item_ids(id);
                            if ids.contains(&title) {
                                ids.retain(|v| *v != title);
                            } else {
                                ids.push(title);
                            }
                            ids.sort();
                            s.set_hidden_usage_item_ids(id, ids);
                        })
                    }
                }));
            list = list.child(row);
        }
        let restore = Self::button_in(
            pal,
            "usage-restore-defaults",
            self.t(K::ProviderRestoreDefaults),
            false,
        );
        let restore = if hidden.is_empty() {
            restore.opacity(0.5)
        } else {
            restore.on_click(cx.listener(move |this, _, _, cx| {
                this.update(cx, move |s| s.set_hidden_usage_item_ids(id, Vec::new()))
            }))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(list)
            .child(div().flex().justify_end().child(restore));
        Self::group_in(
            pal,
            Some(self.t(K::ProviderVisibleUsageItems)),
            vec![body.into_any_element()],
            Some(
                self.t(K::ProviderVisibleUsageItemsFooter)
                    .into_any_element(),
            ),
        )
    }
}
