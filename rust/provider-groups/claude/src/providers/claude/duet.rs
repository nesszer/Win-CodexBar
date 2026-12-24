//! Claude weekly promotional Duet credit (`maple_sundial`).
//!
//! The Web usage response can carry a separate weekly Duet allowance under
//! `maple_sundial`: a started flag, a dollar limit and remaining balance, a
//! reset time, and the promotion's end time. These dollars are display-only.
//! They never enter quota windows, pacing, spend totals, or the prepaid Extra
//! usage balance.
//!
//! The block becomes one transient [`ProviderDisplayDetail`] row, so it
//! reaches the tray card, the Visible usage items toggle, and CLI text through
//! the generic detail path. A missing, malformed, or expired block yields no
//! row and leaves the usage windows untouched.

use chrono::{DateTime, Utc};
use serde::Deserialize;

use crate::core::{ProviderDisplayDetail, format_currency};

/// Row title. The Visible usage items toggle keys on this title, so the
/// detail-section ID is `detailSection:Claude Duet credit`.
pub(super) const DETAIL_TITLE: &str = "Claude Duet credit";
const DETAIL_ROW_ID: &str = "claude-duet-credit";

/// Raw `maple_sundial` block. Amounts are USD, not minor units.
/// `listed_only` and any other extra fields are ignored.
#[derive(Debug, Deserialize)]
struct DuetCreditBlock {
    started: bool,
    limit_dollars: f64,
    remaining_dollars: f64,
    resets_at: String,
    ends_at: String,
}

/// Validated Duet credit.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct DuetCredit {
    limit: f64,
    remaining: f64,
    resets_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
}

impl DuetCredit {
    /// The earlier of the weekly reset and the promotion's end.
    pub(super) fn deadline(&self) -> DateTime<Utc> {
        self.resets_at.min(self.ends_at)
    }
}

/// Parse and validate the raw `maple_sundial` value.
///
/// Returns `None` when the block is absent or malformed: not started, a
/// non-finite or non-positive limit, a non-finite remaining amount outside
/// `0..=limit`, or an unreadable `resets_at`/`ends_at`.
pub(super) fn parse_block(block: &serde_json::Value) -> Option<DuetCredit> {
    let parsed = DuetCreditBlock::deserialize(block).ok()?;
    if !parsed.started {
        return None;
    }
    let limit = parsed.limit_dollars;
    let remaining = parsed.remaining_dollars;
    if !(limit.is_finite() && limit > 0.0) {
        return None;
    }
    if !(remaining.is_finite() && (0.0..=limit).contains(&remaining)) {
        return None;
    }
    let resets_at = DateTime::parse_from_rfc3339(&parsed.resets_at)
        .ok()?
        .with_timezone(&Utc);
    let ends_at = DateTime::parse_from_rfc3339(&parsed.ends_at)
        .ok()?
        .with_timezone(&Utc);
    Some(DuetCredit {
        limit,
        remaining,
        resets_at,
        ends_at,
    })
}

/// Build the display row from the raw `maple_sundial` value.
///
/// Returns `None` when the block is invalid or its deadline is at or before
/// `now`, so a cached reading is not shown after the promotion ends.
pub(super) fn detail_from_block(
    block: &serde_json::Value,
    now: DateTime<Utc>,
) -> Option<ProviderDisplayDetail> {
    parse_block(block)?.detail(now)
}

impl DuetCredit {
    fn detail(&self, now: DateTime<Utc>) -> Option<ProviderDisplayDetail> {
        let deadline = self.deadline();
        if deadline <= now {
            return None;
        }
        let value = format!(
            "{} of {} remaining",
            format_currency(self.remaining, "USD"),
            format_currency(self.limit, "USD"),
        );
        let mut row = ProviderDisplayDetail::new(DETAIL_ROW_ID, DETAIL_TITLE, value)?;
        row = row.with_progress(self.limit - self.remaining, self.limit)?;
        let timing = if self.resets_at < self.ends_at {
            "Resets"
        } else {
            "Expires"
        };
        row = row.with_secondary_value(format!("{timing} {}", deadline.format("%Y-%m-%d")))?;
        row = row.with_hides_at(deadline);
        Some(row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use serde_json::json;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 1, 1, 12, 0, 0).unwrap()
    }

    fn detail(block: serde_json::Value) -> Option<ProviderDisplayDetail> {
        detail_from_block(&block, now())
    }

    #[test]
    fn active_duet_becomes_value_progress_and_reset_line() {
        let row = detail(json!({
            "started": true,
            "listed_only": true,
            "limit_dollars": 500.0,
            "remaining_dollars": 375.25,
            "resets_at": "2099-12-12T14:00:00+00:00",
            "ends_at": "2100-01-09T07:59:59+00:00"
        }))
        .expect("valid active block");

        assert_eq!(row.id(), "claude-duet-credit");
        assert_eq!(row.title(), "Claude Duet credit");
        assert_eq!(row.section_title(), None);
        assert_eq!(row.value(), "$375.25 of $500.00 remaining");
        assert_eq!(row.secondary_value(), Some("Resets 2099-12-12"));
        let progress = row.progress().expect("progress");
        assert_eq!(progress.used(), 124.75);
        assert_eq!(progress.total(), 500.0);
    }

    #[test]
    fn zero_remaining_duet_shows_expires_until_the_promotion_ends() {
        let block = json!({
            "started": true,
            "limit_dollars": 500.0,
            "remaining_dollars": 0.0,
            "resets_at": "2100-01-12T14:00:00Z",
            "ends_at": "2100-01-09T07:59:59Z"
        });
        let before_end = Utc.with_ymd_and_hms(2100, 1, 9, 7, 59, 58).unwrap();
        let row = detail_from_block(&block, before_end).expect("zero remaining stays visible");

        assert_eq!(row.value(), "$0.00 of $500.00 remaining");
        assert_eq!(row.secondary_value(), Some("Expires 2100-01-09"));
        let progress = row.progress().expect("progress");
        assert_eq!(progress.used(), 500.0);
        assert_eq!(progress.total(), 500.0);

        let ends_at = Utc.with_ymd_and_hms(2100, 1, 9, 7, 59, 59).unwrap();
        assert!(detail_from_block(&block, ends_at).is_none());
    }

    #[test]
    fn deadline_is_the_earlier_of_reset_and_end() {
        let block = json!({
            "started": true,
            "limit_dollars": 500.0,
            "remaining_dollars": 1.0,
            "resets_at": "2099-12-12T14:00:00Z",
            "ends_at": "2100-01-09T07:59:59Z"
        });
        let credit = parse_block(&block).expect("valid block");
        assert_eq!(
            credit.deadline(),
            Utc.with_ymd_and_hms(2099, 12, 12, 14, 0, 0).unwrap()
        );

        let at_deadline = Utc.with_ymd_and_hms(2099, 12, 12, 14, 0, 0).unwrap();
        assert!(detail_from_block(&block, at_deadline).is_none());

        let row = detail_from_block(&block, now()).expect("active row");
        assert_eq!(row.hides_at(), Some(credit.deadline()));
    }

    #[test]
    fn malformed_inactive_or_unstarted_blocks_yield_no_row() {
        let cases = [
            json!(null),
            json!({}),
            json!([]),
            json!({
                "started": false,
                "limit_dollars": 500.0,
                "remaining_dollars": 500.0,
                "resets_at": "2099-12-12T14:00:00Z",
                "ends_at": "2100-01-09T07:59:59Z"
            }),
            json!({
                "started": true,
                "limit_dollars": 500.0,
                "remaining_dollars": 501.0,
                "resets_at": "2099-12-12T14:00:00Z",
                "ends_at": "2100-01-09T07:59:59Z"
            }),
            json!({
                "started": true,
                "limit_dollars": 0.0,
                "remaining_dollars": 0.0,
                "resets_at": "2099-12-12T14:00:00Z",
                "ends_at": "2100-01-09T07:59:59Z"
            }),
            json!({
                "started": true,
                "limit_dollars": 500.0,
                "remaining_dollars": 100.0,
                "resets_at": "not-a-date",
                "ends_at": "2100-01-09T07:59:59Z"
            }),
            json!({
                "started": true,
                "limit_dollars": 500.0,
                "remaining_dollars": -1.0,
                "resets_at": "2099-12-12T14:00:00Z",
                "ends_at": "2100-01-09T07:59:59Z"
            }),
        ];
        for block in cases {
            assert!(detail(block.clone()).is_none(), "accepted {block}");
        }
    }
}
