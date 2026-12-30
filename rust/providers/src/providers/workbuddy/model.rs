//! WorkBuddy billing payloads and the card mapping.
//!
//! Ported from upstream CodexBar v0.73.0 `workbuddy.ts`. Amounts arrive as
//! decimal strings ("500"); non-negative numbers are accepted too.

use chrono::{DateTime, Datelike, Duration, FixedOffset, NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value};

use crate::core::{
    NamedRateWindow, ProviderDisplayDetail, ProviderError, ProviderFetchResult, RateWindow,
    UsageSnapshot,
};
use crate::providers::format;

const SECTION: &str = "Credits";
/// China Standard Time; cycle timestamps carry no zone.
const CYCLE_OFFSET_SECONDS: i32 = 8 * 60 * 60;
/// Package code of the platform reward grants (upstream #4799). The summary
/// aggregates them; only the free listing carries each grant's own cycle.
pub(super) const REWARD_PACKAGE_CODE: &str = "TCACA_code_007_nzdH5h4Nl0";

/// Upstream `fail(field)`: names the field, never the body.
pub(super) fn invalid(field: &str) -> ProviderError {
    ProviderError::Parse(format!("Invalid WorkBuddy billing response: {field}"))
}

/// JavaScript `String(value)` for the `code` in an API failure message.
fn js_string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::Null) => "null".to_owned(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => match (number.as_i64(), number.as_f64()) {
            (Some(integer), _) => integer.to_string(),
            (None, Some(float)) if float.fract() == 0.0 && float.abs() < 1e21 => {
                format!("{float:.0}")
            }
            _ => number.to_string(),
        },
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => js_string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
    }
}

/// The `data` object of a `code: 0` response. A non-zero code is an API
/// failure; anything that is not a JSON object is a parse failure.
pub(super) fn response_data(body: &[u8]) -> Result<Map<String, Value>, ProviderError> {
    let root = match serde_json::from_slice::<Value>(body) {
        Ok(Value::Object(root)) => root,
        _ => return Err(invalid("expected a JSON object")),
    };
    let code = root.get("code");
    if code.and_then(Value::as_f64) != Some(0.0) {
        return Err(ProviderError::Other(format!(
            "WorkBuddy billing API returned code {}.",
            js_string(code)
        )));
    }
    match root.get("data") {
        Some(Value::Object(data)) => Ok(data.clone()),
        _ => Err(invalid("data")),
    }
}

/// Upstream `amount`: a non-negative number or a plain decimal string.
fn amount(value: Option<&Value>, field: &str) -> Result<f64, ProviderError> {
    match value {
        Some(Value::Number(number)) => number
            .as_f64()
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or_else(|| invalid(field)),
        Some(Value::String(text)) => {
            let text = text.trim();
            if !is_plain_decimal(text) {
                return Err(invalid(field));
            }
            text.parse::<f64>()
                .ok()
                .filter(|value| value.is_finite())
                .ok_or_else(|| invalid(field))
        }
        _ => Err(invalid(field)),
    }
}

/// `^\d+(?:\.\d+)?$`
fn is_plain_decimal(text: &str) -> bool {
    let (whole, fraction) = match text.split_once('.') {
        Some((whole, fraction)) => (whole, Some(fraction)),
        None => (text, None),
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit());
    digits(whole) && fraction.is_none_or(digits)
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

#[derive(Debug, Clone, PartialEq)]
pub(super) struct Summary {
    pub total: f64,
    pub remaining: f64,
    pub frozen: f64,
    pub plan: Option<String>,
    /// Platform reward credits, already inside `total`; `None` when the
    /// account has none.
    pub rewards: Option<Rewards>,
}

/// The `benefit` credit groups: the reward share of the allowance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rewards {
    pub total: f64,
    pub remaining: f64,
}

/// Sums the `credits` packages of `get-user-resource-summary`; other units
/// are ignored.
pub(super) fn parse_summary(data: &Map<String, Value>) -> Result<Summary, ProviderError> {
    let Some(Value::Array(packages)) = data.get("Packages") else {
        return Err(invalid("Packages"));
    };
    let mut summary = Summary {
        total: 0.0,
        remaining: 0.0,
        frozen: 0.0,
        plan: text(data.get("SubscriptionPackageName")),
        rewards: None,
    };
    for raw in packages {
        let Value::Object(item) = raw else {
            return Err(invalid("package"));
        };
        if item.get("CapacityUnit").and_then(Value::as_str) != Some("credits") {
            continue;
        }
        summary.total += amount(item.get("CycleTotalCapacity"), "CycleTotalCapacity")?;
        summary.remaining += amount(item.get("CycleRemainCapacity"), "CycleRemainCapacity")?;
        // A null frozen amount means none was reported (upstream #5686).
        if let Some(frozen) = item.get("CycleFrozenCapacity").filter(|v| !v.is_null()) {
            summary.frozen += amount(Some(frozen), "CycleFrozenCapacity")?;
        }
    }
    summary.rewards = rewards(data.get("CreditGroups"));
    Ok(summary)
}

/// Sums the `benefit` groups of `CreditGroups`, which split the same
/// allowance by origin. Rewards are optional, so a group of another shape is
/// skipped instead of failing the balance.
fn rewards(groups: Option<&Value>) -> Option<Rewards> {
    let Some(Value::Array(groups)) = groups else {
        return None;
    };
    let mut rewards = Rewards {
        total: 0.0,
        remaining: 0.0,
    };
    for group in groups.iter().filter_map(Value::as_object) {
        if group.get("Kind").and_then(Value::as_str) != Some("benefit")
            || group.get("CapacityUnit").and_then(Value::as_str) != Some("credits")
        {
            continue;
        }
        let (Ok(total), Ok(remaining)) = (
            amount(group.get("CycleTotalCapacity"), "CycleTotalCapacity"),
            amount(group.get("CycleRemainCapacity"), "CycleRemainCapacity"),
        ) else {
            continue;
        };
        rewards.total += total;
        rewards.remaining += remaining;
    }
    (rewards.total > 0.0).then_some(rewards)
}

/// Upstream `cycleEnd`: "YYYY-MM-DD HH:MM:SS" read as China Standard Time,
/// plus one second because the dashboard refreshes after the inclusive end.
pub(super) fn cycle_end(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let raw = text(value)?;
    let bytes = raw.as_bytes();
    let shaped = bytes.len() == 19
        && bytes.iter().enumerate().all(|(index, byte)| match index {
            4 | 7 => *byte == b'-',
            10 => *byte == b' ',
            13 | 16 => *byte == b':',
            _ => byte.is_ascii_digit(),
        });
    if !shaped {
        return None;
    }
    let local = NaiveDateTime::parse_from_str(&raw, "%Y-%m-%d %H:%M:%S").ok()?;
    let offset = FixedOffset::east_opt(CYCLE_OFFSET_SECONDS)?;
    let end = local.and_local_timezone(offset).single()?;
    Some(end.with_timezone(&Utc) + Duration::seconds(1))
}

/// What one package listing answers.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub(super) struct ListingEnds {
    /// The earliest future cycle end that refills or bounds the allowance.
    pub reset: Option<DateTime<Utc>>,
    /// The earliest future end of a reward grant that still holds credits.
    pub reward_expiry: Option<DateTime<Utc>>,
}

/// The earliest future `credits` cycle ends in one package listing. In the
/// free listing, reward grants expire instead of refilling the allowance, so
/// they never supply the reset; they bound the reward expiry instead, and
/// only while they still hold a readable, non-zero balance (spent grants stay
/// listed until their cycle ends). The reset is `CycleEndTime` + 1 s; the
/// reward expiry is the inclusive `CycleEndTime`.
pub(super) fn listing_ends(
    data: &Map<String, Value>,
    now: DateTime<Utc>,
    free_listing: bool,
) -> ListingEnds {
    let Some(Value::Array(accounts)) = data.get("Accounts") else {
        return ListingEnds::default();
    };
    let mut ends = ListingEnds::default();
    let earliest = |slot: &mut Option<DateTime<Utc>>, end: DateTime<Utc>| {
        if slot.is_none_or(|current| end < current) {
            *slot = Some(end);
        }
    };
    for account in accounts.iter().filter_map(Value::as_object) {
        if account.get("CapacityUnit").and_then(Value::as_str) != Some("credits") {
            continue;
        }
        let Some(end) = cycle_end(account.get("CycleEndTime")).filter(|end| *end > now) else {
            continue;
        };
        let is_reward = free_listing
            && account.get("PackageCode").and_then(Value::as_str) == Some(REWARD_PACKAGE_CODE);
        if !is_reward {
            earliest(&mut ends.reset, end);
        } else if amount(account.get("CycleCapacityRemain"), "CycleCapacityRemain")
            .is_ok_and(|left| left > 0.0)
        {
            earliest(&mut ends.reward_expiry, end - Duration::seconds(1));
        }
    }
    ends
}

/// Upstream `ctx.format.monthDay`: the English month and day of `at` in
/// `zone` (the host's local zone in production), as in "Nov 11".
pub(super) fn month_day<Tz: TimeZone>(at: DateTime<Utc>, zone: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let local = at.with_timezone(zone);
    format!("{} {}", local.format("%b"), local.day())
}

/// `ctx.format.number(value, { maximumFractionDigits: 2 })`.
pub(super) fn credits(value: f64) -> String {
    format::number(value, 2)
}

/// Upstream `ctx.pct(used, total)`.
fn percent(used: f64, total: f64) -> f64 {
    (used / total * 100.0).clamp(0.0, 100.0)
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

/// One Credits meter when the allowance is above zero, else Left and Total
/// rows. Reserved (frozen) credits are listed as reported. Reward credits get
/// their own Rewards window; their expiry, when known, is a Reward expiry row
/// dated in `zone`.
pub(super) fn result<Tz: TimeZone>(
    summary: &Summary,
    ends: ListingEnds,
    zone: &Tz,
) -> ProviderFetchResult
where
    Tz::Offset: std::fmt::Display,
{
    let left = credits(summary.remaining);
    let primary = if summary.total > 0.0 {
        let used = (summary.total - summary.remaining).max(0.0);
        RateWindow::with_details(
            percent(used, summary.total),
            None,
            ends.reset,
            Some(format!("{left} / {} credits left", credits(summary.total))),
        )
        .with_description_as_detail()
    } else {
        // Upstream has no meter here; the Windows card always has a primary
        // lane, so it carries the balance as an informational value.
        RateWindow::informational(format!("{left} credits left"))
    };

    let mut rows = Vec::new();
    if summary.total <= 0.0 {
        rows.push(row("left", "Left", left));
        rows.push(row("total", "Total", credits(summary.total)));
    }
    if summary.frozen > 0.0 {
        rows.push(row("reserved", "Reserved", credits(summary.frozen)));
    }
    if let (Some(_), Some(expiry)) = (summary.rewards, ends.reward_expiry) {
        rows.push(row(
            "reward-expiry",
            "Reward expiry",
            month_day(expiry, zone),
        ));
    }

    let mut usage = UsageSnapshot::new(primary);
    if let Some(plan) = &summary.plan {
        usage = usage.with_login_method(plan.clone());
    }
    if let Some(rewards) = summary.rewards {
        usage.extra_rate_windows.push(rewards_window(rewards));
    }
    ProviderFetchResult::new(usage, "web").with_display_details(rows.into_iter().flatten())
}

/// The reward share of the allowance with its own bar. Reward credits lapse
/// grant by grant instead of resetting, so the window has no countdown and the
/// balance is its detail line. The rewards are already inside the Credits
/// meter, so the window is a fallback lane: it never stands in for that meter
/// in Automatic metric selection.
fn rewards_window(rewards: Rewards) -> NamedRateWindow {
    let used = (rewards.total - rewards.remaining).max(0.0);
    let window = RateWindow::with_details(
        percent(used, rewards.total),
        None,
        None,
        Some(format!(
            "{} / {} credits left",
            credits(rewards.remaining),
            credits(rewards.total)
        )),
    )
    .with_description_as_detail();
    NamedRateWindow::new("rewards", "Rewards", window).with_fallback_lane(true)
}

/// The major version of a Chrome version string ("143.0.7499.170" → 143),
/// when it is above 1 as upstream requires.
pub(super) fn chrome_major(version: &str) -> Option<u32> {
    let mut parts = version.trim().split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let rest_ok =
        parts.all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()));
    (major > 1 && rest_ok).then_some(major)
}

/// Upstream `userAgents`: the installed major, then the previous one (an
/// update Chrome has not relaunched into). Windows sends the Windows form of
/// Chrome's reduced User-Agent; without a version there is none.
pub(super) fn user_agents(major: Option<u32>) -> Vec<Option<String>> {
    let agent = |version: u32| {
        Some(format!(
            "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{version}.0.0.0 Safari/537.36"
        ))
    };
    match major {
        Some(major) if major > 1 => vec![agent(major), agent(major - 1)],
        _ => vec![None],
    }
}
