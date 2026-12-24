//! MiniMax coding-plan parser — upstream-parity port of the cookie/web fetch.
//!
//! Parses the coding-plan page JSON and remains API response into a snapshot
//! that maps onto the shared `UsageSnapshot`/`RateWindow` model. HTML scrape
//! lives in `coding_plan_html`. See issue #246; upstream reference is
//! `steipete/CodexBar`' `MiniMaxUsageFetcher.swift`.

use chrono::{DateTime, Duration, FixedOffset, TimeZone, Utc};
use regex_lite::Regex;
use serde_json::Value;

use crate::core::ProviderError;

use super::{scalar_string, value_i64};
use crate::providers::json;

/// Parsed result of a coding-plan fetch (page JSON, remains API, or HTML scrape).
#[derive(Debug, Clone)]
pub(super) enum MiniMaxCodingPlanSnapshot {
    /// Multi-service shape: `data.services[]`.
    Services(Vec<ServiceRow>),
    /// Single-service shape: `model_remains[]` entries.
    Remains {
        plan_name: Option<String>,
        rows: Vec<RemainsRow>,
    },
    /// Visible-text HTML scrape fallback.
    Html {
        plan_name: Option<String>,
        available_prompts: Option<i64>,
        window_minutes: Option<u32>,
        used_percent: Option<f64>,
        resets_at: Option<DateTime<Utc>>,
    },
}

/// A row in the multi-service `data.services[]` shape.
#[derive(Debug, Clone)]
pub(super) struct ServiceRow {
    pub service_type: String,
    pub window_type: String,
    pub time_range: String,
    pub percent: f64,
    pub resets_at: Option<DateTime<Utc>>,
    pub reset_description: Option<String>,
}

/// A row in the single-service `model_remains[]` shape.
#[derive(Debug, Clone)]
pub(super) struct RemainsRow {
    pub service_type: String,
    pub model_name: String,
    pub window_type: String,
    pub percent: f64,
    pub window_minutes: Option<u32>,
    pub resets_at: Option<DateTime<Utc>>,
    pub reset_description: Option<String>,
    pub is_unlimited: bool,
    pub is_weekly: bool,
}

// ponytail: skipped from upstream — optional `Authorization: Bearer` on cookie
// requests (our cookie import has no token concept), `GroupId` remains query
// param (no group id in cookie mode), `pointsBalance`, `formatMiniMaxDateTimeRange`
// for non-weekly rows, IANA timezone names, host/env URL overrides
// (`MiniMaxSettingsReader`).

/// MiniMax console times are China Standard Time.
const CN_TZ: FixedOffset = FixedOffset::east_opt(8 * 3600).unwrap();

/// Look up a value trying snake_case then camelCase (upstream normalizes the
/// camelCase aliases onto the snake_case keys).
fn get_field<'a>(obj: &'a Value, snake: &str, camel: &str) -> Option<&'a Value> {
    obj.get(snake).or_else(|| obj.get(camel))
}

/// Snake/camel key pairs for one quota lane of a `model_remains[]` entry.
struct LaneKeys {
    total: [&'static str; 2],
    usage: [&'static str; 2],
    remaining_percent: [&'static str; 2],
    /// The current China console's used and total percentages (upstream #4832).
    used_percent: [&'static str; 2],
    total_percent: [&'static str; 2],
    status: [&'static str; 2],
    start: [&'static str; 2],
    end: [&'static str; 2],
    remains: [&'static str; 2],
}

const INTERVAL_LANE: LaneKeys = LaneKeys {
    total: ["current_interval_total_count", "currentIntervalTotalCount"],
    usage: ["current_interval_usage_count", "currentIntervalUsageCount"],
    remaining_percent: [
        "current_interval_remaining_percent",
        "currentIntervalRemainingPercent",
    ],
    used_percent: [
        "current_interval_used_percent",
        "currentIntervalUsedPercent",
    ],
    total_percent: [
        "current_interval_total_percent",
        "currentIntervalTotalPercent",
    ],
    status: ["current_interval_status", "currentIntervalStatus"],
    start: ["start_time", "startTime"],
    end: ["end_time", "endTime"],
    remains: ["remains_time", "remainsTime"],
};

const WEEKLY_LANE: LaneKeys = LaneKeys {
    total: ["current_weekly_total_count", "currentWeeklyTotalCount"],
    usage: ["current_weekly_usage_count", "currentWeeklyUsageCount"],
    remaining_percent: [
        "current_weekly_remaining_percent",
        "currentWeeklyRemainingPercent",
    ],
    used_percent: ["current_weekly_used_percent", "currentWeeklyUsedPercent"],
    total_percent: ["current_weekly_total_percent", "currentWeeklyTotalPercent"],
    status: ["current_weekly_status", "currentWeeklyStatus"],
    start: ["weekly_start_time", "weeklyStartTime"],
    end: ["weekly_end_time", "weeklyEndTime"],
    remains: ["weekly_remains_time", "weeklyRemainsTime"],
};

/// Raw lane fields. MiniMax's `usage_count` is the remaining count.
#[derive(Clone, Copy)]
struct LaneFields {
    total: Option<i64>,
    remaining: Option<i64>,
    remaining_percent: Option<f64>,
    /// The lane uses the current console's used/total percent schema.
    web_percent: bool,
    status: Option<i64>,
    start: Option<i64>,
    end: Option<i64>,
    remains: Option<i64>,
}

impl LaneKeys {
    fn read(&self, entry: &Value) -> LaneFields {
        let field = |[snake, camel]: [&str; 2]| get_field(entry, snake, camel);
        let used_percent = percent_value(field(self.used_percent));
        LaneFields {
            total: value_i64(field(self.total)),
            remaining: value_i64(field(self.usage)),
            remaining_percent: json::lenient_f64(field(self.remaining_percent)).or_else(|| {
                remaining_from_used_percent(used_percent, percent_value(field(self.total_percent)))
            }),
            web_percent: used_percent.is_some(),
            status: value_i64(field(self.status)),
            start: value_i64(field(self.start)),
            end: value_i64(field(self.end)),
            remains: value_i64(field(self.remains)),
        }
    }
}

/// Upstream `percentValue`: a finite number, or a string such as `"8%"`.
fn percent_value(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    json::lenient_f64(Some(value))
        .or_else(|| {
            value
                .as_str()?
                .trim()
                .strip_suffix('%')?
                .trim()
                .parse()
                .ok()
        })
        .filter(|percent| percent.is_finite())
}

/// Upstream `remainingPercent(used:total:)`: used over a total that defaults
/// to 100% (also for 0%) and may exceed it when boosted.
fn remaining_from_used_percent(used: Option<f64>, total: Option<f64>) -> Option<f64> {
    let used = used.filter(|used| *used >= 0.0)?;
    let total = total.unwrap_or(100.0);
    if total < 0.0 {
        return None;
    }
    let total = if total == 0.0 { 100.0 } else { total };
    Some((100.0 - used / total * 100.0).clamp(0.0, 100.0))
}

/// The next `time` today in `tz`, or a day from now once it has passed.
pub(super) fn next_time_today(
    time: chrono::NaiveTime,
    tz: FixedOffset,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let dt = now
        .date_naive()
        .and_time(time)
        .and_local_timezone(tz)
        .single()?;
    let candidate = dt.with_timezone(&Utc);
    Some(if candidate < now {
        now + Duration::days(1)
    } else {
        candidate
    })
}

/// Decode an epoch integer that may be in milliseconds, seconds, or unparseable.
fn date_from_epoch(value: Option<i64>) -> Option<DateTime<Utc>> {
    let raw = value?;
    if raw > 1_000_000_000_000 {
        Utc.timestamp_opt(raw / 1000, 0).single()
    } else if raw > 1_000_000_000 {
        Utc.timestamp_opt(raw, 0).single()
    } else {
        None
    }
}

/// `usedPercent(remainingPercent:)` — `min(100, max(0, 100 - remainingPercent))`.
fn used_percent_from_remaining(remaining_percent: f64) -> f64 {
    100.0 - remaining_percent.clamp(0.0, 100.0)
}

/// `usedPercent(total:remaining:)` — `max(0, total-remaining)/total*100` clamped.
fn used_percent_from_counts(total: i64, remaining: i64) -> Option<f64> {
    if total <= 0 {
        return None;
    }
    // Raw API counts: a malformed `remaining` must not overflow (#1287).
    let used = total.saturating_sub(remaining).max(0);
    Some((used as f64 / total as f64 * 100.0).clamp(0.0, 100.0))
}

/// `windowMinutes(start:end:)`.
fn window_minutes(start: Option<DateTime<Utc>>, end: Option<DateTime<Utc>>) -> Option<u32> {
    let (start, end) = (start?, end?);
    let minutes = (end - start).num_minutes();
    if minutes > 0 {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "guarded by `minutes > 0`; a window longer than ~8 million years is impossible"
        )]
        Some(minutes as u32)
    } else {
        None
    }
}

/// Upstream `MiniMaxUsageSnapshot.windowMinutes(for:)`: the length a service
/// row's window type names ("Today", "Weekly", "5 hours", "30 minutes",
/// "2 days"). Other labels ("Custom", "Unknown") have no length.
pub(super) fn window_minutes_for_window_type(window_type: &str) -> Option<u32> {
    let window_type = window_type.trim().to_lowercase();
    match window_type.as_str() {
        "today" => return Some(24 * 60),
        "weekly" => return Some(7 * 24 * 60),
        _ => {}
    }
    let mut parts = window_type.split_whitespace();
    let value = parts.next()?.parse::<u32>().ok()?;
    let per_unit = match parts.next()? {
        "hour" | "hours" | "h" | "hr" | "hrs" => 60,
        "minute" | "minutes" | "min" | "mins" | "m" => 1,
        "day" | "days" | "d" => 24 * 60,
        _ => return None,
    };
    value.checked_mul(per_unit)
}

/// `resetsAt(end:remains:now:)`.
fn resets_at(
    end: Option<DateTime<Utc>>,
    remains: Option<i64>,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    if let Some(end) = end
        && end > now
    {
        return Some(end);
    }
    let remains = remains?;
    if remains <= 0 {
        return None;
    }
    let seconds = if remains > 1_000_000 {
        remains as f64 / 1000.0
    } else {
        remains as f64
    };
    // Display/rounding conversion of an epoch value; sub-second precision is
    // intentionally dropped. An offset that cannot be represented as a
    // timestamp (oversized `remains`) yields no reset line and keeps the usage
    // percentage (upstream #3758/#3764: safely handle unrepresentable
    // timestamps).
    #[allow(
        clippy::cast_possible_truncation,
        reason = "epoch seconds truncated to whole seconds by design"
    )]
    let total_seconds = Duration::try_seconds(seconds as i64)?;
    now.checked_add_signed(total_seconds)
        .filter(|reset| *reset > now)
}

/// Upstream `mapModelNameToServiceType`.
fn map_model_name_to_service_type(model_name: &str) -> String {
    let lower = model_name.trim().to_lowercase();
    if lower == "general" || lower == "video" {
        return lower;
    }
    if is_text_generation_model_name(model_name) {
        return "Text Generation".to_string();
    }
    if lower.contains("speech") {
        return "Text to Speech".to_string();
    }
    if lower.contains("hailuo") && lower.contains("fast") {
        return "Image to Video".to_string();
    }
    if lower.contains("hailuo") {
        return "Text to Video".to_string();
    }
    if lower.starts_with("image-") {
        return "Image Generation".to_string();
    }
    if lower.contains("music") {
        return "Music Generation".to_string();
    }
    model_name.to_string()
}

/// Upstream `isTextGenerationModelName`.
fn is_text_generation_model_name(model_name: &str) -> bool {
    let lower = model_name.to_lowercase();
    lower == "general" || lower.contains("minimax-m") || lower.starts_with("m2.")
}

/// Upstream `shouldRenderWeeklyWindow` — weekly rows only for text-generation models.
fn should_render_weekly_window(model_name: &str) -> bool {
    is_text_generation_model_name(model_name)
}

/// Upstream `isUnavailableQuotaPlaceholder` (with the unlimited-weekly exception).
fn is_unavailable_quota_placeholder(
    service_type: &str,
    window_type_override: Option<&str>,
    lane: &LaneFields,
) -> bool {
    let LaneFields {
        status,
        total,
        remaining,
        remaining_percent,
        ..
    } = *lane;
    // Unlimited windows (the console's web-percent schema, or an unlimited
    // weekly) are not placeholders, with or without timestamps.
    if is_unlimited_quota_window(service_type, window_type_override.unwrap_or_default(), lane) {
        return false;
    }
    status == Some(3)
        && total.unwrap_or(0) == 0
        && remaining.unwrap_or(0) == 0
        && remaining_percent.map(|p| p >= 100.0).unwrap_or(false)
}

/// Upstream `isUnlimitedQuotaWindow`: status 3 on a text-generation lane is
/// unlimited in any window of the current console's percent schema, else
/// only on a full weekly window.
fn is_unlimited_quota_window(service_type: &str, window_type: &str, lane: &LaneFields) -> bool {
    let normalized_service = service_type.trim().to_lowercase();
    let normalized_window = window_type.trim().to_lowercase();
    lane.status == Some(3)
        && matches!(normalized_service.as_str(), "text generation" | "general")
        && (lane.web_percent
            || (normalized_window == "weekly"
                && lane.remaining_percent.map(|p| p >= 100.0).unwrap_or(false)))
}

/// Window type from duration start→end (upstream `parseWindowInfo`).
fn window_type_from_duration(start: Option<DateTime<Utc>>, end: Option<DateTime<Utc>>) -> String {
    let (Some(start), Some(end)) = (start, end) else {
        return "Unknown".to_string();
    };
    let duration_hours = (end - start).num_seconds() as f64 / 3600.0;
    if (23.0..=25.0).contains(&duration_hours) {
        "Today".to_string()
    } else if (4.0..=6.0).contains(&duration_hours) {
        "5 hours".to_string()
    } else if (1.0..23.0).contains(&duration_hours) {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "label only; duration already filtered into the 1..23 hours bucket"
        )]
        let label = format!("{} hours", duration_hours as i64);
        label
    } else {
        "Custom".to_string()
    }
}

/// `timeRange` formatted with UTC+8 offset.
fn time_range_string(start: Option<DateTime<Utc>>, end: Option<DateTime<Utc>>) -> String {
    let (Some(start), Some(end)) = (start, end) else {
        return "N/A".to_string();
    };
    let tz = CN_TZ;
    format!(
        "{}-{}(UTC+8)",
        start.with_timezone(&tz).format("%H:%M"),
        end.with_timezone(&tz).format("%H:%M")
    )
}

/// Weekly `timeRange` in `MM/dd HH:mm - MM/dd HH:mm(UTC+8)` format.
fn weekly_time_range_string(
    start: Option<DateTime<Utc>>,
    end: Option<DateTime<Utc>>,
) -> Option<String> {
    let start = start?;
    let end = end?;
    let tz = CN_TZ;
    Some(format!(
        "{} - {}(UTC+8)",
        start.with_timezone(&tz).format("%m/%d %H:%M"),
        end.with_timezone(&tz).format("%m/%d %H:%M")
    ))
}

/// Upstream `resetDescription(for:timeRange:now:resetsAt:)`.
fn reset_description(
    window_type: &str,
    time_range: &str,
    now: DateTime<Utc>,
    resets_at: Option<DateTime<Utc>>,
) -> String {
    if let Some(resets) = resets_at
        && resets > now
    {
        let interval = (resets - now).num_seconds();
        if interval < 60 {
            return format!("Resets in {interval} seconds");
        }
        let (unit_seconds, unit) = [(86_400, "day"), (3_600, "hour")]
            .into_iter()
            .find(|(unit_seconds, _)| interval >= *unit_seconds)
            .unwrap_or((60, "minute"));
        let count = interval / unit_seconds;
        let plural = if count == 1 { "" } else { "s" };
        return format!("Resets in {count} {unit}{plural}");
    }
    format!("{window_type}: {time_range}")
}

/// Build a `RemainsRow` from the raw interval/weekly fields (upstream
/// `makeServiceUsage`). Returns `None` when the row is a placeholder that
/// should be skipped.
fn make_remains_row(
    service_type: &str,
    window_type_override: Option<&str>,
    lane: &LaneFields,
    now: DateTime<Utc>,
    is_weekly: bool,
) -> Option<RemainsRow> {
    let LaneFields {
        total,
        remaining,
        remaining_percent,
        start,
        end,
        remains: remains_time,
        ..
    } = *lane;
    // The current console's five-hour lane carries no start time.
    let window_type_override =
        window_type_override.or_else(|| (lane.web_percent && start.is_none()).then_some("5 hours"));
    if is_unavailable_quota_placeholder(service_type, window_type_override, lane) {
        return None;
    }

    let start_dt = date_from_epoch(start);
    let end_dt = date_from_epoch(end);

    let mut window_type = window_type_from_duration(start_dt, end_dt);
    if let Some(override_wt) = window_type_override {
        window_type = override_wt.to_string();
    }
    let mut time_range = time_range_string(start_dt, end_dt);
    if window_type.eq_ignore_ascii_case("weekly")
        && let Some(weekly_range) = weekly_time_range_string(start_dt, end_dt)
    {
        time_range = weekly_range;
    }

    let is_unlimited = is_unlimited_quota_window(service_type, &window_type, lane);
    let resets = if is_unlimited {
        None
    } else {
        resets_at(end_dt, remains_time, now)
    };
    let desc = if is_unlimited {
        "Unlimited".to_string()
    } else {
        reset_description(&window_type, &time_range, now, resets)
    };

    // Upstream `MiniMaxUsageSnapshot.windowMinutes(for:)` gives a row with a
    // fixed window type (weekly, or the current console's five hours) its
    // length, even when the payload has no start and end. Other rows keep
    // their payload span.
    let win_minutes = if window_type_override.is_some() {
        window_minutes_for_window_type(&window_type)
    } else {
        window_minutes(start_dt, end_dt)
    };

    let percent = if is_unlimited {
        0.0
    } else if let Some(rp) = remaining_percent {
        used_percent_from_remaining(rp)
    } else {
        let total = total?;
        let remaining = remaining.unwrap_or(0);
        used_percent_from_counts(total, remaining)?
    };

    Some(RemainsRow {
        service_type: service_type.to_string(),
        model_name: String::new(),
        window_type,
        percent,
        window_minutes: win_minutes,
        resets_at: resets,
        reset_description: Some(desc),
        is_unlimited,
        is_weekly,
    })
}

/// Try the multi-service `data.services[]` shape.
fn parse_multi_service(json: &Value) -> Option<Vec<ServiceRow>> {
    let services = json
        .get("data")
        .and_then(|d| d.get("services"))
        .or_else(|| json.get("services"))
        .and_then(|s| s.as_array())?;
    if services.is_empty() {
        return None;
    }
    let mut rows = Vec::new();
    for item in services {
        let service_type = scalar_string(get_field(item, "service_type", "serviceType"))?;
        let window_type = scalar_string(get_field(item, "window_type", "windowType"))?;
        let time_range = scalar_string(get_field(item, "time_range", "timeRange"))?;
        let usage = value_i64(item.get("usage"))?;
        let limit = value_i64(item.get("limit"))?;
        if limit <= 0 {
            continue;
        }
        let percent = match json::lenient_f64(item.get("percent")) {
            Some(p) => p,
            None => (usage as f64 / limit as f64) * 100.0,
        };
        let percent = percent.clamp(0.0, 100.0);
        let resets_at = parse_resets_at_from_time_range(&time_range, &window_type, Utc::now());
        let desc = reset_description(&window_type, &time_range, Utc::now(), resets_at);
        rows.push(ServiceRow {
            service_type,
            window_type,
            time_range,
            percent,
            resets_at,
            reset_description: Some(desc),
        });
    }
    if rows.is_empty() { None } else { Some(rows) }
}

/// Parse a reset timestamp from a multi-service `time_range`.
fn parse_resets_at_from_time_range(
    time_range: &str,
    window_type: &str,
    now: DateTime<Utc>,
) -> Option<DateTime<Utc>> {
    let lower = window_type.trim().to_lowercase();
    let tz = CN_TZ;

    if lower == "today" {
        let parts: Vec<&str> = time_range.splitn(2, '-').collect();
        if parts.len() != 2 {
            return None;
        }
        let end_str = parts[1].trim();
        // "yyyy/MM/dd HH:mm" in UTC+8
        let dt = chrono::NaiveDateTime::parse_from_str(end_str, "%Y/%m/%d %H:%M").ok()?;
        return Some(dt.and_local_timezone(tz).single()?.with_timezone(&Utc));
    }

    if lower.contains("hour") || lower.contains('h') {
        let parts: Vec<&str> = time_range.split('-').collect();
        if parts.len() < 2 {
            return None;
        }
        let end_part = parts[1].trim();
        // strip "(...)" suffix
        let end_clean = {
            let re = Regex::new(r#"\(.*\)"#).ok()?;
            re.replace_all(end_part, "").trim().to_string()
        };
        let time = chrono::NaiveTime::parse_from_str(&end_clean, "%H:%M").ok()?;
        return next_time_today(time, tz, now);
    }

    None
}

/// Extract the plan name from coding-plan data fields (upstream `parsePlanName(data:)`).
fn parse_plan_name_from_data(data: &Value) -> Option<String> {
    for key in [
        ("current_subscribe_title", "currentSubscribeTitle"),
        ("plan_name", "planName"),
        ("combo_title", "comboTitle"),
        ("current_plan_title", "currentPlanTitle"),
    ] {
        if let Some(val) = get_field(data, key.0, key.1)
            && let Some(s) = scalar_string(Some(val))
            && !s.trim().is_empty()
        {
            return Some(s.trim().to_string());
        }
    }
    // current_combo_card.title
    if let Some(card) = get_field(data, "current_combo_card", "currentComboCard")
        && let Some(title) = card.get("title")
        && let Some(s) = scalar_string(Some(title))
        && !s.trim().is_empty()
    {
        return Some(s.trim().to_string());
    }
    // inferred token plan name
    let model_remains = get_field(data, "model_remains", "modelRemains").and_then(|v| v.as_array());
    if let Some(entries) = model_remains {
        let has_text_generation = entries.iter().any(|e| {
            scalar_string(get_field(e, "model_name", "modelName"))
                .map(|n| is_text_generation_model_name(&n))
                .unwrap_or(false)
        });
        let has_unavailable_video = entries.iter().any(|e| {
            let name = scalar_string(get_field(e, "model_name", "modelName"))
                .map(|n| n.trim().to_lowercase())
                .unwrap_or_default();
            let lane = INTERVAL_LANE.read(e);
            name == "video" && is_unavailable_quota_placeholder("Text to Video", None, &lane)
        });
        if has_text_generation && has_unavailable_video {
            return Some("Plus".to_string());
        }
    }
    None
}

/// `base_resp` from data first, then root.
fn base_resp(json: &Value) -> Option<&Value> {
    json.get("data")
        .and_then(|d| d.get("base_resp"))
        .or_else(|| json.get("base_resp"))
        .or_else(|| json.get("baseResp"))
        .or_else(|| json.get("data").and_then(|d| d.get("baseResp")))
}

/// The reply's `base_resp.status_code`, when it has one.
pub(super) fn base_resp_status_code(json: &Value) -> Option<i64> {
    base_resp(json).and_then(|base| value_i64(base.get("status_code")))
}

/// The single-service `model_remains[]` parser (upstream
/// `parseCodingPlanRemains(payload:now:)`).
fn parse_remains(
    json: &Value,
    now: DateTime<Utc>,
) -> Result<MiniMaxCodingPlanSnapshot, ProviderError> {
    if let Some(base) = base_resp(json)
        && let Some(status_code) = value_i64(base.get("status_code"))
        && status_code != 0
    {
        let status_msg = scalar_string(base.get("status_msg"))
            .or_else(|| scalar_string(base.get("statusMessage")))
            .unwrap_or_else(|| format!("MiniMax coding plan status {status_code}"));
        let lower = status_msg.to_lowercase();
        if status_code == 1004
            || lower.contains("cookie")
            || lower.contains("log in")
            || lower.contains("login")
        {
            return Err(ProviderError::AuthRequired);
        }
        return Err(ProviderError::Other(status_msg));
    }

    // model_remains from data first, then root
    let model_remains = get_field(json, "model_remains", "modelRemains")
        .or_else(|| {
            json.get("data")
                .and_then(|d| get_field(d, "model_remains", "modelRemains"))
        })
        .and_then(|v| v.as_array());

    let entries = match model_remains {
        Some(arr) if !arr.is_empty() => arr,
        _ => {
            return Err(ProviderError::Parse("Missing coding plan data.".into()));
        }
    };

    // Locate data for plan-name extraction
    let data_obj = json.get("data").unwrap_or(json);
    let plan_name = parse_plan_name_from_data(data_obj);

    let mut rows: Vec<RemainsRow> = Vec::new();
    for entry in entries {
        let model_name = match scalar_string(get_field(entry, "model_name", "modelName")) {
            Some(n) => n,
            None => continue,
        };
        let service_type = map_model_name_to_service_type(&model_name);

        // Interval row
        if let Some(mut row) =
            make_remains_row(&service_type, None, &INTERVAL_LANE.read(entry), now, false)
        {
            row.model_name = model_name.clone();
            rows.push(row);
        }

        // Weekly row (only for text-generation models)
        if should_render_weekly_window(&model_name)
            && let Some(mut row) = make_remains_row(
                &service_type,
                Some("Weekly"),
                &WEEKLY_LANE.read(entry),
                now,
                true,
            )
        {
            row.model_name = model_name;
            rows.push(row);
        }
    }

    Ok(MiniMaxCodingPlanSnapshot::Remains { plan_name, rows })
}

/// The one parser used for page JSON, `__NEXT_DATA__` payloads, and remains API.
pub(super) fn parse_coding_plan_value(
    json: &Value,
    now: DateTime<Utc>,
) -> Result<MiniMaxCodingPlanSnapshot, ProviderError> {
    // Try multi-service shape first
    if let Some(rows) = parse_multi_service(json) {
        return Ok(MiniMaxCodingPlanSnapshot::Services(rows));
    }
    // Fall through to single-service (model_remains)
    parse_remains(json, now)
}

/// True when the coding-plan endpoint reports that this account has no coding
/// plan because it runs on a Token Plan subscription instead — live evidence:
/// base_resp 2062 "no active token plan subscription" (issue #254). Such
/// accounts are served by the console token-plan endpoints, so `mod.rs` uses
/// this to switch fetch paths.
pub(crate) fn is_token_plan_without_coding_plan(err: &ProviderError) -> bool {
    matches!(err, ProviderError::Other(msg) if msg.to_ascii_lowercase().contains("token plan"))
}

#[cfg(test)]
#[path = "coding_plan_tests.rs"]
mod tests;

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    fn now() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 8, 3, 12, 0, 0).unwrap()
    }

    /// Full-range `remains` values plus the boundaries that matter: zero,
    /// the seconds/milliseconds heuristic at 1_000_000, and the offsets at
    /// which a timestamp can no longer be represented.
    fn remains_strategy() -> impl Strategy<Value = i64> {
        prop_oneof![
            any::<i64>(),
            Just(0),
            Just(1),
            Just(-1),
            Just(1_000_000),
            Just(1_000_001),
            Just(8_000_000_000_000_000),
            Just(8_300_000_000_000_000),
            Just(9_000_000_000_000_000_000),
            Just(i64::MAX),
            Just(i64::MIN),
        ]
    }

    /// `remains` is absent about a third of the time.
    fn remains_opt_strategy() -> impl Strategy<Value = Option<i64>> {
        prop_oneof![
            Just(None),
            remains_strategy().prop_map(Some),
            remains_strategy().prop_map(Some)
        ]
    }

    /// `end` is absent, exactly `now`, or a random offset around `now` so
    /// past, future and boundary end times all occur.
    fn end_strategy(now: DateTime<Utc>) -> impl Strategy<Value = Option<DateTime<Utc>>> {
        prop_oneof![
            Just(None),
            Just(Some(now)),
            (-20_000_000i64..20_000_000)
                .prop_map(move |offset| Some(now + Duration::seconds(offset))),
        ]
    }

    proptest! {
        /// B156 (0.70.0): the reset arithmetic is checked before the
        /// timestamp is built — oversized dashboard `remains` values yield
        /// no reset line instead of aborting the refresh (fix commit
        /// 15b33592b / cd00d988c, upstream #3758/#3764).
        #[test]
        fn resets_at_never_panics_and_stays_strictly_in_the_future(
            end in end_strategy(now()),
            remains in remains_opt_strategy(),
        ) {
            let now = now();
            let result = resets_at(end, remains, now);
            if let Some(end) = end
                && end > now
            {
                prop_assert_eq!(result, Some(end), "a future end time must win");
            }
            prop_assert!(
                result.is_none_or(|reset| reset > now),
                "reset {result:?} is not strictly after now={now}"
            );
        }
    }
}
