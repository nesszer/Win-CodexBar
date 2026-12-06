//! Personal Standard and Select allowances and the workspace Notion Credits
//! balance (upstream #5102, from #2888 and #4919).
//!
//! Since November 2026 `getCreditRateLimitStatus` reports two per-seat monthly
//! allowances in `allowances[]`: Standard (`bucketId: "auto"`, everyday Auto)
//! and Select (`bucketId: "flex"`, chosen models and Custom Agents). They can
//! arrive beside a legacy top-level `status: "not_applicable"`. Each resolved
//! billing-period bucket is read on its own; a missing one is never inferred.
//! The workspace Notion Credits balance comes from `getAIUsageEligibilityV2`
//! and is a display row, not an allowance window.

use chrono::{DateTime, Utc};
use serde_json::Value;

use super::date_from_milliseconds;
use crate::core::{ProviderDisplayDetail, RateWindow};

pub(super) const STANDARD_TITLE: &str = "Standard";
pub(super) const SELECT_TITLE: &str = "Select";
const PERSONAL_SECTION: &str = "Personal credits";
const NOTION_CREDITS_SECTION: &str = "Notion Credits";
const PERSONAL_BUCKETS: [&str; 2] = ["auto", "flex"];

/// One resolved personal allowance.
#[derive(Debug, Clone)]
pub(super) struct PersonalAllowance {
    pub(super) title: &'static str,
    pub(super) window: RateWindow,
    /// Raw credit counts, when the bucket reports a valid `credits` object.
    credits: Option<(f64, f64)>,
}

impl PersonalAllowance {
    /// "<title> remaining" row: remaining credits plus "used / limit used".
    pub(super) fn remaining_row(&self) -> Option<ProviderDisplayDetail> {
        let (used, limit) = self.credits?;
        ProviderDisplayDetail::new(
            format!("notion-{}-remaining", self.title.to_ascii_lowercase()),
            format!("{} remaining", self.title),
            format!("{} credits", format_credits((limit - used).max(0.0))),
        )?
        .with_section_title(PERSONAL_SECTION)?
        .with_secondary_value(format!(
            "{} / {} used",
            format_credits(used),
            format_credits(limit)
        ))
    }
}

/// Standard and Select, plus whether the response uses the personal schema
/// at all (any `auto` or `flex` entry, resolved or not).
#[derive(Debug, Clone, Default)]
pub(super) struct PersonalAllowances {
    pub(super) standard: Option<PersonalAllowance>,
    pub(super) select: Option<PersonalAllowance>,
    pub(super) has_personal_schema: bool,
}

impl PersonalAllowances {
    pub(super) fn parse(raw: Option<&Value>) -> Self {
        let Some(entries) = raw.and_then(Value::as_array) else {
            return Self::default();
        };
        Self {
            standard: allowance(entries, "auto", STANDARD_TITLE),
            select: allowance(entries, "flex", SELECT_TITLE),
            has_personal_schema: entries.iter().any(|entry| {
                entry
                    .get("bucketId")
                    .and_then(Value::as_str)
                    .is_some_and(|id| PERSONAL_BUCKETS.contains(&id))
            }),
        }
    }

    pub(super) fn is_usable(&self) -> bool {
        self.standard.is_some() || self.select.is_some()
    }

    pub(super) fn remaining_rows(&self) -> Vec<ProviderDisplayDetail> {
        [&self.standard, &self.select]
            .into_iter()
            .flatten()
            .filter_map(PersonalAllowance::remaining_row)
            .collect()
    }
}

/// JSON numbers only: a string or Boolean is not a measured value.
fn finite(value: Option<&Value>) -> Option<f64> {
    value.and_then(Value::as_f64).filter(|n| n.is_finite())
}

fn allowance(entries: &[Value], bucket_id: &str, title: &'static str) -> Option<PersonalAllowance> {
    let mut matches = entries.iter().filter(|entry| {
        entry.get("bucketId").and_then(Value::as_str) == Some(bucket_id)
            && entry.get("cadence").and_then(Value::as_str) == Some("billing_period")
    });
    let entry = matches.next()?;
    if matches.next().is_some() || entry.get("state").and_then(Value::as_str) != Some("resolved") {
        return None;
    }
    let used = finite(entry.get("used")).filter(|used| *used >= 0.0)?;
    let limit = finite(entry.get("limit")).filter(|limit| *limit > 0.0)?;
    let percent = used / limit * 100.0;
    if !percent.is_finite() {
        return None;
    }
    let credits = entry.get("credits").and_then(|credits| {
        let used = finite(credits.get("used")).filter(|used| *used >= 0.0)?;
        let limit = finite(credits.get("limit")).filter(|limit| *limit > 0.0)?;
        (used / limit * 100.0).is_finite().then_some((used, limit))
    });
    let start = finite(entry.get("periodStartMs"));
    let end = finite(entry.get("periodEndMs"));
    let resets_at: Option<DateTime<Utc>> = date_from_milliseconds(end);
    let window_minutes = match (start, end) {
        (Some(start), Some(end)) if start > 0.0 => whole_minutes((end - start) / 60_000.0),
        _ => None,
    };
    // The credit counts keep more precision than the percent-scale fields.
    let used_percent = credits.map_or(percent, |(used, limit)| used / limit * 100.0);
    let mut window = RateWindow::with_details(used_percent, window_minutes, resets_at, None)
        .with_measured_duration();
    if let Some((_, limit)) = credits {
        window = window.with_quota(limit, "credits");
    }
    Some(PersonalAllowance {
        title,
        window,
        credits,
    })
}

fn whole_minutes(minutes: f64) -> Option<u32> {
    if minutes.fract() != 0.0 || minutes <= 0.0 || minutes > f64::from(u32::MAX) {
        return None;
    }
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "checked whole, positive and within u32 above"
    )]
    Some(minutes as u32)
}

/// Workspace Notion Credits balance from `getAIUsageEligibilityV2`. Only a
/// finite `premiumCredits.totalCreditBalance` is shown (zero included); no
/// balance is derived from usage counters.
pub(super) fn notion_credits_row(body: &Value) -> Option<ProviderDisplayDetail> {
    let balance = finite(body.get("premiumCredits")?.get("totalCreditBalance"))?;
    ProviderDisplayDetail::new(
        "notion-credits",
        "Remaining credits",
        format_credits(balance),
    )?
    .with_section_title(NOTION_CREDITS_SECTION)
}

/// Grouped number with at most three decimals ("1,365.331", "1,500", "0").
pub(super) fn format_credits(value: f64) -> String {
    let rounded = (value * 1000.0).round() / 1000.0;
    let text = format!("{:.3}", rounded.abs());
    let (int_part, frac_part) = text.split_once('.').unwrap_or((text.as_str(), ""));
    let mut grouped = String::new();
    for (index, digit) in int_part.chars().enumerate() {
        if index > 0 && (int_part.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    let frac = frac_part.trim_end_matches('0');
    let sign = if rounded < 0.0 { "-" } else { "" };
    if frac.is_empty() {
        format!("{sign}{grouped}")
    } else {
        format!("{sign}{grouped}.{frac}")
    }
}

#[cfg(test)]
#[path = "personal_tests.rs"]
mod tests;
