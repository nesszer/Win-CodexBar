//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageItemVisibilitySection.tsx.
//! Ported: window titles localized through `codexbar::locale::window_labels`. Restore-defaults clears the hidden ids.
//! Rows come from `usage_items::usage_item_rows`, a port of Tauri `usage_item_descriptors`: window rows, detail sections, Claude section rows (subscription, reset credits, Extra usage) and placeholders for hidden ids with no current data. Available rows show a localized title; unavailable rows show the not-fetched note. Rows that need the cost summary show a note when the cost summary is hidden. Hidden ids are saved through `hidden_usage_item_ids`, and restore-defaults clears them (disabled when nothing is hidden).
//! Window ids are `metric:` + the raw key (`primary`, `extra-<id>`), the same ids Tauri saves.

use super::usage_items::{UsageItemSource, usage_item_rows};
use super::*;
use crate::model::Lane;
use codexbar::locale::window_labels::localize_window_label;
use codexbar::settings::CostSummaryDisplayStyle;

impl SettingsView {
    /// The title shown in the usage list: a translated label, or the raw title.
    fn window_title_label(&self, raw: &str) -> SharedString {
        localize_window_label(raw, self.lang(), None, None, None).into()
    }

    pub(crate) fn prov_usage_item_visibility(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        // (raw key, label). Keys match Tauri lib/usageItemVisibility.ts; rows add the `metric:` prefix.
        let mut windows: Vec<(String, String)> = Vec::new();
        let provider = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == id.cli_name());
        if let Some(provider) = provider {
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
                if !windows.iter().any(|(k, _)| *k == key) {
                    windows.push((key, title.clone()));
                }
            }
        }
        let hidden = self.settings.hidden_usage_item_ids(id);
        let detail = crate::model::provider_detail(id.cli_name());
        let source = UsageItemSource {
            windows: &windows,
            detail: detail.as_ref(),
            is_claude: id.cli_name() == "claude",
            cost_present: provider.is_some_and(|p| p.cost.is_some()),
            source_label: provider.map_or("", |p| p.source_label.as_str()),
            hidden: &hidden,
            lang: self.lang(),
            hide_personal_info: self.settings.hide_personal_info,
        };
        let rows = usage_item_rows(&source);
        if rows.is_empty() {
            return div().hidden();
        }
        let cost_summary_hidden = matches!(
            self.settings.cost_summary_display_style,
            CostSummaryDisplayStyle::Hidden
        );
        let mut list = div().flex().flex_col().gap(px(2.0));
        for (n, row) in rows.iter().enumerate() {
            let key = row.id.clone();
            let visible = !hidden.contains(&key);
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
            let label = if row.available {
                self.window_title_label(&row.title)
            } else {
                row.title.clone().into()
            };
            let mut line = div().flex().flex_col().gap(px(2.0)).child(label.clone());
            if !row.available {
                line = line.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(pal.text_2))
                        .child(self.t(K::ProviderUsageNotFetchedYet)),
                );
            } else if row.requires_cost_summary && cost_summary_hidden {
                line = line.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(pal.text_2))
                        .child(self.t(K::UsageItemHiddenByCostSummary)),
                );
            }
            let row_el = div()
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
                .role(Role::CheckBox)
                .aria_label(label)
                .aria_toggled(if visible {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .child(check)
                .child(line)
                .on_press(cx.listener({
                    let key = key.clone();
                    move |this, _, _, cx| {
                        let key = key.clone();
                        this.update(cx, move |s| {
                            let mut ids = s.hidden_usage_item_ids(id);
                            if ids.contains(&key) {
                                ids.retain(|v| *v != key);
                            } else {
                                ids.push(key);
                            }
                            ids.sort();
                            s.set_hidden_usage_item_ids(id, ids);
                        })
                    }
                }));
            list = list.child(row_el);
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
            restore.on_press(cx.listener(move |this, _, _, cx| {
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
