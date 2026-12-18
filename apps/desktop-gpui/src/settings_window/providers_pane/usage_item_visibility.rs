//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageItemVisibilitySection.tsx.
//! Ported: window titles localized (see `window_label`), one checkbox per visible window (primary, secondary, model-specific, tertiary, extra-<id>), hidden ids saved through `hidden_usage_item_ids`, and the restore-defaults button (disabled when nothing is hidden).
//! Not ported: the not-fetched helper. GPUI lists only windows present in the snapshot, so no row is ever unavailable (Tauri's placeholder rows for unavailable lanes have no GPUI counterpart).
//! Not ported: the cost-summary helper. Tauri gates only the Claude Extra usage row (`section:claude-extra-usage`), and GPUI's list has no row with that id (suspected: section rows are Tauri-only). Window titles go through `window_label`, a port of Tauri `localizeWindowLabel` for the common keys (exact labels, hour and day counts, `X only`, `Team X`, `X balance`). Not ported: the Claude scoped-weekly label (no GPUI row carries a `claude-weekly-scoped-` id), the Chinese duration labels, and most of the 190-entry `PROVIDER_LABEL_KEYS` table, so titles outside the subset keep their raw text or the suffix template.
use super::*;
use crate::model::Lane;
use codexbar::locale::format_locale;

/// A window title resolved to a locale key. `Key` is `t(K)`; `Arg` fills the key's `{}`.
pub(crate) enum WindowLabel {
    Key(K),
    Arg(K, String),
}

/// The digits that sit before `suffix`, e.g. `5` for `5-hour` with `-hour`.
fn digits_before<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let head = s.strip_suffix(suffix)?;
    (!head.is_empty() && head.bytes().all(|b| b.is_ascii_digit())).then_some(head)
}

/// Port of Tauri `localizeWindowLabel` (lib/windowLabels.ts) for the common keys.
/// `None` means the title passes through unchanged.
pub(crate) fn window_label(raw: &str) -> Option<WindowLabel> {
    let trimmed = raw.trim();
    let lower = trimmed.to_ascii_lowercase();
    let exact = match lower.as_str() {
        "session" => K::ProviderSessionLabel,
        "weekly" => K::ProviderWeeklyLabel,
        "monthly" => K::ProviderMonthly,
        "credits" => K::CreditsLabel,
        "quota" => K::WindowLabelQuota,
        "daily" => K::WindowLabelDaily,
        "budget" => K::WindowLabelBudget,
        "weekly quota" => K::WindowLabelWeeklyQuota,
        "monthly quota" => K::WindowLabelMonthlyQuota,
        "status" => K::WindowLabelStatus,
        "cost" => K::WindowLabelCost,
        "standard" => K::WindowLabelStandard,
        "total" => K::ProviderLabelTotal,
        _ => return window_label_pattern(trimmed, &lower),
    };
    Some(WindowLabel::Key(exact))
}

fn window_label_pattern(trimmed: &str, lower: &str) -> Option<WindowLabel> {
    if let Some(n) = digits_before(lower, "-hours")
        .or_else(|| digits_before(lower, "-hour"))
        .or_else(|| digits_before(lower, " hours"))
        .or_else(|| digits_before(lower, " hour"))
    {
        return Some(WindowLabel::Arg(K::WindowLabelHours, n.to_string()));
    }
    if let Some(n) = digits_before(lower, "-hour quota") {
        return Some(WindowLabel::Arg(K::WindowLabelHourQuota, n.to_string()));
    }
    if let Some(n) = digits_before(lower, "-day") {
        return Some(WindowLabel::Arg(K::WindowLabelDays, n.to_string()));
    }
    if let Some(n) = digits_before(lower, " hour limit") {
        return Some(WindowLabel::Arg(K::ProviderLabelHourLimit, n.to_string()));
    }
    if let Some(n) = digits_before(lower, " day limit") {
        return Some(WindowLabel::Arg(K::ProviderLabelDayLimit, n.to_string()));
    }
    // Suffix checks: ASCII lowercasing keeps byte offsets, so slicing `trimmed` is safe.
    if lower.ends_with(" only") && trimmed.len() > " only".len() {
        let head = &trimmed[..trimmed.len() - " only".len()];
        return Some(WindowLabel::Arg(
            K::ProviderLabelModelOnly,
            head.to_string(),
        ));
    }
    if let Some(name) = trimmed.strip_prefix("Team ") {
        if name.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            return Some(WindowLabel::Arg(
                K::ProviderLabelTeamNamed,
                name.to_string(),
            ));
        }
    }
    if lower.ends_with(" balance") && trimmed.len() > " balance".len() {
        let head = &trimmed[..trimmed.len() - " balance".len()];
        return Some(WindowLabel::Arg(
            K::ProviderTextBalanceSuffix,
            head.to_string(),
        ));
    }
    None
}

impl SettingsView {
    /// The title shown in the usage list: a translated label, or the raw title.
    fn window_title_label(&self, raw: &str) -> SharedString {
        match window_label(raw) {
            Some(WindowLabel::Key(k)) => self.t(k),
            Some(WindowLabel::Arg(k, arg)) => {
                SharedString::from(format_locale(self.lang(), k, &[arg.as_str()]))
            }
            None => SharedString::from(raw.to_string()),
        }
    }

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
                .child(self.window_title_label(title))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_label_maps_common_titles_to_keys() {
        assert!(matches!(
            window_label("Session"),
            Some(WindowLabel::Key(K::ProviderSessionLabel))
        ));
        assert!(matches!(
            window_label(" weekly quota "),
            Some(WindowLabel::Key(K::WindowLabelWeeklyQuota))
        ));
        assert!(window_label("Model-specific").is_none());
    }

    #[test]
    fn window_label_fills_count_and_suffix_keys() {
        assert!(
            matches!(window_label("5-hour"), Some(WindowLabel::Arg(K::WindowLabelHours, n)) if n == "5")
        );
        assert!(
            matches!(window_label("7 day limit"), Some(WindowLabel::Arg(K::ProviderLabelDayLimit, n)) if n == "7")
        );
        assert!(
            matches!(window_label("Opus only"), Some(WindowLabel::Arg(K::ProviderLabelModelOnly, n)) if n == "Opus")
        );
        assert!(
            matches!(window_label("Team Acme"), Some(WindowLabel::Arg(K::ProviderLabelTeamNamed, n)) if n == "Acme")
        );
        assert!(
            matches!(window_label("Pro BALANCE"), Some(WindowLabel::Arg(K::ProviderTextBalanceSuffix, n)) if n == "Pro")
        );
        assert!(window_label("Team credits").is_none());
    }
}
