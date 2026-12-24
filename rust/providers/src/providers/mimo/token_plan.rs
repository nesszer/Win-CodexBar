//! Token Plan API source (upstream #5138, issue #5124).
//!
//! `GET https://token-plan-{cn|sgp}.xiaomimimo.com/v1/platform/token_plan` with
//! the dedicated Token Plan (`tp-`) key as a Bearer token returns the plan's
//! credit quota and its UTC billing period. Only the two fixed regional hosts
//! are contacted. The answer is read strictly: an inconsistent or malformed
//! quota fails instead of drawing a guessed meter, and no cash balance is
//! derived from it.

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use serde_json::Value;

use super::{capitalize_words, grouped_integer};
use crate::core::{ApiRegionOption, ProviderError, RateWindow, UsageSnapshot};
use crate::locale::LocaleKey;

pub(super) const API_KEY_ENV: &str = "MIMO_API_KEY";
pub(super) const CREDENTIAL_TARGET: &str = "codexbar-mimo";
const REGION_ENV: &str = "MIMO_TOKEN_PLAN_REGION";

/// China mainland first: it is upstream's default region.
pub(super) const REGIONS: &[ApiRegionOption] = &[
    ApiRegionOption {
        value: "cn",
        label_key: LocaleKey::RegionMiMoChinaMainland,
        literal_label: None,
    },
    ApiRegionOption {
        value: "sgp",
        label_key: LocaleKey::RegionMiMoSingapore,
        literal_label: None,
    },
];

pub(super) const KEY_REJECTED: &str = "Check your API key in Settings.";
const RATE_LIMITED: &str = "MiMo is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "MiMo request failed. Try refreshing later.";
const UNRECOGNIZED: &str = "MiMo returned an unrecognized response. Update CodexBar and try again.";

/// Largest integer a JSON number carries exactly (upstream `Number.isSafeInteger`).
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

pub(super) fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.to_string())
}

/// The region a fetch uses: the saved Settings value when there is one, which
/// must be `cn` or `sgp` (anything else is rejected). With no saved value,
/// `MIMO_TOKEN_PLAN_REGION` applies when it names `cn` or `sgp`; an unset,
/// empty or unsupported variable falls back to `cn`.
pub(super) fn resolve_region(configured: Option<&str>) -> Result<&'static str, ProviderError> {
    match configured.map(str::trim).filter(|value| !value.is_empty()) {
        Some(region) => REGIONS
            .iter()
            .find(|option| option.value == region)
            .map(|option| option.value)
            .ok_or_else(unrecognized),
        None => Ok(env_region()),
    }
}

/// The region a fetch uses when none is saved: `MIMO_TOKEN_PLAN_REGION` when it
/// names `cn` or `sgp`, otherwise `cn`. Always agrees with `resolve_region(None)`.
pub(super) fn default_region() -> &'static str {
    env_region()
}

/// `MIMO_TOKEN_PLAN_REGION` when it names a supported region, otherwise `cn`.
fn env_region() -> &'static str {
    std::env::var(REGION_ENV)
        .ok()
        .and_then(|value| {
            let trimmed = value.trim();
            let unquoted = trimmed
                .strip_prefix('"')
                .and_then(|inner| inner.strip_suffix('"'))
                .or_else(|| {
                    trimmed
                        .strip_prefix('\'')
                        .and_then(|inner| inner.strip_suffix('\''))
                })
                .unwrap_or(trimmed);
            let region = unquoted.trim().to_ascii_lowercase();
            REGIONS
                .iter()
                .find(|option| option.value == region)
                .map(|option| option.value)
        })
        .unwrap_or("cn")
}

pub(super) const TOKEN_PLAN_PATH: &str = "/v1/platform/token_plan";

/// The fixed regional host; no other host ever receives the key.
pub(super) fn regional_origin(region: &'static str) -> String {
    format!("https://token-plan-{region}.xiaomimimo.com")
}

/// Error for a non-200 status, as upstream maps it.
pub(super) fn status_error(status: u16) -> ProviderError {
    let message = match status {
        401 | 403 => KEY_REJECTED,
        429 => RATE_LIMITED,
        _ => REQUEST_FAILED,
    };
    ProviderError::Other(message.to_string())
}

fn count(value: Option<&Value>) -> Result<f64, ProviderError> {
    value
        .and_then(Value::as_f64)
        .filter(|n| n.fract() == 0.0 && *n >= 0.0 && *n <= MAX_SAFE_INTEGER)
        .ok_or_else(unrecognized)
}

/// `YYYY-MM-DD HH:MM:SS`, documented as UTC. Absent or null is unknown;
/// any other shape, or an impossible date, is malformed.
fn period_date(value: Option<&Value>) -> Result<Option<DateTime<Utc>>, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if text.len() == 19 => {
            let date = NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
                .map_err(|_| unrecognized())?;
            // chrono also takes unpadded fields such as "2026-1-01"; keep only the exact form.
            if date.format("%Y-%m-%d %H:%M:%S").to_string() != *text {
                return Err(unrecognized());
            }
            Ok(Some(Utc.from_utc_datetime(&date)))
        }
        Some(_) => Err(unrecognized()),
    }
}

/// Map a `token_plan` answer to the Token Plan credits meter.
pub(super) fn snapshot_from_token_plan(body: &Value) -> Result<UsageSnapshot, ProviderError> {
    let root = body.as_object().ok_or_else(unrecognized)?;
    if root.get("object").and_then(Value::as_str) != Some("token_plan") {
        return Err(unrecognized());
    }
    let quota = root
        .get("quota")
        .filter(|v| v.is_object())
        .ok_or_else(unrecognized)?;
    let total = count(quota.get("total_credits"))?;
    let used = count(quota.get("used_credits"))?;
    let remaining = count(quota.get("remaining_credits"))?;
    if remaining != (total - used).max(0.0) {
        return Err(unrecognized());
    }
    let period = root
        .get("period")
        .filter(|v| v.is_object())
        .ok_or_else(unrecognized)?;
    let start = period_date(period.get("start_at"))?;
    let end = period_date(period.get("end_at"))?;
    let window_minutes = match (start, end) {
        (Some(start), Some(end)) if end <= start => return Err(unrecognized()),
        (Some(start), Some(end)) => {
            let seconds = (end - start).num_seconds();
            (seconds % 60 == 0)
                .then(|| u32::try_from(seconds / 60).ok())
                .flatten()
        }
        _ => None,
    };

    // Counts are whole numbers within 2^53, so the i64 casts are exact.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "checked whole and below 2^53"
    )]
    let (used_count, total_count) = (used as i64, total as i64);
    let primary = if total > 0.0 {
        RateWindow::with_details(
            used / total * 100.0,
            window_minutes,
            end,
            Some(format!(
                "{} / {} Credits",
                grouped_integer(used_count),
                grouped_integer(total_count)
            )),
        )
        .with_description_as_detail()
        .with_quota(total, "credits")
    } else {
        // Upstream reports an empty plan: no meter and no plan label.
        RateWindow::informational("No token-plan usage")
    };

    let snapshot = UsageSnapshot::new(primary);
    let plan = root
        .get("plan_code")
        .and_then(Value::as_str)
        .map(capitalize_words)
        .filter(|plan| total > 0.0 && !plan.trim().is_empty());
    Ok(match plan {
        Some(plan) => snapshot.with_login_method(plan),
        None => snapshot,
    })
}

#[cfg(test)]
#[path = "token_plan_tests.rs"]
mod tests;
