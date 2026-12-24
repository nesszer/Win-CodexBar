use chrono::{DateTime, TimeZone, Utc};

use crate::core::{ProviderError, RateWindow, UsageSnapshot};
use crate::providers::is_signed_out_message;

const LOGIN_KEYS: &[&str] = &[
    "errorCode",
    "Code",
    "code",
    "status",
    "statusCode",
    "errorMsg",
    "errorMessage",
    "Message",
    "message",
    "msg",
    "statusMessage",
    "status_msg",
];

fn embedded_json(text: &str) -> Option<serde_json::Value> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .filter(|nested| nested.is_object() || nested.is_array())
}

/// Ports upstream `OneConsole.requiresLogin` over the expanded console JSON.
fn requires_login(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            let matched = map.iter().any(|(key, nested)| {
                if LOGIN_KEYS.contains(&key.as_str())
                    && let Some(text) = nested.as_str()
                    && embedded_json(text).is_none()
                {
                    is_signed_out_message(text)
                } else {
                    false
                }
            });
            matched || map.values().any(requires_login)
        }
        serde_json::Value::Array(values) => values.iter().any(requires_login),
        serde_json::Value::String(text) => {
            embedded_json(text).is_some_and(|nested| requires_login(&nested))
        }
        _ => false,
    }
}

/// Ports upstream `OneConsole.isLoginHTML`: an HTML page that also carries a
/// sign-in marker is a login redirect, not a gateway error.
pub fn is_login_html(data: &[u8]) -> bool {
    let Ok(text) = std::str::from_utf8(data) else {
        return false;
    };
    let lower = text.to_lowercase();
    if !lower.contains("<html") && !lower.contains("<!doctype html") {
        return false;
    }
    ["sign in", "signin", "login", "log in"]
        .iter()
        .any(|marker| lower.contains(marker))
}

pub fn parse_response(json: &serde_json::Value) -> Result<UsageSnapshot, ProviderError> {
    if requires_login(json) {
        return Err(ProviderError::AuthRequired);
    }
    let top_code = json.get("code").and_then(|v| v.as_str()).unwrap_or("");
    if !top_code.is_empty() && top_code != "200" {
        if top_code == "401" || top_code == "403" {
            return Err(ProviderError::AuthRequired);
        }
        let msg = json
            .get("message")
            .and_then(|v| v.as_str())
            .unwrap_or(top_code);
        return Err(ProviderError::Other(format!("API error: {msg}")));
    }

    if let Some(ret) = json.pointer("/data/DataV2/ret").and_then(|v| v.as_array()) {
        let joined: String = ret
            .iter()
            .filter_map(|v| v.as_str())
            .collect::<Vec<_>>()
            .join(";");
        if joined.contains("No Authority")
            || joined.contains("10032390")
            || joined.contains("NeedLogin")
        {
            return Err(ProviderError::AuthRequired);
        }
    }

    let instances = json
        .pointer("/data/DataV2/data/data/codingPlanInstanceInfos")
        .and_then(|v| v.as_array())
        .ok_or_else(|| {
            ProviderError::Parse("codingPlanInstanceInfos not found in response".into())
        })?;

    let instance = selected_instance(instances, Utc::now())
        .ok_or_else(|| ProviderError::Parse("no Coding Plan instance in response".into()))?;

    let quota = instance
        .get("codingPlanQuotaInfo")
        .ok_or_else(|| ProviderError::Parse("codingPlanQuotaInfo missing".into()))?;

    // The name comes from the selected instance first, then from the enclosing
    // data object. An expired sibling instance never supplies it.
    let plan_name = first_non_blank_string(
        instance,
        &[
            "planName",
            "plan_name",
            "instanceName",
            "instance_name",
            "packageName",
            "package_name",
        ],
    )
    .or_else(|| {
        json.pointer("/data/DataV2/data/data")
            .and_then(|enclosing| {
                first_non_blank_string(
                    enclosing,
                    &["planName", "plan_name", "packageName", "package_name"],
                )
            })
    })
    .unwrap_or_else(|| "Coding Plan".to_string());

    let ms_to_dt = |key: &str| -> Option<DateTime<Utc>> {
        quota
            .get(key)
            .and_then(|v| v.as_i64())
            .and_then(|ms| Utc.timestamp_opt(ms / 1000, 0).single())
    };

    let pct = |used_key: &str, total_key: &str| -> f64 {
        let used = quota.get(used_key).and_then(|v| v.as_f64()).unwrap_or(0.0);
        let total = quota.get(total_key).and_then(|v| v.as_f64()).unwrap_or(1.0);
        if total > 0.0 {
            (used / total * 100.0).clamp(0.0, 100.0)
        } else {
            0.0
        }
    };

    let detail = |used_key: &str, total_key: &str| -> Option<String> {
        let used = quota.get(used_key).and_then(|v| v.as_f64())?;
        let total = quota.get(total_key).and_then(|v| v.as_f64())?;
        // Token counts are whole numbers; the fractional part is rounding
        // noise from JSON float parsing.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "token counts are whole numbers; fractional part is rounding noise"
        )]
        let used_tokens = used as i64;
        #[expect(
            clippy::cast_possible_truncation,
            reason = "token counts are whole numbers; fractional part is rounding noise"
        )]
        let total_tokens = total as i64;
        Some(format!(
            "{} / {} tokens",
            fmt_tokens(used_tokens),
            fmt_tokens(total_tokens)
        ))
    };

    let five_hour = RateWindow::with_details(
        pct("per5HourUsedQuota", "per5HourTotalQuota"),
        Some(300),
        ms_to_dt("per5HourQuotaNextRefreshTime"),
        detail("per5HourUsedQuota", "per5HourTotalQuota"),
    )
    .with_description_as_detail();
    let weekly = RateWindow::with_details(
        pct("perWeekUsedQuota", "perWeekTotalQuota"),
        Some(7 * 24 * 60),
        ms_to_dt("perWeekQuotaNextRefreshTime"),
        detail("perWeekUsedQuota", "perWeekTotalQuota"),
    )
    .with_description_as_detail();
    let monthly_reset = ms_to_dt("perBillMonthQuotaNextRefreshTime");
    let monthly = RateWindow::with_details(
        pct("perBillMonthUsedQuota", "perBillMonthTotalQuota"),
        RateWindow::monthly_window_minutes(monthly_reset).or(Some(30 * 24 * 60)),
        monthly_reset,
        detail("perBillMonthUsedQuota", "perBillMonthTotalQuota"),
    )
    .with_description_as_detail();

    Ok(UsageSnapshot::new(five_hour)
        .with_secondary(weekly)
        .with_tertiary(monthly)
        .with_login_method(plan_name))
}

fn first_non_blank_string(object: &serde_json::Value, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| {
        object
            .get(*key)
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    })
}

/// Ports upstream `selectedInstance`: the first instance with the highest
/// active signal score. A later instance replaces the choice only when its
/// score is strictly greater, so an expired sibling never wins over a
/// non-expired one, and ties keep the earlier instance. Unlike upstream, the
/// first instance starts from its own score, so an expired first plan also
/// loses to a later one whose state is unknown.
fn selected_instance(
    instances: &[serde_json::Value],
    now: DateTime<Utc>,
) -> Option<&serde_json::Value> {
    let mut best = instances.first()?;
    let mut best_score = active_signal_score(best, now);
    for instance in &instances[1..] {
        let score = active_signal_score(instance, now);
        if score > best_score {
            best = instance;
            best_score = score;
        }
    }
    Some(best)
}

/// Ports upstream `activeSignalScore`: ranks one instance for selection.
/// 3 = active, 1 = not yet past its end time, 0 = unknown, -1 = expired or inactive.
fn active_signal_score(instance: &serde_json::Value, now: DateTime<Utc>) -> i32 {
    if let Some(status) = first_non_blank_string(instance, &["status", "instanceStatus"]) {
        match status.to_uppercase().as_str() {
            "VALID" | "ACTIVE" => return 3,
            "EXPIRED" | "INVALID" | "INACTIVE" | "DISABLED" | "TERMINATED" | "STOPPED" => {
                return -1;
            }
            _ => {}
        }
    }
    if let Some(is_active) = first_bool(instance, &["isActive", "active"]) {
        return if is_active { 3 } else { -1 };
    }
    let expiry = ["endTime", "periodEndTime", "expireTime", "expirationTime"]
        .iter()
        .find_map(|key| instance.get(*key).and_then(parse_instance_date));
    match expiry {
        Some(end) if end > now => 1,
        Some(_) => -1,
        None => 0,
    }
}

/// First key whose value parses as a bool (upstream `OneConsoleJSON.firstValue` with `parseBool`).
fn first_bool(object: &serde_json::Value, keys: &[&str]) -> Option<bool> {
    keys.iter().find_map(|key| parse_bool(object.get(*key)?))
}

/// Ports upstream `parseBool`: JSON bools, numbers (nonzero is true), and
/// true/false words. Anything else is missing.
fn parse_bool(value: &serde_json::Value) -> Option<bool> {
    if let Some(flag) = value.as_bool() {
        return Some(flag);
    }
    if let Some(number) = value.as_f64() {
        return Some(number != 0.0);
    }
    match value.as_str()?.trim().to_lowercase().as_str() {
        "true" | "1" | "yes" | "active" | "valid" => Some(true),
        "false" | "0" | "no" | "inactive" | "invalid" | "expired" => Some(false),
        _ => None,
    }
}

/// Ports upstream `OneConsoleJSON.number`: JSON numbers and numeric strings.
/// Non-finite values are treated as missing.
fn instance_number(value: &serde_json::Value) -> Option<f64> {
    let number = match value {
        serde_json::Value::Number(n) => n.as_f64()?,
        serde_json::Value::String(s) => s.trim().parse::<f64>().ok()?,
        _ => return None,
    };
    number.is_finite().then_some(number)
}

/// Ports upstream `OneConsoleJSON.date`: positive epoch seconds or milliseconds
/// (milliseconds when >= 1e12), an ISO 8601 string, or a local
/// `yyyy-MM-dd`, `yyyy-MM-dd HH:mm` or `yyyy-MM-dd HH:mm:ss` string.
fn parse_instance_date(value: &serde_json::Value) -> Option<DateTime<Utc>> {
    if let Some(number) = instance_number(value).filter(|n| *n > 0.0) {
        let millis = if number >= 1_000_000_000_000.0 {
            number
        } else {
            number * 1000.0
        };
        return epoch_millis_to_utc(millis);
    }
    let text = value.as_str()?.trim();
    if let Ok(parsed) = DateTime::parse_from_rfc3339(text) {
        return Some(parsed.with_timezone(&Utc));
    }
    let naive = chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S")
        .or_else(|_| chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M"))
        .or_else(|_| {
            chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d")
                .map(|d| d.and_hms_opt(0, 0, 0).unwrap_or_default())
        })
        .ok()?;
    chrono::Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|local| local.with_timezone(&Utc))
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "millis are range-checked to below 1e15 before the cast to i64"
)]
fn epoch_millis_to_utc(millis: f64) -> Option<DateTime<Utc>> {
    if !(millis > 0.0 && millis < 1e15) {
        return None;
    }
    DateTime::from_timestamp_millis(millis.round() as i64)
}

fn fmt_tokens(n: i64) -> String {
    let negative = n < 0;
    let magnitude = (n as i128).unsigned_abs();
    let digits = magnitude.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 1);
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let mut result: String = out.chars().rev().collect();
    if negative {
        result.insert(0, '-');
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_response() -> serde_json::Value {
        serde_json::json!({
            "code": "200",
            "data": {
                "DataV2": {
                    "data": {
                        "data": {
                            "codingPlanInstanceInfos": [{
                                "instanceName": "Coding Plan Pro",
                                "status": "VALID",
                                "codingPlanQuotaInfo": {
                                    "per5HourUsedQuota": 0,
                                    "per5HourTotalQuota": 6000,
                                    "per5HourQuotaNextRefreshTime": 1780731422000_i64,
                                    "perWeekUsedQuota": 2019,
                                    "perWeekTotalQuota": 45000,
                                    "perWeekQuotaNextRefreshTime": 1780848000000_i64,
                                    "perBillMonthUsedQuota": 25,
                                    "perBillMonthTotalQuota": 90000,
                                    "perBillMonthQuotaNextRefreshTime": 1783267200000_i64
                                }
                            }]
                        }
                    }
                }
            }
        })
    }

    #[test]
    fn parses_real_response_shape() {
        let usage = parse_response(&sample_response()).unwrap();

        assert!((usage.primary.used_percent - 0.0).abs() < 0.01);
        assert_eq!(usage.primary.window_minutes, Some(300));
        assert!(usage.primary.resets_at.is_some());

        let weekly = usage.secondary.unwrap();
        assert!((weekly.used_percent - 4.487).abs() < 0.01);

        let monthly = usage.tertiary.unwrap();
        assert!((monthly.used_percent - 0.028).abs() < 0.01);
        // perBillMonthQuotaNextRefreshTime 1783267200000 = 2026-07-05 → 30-day cycle.
        assert_eq!(monthly.window_minutes, Some(30 * 24 * 60));

        assert_eq!(usage.login_method.as_deref(), Some("Coding Plan Pro"));
    }

    #[test]
    fn token_totals_are_details_and_keep_reset_info() {
        let usage = parse_response(&sample_response()).unwrap();
        let weekly = usage.secondary.as_ref().unwrap();
        let monthly = usage.tertiary.as_ref().unwrap();
        for window in [&usage.primary, weekly, monthly] {
            assert!(window.description_is_detail);
            assert!(
                window
                    .reset_description
                    .as_deref()
                    .is_some_and(|d| d.contains(" tokens"))
            );
            assert!(window.resets_at.is_some());
        }

        let mut no_reset = sample_response();
        let quota = no_reset
            .pointer_mut("/data/DataV2/data/data/codingPlanInstanceInfos/0/codingPlanQuotaInfo")
            .unwrap();
        quota
            .as_object_mut()
            .unwrap()
            .remove("perBillMonthQuotaNextRefreshTime");
        let usage = parse_response(&no_reset).unwrap();
        let monthly = usage.tertiary.unwrap();
        assert_eq!(monthly.resets_at, None);
        assert!(monthly.description_is_detail);
        assert!(
            monthly
                .reset_description
                .as_deref()
                .is_some_and(|d| d.contains(" tokens"))
        );
    }

    #[test]
    fn picks_valid_instance_over_first() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "instanceName": "Expired",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 100, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "instanceName": "Coding Plan Pro",
                        "status": "VALID",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 0, "per5HourTotalQuota": 6000,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        let usage = parse_response(&json).unwrap();
        assert_eq!(usage.login_method.as_deref(), Some("Coding Plan Pro"));
        assert!(usage.primary.used_percent < 1.0);
    }

    fn plan_name_for(json: &serde_json::Value) -> Option<String> {
        let usage = parse_response(json).unwrap();
        usage.login_method
    }

    #[test]
    fn active_instance_name_wins_over_expired_sibling() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "instanceName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 100, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "instanceName": "Coding Plan Pro",
                        "status": "VALID",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 0, "per5HourTotalQuota": 6000,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        assert_eq!(plan_name_for(&json).as_deref(), Some("Coding Plan Pro"));
    }

    #[test]
    fn active_status_instance_wins_over_expired_sibling() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "planName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 90, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "planName": "Coding Plan Pro",
                        "status": "ACTIVE",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 10, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        let usage = parse_response(&json).unwrap();
        assert_eq!(usage.login_method.as_deref(), Some("Coding Plan Pro"));
        assert!((usage.primary.used_percent - 10.0).abs() < 0.01);
    }

    #[test]
    fn is_active_flag_instance_wins_over_expired_sibling() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "planName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 90, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "planName": "Coding Plan Pro",
                        "isActive": true,
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 10, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        let usage = parse_response(&json).unwrap();
        assert_eq!(usage.login_method.as_deref(), Some("Coding Plan Pro"));
        assert!((usage.primary.used_percent - 10.0).abs() < 0.01);
    }

    #[test]
    fn future_end_time_instance_wins_over_expired_sibling() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "planName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 90, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "planName": "Coding Plan Pro",
                        "endTime": "2999-04-01 17:00",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 10, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        let usage = parse_response(&json).unwrap();
        assert_eq!(usage.login_method.as_deref(), Some("Coding Plan Pro"));
        assert!((usage.primary.used_percent - 10.0).abs() < 0.01);
    }

    #[test]
    fn unknown_instance_wins_over_expired_first_plan() {
        let now = Utc::now();
        let unknown = serde_json::json!({ "planName": "Later", "status": "PENDING" });
        for expired in [
            serde_json::json!({ "planName": "First", "status": "EXPIRED" }),
            serde_json::json!({ "planName": "First", "endTime": "2020-04-01 17:00" }),
        ] {
            let instances = [expired, unknown.clone()];
            let chosen = selected_instance(&instances, now).expect("an instance");
            assert_eq!(chosen["planName"], "Later");
        }
        let ties = [unknown.clone(), unknown];
        assert!(std::ptr::eq(
            selected_instance(&ties, now).expect("an instance"),
            &ties[0]
        ));
        assert!(selected_instance(&[], now).is_none());
    }

    #[test]
    fn first_instance_kept_when_all_instances_expired() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "planName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 90, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "planName": "Coding Plan Pro",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 10, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        let usage = parse_response(&json).unwrap();
        assert_eq!(usage.login_method.as_deref(), Some("Coding Plan Lite"));
        assert!((usage.primary.used_percent - 90.0).abs() < 0.01);
    }

    #[test]
    fn active_instance_plan_name_used_when_no_instance_name() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "codingPlanInstanceInfos": [
                    {
                        "instanceName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 100, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "planName": "Coding Plan Pro",
                        "status": "VALID",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 0, "per5HourTotalQuota": 6000,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        assert_eq!(plan_name_for(&json).as_deref(), Some("Coding Plan Pro"));
    }

    #[test]
    fn unnamed_active_instance_uses_enclosing_plan_name_not_expired_sibling() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "planName": "Model Studio Coding Plan",
                "codingPlanInstanceInfos": [
                    {
                        "instanceName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 100, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "status": "VALID",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 0, "per5HourTotalQuota": 6000,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        assert_eq!(
            plan_name_for(&json).as_deref(),
            Some("Model Studio Coding Plan")
        );
    }

    #[test]
    fn unnamed_active_instance_with_blank_enclosing_name_falls_back_to_default() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "data": { "data": {
                "planName": "",
                "codingPlanInstanceInfos": [
                    {
                        "instanceName": "Coding Plan Lite",
                        "status": "EXPIRED",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 100, "per5HourTotalQuota": 100,
                            "perWeekUsedQuota": 100, "perWeekTotalQuota": 100,
                            "perBillMonthUsedQuota": 100, "perBillMonthTotalQuota": 100
                        }
                    },
                    {
                        "status": "VALID",
                        "codingPlanQuotaInfo": {
                            "per5HourUsedQuota": 0, "per5HourTotalQuota": 6000,
                            "perWeekUsedQuota": 10, "perWeekTotalQuota": 45000,
                            "perBillMonthUsedQuota": 25, "perBillMonthTotalQuota": 90000
                        }
                    }
                ]
            }}}}
        });
        assert_eq!(plan_name_for(&json).as_deref(), Some("Coding Plan"));
    }

    #[test]
    fn expired_session_bodies_map_to_auth_required() {
        for body in [
            r#"{"code":"ConsoleNeedLogin","successResponse":false}"#,
            r#"{"code":"PostonlyOrTokenError","successResponse":false}"#,
            r#"{"errorMsg":"Your request has expired. Please refresh page."}"#,
            r#"{"statusCode":500,"data":{"success":false,"errorCode":"BailianGateway.Login.NotLogined"}}"#,
        ] {
            let json: serde_json::Value = serde_json::from_str(body).unwrap();
            assert!(
                matches!(parse_response(&json), Err(ProviderError::AuthRequired)),
                "expected AuthRequired for {body}"
            );
        }
    }

    #[test]
    fn unrelated_login_text_in_error_message_is_not_auth_required() {
        let json = serde_json::json!({
            "code": "500",
            "message": "internal error",
            "errorMessage": "login backend unavailable"
        });
        assert!(matches!(
            parse_response(&json),
            Err(ProviderError::Other(_))
        ));
    }

    #[test]
    fn every_message_key_tells_a_sign_out_from_a_login_outage() {
        for key in ["message", "errorMessage"] {
            let outage = serde_json::json!({ "code": "500", key: "login backend unavailable" });
            assert!(
                matches!(parse_response(&outage), Err(ProviderError::Other(_))),
                "{key}"
            );
            for text in ["login expired", "Please log in", "NeedLogin"] {
                let body = serde_json::json!({ "code": "500", key: text });
                assert!(
                    matches!(parse_response(&body), Err(ProviderError::AuthRequired)),
                    "{key}: {text}"
                );
            }
        }
    }

    #[test]
    fn nested_json_string_payloads_are_checked_for_login() {
        let json = serde_json::json!({
            "code": "200",
            "data": "{\"errorCode\":\"BailianGateway.Login.NotLogined\"}"
        });
        assert!(matches!(
            parse_response(&json),
            Err(ProviderError::AuthRequired)
        ));
    }

    #[test]
    fn login_html_detection_requires_html_and_login_marker() {
        assert!(!is_login_html(b"<html>Bad gateway</html>"));
        assert!(is_login_html(
            b"<!DOCTYPE html><html><title>Alibaba Cloud Sign In</title></html>"
        ));
    }

    #[test]
    fn no_authority_response_maps_to_auth_required() {
        let json = serde_json::json!({
            "code": "200",
            "data": { "DataV2": { "ret": ["10032390::No Authority"], "data": {} } }
        });
        assert!(matches!(
            parse_response(&json),
            Err(ProviderError::AuthRequired)
        ));
    }

    #[test]
    fn fmt_tokens_formats_correctly() {
        assert_eq!(fmt_tokens(6000), "6,000");
        assert_eq!(fmt_tokens(90000), "90,000");
        assert_eq!(fmt_tokens(25), "25");
        assert_eq!(fmt_tokens(1000000), "1,000,000");
    }

    #[test]
    fn fmt_tokens_handles_negative_values() {
        assert_eq!(fmt_tokens(-100), "-100");
        assert_eq!(fmt_tokens(-1000), "-1,000");
        assert_eq!(fmt_tokens(-1000000), "-1,000,000");
        assert_eq!(fmt_tokens(-1), "-1");
        assert_eq!(fmt_tokens(0), "0");
        assert_eq!(fmt_tokens(i64::MIN), "-9,223,372,036,854,775,808");
    }
}
