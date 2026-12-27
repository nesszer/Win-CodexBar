use chrono::{DateTime, TimeZone, Utc};
use serde::Deserialize;
use std::collections::{HashMap, HashSet};

use super::legacy_status::slug;
use crate::core::{
    HookQuotaWindow, NamedRateWindow, ProviderError, ProviderId, RateWindow, UsageSnapshot,
};

const WINDOW_ID_PREFIX: &str = "antigravity-quota-summary-";
const SESSION_MINUTES: u32 = 300;
const WEEKLY_MINUTES: u32 = 7 * 24 * 60;
/// Normalized cadence names that mean a five-hour session bucket.
const SESSION_ALIASES: [&str; 5] = ["session", "5h", "5-hour", "five hour", "five-hour"];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaSummaryEnvelope {
    response: Option<QuotaSummaryPayload>,
    summary: Option<QuotaSummaryPayload>,
    description: Option<String>,
    groups: Option<Vec<QuotaSummaryGroup>>,
}

#[derive(Debug, Deserialize)]
struct QuotaSummaryCliReport {
    status: String,
    command: QuotaSummaryCliCommand,
}

#[derive(Debug, Deserialize)]
struct QuotaSummaryCliCommand {
    name: String,
    data: QuotaSummaryPayload,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaSummaryPayload {
    #[allow(dead_code, reason = "mirrors the local quota-summary response")]
    description: Option<String>,
    #[serde(default)]
    groups: Vec<QuotaSummaryGroup>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaSummaryGroup {
    display_name: Option<String>,
    name: Option<String>,
    description: Option<String>,
    #[serde(default)]
    buckets: Vec<QuotaSummaryBucket>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaSummaryBucket {
    bucket_id: Option<String>,
    id: Option<String>,
    display_name: Option<String>,
    name: Option<String>,
    description: Option<String>,
    disabled: Option<bool>,
    #[serde(alias = "remaining_fraction")]
    remaining_fraction: Option<f64>,
    remaining: Option<QuotaSummaryRemaining>,
    #[serde(alias = "reset_time")]
    reset_time: Option<String>,
    /// Explicit cadence (`weekly`, `5h`, ...). When non-empty it replaces the id/name candidates.
    window: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct QuotaSummaryRemaining {
    #[serde(alias = "remaining_fraction")]
    remaining_fraction: Option<f64>,
    #[serde(rename = "case")]
    oneof_case: Option<String>,
    value: Option<f64>,
}

impl QuotaSummaryBucket {
    fn resolved_remaining_fraction(&self) -> Option<f64> {
        self.remaining_fraction.or_else(|| {
            let remaining = self.remaining.as_ref()?;
            remaining.remaining_fraction.or_else(|| {
                (remaining.oneof_case.as_deref() == Some("remainingFraction"))
                    .then_some(remaining.value)
                    .flatten()
            })
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BucketKind {
    Session,
    Weekly,
    Other,
}

pub(super) fn parse_usage_snapshot(data: &[u8]) -> Result<UsageSnapshot, ProviderError> {
    // serde error text quotes string values from the response, so a decode
    // failure reduces to a fixed category: response content must not reach
    // user-facing errors or logs.
    let envelope: QuotaSummaryEnvelope = serde_json::from_slice(data).map_err(|_| {
        ProviderError::Parse("Antigravity quota summary: unexpected response shape".into())
    })?;
    let payload = envelope
        .response
        .or(envelope.summary)
        .or_else(|| {
            envelope.groups.map(|groups| QuotaSummaryPayload {
                description: envelope.description,
                groups,
            })
        })
        .ok_or_else(|| ProviderError::Parse("Antigravity quota summary missing payload".into()))?;

    build_usage_snapshot(payload.groups)
}

pub(super) fn parse_cli_usage_report(data: &[u8]) -> Result<UsageSnapshot, ProviderError> {
    let report: QuotaSummaryCliReport = serde_json::from_slice(data)
        .map_err(|error| ProviderError::Parse(format!("Antigravity CLI usage report: {error}")))?;
    if report.status != "SUCCESS" || report.command.name != "usage" {
        return Err(ProviderError::Parse(
            "Antigravity CLI usage report was not successful".into(),
        ));
    }
    build_usage_snapshot(report.command.data.groups)
}

fn build_usage_snapshot(groups: Vec<QuotaSummaryGroup>) -> Result<UsageSnapshot, ProviderError> {
    let (primary_windows, extra_windows, has_gemini_group, ordinary_gemini_ids) =
        split_quota_windows(groups);
    let all_windows: Vec<NamedRateWindow> = primary_windows
        .iter()
        .chain(extra_windows.iter())
        .cloned()
        .collect();

    if !all_windows.iter().any(|window| window.usage_known) {
        return Err(ProviderError::Parse(
            "Antigravity quota summary has no usable quota buckets".into(),
        ));
    }

    let cadence_windows = if has_gemini_group {
        &primary_windows
    } else {
        &all_windows
    };
    let primary_selected =
        most_constrained_named(cadence_windows, SESSION_MINUTES, &ordinary_gemini_ids);
    let secondary_selected =
        most_constrained_named(cadence_windows, WEEKLY_MINUTES, &ordinary_gemini_ids);

    let mut selected_ids = Vec::new();
    let mut snapshot = if let Some(primary) = primary_selected {
        selected_ids.push(primary.id.clone());
        let label = if primary.title.to_ascii_lowercase().contains("gemini") {
            "Gemini 5h".to_string()
        } else {
            primary.title.clone()
        };
        UsageSnapshot::new(primary.window.clone()).with_primary_label(label)
    } else {
        UsageSnapshot::new(RateWindow::no_active_session()).with_primary_label("Session")
    };

    if let Some(secondary) = secondary_selected {
        selected_ids.push(secondary.id.clone());
        let label = if secondary.title.to_ascii_lowercase().contains("gemini") {
            "Gemini Weekly".to_string()
        } else {
            secondary.title.clone()
        };
        snapshot = snapshot
            .with_secondary(secondary.window.clone())
            .with_secondary_label(label);
    }

    snapshot.quota_family_windows = all_windows.clone();
    snapshot.extra_rate_windows = all_windows
        .into_iter()
        .filter(|window| !selected_ids.iter().any(|id| id == &window.id))
        .collect();

    Ok(snapshot)
}

/// Returns the primary windows, the extra windows, whether a Gemini group
/// exists, and the IDs of ordinary Gemini buckets among the primary windows.
fn split_quota_windows(
    groups: Vec<QuotaSummaryGroup>,
) -> (
    Vec<NamedRateWindow>,
    Vec<NamedRateWindow>,
    bool,
    HashSet<String>,
) {
    let mut indexed_groups = groups.into_iter().enumerate().collect::<Vec<_>>();
    let has_gemini_group = indexed_groups
        .iter()
        .any(|(_, group)| group_rank(group) == 0);
    indexed_groups.sort_by_key(|(index, group)| (group_rank(group), *index));

    let mut primary_windows = Vec::new();
    let mut extra_windows = Vec::new();
    let mut used_window_ids = HashSet::new();
    let mut ordinary_gemini_ids = HashSet::new();
    let mut group_scope_counts = HashMap::<String, usize>::new();

    for (pos, (_, group)) in indexed_groups.into_iter().enumerate() {
        let base_scope = group_scope(&group);
        let occurrence = group_scope_counts.entry(base_scope.clone()).or_default();
        let scoped_group = if *occurrence == 0 {
            base_scope
        } else {
            format!("{base_scope}-{}", *occurrence)
        };
        *occurrence += 1;
        let windows = group_quota_windows(
            &group,
            &scoped_group,
            &mut used_window_ids,
            &mut ordinary_gemini_ids,
        );
        if pos == 0 {
            primary_windows = windows;
        } else {
            extra_windows.extend(windows);
        }
    }

    (
        primary_windows,
        extra_windows,
        has_gemini_group,
        ordinary_gemini_ids,
    )
}

fn group_quota_windows(
    group: &QuotaSummaryGroup,
    group_scope: &str,
    used_window_ids: &mut HashSet<String>,
    ordinary_gemini_ids: &mut HashSet<String>,
) -> Vec<NamedRateWindow> {
    let group_title = group_title(group);
    // Upstream #5595: a weekly bucket at zero that is still enabled means the
    // group hit its weekly cap, so its disabled five-hour rows explain why.
    let weekly_limit_reached = group.buckets.iter().any(|bucket| {
        matches!(bucket_kind(bucket), BucketKind::Weekly)
            && !bucket.disabled.unwrap_or(false)
            && bucket.resolved_remaining_fraction() == Some(0.0)
    });
    let mut buckets = group.buckets.iter().enumerate().collect::<Vec<_>>();
    buckets.sort_by_key(|(index, bucket)| (bucket_kind(bucket), *index));

    let mut windows = Vec::new();
    for (_, bucket) in buckets {
        let Some(bucket_id) = non_empty(bucket.bucket_id.as_deref().or(bucket.id.as_deref()))
        else {
            continue;
        };
        let kind = bucket_kind(bucket);
        let title = format!("{} {}", group_title, bucket_title(bucket, kind));
        let remaining = bucket.resolved_remaining_fraction();
        let usage_known = !bucket.disabled.unwrap_or(false) && remaining.is_some();
        let used_percent = remaining
            .map(|fraction| 100.0 - (fraction * 100.0).clamp(0.0, 100.0))
            .unwrap_or(0.0);
        let window_minutes = match kind {
            BucketKind::Session => Some(SESSION_MINUTES),
            BucketKind::Weekly => Some(WEEKLY_MINUTES),
            BucketKind::Other => None,
        };
        let reset = bucket.reset_time.as_deref().and_then(parse_reset_time);
        let blocked_by_weekly_limit = weekly_limit_reached
            && matches!(kind, BucketKind::Session)
            && bucket.disabled.unwrap_or(false)
            && remaining.is_some_and(|fraction| (0.0..=1.0).contains(&fraction));
        let mut window = RateWindow::with_details(
            used_percent,
            window_minutes,
            reset,
            bucket.description.clone(),
        );
        if !usage_known {
            window.is_informational = true;
            window.reset_description = Some(
                if blocked_by_weekly_limit {
                    "Weekly limit reached"
                } else {
                    "Unavailable"
                }
                .to_string(),
            );
        }
        let base_id = format!("{WINDOW_ID_PREFIX}{group_scope}-{bucket_id}");
        let id = unique_window_id(base_id, group_scope, used_window_ids);
        if group_rank(group) == 0 && is_ordinary_gemini_bucket(bucket_id) {
            ordinary_gemini_ids.insert(id.clone());
        }
        windows.push(NamedRateWindow::new(id, title, window).with_usage_known(usage_known));
    }
    windows
}

fn unique_window_id(
    base_id: String,
    group_scope: &str,
    used_window_ids: &mut HashSet<String>,
) -> String {
    if used_window_ids.insert(base_id.clone()) {
        return base_id;
    }

    let mut ordinal = 1;
    loop {
        let candidate = format!("{base_id}-{group_scope}-{ordinal}");
        if used_window_ids.insert(candidate.clone()) {
            return candidate;
        }
        ordinal += 1;
    }
}

/// The most constrained known window of one cadence. Ordinary Gemini buckets
/// represent Gemini; a model-specific bucket of that cadence is used only when
/// no ordinary bucket of that cadence is known (absent, unknown or disabled).
fn most_constrained_named<'a>(
    windows: &'a [NamedRateWindow],
    minutes: u32,
    ordinary_ids: &HashSet<String>,
) -> Option<&'a NamedRateWindow> {
    let most_constrained = |ordinary_only: bool| {
        windows
            .iter()
            .filter(|row| row.usage_known && row.window.window_minutes == Some(minutes))
            .filter(|row| !ordinary_only || ordinary_ids.contains(&row.id))
            .max_by(|left, right| {
                left.window
                    .used_percent
                    .partial_cmp(&right.window.used_percent)
                    .unwrap_or(std::cmp::Ordering::Equal)
                    .then_with(|| right.id.cmp(&left.id))
            })
    };
    most_constrained(true).or_else(|| most_constrained(false))
}

/// Stable ordinary Gemini bucket IDs: `gemini-weekly` and `gemini-` plus a
/// session alias. IDs are compared lowercased with `_` as `-`, so display
/// labels never decide which bucket represents Gemini.
fn is_ordinary_gemini_bucket(bucket_id: &str) -> bool {
    let lowered = bucket_id.trim().to_ascii_lowercase().replace('_', "-");
    let id = lowered.strip_suffix(" limit").unwrap_or(&lowered);
    id == "gemini-weekly"
        || SESSION_ALIASES
            .iter()
            .any(|alias| id == format!("gemini-{alias}"))
}

/// The group's trimmed name, or `None` when it is blank.
fn group_name(group: &QuotaSummaryGroup) -> Option<&str> {
    non_empty(group.display_name.as_deref().or(group.name.as_deref()))
}

/// A Gemini group is one whose name contains "gemini". It keeps the Gemini
/// branch of the title rules even when its name also mentions Claude or GPT.
fn is_gemini_group(group: &QuotaSummaryGroup) -> bool {
    group_name(group).is_some_and(|name| name.to_ascii_lowercase().contains("gemini"))
}

/// Upstream `thirdPartyFamilyLabel`: the label for the families a text names.
fn family_label(claude: bool, gpt: bool) -> Option<&'static str> {
    match (claude, gpt) {
        (true, true) => Some("Claude/GPT"),
        (true, false) => Some("Claude"),
        (false, true) => Some("GPT"),
        (false, false) => None,
    }
}

fn names_claude(lower: &str) -> bool {
    lower.contains("claude")
}

/// "gpt" also matches "openai", as upstream does.
fn names_gpt(lower: &str) -> bool {
    lower.contains("gpt") || lower.contains("openai")
}

/// Upstream roster override: a description of "Models within this group: ..."
/// labels the group by the families of the models it lists. One entry that
/// names neither family makes the roster unusable.
fn roster_label(description: &str) -> Option<&'static str> {
    let lower = description.trim().to_ascii_lowercase();
    let roster = lower.strip_prefix("models within this group:")?;
    let (mut claude, mut gpt) = (false, false);
    for entry in roster
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
    {
        let (entry_claude, entry_gpt) = (names_claude(entry), names_gpt(entry));
        if !entry_claude && !entry_gpt {
            return None;
        }
        claude |= entry_claude;
        gpt |= entry_gpt;
    }
    family_label(claude, gpt)
}

/// A Gemini title: the name itself when it has a digit ("Gemini 4 Argon"),
/// otherwise "Gemini".
fn gemini_title(name: Option<&str>) -> String {
    match name {
        Some(name) if name.chars().any(char::is_numeric) => name.into(),
        _ => "Gemini".into(),
    }
}

/// The display title. A Gemini group uses the Gemini rule. Any other group takes
/// its roster label, then the family its name names, then its own trimmed name,
/// or "Quota" when the name is blank.
///
/// Unlike upstream, a Gemini group never takes a Claude/GPT title, so a versioned
/// "Gemini 4 + GPT" keeps its name.
fn group_title(group: &QuotaSummaryGroup) -> String {
    let name = group_name(group);
    if is_gemini_group(group) {
        return gemini_title(name);
    }
    if let Some(label) = group.description.as_deref().and_then(roster_label) {
        return label.into();
    }
    let lower = name.unwrap_or_default().to_ascii_lowercase();
    if let Some(label) = family_label(names_claude(&lower), names_gpt(&lower)) {
        return label.into();
    }
    name.unwrap_or("Quota").into()
}

/// Sort rank: 0 for Gemini, 1 for Claude/GPT, Claude or GPT, 2 for everything else.
fn group_rank(group: &QuotaSummaryGroup) -> u8 {
    if is_gemini_group(group) {
        return 0;
    }
    match group_title(group).as_str() {
        "Claude/GPT" | "Claude" | "GPT" => 1,
        _ => 2,
    }
}

/// The name-only title used before roster labels existed. Window ids are built
/// from it, so they stay the same when the display title changes.
fn scope_title(group: &QuotaSummaryGroup) -> String {
    let name = group_name(group);
    let lower = name.unwrap_or_default().to_ascii_lowercase();
    if lower.contains("gemini") {
        gemini_title(name)
    } else if lower.contains("claude") || lower.contains("gpt") {
        "Claude/GPT".into()
    } else {
        name.unwrap_or("Quota").into()
    }
}

fn group_scope(group: &QuotaSummaryGroup) -> String {
    slug(&scope_title(group))
}

fn bucket_kind(bucket: &QuotaSummaryBucket) -> BucketKind {
    // An explicit, non-empty `window` replaces the id/name candidates entirely.
    let raw_candidates = match non_empty(bucket.window.as_deref()) {
        Some(window) => [Some(window), None],
        None => [
            bucket.bucket_id.as_deref().or(bucket.id.as_deref()),
            bucket.display_name.as_deref().or(bucket.name.as_deref()),
        ],
    };
    let mut candidates = Vec::new();
    for raw in raw_candidates.into_iter().flatten() {
        let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
        if normalized.is_empty() {
            continue;
        }
        candidates.push(normalized.clone());
        if let Some(stripped) = normalized.strip_suffix(" limit") {
            candidates.push(stripped.to_string());
        }
    }
    if candidates.iter().any(|candidate| {
        SESSION_ALIASES
            .iter()
            .any(|alias| candidate == alias || candidate.ends_with(&format!("-{alias}")))
    }) {
        BucketKind::Session
    } else if candidates
        .iter()
        .any(|candidate| candidate == "weekly" || candidate.ends_with("-weekly"))
    {
        BucketKind::Weekly
    } else {
        BucketKind::Other
    }
}

fn bucket_title(bucket: &QuotaSummaryBucket, kind: BucketKind) -> String {
    match kind {
        BucketKind::Session => "5-hour".into(),
        BucketKind::Weekly => "weekly".into(),
        BucketKind::Other => non_empty(bucket.display_name.as_deref().or(bucket.name.as_deref()))
            .or_else(|| non_empty(bucket.bucket_id.as_deref().or(bucket.id.as_deref())))
            .unwrap_or("quota")
            .to_string(),
    }
}

fn non_empty(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|value| !value.is_empty())
}

pub(super) fn parse_reset_time(raw: &str) -> Option<DateTime<Utc>> {
    let raw = raw.trim();
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|value| value.with_timezone(&Utc))
        .or_else(|| {
            let seconds = raw.parse::<f64>().ok()?;
            if !seconds.is_finite() {
                return None;
            }
            let whole = seconds.trunc();
            if whole < i64::MIN as f64 || whole > i64::MAX as f64 {
                return None;
            }
            #[allow(
                clippy::cast_possible_truncation,
                reason = "finite epoch seconds are range-checked before this conversion"
            )]
            let whole_seconds = whole as i64;
            Utc.timestamp_opt(whole_seconds, 0).single()
        })
        // Epoch 0 and earlier are not real reset instants (upstream 0.88.1 #5602).
        .filter(|value| value.timestamp() > 0)
}

/// A reset at or before epoch 0 is not a scheduled reset (upstream 0.88.1 #5602).
pub(super) fn is_unscheduled_reset(raw: &str) -> bool {
    let raw = raw.trim();
    if let Ok(value) = DateTime::parse_from_rfc3339(raw) {
        return value.timestamp() <= 0;
    }
    raw.parse::<f64>()
        .is_ok_and(|seconds| seconds.is_finite() && seconds.trunc() <= 0.0)
}

/// Quota-summary family windows as hook lanes, one per known five-hour or weekly family.
///
/// Returns `None` unless the snapshot carries quota-summary family windows, so callers
/// keep the aggregate session and weekly lanes. When family windows are present the
/// aggregate minimum is not a lane: each family owns its own baseline. Unknown usage
/// and cadences other than five hours or one week are skipped.
pub fn family_quota_lanes(
    provider: ProviderId,
    usage: &UsageSnapshot,
) -> Option<Vec<(HookQuotaWindow, &NamedRateWindow)>> {
    if provider != ProviderId::Antigravity {
        return None;
    }
    // Snapshots cached before `quota_family_windows` existed carry the
    // families only in the extras.
    let source = if usage.quota_family_windows.is_empty() {
        &usage.extra_rate_windows
    } else {
        &usage.quota_family_windows
    };
    let families: Vec<&NamedRateWindow> = source
        .iter()
        .filter(|named| named.id.starts_with(WINDOW_ID_PREFIX))
        .collect();
    if families.is_empty() {
        return None;
    }
    Some(
        families
            .into_iter()
            .filter(|named| named.usage_known)
            .filter_map(|named| {
                let window = match named.window.window_minutes {
                    Some(SESSION_MINUTES) => HookQuotaWindow::Session,
                    Some(WEEKLY_MINUTES) => HookQuotaWindow::Weekly,
                    _ => return None,
                };
                Some((window, named))
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_reset_time_accepts_padded_fractional_rfc3339_and_positive_epochs() {
        let fractional = parse_reset_time(" 2026-09-17T18:40:27.123456Z ").unwrap();
        assert_eq!(fractional.timestamp(), 1_789_670_427);
        assert_eq!(fractional.timestamp_subsec_micros(), 123_456);
        assert_eq!(
            parse_reset_time("2026-09-17T18:40:27Z").map(|value| value.timestamp()),
            Some(1_789_670_427)
        );
        assert_eq!(
            parse_reset_time("1789670427").map(|value| value.timestamp()),
            Some(1_789_670_427)
        );
    }

    #[test]
    fn parse_reset_time_rejects_epoch_zero_and_earlier_and_non_finite_seconds() {
        for raw in [
            "0",
            "-1",
            "1970-01-01T00:00:00Z",
            "0001-01-01T00:00:00Z",
            "nan",
            "inf",
            "",
        ] {
            assert_eq!(parse_reset_time(raw), None, "{raw:?} must not parse");
        }
    }

    #[test]
    fn separates_gemini_and_third_party_rate_windows() {
        let data = br#"{
          "response": {"groups": [
            {"displayName":"Claude and GPT","buckets":[
              {"bucketId":"3p-5h","displayName":"5-hour limit","remainingFraction":0.2},
              {"bucketId":"3p-weekly","displayName":"Weekly","remainingFraction":0.8}
            ]},
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.9},
              {"bucketId":"gemini-weekly","displayName":"Weekly","remainingFraction":0.1}
            ]}
          ]}
        }"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert!((snapshot.primary.used_percent - 10.0).abs() < 0.001);
        assert_eq!(snapshot.primary.window_minutes, Some(300));
        assert_eq!(snapshot.primary_label.as_deref(), Some("Gemini 5h"));
        let weekly = snapshot.secondary.unwrap();
        assert!((weekly.used_percent - 90.0).abs() < 0.001);
        assert_eq!(weekly.window_minutes, Some(10_080));
        assert_eq!(snapshot.secondary_label.as_deref(), Some("Gemini Weekly"));
        assert_eq!(snapshot.extra_rate_windows.len(), 2);
        assert_eq!(snapshot.extra_rate_windows[0].title, "Claude/GPT 5-hour");
        assert!((snapshot.extra_rate_windows[0].window.used_percent - 80.0).abs() < 0.001);
        assert_eq!(snapshot.extra_rate_windows[1].title, "Claude/GPT weekly");
        assert!((snapshot.extra_rate_windows[1].window.used_percent - 20.0).abs() < 0.001);
    }

    #[test]
    fn duplicate_bucket_ids_across_groups_remain_distinct() {
        let data = br#"{
          "groups": [
            {"displayName":"Claude and GPT","buckets":[
              {"bucketId":"weekly","displayName":"Weekly","remainingFraction":0.4}
            ]},
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"weekly","displayName":"Weekly","remainingFraction":0.8}
            ]}
          ]
        }"#;

        let snapshot = parse_usage_snapshot(data).unwrap();

        assert_eq!(snapshot.extra_rate_windows.len(), 1);
        assert_eq!(snapshot.extra_rate_windows[0].title, "Claude/GPT weekly");
        assert!(
            snapshot.extra_rate_windows[0]
                .id
                .contains("-claude-gpt-weekly")
        );
    }

    #[test]
    fn missing_gemini_cadence_stays_missing_when_third_party_has_it() {
        let data = br#"{
          "groups": [
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.9}
            ]},
            {"displayName":"Claude and GPT","buckets":[
              {"bucketId":"3p-weekly","displayName":"Weekly","remainingFraction":0.2}
            ]}
          ]
        }"#;

        let snapshot = parse_usage_snapshot(data).unwrap();

        assert_eq!(snapshot.primary_label.as_deref(), Some("Gemini 5h"));
        assert!(snapshot.secondary.is_none());
        assert_eq!(snapshot.extra_rate_windows.len(), 1);
        assert_eq!(snapshot.extra_rate_windows[0].title, "Claude/GPT weekly");
    }

    #[test]
    fn unknown_extra_group_remains_an_extra_window() {
        let data = br#"{
          "groups": [
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.9}
            ]},
            {"displayName":"Experimental","buckets":[
              {"bucketId":"experimental-daily","displayName":"Daily","remainingFraction":0.4}
            ]}
          ]
        }"#;

        let snapshot = parse_usage_snapshot(data).unwrap();

        assert_eq!(snapshot.primary_label.as_deref(), Some("Gemini 5h"));
        assert_eq!(snapshot.extra_rate_windows.len(), 1);
        assert_eq!(snapshot.extra_rate_windows[0].title, "Experimental Daily");
        assert_eq!(snapshot.extra_rate_windows[0].window.window_minutes, None);
    }

    #[test]
    fn exhausted_third_party_window_does_not_mask_active_gemini_quota() {
        let data = br#"{
          "response": {"groups": [
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.93},
              {"bucketId":"gemini-weekly","displayName":"Weekly","remainingFraction":0.12}
            ]},
            {"displayName":"Claude and GPT models","buckets":[
              {"bucketId":"3p-5h","displayName":"5-hour limit","disabled":true,"remainingFraction":1.0},
              {"bucketId":"3p-weekly","displayName":"Weekly","remainingFraction":0.0}
            ]}
          ]}
        }"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert!((snapshot.primary.used_percent - 7.0).abs() < 0.001);
        assert_eq!(snapshot.primary_label.as_deref(), Some("Gemini 5h"));
        let weekly = snapshot.secondary.unwrap();
        assert!((weekly.used_percent - 88.0).abs() < 0.001);
        assert_eq!(snapshot.secondary_label.as_deref(), Some("Gemini Weekly"));
        assert!(!weekly.is_exhausted());
        assert_eq!(snapshot.extra_rate_windows.len(), 2);
        assert_eq!(snapshot.extra_rate_windows[1].title, "Claude/GPT weekly");
        assert_eq!(snapshot.extra_rate_windows[1].window.used_percent, 100.0);
    }

    #[test]
    fn nested_oneof_remaining_and_disabled_buckets_preserve_unknown_state() {
        let data = br#"{
          "groups": [{"displayName":"Gemini","buckets":[
            {"bucketId":"gemini_session","displayName":"Session","remaining":{"case":"remainingFraction","value":0.25}},
            {"bucketId":"gemini-weekly","displayName":"Weekly","disabled":true,"remainingFraction":0.01},
            {"bucketId":"future","displayName":"Daily"}
          ]}]
        }"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert!((snapshot.primary.used_percent - 75.0).abs() < 0.001);
        assert!(snapshot.secondary.is_none());
        assert_eq!(snapshot.extra_rate_windows.len(), 2);
        assert!(!snapshot.extra_rate_windows[0].usage_known);
        assert!(!snapshot.extra_rate_windows[1].usage_known);
    }

    #[test]
    fn ordinary_gemini_buckets_represent_gemini_over_exhausted_model_allowances() {
        let data = br#"{"groups":[{"displayName":"Gemini Models","buckets":[
            {"bucketId":"gemini-2.5-pro-5h","displayName":"5h","remainingFraction":0.0},
            {"bucketId":"gemini-2.5-pro-weekly","displayName":"Weekly","remainingFraction":0.0},
            {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.96},
            {"bucketId":"gemini-weekly","displayName":"Weekly","remainingFraction":0.9}
          ]}]}"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert!((snapshot.primary.used_percent - 4.0).abs() < 0.001);
        assert_eq!(snapshot.primary_label.as_deref(), Some("Gemini 5h"));
        let weekly = snapshot.secondary.unwrap();
        assert!((weekly.used_percent - 10.0).abs() < 0.001);
        assert_eq!(snapshot.secondary_label.as_deref(), Some("Gemini Weekly"));
        // Model-specific rows stay visible with their own usage and reset data.
        assert_eq!(snapshot.extra_rate_windows.len(), 2);
        assert!(
            snapshot
                .extra_rate_windows
                .iter()
                .any(|row| (row.window.used_percent - 100.0).abs() < 0.001)
        );
    }

    #[test]
    fn model_specific_gemini_represents_when_ordinary_bucket_is_disabled_or_unknown() {
        let disabled = br#"{"groups":[{"displayName":"Gemini Models","buckets":[
            {"bucketId":"gemini-5h","displayName":"5h","disabled":true,"remainingFraction":0.96},
            {"bucketId":"gemini-2.5-pro-5h","displayName":"5h","remainingFraction":0.4}
          ]}]}"#;
        let snapshot = parse_usage_snapshot(disabled).unwrap();
        assert!((snapshot.primary.used_percent - 60.0).abs() < 0.001);

        let unknown = br#"{"groups":[{"displayName":"Gemini Models","buckets":[
            {"bucketId":"gemini-5h","displayName":"5h"},
            {"bucketId":"gemini-2.5-pro-5h","displayName":"5h","remainingFraction":0.4}
          ]}]}"#;
        let snapshot = parse_usage_snapshot(unknown).unwrap();
        assert!((snapshot.primary.used_percent - 60.0).abs() < 0.001);
    }

    #[test]
    fn ordinary_gemini_ids_match_after_normalizing_case_underscores_and_limit_suffix() {
        assert!(is_ordinary_gemini_bucket("gemini-5h"));
        assert!(is_ordinary_gemini_bucket("Gemini_Session"));
        assert!(is_ordinary_gemini_bucket("GEMINI-WEEKLY limit"));
        assert!(!is_ordinary_gemini_bucket("gemini-2.5-pro-5h"));
        assert!(!is_ordinary_gemini_bucket("3p-weekly"));
        assert!(!is_ordinary_gemini_bucket("gemini-weekly-extra"));
    }

    #[test]
    fn rejects_empty_or_unusable_quota_summary() {
        assert!(parse_usage_snapshot(br#"{}"#).is_err());
        assert!(parse_usage_snapshot(
            br#"{"groups":[{"displayName":"Gemini","buckets":[{"bucketId":"weekly","displayName":"Weekly"}]}]}"#
        )
        .is_err());
    }

    #[test]
    fn parse_failure_is_a_fixed_category_without_response_text() {
        let error = parse_usage_snapshot(br#"{"groups": "proj-secret-leak"}"#).unwrap_err();
        let message = error.to_string();
        assert!(message.contains("unexpected response shape"), "{message}");
        assert!(!message.contains("proj-secret-leak"), "{message}");
    }

    #[test]
    fn parses_structured_cli_usage_report_with_snake_case_fields() {
        let data = br#"{
          "status": "SUCCESS",
          "command": {
            "name": "usage",
            "data": {
              "groups": [{
                "name": "Gemini Models",
                "buckets": [
                  {"id":"gemini-5h","name":"Five Hour Limit Remaining","remaining_fraction":0.6,"reset_time":"2026-09-20T12:34:56Z"},
                  {"id":"gemini-weekly","name":"Weekly Limit Remaining","remaining_fraction":0.8}
                ]
              }]
            }
          }
        }"#;

        let snapshot = parse_cli_usage_report(data).expect("CLI report");
        assert_eq!(snapshot.primary_label.as_deref(), Some("Gemini 5h"));
        assert!((snapshot.primary.used_percent - 40.0).abs() < 0.001);
        assert_eq!(
            snapshot.primary.resets_at.map(|value| value.to_rfc3339()),
            Some("2026-09-20T12:34:56+00:00".to_string())
        );
        assert_eq!(snapshot.secondary_label.as_deref(), Some("Gemini Weekly"));
        assert!((snapshot.secondary.expect("weekly").used_percent - 20.0).abs() < 0.001);
    }

    #[test]
    fn rejects_unsuccessful_or_unrelated_cli_reports() {
        assert!(
            parse_cli_usage_report(
                br#"{"status":"ERROR","command":{"name":"usage","data":{"groups":[]}}}"#
            )
            .is_err()
        );
        assert!(
            parse_cli_usage_report(
                br#"{"status":"SUCCESS","command":{"name":"models","data":{"groups":[]}}}"#
            )
            .is_err()
        );
    }

    #[test]
    fn cli_report_keeps_a_versioned_gemini_group_name_distinct() {
        // Upstream #4585: "Gemini 4 Argon" is its own quota, not a second "Gemini".
        let data = br#"{
          "status": "SUCCESS",
          "command": {"name": "usage", "data": {"groups": [
            {"name": "Gemini Models", "buckets": [
              {"id": "gemini-weekly", "name": "Weekly Limit Remaining", "window": "weekly", "remaining_fraction": 0.99}
            ]},
            {"name": "Gemini 4 Argon", "description": "For paid Pro plans, Argon quota is separate.", "buckets": [
              {"id": "gemini-argon-wtu-weekly", "name": "Gemini 4 Argon Weekly Limit", "window": "weekly", "remaining_fraction": 0.53, "reset_time": "2026-10-23T10:24:14Z"}
            ]}
          ]}}
        }"#;

        let snapshot = parse_cli_usage_report(data).expect("CLI report");

        assert_eq!(snapshot.secondary_label.as_deref(), Some("Gemini Weekly"));
        let extra_titles: Vec<&str> = snapshot
            .extra_rate_windows
            .iter()
            .map(|window| window.title.as_str())
            .collect();
        assert_eq!(extra_titles, ["Gemini 4 Argon weekly"]);
    }

    #[test]
    fn group_rank_title_and_scope_follow_the_group_family() {
        // (displayName, name, rank, title, scope)
        let cases = [
            (Some("Gemini Pro"), None, 0, "Gemini", "gemini"),
            (
                Some("Gemini 4 Argon"),
                None,
                0,
                "Gemini 4 Argon",
                "gemini-4-argon",
            ),
            (
                Some("Gemini 4 + GPT"),
                None,
                0,
                "Gemini 4 + GPT",
                "gemini-4---gpt",
            ),
            (None, Some("claude & GPT"), 1, "Claude/GPT", "claude-gpt"),
            (
                Some("OpenAI gpt-oss"),
                Some("Gemini"),
                1,
                "GPT",
                "claude-gpt",
            ),
            (Some("  "), Some("Gemini"), 2, "Quota", "quota"),
            (
                Some(" Third Party! "),
                None,
                2,
                "Third Party!",
                "third-party",
            ),
            (None, None, 2, "Quota", "quota"),
        ];
        for (display_name, name, rank, title, scope) in cases {
            let group: QuotaSummaryGroup = serde_json::from_value(serde_json::json!({
                "displayName": display_name,
                "name": name,
            }))
            .unwrap();
            assert_eq!(group_rank(&group), rank, "{display_name:?} {name:?}");
            assert_eq!(group_title(&group), title, "{display_name:?} {name:?}");
            assert_eq!(group_scope(&group), scope, "{display_name:?} {name:?}");
        }
    }

    #[test]
    fn group_title_reads_the_model_roster_and_the_title() {
        // (displayName, description, rank, title, scope)
        let cases = [
            (
                "Partner models",
                Some("Models within this group: Claude Opus, Claude Sonnet, GPT-OSS"),
                1,
                "Claude/GPT",
                "partner-models",
            ),
            (
                "Partner models",
                Some("Models within this group: Claude Opus 5.5, Claude Sonnet 5.5"),
                1,
                "Claude",
                "partner-models",
            ),
            (
                "Partner models",
                Some("Models within this group: GPT-OSS, OpenAI o4"),
                1,
                "GPT",
                "partner-models",
            ),
            (
                "Partner models",
                Some("Models within this group: Claude Opus, Mystery Model"),
                2,
                "Partner models",
                "partner-models",
            ),
            ("Claude and GPT models", None, 1, "Claude/GPT", "claude-gpt"),
        ];
        for (display_name, description, rank, title, scope) in cases {
            let group: QuotaSummaryGroup = serde_json::from_value(serde_json::json!({
                "displayName": display_name,
                "description": description,
            }))
            .unwrap();
            assert_eq!(group_rank(&group), rank, "{display_name:?} {description:?}");
            assert_eq!(
                group_title(&group),
                title,
                "{display_name:?} {description:?}"
            );
            assert_eq!(
                group_scope(&group),
                scope,
                "{display_name:?} {description:?}"
            );
        }
    }

    #[test]
    fn roster_titled_group_keeps_its_window_ids() {
        let data = br#"{
          "groups": [
            {"displayName":"Claude Models",
             "description":"Models within this group: Claude Opus 5.5, Claude Sonnet 5.5",
             "buckets":[
              {"bucketId":"3p-5h","displayName":"5-hour limit","remainingFraction":0.2},
              {"bucketId":"3p-weekly","displayName":"Weekly","remainingFraction":0.8}
            ]},
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.9},
              {"bucketId":"gemini-weekly","displayName":"Weekly","remainingFraction":0.1}
            ]}
          ]
        }"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        let extra_titles: Vec<&str> = snapshot
            .extra_rate_windows
            .iter()
            .map(|window| window.title.as_str())
            .collect();
        assert_eq!(extra_titles, ["Claude 5-hour", "Claude weekly"]);
        assert!(
            snapshot.extra_rate_windows[0]
                .id
                .ends_with("-claude-gpt-3p-5h")
        );
        assert!(
            snapshot.extra_rate_windows[1]
                .id
                .ends_with("-claude-gpt-3p-weekly")
        );
    }

    fn single_bucket_snapshot(bucket_id: &str, display_name: &str, window: &str) -> UsageSnapshot {
        let data = format!(
            r#"{{"groups":[{{"displayName":"Gemini Models","buckets":[
              {{"bucketId":"{bucket_id}","displayName":"{display_name}","window":"{window}","remainingFraction":0.8}}
            ]}}]}}"#
        );
        parse_usage_snapshot(data.as_bytes()).unwrap()
    }

    #[test]
    fn explicit_window_sets_cadence_for_opaque_bucket_ids() {
        let weekly = single_bucket_snapshot("gemini-allowance", "Limit Remaining", "weekly");
        assert_eq!(
            weekly.secondary.unwrap().window_minutes,
            Some(WEEKLY_MINUTES)
        );
        assert!(weekly.primary.is_informational);

        let session = single_bucket_snapshot("gemini-allowance", "Limit Remaining", "5h");
        assert_eq!(session.primary.window_minutes, Some(SESSION_MINUTES));
    }

    #[test]
    fn explicit_window_replaces_legacy_bucket_names() {
        let weekly = single_bucket_snapshot("gemini-5h", "Five Hour Limit", "weekly");
        assert_eq!(
            weekly.secondary.unwrap().window_minutes,
            Some(WEEKLY_MINUTES)
        );
        assert!(weekly.extra_rate_windows.is_empty());
        assert!(weekly.primary.is_informational);

        let unknown = single_bucket_snapshot("gemini-5h", "Five Hour Limit", "unknown");
        assert!(unknown.secondary.is_none());
        assert!(unknown.primary.is_informational);
        assert_eq!(unknown.extra_rate_windows.len(), 1);
        assert_eq!(unknown.extra_rate_windows[0].window.window_minutes, None);
    }

    #[test]
    fn blank_explicit_window_falls_back_to_bucket_names() {
        let data = br#"{"groups":[{"displayName":"Gemini","buckets":[
          {"bucketId":"gemini-5h","displayName":"Five Hour Limit","window":"  ","remainingFraction":0.5}
        ]}]}"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert_eq!(snapshot.primary.window_minutes, Some(SESSION_MINUTES));
    }

    #[test]
    fn weekly_only_starter_groups_stay_visible_without_a_five_hour_window() {
        let data = br#"{"groups":[
          {"displayName":"Gemini Models","buckets":[
            {"bucketId":"gemini-weekly","displayName":"Weekly Limit","window":"weekly","remainingFraction":1.0}]},
          {"displayName":"Claude and GPT models","buckets":[
            {"bucketId":"3p-weekly","displayName":"Weekly Limit","window":"weekly","remainingFraction":1.0}]}
        ]}"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert!(snapshot.primary.is_informational);
        let secondary = snapshot.secondary.as_ref().unwrap();
        assert_eq!(secondary.window_minutes, Some(WEEKLY_MINUTES));
        assert_eq!(snapshot.secondary_label.as_deref(), Some("Gemini Weekly"));
        assert_eq!(snapshot.extra_rate_windows.len(), 1);
        assert_eq!(snapshot.extra_rate_windows[0].title, "Claude/GPT weekly");
        assert_eq!(
            snapshot.extra_rate_windows[0].window.window_minutes,
            Some(WEEKLY_MINUTES)
        );
    }

    #[test]
    fn promoted_gemini_windows_stay_in_family_windows() {
        let data = br#"{
          "response": {"groups": [
            {"displayName":"Gemini Models","buckets":[
              {"bucketId":"gemini-5h","displayName":"5h","remainingFraction":0.1},
              {"bucketId":"gemini-weekly","displayName":"Weekly","remainingFraction":0.9}
            ]},
            {"displayName":"Claude and GPT","buckets":[
              {"bucketId":"3p-5h","displayName":"5-hour limit","remainingFraction":0.8}
            ]}
          ]}
        }"#;
        let snapshot = parse_usage_snapshot(data).unwrap();
        assert_eq!(snapshot.quota_family_windows.len(), 3);
        assert!(
            snapshot
                .quota_family_windows
                .iter()
                .any(|named| named.title == "Gemini 5-hour")
        );
        assert!(
            snapshot
                .extra_rate_windows
                .iter()
                .all(|named| named.title != "Gemini 5-hour" && named.title != "Gemini weekly")
        );
    }

    fn weekly_limit_report(groups: &str) -> UsageSnapshot {
        let data = format!(
            r#"{{"status":"SUCCESS","command":{{"name":"usage","data":{{"groups":{groups}}}}}}}"#
        );
        parse_cli_usage_report(data.as_bytes()).unwrap()
    }

    fn window_ending_with<'a>(snapshot: &'a UsageSnapshot, suffix: &str) -> &'a NamedRateWindow {
        snapshot
            .quota_family_windows
            .iter()
            .find(|window| window.id.ends_with(suffix))
            .unwrap_or_else(|| panic!("no window ending with {suffix}"))
    }

    #[test]
    fn weekly_limit_marks_the_disabled_five_hour_row_with_its_reason() {
        let snapshot = weekly_limit_report(
            r#"[
            {"name":"Gemini Models","buckets":[
              {"id":"gemini-weekly","window":"weekly","remaining_fraction":0,"reset_time":"2026-12-20T00:00:00Z"},
              {"id":"gemini-5h","window":"5h","disabled":true,"remaining_fraction":1}]},
            {"name":"Claude and GPT models","buckets":[
              {"id":"3p-5h","window":"5h","remaining_fraction":1},
              {"id":"3p-weekly","window":"weekly","remaining_fraction":1}]}
        ]"#,
        );

        let gemini_5h = window_ending_with(&snapshot, "-gemini-5h");
        assert!(!gemini_5h.usage_known);
        assert!(gemini_5h.window.is_informational);
        assert_eq!(
            gemini_5h.window.reset_description.as_deref(),
            Some("Weekly limit reached")
        );

        let gemini_weekly = window_ending_with(&snapshot, "-gemini-weekly");
        assert!(gemini_weekly.usage_known);
        assert!(gemini_weekly.window.resets_at.is_some());
    }

    #[test]
    fn weekly_limit_blocks_only_a_disabled_five_hour_row_in_its_own_group() {
        let snapshot = weekly_limit_report(
            r#"[
            {"name":"Gemini Models","buckets":[
              {"id":"gemini-5h","window":"5h","disabled":true,"remaining_fraction":1},
              {"id":"gemini-weekly","window":"weekly","remaining_fraction":0.4}]},
            {"name":"Claude and GPT models","buckets":[
              {"id":"3p-5h","window":"5h","disabled":true,"remaining_fraction":0.75,"reset_time":"2026-12-20T00:00:00Z"},
              {"id":"3p-weekly","window":"weekly","remaining_fraction":0}]},
            {"name":"Other","buckets":[
              {"id":"missing","window":"5h","disabled":true},
              {"id":"invalid","window":"5h","disabled":true,"remaining_fraction":2},
              {"id":"active","window":"5h","remaining_fraction":1},
              {"id":"other-weekly","window":"weekly","remaining_fraction":0}]}
        ]"#,
        );

        let blocked = window_ending_with(&snapshot, "-3p-5h");
        assert!(!blocked.usage_known);
        assert!(blocked.window.is_informational);
        assert_eq!(
            blocked.window.reset_description.as_deref(),
            Some("Weekly limit reached")
        );
        assert!(blocked.window.resets_at.is_some());

        for suffix in ["-gemini-5h", "-missing", "-invalid"] {
            let window = window_ending_with(&snapshot, suffix);
            assert!(!window.usage_known, "{suffix} must stay unknown");
            assert!(
                window.window.is_informational,
                "{suffix} must be informational"
            );
            assert_eq!(
                window.window.reset_description.as_deref(),
                Some("Unavailable"),
                "{suffix} must read Unavailable"
            );
        }

        assert!(window_ending_with(&snapshot, "-active").usage_known);
        assert!(window_ending_with(&snapshot, "-other-weekly").usage_known);
        let blocked_count = snapshot
            .quota_family_windows
            .iter()
            .filter(|window| {
                window.window.reset_description.as_deref() == Some("Weekly limit reached")
            })
            .count();
        assert_eq!(blocked_count, 1);
    }
}
