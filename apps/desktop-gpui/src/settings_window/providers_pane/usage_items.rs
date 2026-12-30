//! Tauri: apps/desktop-tauri/src-tauri/src/commands/usage_items.rs (`usage_item_descriptors`).
//! Builds the rows of the "Visible usage items" group: windows, detail sections,
//! Claude section rows, and hidden ids that have no current data (unavailable rows).
//! Pure functions over GPUI-shaped inputs, so the view and the tests share them.
//! Ids match the Tauri ids: window rows are `metric:` + the raw key (`primary`,
//! `secondary`, `tertiary`, `model-specific`, `extra-<id>`), detail sections and Claude sections use their prefixes.

use std::collections::HashSet;

use codexbar::core::PersonalInfoRedactor;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};
use codexbar::settings::{
    CLAUDE_EXTRA_USAGE_USAGE_ITEM_ID, CLAUDE_RESET_CREDITS_USAGE_ITEM_ID, Language,
    SUBSCRIPTION_USAGE_ITEM_ID, USAGE_ITEM_DETAIL_SECTION_PREFIX, USAGE_ITEM_METRIC_PREFIX,
    USAGE_ITEM_SECTION_PREFIX,
};

use crate::model::ProviderDetail;

/// Inventory title that Tauri matches by id `reset-credits`. GPUI's `InventoryItem` has no id.
const RESET_CREDITS_INVENTORY_TITLE: &str = "reset-credits";

/// Saved id for a window row: the `metric:` prefix plus the raw key Tauri uses.
pub(crate) fn usage_window_id(raw_key: &str) -> String {
    format!("{USAGE_ITEM_METRIC_PREFIX}{raw_key}")
}

/// Whether the window with `raw_key` is in the provider's saved hidden list.
pub(crate) fn usage_window_hidden(hidden: &[String], raw_key: &str) -> bool {
    hidden.contains(&usage_window_id(raw_key))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct UsageItemRow {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) available: bool,
    pub(crate) requires_cost_summary: bool,
}

pub(crate) struct UsageItemSource<'a> {
    /// (raw key, title) for each window the provider reports now; `usage_window_id` adds the prefix.
    pub(crate) windows: &'a [(String, String)],
    pub(crate) detail: Option<&'a ProviderDetail>,
    pub(crate) is_claude: bool,
    /// The provider has a cost snapshot (Claude Extra usage is reported from it).
    pub(crate) cost_present: bool,
    pub(crate) source_label: &'a str,
    pub(crate) hidden: &'a [String],
    pub(crate) lang: Language,
    pub(crate) hide_personal_info: bool,
}

/// Tauri `usage_item_descriptors`: the rows in display order.
pub(crate) fn usage_item_rows(source: &UsageItemSource<'_>) -> Vec<UsageItemRow> {
    let mut rows = Vec::new();
    let mut seen = HashSet::new();
    let hide = source.hide_personal_info;

    // Detail sections the provider reports now, one per title.
    let mut titles = HashSet::new();
    for detail in source.detail.iter().flat_map(|d| d.display_details.iter()) {
        if !titles.insert(detail.title.as_str()) {
            continue;
        }
        let id = format!(
            "{USAGE_ITEM_DETAIL_SECTION_PREFIX}{}",
            redact_emails_in_text(&detail.title, hide)
        );
        if seen.insert(id.clone()) {
            let title = hide_emails_in_title(&detail.title, hide);
            rows.push(UsageItemRow {
                id,
                title,
                available: true,
                requires_cost_summary: false,
            });
        }
    }

    // Hidden detail sections with no current data.
    for id in source
        .hidden
        .iter()
        .filter(|id| id.starts_with(USAGE_ITEM_DETAIL_SECTION_PREFIX))
    {
        if seen.insert(id.clone()) {
            let raw = id
                .strip_prefix(USAGE_ITEM_DETAIL_SECTION_PREFIX)
                .unwrap_or(id);
            let title = unavailable_title(&hide_emails_in_title(raw, hide), source.lang);
            rows.push(UsageItemRow {
                id: id.clone(),
                title,
                available: false,
                requires_cost_summary: false,
            });
        }
    }

    // Windows the provider reports now.
    for (key, title) in source.windows {
        let id = usage_window_id(key);
        if seen.insert(id.clone()) {
            rows.push(UsageItemRow {
                id,
                title: title.clone(),
                available: true,
                requires_cost_summary: false,
            });
        }
    }

    // Hidden windows (and other metric ids) with no current data.
    for id in source.hidden.iter().filter(|id| {
        !id.starts_with(USAGE_ITEM_DETAIL_SECTION_PREFIX)
            && !id.starts_with(USAGE_ITEM_SECTION_PREFIX)
    }) {
        let raw = id.strip_prefix(USAGE_ITEM_METRIC_PREFIX).unwrap_or(id);
        let id = usage_window_id(raw);
        if seen.insert(id.clone()) {
            rows.push(UsageItemRow {
                id,
                title: unavailable_usage_item_title(raw, source.lang),
                available: false,
                requires_cost_summary: false,
            });
        }
    }

    if source.is_claude {
        let reported = claude_reported_sections(source);
        let saved: Vec<String> = source
            .hidden
            .iter()
            .filter(|id| id.starts_with(USAGE_ITEM_SECTION_PREFIX) && !reported.contains(id))
            .cloned()
            .collect();
        let ordered = reported
            .iter()
            .map(|id| (id.clone(), true))
            .chain(saved.into_iter().map(|id| (id, false)));
        for (id, available) in ordered {
            let Some((label, requires_cost_summary)) = claude_section_title(&id, source.lang)
            else {
                continue;
            };
            if seen.insert(id.clone()) {
                let title = if available {
                    label
                } else {
                    unavailable_title(&label, source.lang)
                };
                rows.push(UsageItemRow {
                    id,
                    title,
                    available,
                    requires_cost_summary,
                });
            }
        }
    }
    rows
}

/// Tauri `claude_section_title`: the label and whether the row needs the cost summary.
pub(crate) fn claude_section_title(id: &str, lang: Language) -> Option<(String, bool)> {
    match id {
        SUBSCRIPTION_USAGE_ITEM_ID => Some((get_text(lang, K::UsageItemPlanRenewalExpiry), false)),
        CLAUDE_RESET_CREDITS_USAGE_ITEM_ID => {
            Some((get_text(lang, K::ProviderLabelLimitResetCredits), false))
        }
        CLAUDE_EXTRA_USAGE_USAGE_ITEM_ID => Some((get_text(lang, K::ExtraUsage), true)),
        _ => None,
    }
}

/// Tauri `claude_reported_sections`: the section ids the Claude data reports now.
fn claude_reported_sections(source: &UsageItemSource<'_>) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    if let Some(detail) = source.detail {
        let has_plan_dates = detail
            .subscription
            .as_ref()
            .is_some_and(|dates| dates.renews_at.is_some() || dates.expires_at.is_some());
        if has_plan_dates {
            ids.push(SUBSCRIPTION_USAGE_ITEM_ID.to_string());
        }
        if detail
            .inventory
            .iter()
            .any(|item| item.title == RESET_CREDITS_INVENTORY_TITLE)
        {
            ids.push(CLAUDE_RESET_CREDITS_USAGE_ITEM_ID.to_string());
        }
    }
    // Tauri gates on `always_visible`, which GPUI's cost bridge lacks; approximated here.
    if source.cost_present && source.source_label != "admin-api" {
        ids.push(CLAUDE_EXTRA_USAGE_USAGE_ITEM_ID.to_string());
    }
    ids
}

/// Tauri `unavailable_usage_item_title`: the label for a hidden id with no current data.
pub(crate) fn unavailable_usage_item_title(id: &str, lang: Language) -> String {
    let key = id.strip_prefix(USAGE_ITEM_METRIC_PREFIX).unwrap_or(id);
    let label = match key {
        "extra-codex-spark" => "Codex Spark".to_string(),
        "extra-codex-spark-weekly" => "Codex Spark Weekly".to_string(),
        "extra-claude-routines" => "Daily Routines".to_string(),
        "primary" => get_text(lang, K::ProviderSessionLabel),
        "secondary" => get_text(lang, K::ProviderWeeklyLabel),
        "model-specific" => get_text(lang, K::DetailWindowModelSpecific),
        "tertiary" => get_text(lang, K::DetailWindowTertiary),
        other => title_case_words(other.strip_prefix("extra-").unwrap_or(other)),
    };
    if label.is_empty() {
        get_text(lang, K::UsageItemFallbackTitle)
    } else {
        format_locale(lang, K::UsageItemUnavailableTitle, &[label.as_str()])
    }
}

fn unavailable_title(label: &str, lang: Language) -> String {
    format_locale(lang, K::UsageItemUnavailableTitle, &[label])
}

fn title_case_words(raw: &str) -> String {
    raw.split(['-', '_'])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect::<String>(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(crate) fn redact_emails_in_text(text: &str, enabled: bool) -> String {
    PersonalInfoRedactor::redact_emails_in_text(Some(text), enabled).unwrap_or_default()
}

pub(crate) fn hide_emails_in_title(text: &str, enabled: bool) -> String {
    PersonalInfoRedactor::hide_emails_in_text(Some(text), enabled).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{DisplayDetail, InventoryItem, PlanDates};
    use codexbar::core::ProviderId;
    use codexbar::settings::Settings;

    const EN: Language = Language::English;

    fn source<'a>(
        windows: &'a [(String, String)],
        detail: Option<&'a ProviderDetail>,
        hidden: &'a [String],
    ) -> UsageItemSource<'a> {
        UsageItemSource {
            windows,
            detail,
            is_claude: false,
            cost_present: false,
            source_label: "oauth",
            hidden,
            lang: EN,
            hide_personal_info: false,
        }
    }

    fn detail_row(title: &str) -> DisplayDetail {
        DisplayDetail {
            section_title: None,
            title: title.to_string(),
            value: None,
            secondary_value: None,
            progress: None,
            chart: None,
            hides_at: None,
        }
    }

    #[test]
    fn unavailable_titles_cover_known_and_generic_ids() {
        let session = get_text(EN, K::ProviderSessionLabel);
        assert_eq!(
            unavailable_usage_item_title("primary", EN),
            format_locale(EN, K::UsageItemUnavailableTitle, &[&session])
        );
        assert_eq!(
            unavailable_usage_item_title("metric:extra-codex-spark", EN),
            format_locale(EN, K::UsageItemUnavailableTitle, &["Codex Spark"])
        );
        assert_eq!(
            unavailable_usage_item_title("extra-new-row", EN),
            format_locale(EN, K::UsageItemUnavailableTitle, &["New Row"])
        );
        assert_eq!(
            unavailable_usage_item_title("metric:", EN),
            get_text(EN, K::UsageItemFallbackTitle)
        );
    }

    #[test]
    fn claude_section_titles_map_known_ids_only() {
        assert_eq!(
            claude_section_title(CLAUDE_EXTRA_USAGE_USAGE_ITEM_ID, EN),
            Some((get_text(EN, K::ExtraUsage), true))
        );
        assert_eq!(
            claude_section_title(SUBSCRIPTION_USAGE_ITEM_ID, EN),
            Some((get_text(EN, K::UsageItemPlanRenewalExpiry), false))
        );
        assert_eq!(claude_section_title("section:unknown", EN), None);
    }

    #[test]
    fn detail_sections_are_listed_once_and_hidden_ones_stay_unavailable() {
        let detail = ProviderDetail {
            display_details: vec![detail_row("Plan"), detail_row("Plan"), detail_row("Region")],
            ..Default::default()
        };
        let hidden = vec!["detailSection:Gone".to_string()];
        let rows = usage_item_rows(&source(&[], Some(&detail), &hidden));
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "detailSection:Plan",
                "detailSection:Region",
                "detailSection:Gone"
            ]
        );
        assert!(rows[0].available && rows[1].available);
        assert!(!rows[2].available);
        assert_eq!(rows[2].title, unavailable_title("Gone", EN));
    }

    #[test]
    fn hidden_window_without_data_becomes_placeholder_row() {
        let windows = vec![("secondary".to_string(), "Weekly".to_string())];
        let hidden = vec!["metric:primary".to_string(), "metric:secondary".to_string()];
        let rows = usage_item_rows(&source(&windows, None, &hidden));
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].id, "metric:secondary");
        assert!(rows[0].available);
        assert_eq!(rows[1].id, "metric:primary");
        assert!(!rows[1].available);
    }

    #[test]
    fn claude_rows_follow_reported_sections_then_saved_placeholders() {
        let detail = ProviderDetail {
            subscription: Some(PlanDates {
                renews_at: Some("2027-01-15".to_string()),
                ..Default::default()
            }),
            inventory: vec![InventoryItem {
                title: RESET_CREDITS_INVENTORY_TITLE.to_string(),
                available_count: 2.0,
                next_expires_at: None,
            }],
            ..Default::default()
        };
        let hidden = vec![
            CLAUDE_EXTRA_USAGE_USAGE_ITEM_ID.to_string(),
            SUBSCRIPTION_USAGE_ITEM_ID.to_string(),
        ];
        let mut src = source(&[], Some(&detail), &hidden);
        src.is_claude = true;
        let rows = usage_item_rows(&src);
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                SUBSCRIPTION_USAGE_ITEM_ID,
                CLAUDE_RESET_CREDITS_USAGE_ITEM_ID,
                CLAUDE_EXTRA_USAGE_USAGE_ITEM_ID,
            ]
        );
        assert!(rows[0].available && rows[1].available);
        assert!(!rows[2].available);
        assert!(rows[2].requires_cost_summary);
    }

    #[test]
    fn admin_api_cost_does_not_report_extra_usage() {
        let mut src = source(&[], None, &[]);
        src.is_claude = true;
        src.cost_present = true;
        src.source_label = "admin-api";
        assert!(usage_item_rows(&src).is_empty());
    }

    #[test]
    fn personal_info_is_untouched_when_hiding_is_off() {
        let detail = ProviderDetail {
            display_details: vec![detail_row("Account a@example.com")],
            ..Default::default()
        };
        let rows = usage_item_rows(&source(&[], Some(&detail), &[]));
        assert_eq!(rows[0].title, "Account a@example.com");
        assert_eq!(rows[0].id, "detailSection:Account a@example.com");
    }

    #[test]
    fn metric_prefixed_secondary_counts_as_hidden_in_list_and_filter() {
        let windows = [("secondary".to_string(), "Weekly".to_string())];
        let hidden = vec!["metric:secondary".to_string()];
        let rows = usage_item_rows(&source(&windows, None, &hidden));
        let row = rows
            .iter()
            .find(|r| r.id == "metric:secondary")
            .expect("secondary window row keeps the metric: id");
        assert!(row.available);
        assert!(usage_window_hidden(&hidden, "secondary"));
        assert!(!usage_window_hidden(&hidden, "primary"));
    }

    #[test]
    fn hidden_metric_ids_survive_settings_round_trip() {
        let mut settings = Settings::default();
        settings.set_hidden_usage_item_ids(
            ProviderId::Codex,
            vec!["metric:secondary".to_string(), "secondary".to_string()],
        );
        assert_eq!(
            settings.hidden_usage_item_ids(ProviderId::Codex),
            vec!["metric:secondary".to_string()]
        );
    }
}
