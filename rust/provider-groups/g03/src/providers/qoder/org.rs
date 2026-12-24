//! Qoder organization balances for Teams and enterprise members.
//!
//! Pure functions over the JSON the organization endpoints return, ported from
//! the upstream `qoder.js` plugin (organization presentation, shared member
//! quota and the userplan refresh date). Nothing here does I/O; the fetch step
//! decides which endpoint to call and falls back to the member snapshot when a
//! function returns `None`.

use chrono::{DateTime, Utc};
use serde_json::Value;

use crate::core::{RateWindow, UsageSnapshot};
use crate::providers::format;

/// Credits used, cap and remaining for one quota. `remaining` is `None` only
/// for presentation packages that omit it.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct OrgQuota {
    pub used: f64,
    pub total: f64,
    pub remaining: Option<f64>,
}

/// `qoderUsage.orgResourcePackage` in the `/sash/api/v2/me/usage` response,
/// shown for Teams and enterprise members. `None` when the response is not a
/// Qoder presentation, the package is unavailable, or its cap is not positive.
pub(super) fn parse_organization(
    root: &Value,
    member: &UsageSnapshot,
    unit: &str,
) -> Option<UsageSnapshot> {
    if root.get("displayMode")?.as_str()? != "qoder" {
        return None;
    }
    let usage = root.get("qoderUsage")?.as_object()?;
    match usage.get("usageType") {
        None | Some(Value::Null) => {}
        Some(value) if value.as_str() == Some("credits") => {}
        Some(_) => return None,
    }
    match usage.get("userType")?.as_str()? {
        "teams" | "enterprise" => {}
        _ => return None,
    }
    let package = usage.get("orgResourcePackage")?;
    if package.as_object().is_none()
        || package.get("available").and_then(Value::as_bool) == Some(false)
    {
        return None;
    }
    let org = presentation_quota(package)?;
    if org.total <= 0.0 {
        return None;
    }
    let refresh = parse_date(usage.get("refreshAt")).or_else(|| parse_date(usage.get("expiresAt")));
    let exceeded = usage.get("isQuotaExceeded").and_then(Value::as_bool) == Some(true);
    Some(organization_snapshot(member, &org, refresh, exceeded, unit))
}

/// Enterprise member quota from `/api/v1/me/organization-shared-usages/big_model_credits`.
/// Only `shared_quota.quota_summary` belongs to this member; `organization_pool`
/// covers the whole team and is never read.
pub(super) fn enterprise_snapshot(
    shared: &Value,
    member: &UsageSnapshot,
    unit: &str,
) -> Option<UsageSnapshot> {
    let summary = shared.get("shared_quota")?.get("quota_summary")?;
    let org = quota(summary)?;
    if org.total <= 0.0 || org.remaining.is_some_and(|remaining| remaining > org.total) {
        return None;
    }
    Some(organization_snapshot(member, &org, None, false, unit))
}

/// Refresh time from `/api/v1/me/userplan`: `next_refresh_date`, else `end_date`.
pub(super) fn plan_refresh(plan: &Value) -> Option<DateTime<Utc>> {
    parse_date(plan.get("next_refresh_date")).or_else(|| parse_date(plan.get("end_date")))
}

/// Upstream `parseDate`: a number is epoch milliseconds above 10^10 and epoch
/// seconds otherwise; zero, negative and non-finite numbers are missing; a
/// string is ISO 8601 (RFC 3339 here).
pub(super) fn parse_date(value: Option<&Value>) -> Option<DateTime<Utc>> {
    match value? {
        Value::Number(number) => epoch_date(number.as_f64()?),
        Value::String(text) => DateTime::parse_from_rfc3339(text)
            .ok()
            .map(|dt| dt.with_timezone(&Utc)),
        _ => None,
    }
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "epoch seconds or milliseconds from a JSON number fit i64"
)]
fn epoch_date(number: f64) -> Option<DateTime<Utc>> {
    if !number.is_finite() || number <= 0.0 {
        return None;
    }
    if number > 10_000_000_000.0 {
        DateTime::<Utc>::from_timestamp_millis(number.trunc() as i64)
    } else {
        DateTime::<Utc>::from_timestamp(number.trunc() as i64, 0)
    }
}

/// Upstream `presentationQuota`: `used`, `cap` and optional `remaining`, all
/// finite and nonnegative. Field names are exactly `used`, `cap`, `remaining`.
fn presentation_quota(value: &Value) -> Option<OrgQuota> {
    value.as_object()?;
    let used = finite_number(value.get("used")?)?;
    let total = finite_number(value.get("cap")?)?;
    let remaining = match value.get("remaining") {
        None | Some(Value::Null) => None,
        Some(remaining) => Some(finite_number(remaining)?),
    };
    if used < 0.0 || total < 0.0 || remaining.is_some_and(|remaining| remaining < 0.0) {
        return None;
    }
    Some(OrgQuota {
        used,
        total,
        remaining,
    })
}

/// Upstream `quota()` for a `quota_summary` object. Accepts snake_case or
/// camelCase keys; `remaining` defaults to `max(0, total - used)`.
fn quota(summary: &Value) -> Option<OrgQuota> {
    summary.as_object()?;
    match summary.get("unit") {
        None | Some(Value::Null) | Some(Value::String(_)) => {}
        Some(_) => return None,
    }
    let used = finite_number(field(summary, "usedValue", "used_value")?)?;
    let total = finite_number(field(summary, "limitValue", "limit_value")?)?;
    let remaining = match field(summary, "remainingValue", "remaining_value") {
        None => (total - used).max(0.0),
        Some(value) => finite_number(value)?,
    };
    if let Some(percentage) = field(summary, "usagePercentage", "usage_percentage") {
        finite_number(percentage)?;
    }
    if used < 0.0 || total < 0.0 || remaining < 0.0 {
        return None;
    }
    Some(OrgQuota {
        used,
        total,
        remaining: Some(remaining),
    })
}

/// Upstream `organizationSnapshot`: the member's primary window shown as fully
/// used until the organization refresh (or the member reset), and a secondary
/// window with the organization balance.
fn organization_snapshot(
    member: &UsageSnapshot,
    org: &OrgQuota,
    refresh: Option<DateTime<Utc>>,
    exceeded: bool,
    unit: &str,
) -> UsageSnapshot {
    let used_percent = match org.remaining {
        Some(remaining) if remaining > 0.0 => (1.0 - remaining / org.total) * 100.0,
        Some(_) => 100.0,
        None if exceeded => 100.0,
        None => org.used / org.total * 100.0,
    };
    let display_used = match org.remaining {
        Some(remaining) => Some((org.total - remaining).max(0.0)),
        None if !exceeded => Some(org.used),
        None => None,
    };
    let reset_description = display_used.map(|used| {
        format!(
            "{} / {} {unit}",
            format_credits(used),
            format_credits(org.total)
        )
    });
    let secondary = RateWindow::with_details(
        used_percent.clamp(0.0, 100.0),
        None,
        None,
        reset_description,
    );

    let mut snapshot = member.clone();
    snapshot.primary = RateWindow {
        used_percent: 100.0,
        resets_at: refresh.or(member.primary.resets_at),
        ..member.primary.clone()
    };
    snapshot.secondary = Some(secondary);
    snapshot
}

/// Upstream `format(value)`: thousands separators, no decimals for whole
/// numbers, otherwise up to two decimals.
fn format_credits(value: f64) -> String {
    let digits = if value.fract() == 0.0 { 0 } else { 2 };
    format::number(value, digits)
}

fn finite_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

/// Upstream `field(object, camel, snake)`: `object[camel] ?? object[snake]`.
/// A null value counts as missing, as `??` does in JavaScript.
fn field<'a>(object: &'a Value, camel: &str, snake: &str) -> Option<&'a Value> {
    object
        .get(camel)
        .filter(|value| !value.is_null())
        .or_else(|| object.get(snake))
        .filter(|value| !value.is_null())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::UsageSnapshot;
    use chrono::TimeZone;
    use serde_json::json;

    fn member() -> UsageSnapshot {
        let primary = RateWindow::with_details(
            10.0,
            None,
            Some(Utc.with_ymd_and_hms(2026, 2, 1, 0, 0, 0).unwrap()),
            Some("7 / 70 credits".to_string()),
        );
        UsageSnapshot::new(primary).with_login_method("Qoder Pro / qoder.com")
    }

    fn root(user_type: &str, package: Value) -> Value {
        json!({
            "displayMode": "qoder",
            "qoderUsage": {
                "usageType": "credits",
                "userType": user_type,
                "orgResourcePackage": package,
                "refreshAt": 1767225600
            }
        })
    }

    #[test]
    fn teams_package_shows_organization_balance_and_refresh() {
        let body = root("teams", json!({ "used": 25, "cap": 100, "remaining": 75 }));
        let snapshot = parse_organization(&body, &member(), "credits").unwrap();

        assert_eq!(snapshot.primary.used_percent, 100.0);
        assert_eq!(
            snapshot.primary.resets_at,
            Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap())
        );
        let secondary = snapshot.secondary.expect("secondary window");
        assert_eq!(secondary.used_percent, 25.0);
        assert_eq!(
            secondary.reset_description.as_deref(),
            Some("25 / 100 credits")
        );
        assert_eq!(
            snapshot.login_method.as_deref(),
            Some("Qoder Pro / qoder.com")
        );
    }

    #[test]
    fn teams_package_without_refresh_keeps_member_reset() {
        let mut body = root("teams", json!({ "used": 0, "cap": 50, "remaining": 50 }));
        body["qoderUsage"]
            .as_object_mut()
            .unwrap()
            .remove("refreshAt");
        let snapshot = parse_organization(&body, &member(), "credits").unwrap();

        assert_eq!(
            snapshot.primary.resets_at,
            Some(Utc.with_ymd_and_hms(2026, 2, 1, 0, 0, 0).unwrap())
        );
        let secondary = snapshot.secondary.expect("secondary window");
        assert_eq!(secondary.used_percent, 0.0);
    }

    #[test]
    fn large_organization_numbers_use_thousands_separators() {
        let body = root(
            "enterprise",
            json!({ "used": 7500, "cap": 12000, "remaining": 4500 }),
        );
        let snapshot = parse_organization(&body, &member(), "units").unwrap();
        let secondary = snapshot.secondary.expect("secondary window");

        assert_eq!(
            secondary.reset_description.as_deref(),
            Some("7,500 / 12,000 units")
        );
        assert_eq!(secondary.used_percent, 62.5);
    }

    #[test]
    fn unavailable_package_is_ignored() {
        let body = root(
            "teams",
            json!({ "used": 25, "cap": 100, "remaining": 75, "available": false }),
        );
        assert!(parse_organization(&body, &member(), "credits").is_none());
    }

    #[test]
    fn unknown_user_type_and_zero_cap_are_ignored() {
        let personal = root(
            "personal",
            json!({ "used": 1, "cap": 100, "remaining": 99 }),
        );
        assert!(parse_organization(&personal, &member(), "credits").is_none());

        let zero_cap = root("teams", json!({ "used": 0, "cap": 0 }));
        assert!(parse_organization(&zero_cap, &member(), "credits").is_none());
    }

    #[test]
    fn enterprise_shared_summary_reads_only_shared_quota() {
        let shared = json!({
            "shared_quota": {
                "quota_summary": { "used_value": 30, "limit_value": 200, "remaining_value": 170, "unit": "credits" }
            },
            "organization_pool": {
                "quota_summary": { "used_value": 9000, "limit_value": 99999, "remaining_value": 90999 }
            }
        });
        let snapshot = enterprise_snapshot(&shared, &member(), "credits").unwrap();

        assert_eq!(snapshot.primary.used_percent, 100.0);
        assert_eq!(
            snapshot.primary.resets_at,
            Some(Utc.with_ymd_and_hms(2026, 2, 1, 0, 0, 0).unwrap())
        );
        let secondary = snapshot.secondary.expect("secondary window");
        assert!((secondary.used_percent - 15.0).abs() < 1e-9);
        assert_eq!(
            secondary.reset_description.as_deref(),
            Some("30 / 200 credits")
        );
    }

    #[test]
    fn enterprise_summary_missing_remaining_is_derived() {
        let shared = json!({
            "shared_quota": { "quota_summary": { "used_value": 50, "limit_value": 200 } }
        });
        let snapshot = enterprise_snapshot(&shared, &member(), "credits").unwrap();
        let secondary = snapshot.secondary.expect("secondary window");

        assert_eq!(secondary.used_percent, 25.0);
        assert_eq!(
            secondary.reset_description.as_deref(),
            Some("50 / 200 credits")
        );
    }

    #[test]
    fn enterprise_remaining_above_total_is_ignored() {
        let shared = json!({
            "shared_quota": {
                "quota_summary": { "used_value": 30, "limit_value": 200, "remaining_value": 300 }
            }
        });
        assert!(enterprise_snapshot(&shared, &member(), "credits").is_none());
    }

    #[test]
    fn enterprise_without_shared_summary_is_ignored() {
        let shared = json!({ "organization_pool": { "quota_summary": { "used_value": 1, "limit_value": 2 } } });
        assert!(enterprise_snapshot(&shared, &member(), "credits").is_none());
    }

    #[test]
    fn plan_refresh_prefers_next_refresh_then_end_date() {
        let both = json!({ "next_refresh_date": "2026-03-01T00:00:00Z", "end_date": "2026-04-01T00:00:00Z" });
        assert_eq!(
            plan_refresh(&both),
            Some(Utc.with_ymd_and_hms(2026, 3, 1, 0, 0, 0).unwrap())
        );

        let end_only = json!({ "next_refresh_date": 0, "end_date": "2026-04-01T00:00:00Z" });
        assert_eq!(
            plan_refresh(&end_only),
            Some(Utc.with_ymd_and_hms(2026, 4, 1, 0, 0, 0).unwrap())
        );
    }

    #[test]
    fn parse_date_treats_millis_seconds_and_nonpositive_numbers() {
        assert_eq!(
            parse_date(Some(&json!(1767225600000_u64))),
            Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap())
        );
        assert_eq!(
            parse_date(Some(&json!(1767225600))),
            Some(Utc.with_ymd_and_hms(2026, 1, 1, 0, 0, 0).unwrap())
        );
        assert!(parse_date(Some(&json!(-5))).is_none());
        assert!(parse_date(Some(&json!(0))).is_none());
        assert!(parse_date(None).is_none());
    }
}
