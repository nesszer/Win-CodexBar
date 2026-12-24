//! Ollama API-key model activity (`GET /api/usage`, upstream #5667).
//!
//! Optional display-only detail rows: requests, reported USD cost and token
//! counts per model for the last 24 hours and 30 days, plus a daily request
//! chart for the 30-day report. Activity never affects quota, credits or
//! balance: every transport, status or shape failure yields no rows.

use std::time::Duration;

use chrono::NaiveDate;
use reqwest::Url;
use serde_json::{Map, Value};

use crate::core::ProviderDisplayDetail;

const MODELS_24H_TITLE: &str = "Models (last 24 hours)";
const MODELS_30D_TITLE: &str = "Models (last 30 days)";
const DAILY_REQUESTS_TITLE: &str = "Daily requests (UTC)";
const OTHER_MODELS_LABEL: &str = "Other models";
const DAILY_DETAIL_ID: &str = "ollama-daily-requests";
const ACTIVITY_BUDGET: Duration = Duration::from_secs(1);
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const COMPACT_UNITS: [&str; 5] = ["", "K", "M", "B", "T"];

/// Fetch both model periods concurrently under a one-second budget each.
/// Any failure (timeout, HTTP status, invalid JSON or shape) is ignored.
pub(super) async fn fetch_activity(
    client: &reqwest::Client,
    api_key: &str,
    balance_url: &Url,
) -> Vec<ProviderDisplayDetail> {
    let (recent_url, month_url) = usage_urls(balance_url);
    let recent = fetch_report(client, api_key, recent_url);
    let month = fetch_report(client, api_key, month_url);
    let (recent, month) = tokio::join!(recent, month);
    let mut details = Vec::new();
    if let Some((status, body)) = recent {
        details.extend(parse_report("24h", status, &body));
    }
    if let Some((status, body)) = month {
        details.extend(parse_report("30d", status, &body));
    }
    details
}

fn usage_urls(balance_url: &Url) -> (Url, Url) {
    let usage_url = |range: &str| {
        let mut url = balance_url.clone();
        url.set_path("/api/usage");
        url.set_query(Some(&format!("range={range}&group_by=model")));
        url
    };
    (usage_url("24h"), usage_url("30d"))
}

async fn fetch_report(client: &reqwest::Client, api_key: &str, url: Url) -> Option<(u16, Vec<u8>)> {
    let request = client
        .get(url)
        .bearer_auth(api_key)
        .header("Accept", "application/json")
        .header("User-Agent", "CodexBar/1.0");
    let response = tokio::time::timeout(ACTIVITY_BUDGET, async {
        let response = request.send().await.ok()?;
        let status = response.status().as_u16();
        if status != 200 {
            return Some((status, Vec::new()));
        }
        let bytes = response.bytes().await.ok()?;
        Some((status, bytes.to_vec()))
    })
    .await;
    response.ok().flatten()
}

fn parse_report(range: &str, status: u16, body: &[u8]) -> Vec<ProviderDisplayDetail> {
    if status != 200 {
        return Vec::new();
    }
    let Ok(value) = serde_json::from_slice::<Value>(body) else {
        return Vec::new();
    };
    let Some(report) = value.as_object() else {
        return Vec::new();
    };
    if !optional_field_matches(report, "range", range)
        || !optional_field_matches(report, "scope", "self")
        || !optional_field_matches(report, "group_by", "model")
    {
        return Vec::new();
    }

    let mut details = Vec::new();
    let section_title = if range == "24h" {
        MODELS_24H_TITLE
    } else {
        MODELS_30D_TITLE
    };
    if let Some(totals) = report.get("totals").and_then(Value::as_object) {
        if let Some(groups) = totals.get("groups").and_then(Value::as_array) {
            for (index, group) in groups.iter().take(10).enumerate() {
                let Some(group) = group.as_object() else {
                    continue;
                };
                let Some(model) = group.get("model").and_then(Value::as_str) else {
                    continue;
                };
                if !valid_model_name(model) {
                    continue;
                }
                let id = format!("ollama-activity-{range}-model-{index}");
                if let Some(row) = model_row(&id, model, group, section_title) {
                    details.push(row);
                }
            }
        }
        if let Some(remainder) = totals.get("remainder").and_then(Value::as_object) {
            let id = format!("ollama-activity-{range}-other");
            if let Some(row) = model_row(&id, OTHER_MODELS_LABEL, remainder, section_title) {
                details.push(row);
            }
        }
    }

    if range == "30d"
        && optional_field_matches(report, "granularity", "day")
        && let Some(buckets) = report.get("buckets").and_then(Value::as_array)
    {
        let points = bucket_points(buckets);
        if !points.is_empty()
            && let Some(row) = daily_detail(&points)
        {
            details.push(row);
        }
    }
    details
}

fn optional_field_matches(object: &Map<String, Value>, key: &str, expected: &str) -> bool {
    match object.get(key) {
        None | Some(Value::Null) => true,
        Some(Value::String(value)) => value == expected,
        Some(_) => false,
    }
}

fn valid_model_name(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 120
        && model.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
        })
}

fn model_row(
    id: &str,
    label: &str,
    group: &Map<String, Value>,
    section_title: &str,
) -> Option<ProviderDisplayDetail> {
    let requests = count_value(group.get("request_count"))?;
    if requests == 0 {
        return None;
    }
    let mut value = request_count_text(requests);
    if let Some(cost) = usage_cost(group.get("usage_usd")) {
        value.push_str(" · ");
        value.push_str(&format_usd(cost));
    }
    let row = ProviderDisplayDetail::new(id, label, value)?.with_section_title(section_title)?;
    match token_summary(group) {
        Some(secondary) => row.with_secondary_value(secondary),
        None => Some(row),
    }
}

fn usage_cost(value: Option<&Value>) -> Option<f64> {
    let cost = value?.as_f64()?;
    (cost.is_finite() && cost >= 0.0).then_some(cost)
}

fn count_value(value: Option<&Value>) -> Option<u64> {
    let value = value?;
    if let Some(count) = value.as_u64() {
        return (count <= MAX_SAFE_INTEGER).then_some(count);
    }
    let count = value.as_f64()?;
    if count.is_finite() && count >= 0.0 && count.fract() == 0.0 && count <= MAX_SAFE_INTEGER as f64
    {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "value is checked to be a non-negative integer within the safe range"
        )]
        Some(count as u64)
    } else {
        None
    }
}

fn request_count_text(requests: u64) -> String {
    if requests == 1 {
        "1 request".to_string()
    } else {
        format!("{} requests", compact(requests))
    }
}

fn compact(value: u64) -> String {
    let mut scaled = value as f64;
    let mut scale = 0;
    while scaled >= 999.95 && scale < COMPACT_UNITS.len() - 1 {
        scaled /= 1000.0;
        scale += 1;
    }
    let rounded = (scaled * 10.0).round() / 10.0;
    format!("{rounded}{}", COMPACT_UNITS[scale])
}

fn format_usd(cost: f64) -> String {
    if cost == 0.0 || cost >= 0.01 {
        format!("${}", fixed_half_up(cost, 2))
    } else if cost < 0.000001 {
        "<$0.000001".to_string()
    } else {
        let trimmed = fixed_half_up(cost, 6);
        let trimmed = trimmed.trim_end_matches('0').trim_end_matches('.');
        format!("${trimmed}")
    }
}

/// Round like JavaScript `Number.prototype.toFixed`: ties round up, using
/// enough extra digits to see whether the binary value is actually at a tie.
fn fixed_half_up(value: f64, decimals: usize) -> String {
    let precision = decimals + 20;
    let raw = format!("{value:.precision$}");
    let (integer, fraction) = raw.split_once('.').unwrap_or((&raw, ""));
    let mut digits: Vec<u8> = integer
        .bytes()
        .chain(fraction.bytes().take(decimals))
        .collect();
    let next = fraction.as_bytes().get(decimals).copied().unwrap_or(b'0');
    if next >= b'5' {
        let mut index = digits.len();
        loop {
            if index == 0 {
                digits.insert(0, b'1');
                break;
            }
            index -= 1;
            if digits[index] == b'9' {
                digits[index] = b'0';
            } else {
                digits[index] += 1;
                break;
            }
        }
    }
    if decimals == 0 {
        return String::from_utf8(digits).unwrap_or_default();
    }
    let split = digits.len().saturating_sub(decimals);
    let integer = std::str::from_utf8(&digits[..split]).unwrap_or("0");
    let fraction = std::str::from_utf8(&digits[split..]).unwrap_or("");
    format!("{integer}.{fraction}")
}

fn token_summary(group: &Map<String, Value>) -> Option<String> {
    let mut parts = Vec::new();
    for (key, suffix) in [
        ("input_tokens", "in"),
        ("cached_input_tokens", "cached"),
        ("output_tokens", "out"),
    ] {
        if let Some(count) = count_value(group.get(key)) {
            parts.push(format!("{} {suffix}", compact(count)));
        }
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

fn bucket_points(buckets: &[Value]) -> Vec<(String, u64)> {
    let mut points = Vec::new();
    for bucket in buckets.iter().take(31) {
        let Some(bucket) = bucket.as_object() else {
            continue;
        };
        let Some(from) = bucket.get("from").and_then(Value::as_str) else {
            continue;
        };
        if !valid_bucket_date(from) {
            continue;
        }
        let Some(count) = count_value(bucket.get("request_count")) else {
            continue;
        };
        points.push((from[..10].to_string(), count));
    }
    points
}

fn valid_bucket_date(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 20 || !value.is_ascii() {
        return false;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
        || &bytes[11..19] != b"00:00:00"
    {
        return false;
    }
    let all_digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    if !all_digits(&bytes[0..4]) || !all_digits(&bytes[5..7]) || !all_digits(&bytes[8..10]) {
        return false;
    }
    let Ok(year) = value[0..4].parse::<i32>() else {
        return false;
    };
    let Ok(month) = value[5..7].parse::<u32>() else {
        return false;
    };
    let Ok(day) = value[8..10].parse::<u32>() else {
        return false;
    };
    NaiveDate::from_ymd_opt(year, month, day).is_some()
}

fn daily_detail(points: &[(String, u64)]) -> Option<ProviderDisplayDetail> {
    let total = points
        .iter()
        .fold(0u64, |sum, (_, value)| sum.saturating_add(*value));
    ProviderDisplayDetail::new(
        DAILY_DETAIL_ID,
        DAILY_REQUESTS_TITLE,
        request_count_text(total),
    )?
    .with_section_title(DAILY_REQUESTS_TITLE)?
    .with_chart(points.iter().map(|(label, value)| (label.as_str(), *value)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(range: &str, status: u16, body: &str) -> Vec<ProviderDisplayDetail> {
        parse_report(range, status, body.as_bytes())
    }

    #[test]
    fn twenty_four_hour_model_row_formats_requests_cost_and_tokens() {
        let body = r#"{
            "range":"24h",
            "scope":"self",
            "group_by":"model",
            "totals":{"groups":[{
                "model":"fixture-model",
                "request_count":2,
                "usage_usd":0.125,
                "input_tokens":55137620,
                "cached_input_tokens":52061312,
                "output_tokens":397487
            }]}
        }"#;
        let details = parse("24h", 200, body);
        assert_eq!(details.len(), 1);
        let row = &details[0];
        assert_eq!(row.section_title(), Some("Models (last 24 hours)"));
        assert_eq!(row.title(), "fixture-model");
        assert_eq!(row.value(), "2 requests · $0.13");
        assert_eq!(
            row.secondary_value(),
            Some("55.1M in · 52.1M cached · 397.5K out")
        );
        assert!(row.chart().is_none());
    }

    #[test]
    fn thirty_day_report_keeps_models_before_the_daily_chart() {
        let buckets = (1..=31)
            .map(|day| {
                format!(
                    r#"{{"from":"2026-10-{day:02}T00:00:00Z","request_count":{}}}"#,
                    day % 7
                )
            })
            .collect::<Vec<_>>()
            .join(",");
        let body = format!(
            r#"{{"totals":{{"groups":[{{"model":"fixture-model","request_count":90}}]}},"buckets":[{buckets}]}}"#
        );
        let details = parse("30d", 200, &body);
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].section_title(), Some("Models (last 30 days)"));
        assert_eq!(details[0].title(), "fixture-model");
        assert_eq!(details[0].value(), "90 requests");
        assert_eq!(details[1].section_title(), Some("Daily requests (UTC)"));
        assert_eq!(details[1].title(), "Daily requests (UTC)");
        assert_eq!(details[1].value(), "90 requests");
        let chart = details[1].chart().expect("daily chart");
        assert_eq!(chart.points().len(), 31);
        assert_eq!(chart.points()[0].label(), "2026-10-01");
        assert_eq!(chart.points()[0].value(), 1);
        assert_eq!(chart.points()[30].label(), "2026-10-31");
        assert_eq!(chart.points()[30].value(), 3);
    }

    #[test]
    fn activity_report_rejections_yield_no_rows() {
        let valid = r#"{"totals":{"groups":[{"model":"m","request_count":1}]}}"#;
        assert!(parse("24h", 500, valid).is_empty());
        assert!(parse("24h", 200, "not json").is_empty());
        assert!(parse("24h", 200, "null").is_empty());
        assert!(parse("24h", 200, "[]").is_empty());
        assert!(
            parse(
                "24h",
                200,
                r#"{"range":"30d","totals":{"groups":[{"model":"m","request_count":1}]}}"#
            )
            .is_empty()
        );
        assert!(
            parse(
                "24h",
                200,
                r#"{"scope":"team","totals":{"groups":[{"model":"m","request_count":1}]}}"#
            )
            .is_empty()
        );
        assert!(
            parse(
                "24h",
                200,
                r#"{"group_by":"day","totals":{"groups":[{"model":"m","request_count":1}]}}"#
            )
            .is_empty()
        );
        assert_eq!(parse("24h", 200, valid).len(), 1);
        assert_eq!(
            parse(
                "24h",
                200,
                r#"{"range":null,"scope":null,"group_by":null,"totals":{"groups":[{"model":"m","request_count":1}]}}"#
            )
            .len(),
            1
        );
    }

    #[test]
    fn invalid_granularity_keeps_models_but_drops_the_daily_chart() {
        let body = r#"{
            "granularity":"hour",
            "totals":{"groups":[{"model":"m","request_count":2}]},
            "buckets":[{"from":"2026-10-01T00:00:00Z","request_count":1}]
        }"#;
        let details = parse("30d", 200, body);
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].section_title(), Some("Models (last 30 days)"));
    }

    #[test]
    fn model_validation_caps_groups_and_titles_remainder() {
        let mut groups = vec![
            r#"{"model":"bad model","request_count":2}"#.to_string(),
            r#"{"model":"zero","request_count":0}"#.to_string(),
            r#"{"model":"negative","request_count":-1}"#.to_string(),
            r#"{"model":"fraction","request_count":1.5}"#.to_string(),
            r#"{"model":"string-count","request_count":"2"}"#.to_string(),
            r#"{"model":"no-count"}"#.to_string(),
        ];
        for index in 0..4 {
            groups.push(format!(r#"{{"model":"m{index}","request_count":1}}"#));
        }
        groups.push(r#"{"model":"m4","request_count":1}"#.to_string());
        groups.push(r#"{"model":"eleventh","request_count":9}"#.to_string());
        let body = format!(
            r#"{{"totals":{{"groups":[{}],"remainder":{{"request_count":2,"input_tokens":0}}}}}}"#,
            groups.join(",")
        );
        let details = parse("24h", 200, &body);
        let titles: Vec<&str> = details.iter().map(ProviderDisplayDetail::title).collect();
        assert_eq!(titles, vec!["m0", "m1", "m2", "m3", "Other models"]);
        assert!(
            details
                .iter()
                .all(|row| row.section_title() == Some("Models (last 24 hours)"))
        );
        assert_eq!(details[0].value(), "1 request");
        assert_eq!(details[0].secondary_value(), None);
        assert_eq!(details[4].value(), "2 requests");
        assert_eq!(details[4].secondary_value(), Some("0 in"));
    }

    #[test]
    fn invalid_model_names_and_bucket_dates_are_skipped() {
        let long_name = "a".repeat(121);
        let body = format!(
            r#"{{
                "totals":{{
                    "groups":[
                        {{"model":"{long_name}","request_count":1}},
                        {{"model":"ok/model:v1.2_a-b","request_count":1}}
                    ]
                }},
                "buckets":[
                    {{"from":"2026-02-30T00:00:00Z","request_count":1}},
                    {{"from":"2026-10-01T00:00:01Z","request_count":1}},
                    {{"from":"2026-10-01","request_count":1}},
                    {{"from":"2026-10-01T00:00:00Z","request_count":0}},
                    {{"from":"2026-10-02T00:00:00Z","request_count":"2"}}
                ]
            }}"#
        );
        let details = parse("30d", 200, &body);
        assert_eq!(details.len(), 2);
        assert_eq!(details[0].title(), "ok/model:v1.2_a-b");
        let chart = details[1].chart().expect("daily chart");
        assert_eq!(chart.points().len(), 1);
        assert_eq!(chart.points()[0].label(), "2026-10-01");
        assert_eq!(chart.points()[0].value(), 0);
    }

    #[test]
    fn usd_formatting_matches_upstream_rules() {
        assert_eq!(format_usd(0.0), "$0.00");
        assert_eq!(format_usd(0.125), "$0.13");
        assert_eq!(format_usd(0.01), "$0.01");
        assert_eq!(format_usd(2.675), "$2.67");
        assert_eq!(format_usd(0.009), "$0.009");
        assert_eq!(format_usd(0.000001), "$0.000001");
        assert_eq!(format_usd(0.0000009), "<$0.000001");
    }

    #[test]
    fn compact_uses_upstream_units_and_thresholds() {
        assert_eq!(compact(0), "0");
        assert_eq!(compact(999), "999");
        assert_eq!(compact(999_949), "999.9K");
        assert_eq!(compact(999_950), "1M");
        assert_eq!(compact(397_487), "397.5K");
        assert_eq!(compact(52_061_312), "52.1M");
        assert_eq!(compact(55_137_620), "55.1M");
    }

    #[test]
    fn missing_usage_cost_and_invalid_cost_are_omitted() {
        let body = r#"{"totals":{"groups":[
            {"model":"a","request_count":1,"usage_usd":"0.5"},
            {"model":"b","request_count":1,"usage_usd":-1},
            {"model":"c","request_count":1,"usage_usd":0}
        ]}}"#;
        let details = parse("24h", 200, body);
        assert_eq!(details[0].value(), "1 request");
        assert_eq!(details[1].value(), "1 request");
        assert_eq!(details[2].value(), "1 request · $0.00");
    }
}
