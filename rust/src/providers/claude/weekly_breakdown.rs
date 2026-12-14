//! Claude weekly usage shares by product (`seven_day_breakdown`).
//!
//! The claude.ai usage response can split this week's usage across Claude
//! products (Claude Code, Chats, Cowork and so on). Each `percent` is a share
//! of the week's usage, not a separate quota: the shares compose 100 and never
//! change the weekly window. The nonzero shares show as plain rows in the
//! usage detail section, beside the weekly bar they split.
//!
//! A missing or malformed block yields no rows and leaves the usage windows
//! untouched. Any unusable row drops the whole breakdown rather than showing
//! shares that no longer add up.

use std::collections::HashSet;

use serde::Deserialize;

use crate::core::ProviderDisplayDetail;

/// Section title shared by every product row.
pub(super) const DETAIL_SECTION: &str = "Usage breakdown";
const DETAIL_ID_PREFIX: &str = "claude-product-";
/// Row id and title bounds of `ProviderDisplayDetail::new` and `with_section_title`.
const DETAIL_ID_MAX_CHARS: usize = 64;
const DETAIL_TITLE_MAX_CHARS: usize = 128;
/// Whole-number shares of four products can round up to 2 points away from 100.
const COMPOSITION_TOLERANCE_PERCENT: f64 = 2.0;

/// Raw `seven_day_breakdown` block. Unknown keys are ignored.
#[derive(Debug, Deserialize)]
struct BreakdownBlock {
    rows: Vec<BreakdownRow>,
}

#[derive(Debug, Deserialize)]
struct BreakdownRow {
    key: String,
    #[serde(default)]
    display_name: Option<String>,
    percent: f64,
}

/// One validated product share.
#[derive(Debug, Clone, PartialEq)]
struct ProductShare {
    key: String,
    name: String,
    share_percent: f64,
}

impl BreakdownBlock {
    /// Returns `None` when any row is unusable, the keys repeat, or the shares
    /// do not compose the week (100 within the rounding tolerance).
    fn validate(self) -> Option<Vec<ProductShare>> {
        let mut products = Vec::with_capacity(self.rows.len());
        for row in self.rows {
            let key = row.key.trim().to_string();
            let share_percent = row.percent;
            // The row id is the prefix plus the key and must pass the display shape check.
            if key.is_empty()
                || key.chars().any(char::is_control)
                || DETAIL_ID_PREFIX.chars().count() + key.chars().count() > DETAIL_ID_MAX_CHARS
                || !(share_percent.is_finite() && (0.0..=100.0).contains(&share_percent))
            {
                return None;
            }
            // The name is the row title. Strip control characters and cap the length here,
            // so a long remote name cannot fail the row check and drop the whole breakdown.
            let name = row
                .display_name
                .as_deref()
                .map(|name| {
                    name.chars()
                        .filter(|c| !c.is_control())
                        .take(DETAIL_TITLE_MAX_CHARS)
                        .collect::<String>()
                        .trim()
                        .to_string()
                })
                .filter(|name| !name.is_empty())
                .unwrap_or_else(|| key.clone());
            products.push(ProductShare {
                key,
                name,
                share_percent,
            });
        }
        let unique_keys: HashSet<&str> = products.iter().map(|p| p.key.as_str()).collect();
        if unique_keys.len() != products.len() {
            return None;
        }
        let total: f64 = products.iter().map(|p| p.share_percent).sum();
        ((total - 100.0).abs() <= COMPOSITION_TOLERANCE_PERCENT).then_some(products)
    }
}

/// Display rows for the product shares, largest first, zero shares left out.
///
/// `weekly_shown` is true only when the same snapshot shows the weekly window:
/// shares never appear without the bar they split.
pub(super) fn detail_rows(
    block: Option<&serde_json::Value>,
    weekly_shown: bool,
) -> Vec<ProviderDisplayDetail> {
    if !weekly_shown {
        return Vec::new();
    }
    let Some(products) = block
        .and_then(|block| BreakdownBlock::deserialize(block).ok())
        .and_then(BreakdownBlock::validate)
    else {
        return Vec::new();
    };
    let mut products: Vec<ProductShare> = products
        .into_iter()
        .filter(|product| product.share_percent > 0.0)
        .collect();
    // Stable sort: equal shares keep the response order.
    products.sort_by(|a, b| b.share_percent.total_cmp(&a.share_percent));
    products
        .iter()
        .map(detail_row)
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default()
}

/// Percent text as `UsageFormatter.percentString` renders it: whole points,
/// and "<1%" for a fraction below one point.
fn percent_text(percent: f64) -> String {
    let clamped = percent.clamp(0.0, 100.0);
    if clamped > 0.0 && clamped < 1.0 {
        "<1%".to_string()
    } else {
        format!("{clamped:.0}%")
    }
}

fn detail_row(product: &ProductShare) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(
        format!("{DETAIL_ID_PREFIX}{}", product.key),
        product.name.as_str(),
        percent_text(product.share_percent),
    )?
    .with_section_title(DETAIL_SECTION)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Redacted `seven_day_breakdown` from a claude.ai usage response (Max plan).
    fn fixture() -> serde_json::Value {
        json!({
            "as_of": "2026-11-23T21:18:29.513999+00:00",
            "window_started_at": "2026-11-17T10:00:00.494918+00:00",
            "rows": [
                {"key": "claude_code", "display_name": "Claude Code", "percent": 96, "percent_of_limit": 68},
                {"key": "chat", "display_name": "Chats", "percent": 1, "percent_of_limit": 1},
                {"key": "cowork", "display_name": "Cowork", "percent": 3, "percent_of_limit": 2},
                {"key": "other", "display_name": "Other", "percent": 0, "percent_of_limit": 0}
            ]
        })
    }

    #[test]
    fn nonzero_shares_become_rows_sorted_by_share_under_one_section() {
        let rows = detail_rows(Some(&fixture()), true);

        assert_eq!(
            rows.iter().map(|row| row.title()).collect::<Vec<_>>(),
            ["Claude Code", "Cowork", "Chats"]
        );
        assert_eq!(
            rows.iter().map(|row| row.value()).collect::<Vec<_>>(),
            ["96%", "3%", "1%"]
        );
        assert_eq!(
            rows.iter().map(|row| row.id()).collect::<Vec<_>>(),
            [
                "claude-product-claude_code",
                "claude-product-cowork",
                "claude-product-chat"
            ]
        );
        assert!(
            rows.iter()
                .all(|row| row.section_title() == Some("Usage breakdown"))
        );
    }

    #[test]
    fn long_or_control_name_is_capped_so_the_row_survives() {
        let block = json!({"rows": [
            {"key": "claude_code", "display_name": format!("{}\u{7}", "A".repeat(200)), "percent": 100}
        ]});
        let rows = detail_rows(Some(&block), true);

        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title().chars().count(), 128);
    }

    #[test]
    fn overlong_or_control_key_drops_the_whole_breakdown() {
        let overlong = json!({"rows": [
            {"key": "claude_code", "percent": 60},
            {"key": "k".repeat(60), "percent": 40}
        ]});
        let control = json!({"rows": [
            {"key": "claude\u{7}code", "percent": 100}
        ]});

        assert!(detail_rows(Some(&overlong), true).is_empty());
        assert!(detail_rows(Some(&control), true).is_empty());
    }

    #[test]
    fn blank_or_missing_display_name_falls_back_to_the_key() {
        let block = json!({"rows": [
            {"key": "claude_code", "percent": 100},
            {"key": "chat", "display_name": "  ", "percent": 0}
        ]});
        let rows = detail_rows(Some(&block), true);

        assert_eq!(
            rows.iter().map(|row| row.title()).collect::<Vec<_>>(),
            ["claude_code"]
        );
    }

    #[test]
    fn rounding_within_tolerance_is_accepted() {
        let block = json!({"rows": [
            {"key": "a", "display_name": "A", "percent": 33},
            {"key": "b", "display_name": "B", "percent": 33},
            {"key": "c", "display_name": "C", "percent": 33}
        ]});

        assert_eq!(detail_rows(Some(&block), true).len(), 3);
    }

    #[test]
    fn absent_or_malformed_blocks_yield_no_rows() {
        let cases = [
            json!(null),
            json!({}),
            json!([]),
            json!({"rows": null}),
            json!({"rows": {}}),
            json!({"rows": []}),
            json!({"rows": [{"display_name": "Chats", "percent": 100}]}),
            json!({"rows": [{"key": " ", "display_name": "Chats", "percent": 100}]}),
            json!({"rows": [{"key": "chat", "display_name": "Chats", "percent": "100"}]}),
            json!({"rows": [{"key": "chat", "display_name": "Chats", "percent": true}]}),
            json!({"rows": [{"key": "chat", "display_name": "Chats", "percent": 101}]}),
            json!({"rows": [{"key": "chat", "percent": 104}, {"key": "cowork", "percent": -4}]}),
            json!({"rows": [{"key": "chat", "percent": 60}, {"key": "cowork", "percent": 30}]}),
            json!({"rows": [{"key": "chat", "percent": 50}, {"key": "chat", "percent": 50}]}),
            json!({"rows": [{"key": "chat", "percent": 0}, {"key": "cowork", "percent": 0}]}),
        ];
        for block in cases {
            assert!(
                detail_rows(Some(&block), true).is_empty(),
                "accepted {block}"
            );
        }
        assert!(detail_rows(None, true).is_empty());
    }

    #[test]
    fn fraction_below_one_point_reads_less_than_one() {
        let block = json!({"rows": [
            {"key": "claude_code", "display_name": "Claude Code", "percent": 99.6},
            {"key": "chat", "display_name": "Chats", "percent": 0.4}
        ]});
        let rows = detail_rows(Some(&block), true);

        assert_eq!(
            rows.iter().map(|row| row.value()).collect::<Vec<_>>(),
            ["100%", "<1%"]
        );
    }

    #[test]
    fn shares_stay_hidden_without_the_weekly_window() {
        assert!(detail_rows(Some(&fixture()), false).is_empty());
    }
}
