//! Local usage summaries from Codex, Claude, Muse and OpenCode Go logs.
//!
//! The pure loader and its process-wide cache, shared by the Tauri shell and GPUI.

use chrono::{DateTime, Utc};
use codexbar_base::core::CostScanOptions;
use codexbar_base::cost_reporting_period::{CostReportingPeriod, CostTimeZone};
use codexbar_base::cost_scanner::{CostScanner, CostSummary, TodayUsage};
use codexbar_base::locale;
use codexbar_base::locale::LocaleKey;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Real local usage summary from Codex / Claude log files.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ProviderLocalUsageSummary {
    pub today_cost: Option<f64>,
    /// Always the trailing 30 days (the published PowerToys pipe reads it).
    pub thirty_day_cost: Option<f64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub thirty_day_tokens: Option<u64>,
    /// Cost over the selected History window (`reporting_period`).
    #[serde(default)]
    pub period_cost: Option<f64>,
    /// Tokens over the selected History window.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub period_tokens: Option<u64>,
    /// Raw reporting period the `period_*` fields cover; empty when unknown.
    #[serde(default)]
    pub reporting_period: String,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub latest_tokens: Option<u64>,
    pub top_model: Option<String>,
    pub estimate_note: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub token_cost_updated_at_ms: i64,
    /// Incomplete Claude requests excluded from the selected-period totals
    /// (`period_cost` / `period_tokens`). Omitted when zero or not applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub incomplete_request_count: Option<u32>,
}

const LOCAL_USAGE_TTL: Duration = Duration::from_secs(30);

/// "Track costs" (Usage & Spend). Off means no local cost-log scan at all.
pub fn cost_tracking_enabled() -> bool {
    codexbar_base::settings::Settings::load().cost_usage_enabled
}

/// The History window the desktop is configured to report.
pub fn current_reporting_period() -> CostReportingPeriod {
    codexbar_base::settings::Settings::load().cost_reporting_period
}

/// The period summary for `provider_id`, reusing the 30-day scan when the
/// selected window is exactly the trailing 30 days.
pub fn period_summary_for(
    provider_id: &str,
    period: CostReportingPeriod,
    thirty_day: &CostSummary,
    cancel: Option<&AtomicBool>,
) -> Option<CostSummary> {
    if period == CostReportingPeriod::Rolling(30) {
        return Some(thirty_day.clone());
    }
    scan_local_cost(provider_id, period, cancel)
}

pub fn local_usage_summary_from_cost_summary(
    provider_id: &str,
    summary: &CostSummary,
    period: CostReportingPeriod,
    period_summary: Option<&CostSummary>,
    today: Option<&TodayUsage>,
) -> Option<ProviderLocalUsageSummary> {
    let thirty_tokens = total_tokens(provider_id, summary);
    let has_usage = summary.sessions_count > 0
        || summary.total_cost_usd > 0.0
        || thirty_tokens > 0
        || summary.incomplete_request_count > 0;
    has_usage.then(|| ProviderLocalUsageSummary {
        today_cost: today.and_then(|t| t.cost_usd).and_then(non_zero_f64),
        thirty_day_cost: non_zero_f64(summary.total_cost_usd),
        thirty_day_tokens: non_zero_u64(thirty_tokens),
        period_cost: period_summary.and_then(|s| non_zero_f64(s.total_cost_usd)),
        period_tokens: period_summary.and_then(|s| non_zero_u64(total_tokens(provider_id, s))),
        reporting_period: period.raw(),
        latest_tokens: today.and_then(|t| non_zero_u64(t.tokens)),
        top_model: top_model(provider_id, summary),
        estimate_note: estimate_note_for(provider_id, summary, locale::current_language()),
        token_cost_updated_at_ms: current_unix_ms(),
        // The note sits under the selected-period totals, so count that window.
        incomplete_request_count: period_summary
            .and_then(|s| non_zero_u32(s.incomplete_request_count)),
    })
}

fn load_local_usage_summary(
    provider_id: &str,
    cancel: Option<&AtomicBool>,
) -> Option<ProviderLocalUsageSummary> {
    load_local_usage_summary_with_unknown_models(provider_id, cancel).0
}

fn load_local_usage_summary_with_unknown_models(
    provider_id: &str,
    cancel: Option<&AtomicBool>,
) -> (Option<ProviderLocalUsageSummary>, HashSet<String>) {
    if !cost_tracking_enabled() {
        return (None, HashSet::new());
    }
    let period = current_reporting_period();
    if provider_id == "muse" {
        let summary = if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            None
        } else {
            let report = crate::providers::muse::local_usage::scan(30, cancel);
            let period_report = muse_period_report(period, &report, cancel);
            muse_local_usage_summary(&report, &period_report, period, locale::current_language())
        };
        return (summary, HashSet::new());
    }
    let Some(thirty_day) = scan_local_cost(provider_id, CostReportingPeriod::Rolling(30), cancel)
    else {
        return (None, HashSet::new());
    };
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return (None, HashSet::new());
    }
    let today =
        scan_local_cost(provider_id, CostReportingPeriod::Rolling(1), cancel).unwrap_or_default();
    let period_summary = period_summary_for(provider_id, period, &thirty_day, cancel);
    let mut unknown_models: HashSet<String> = thirty_day
        .unknown_models
        .union(&today.unknown_models)
        .cloned()
        .collect();
    if let Some(period_summary) = period_summary.as_ref() {
        unknown_models.extend(period_summary.unknown_models.iter().cloned());
    }

    let thirty_day_tokens = total_tokens(provider_id, &thirty_day);
    let latest_tokens = total_tokens(provider_id, &today);
    let has_usage = thirty_day.sessions_count > 0
        || thirty_day.total_cost_usd > 0.0
        || thirty_day_tokens > 0
        || thirty_day.incomplete_request_count > 0;
    if !has_usage {
        return (None, unknown_models);
    }

    let lang = locale::current_language();
    (
        Some(ProviderLocalUsageSummary {
            today_cost: non_zero_f64(today.total_cost_usd),
            thirty_day_cost: non_zero_f64(thirty_day.total_cost_usd),
            thirty_day_tokens: non_zero_u64(thirty_day_tokens),
            period_cost: period_summary
                .as_ref()
                .and_then(|s| non_zero_f64(s.total_cost_usd)),
            period_tokens: period_summary
                .as_ref()
                .and_then(|s| non_zero_u64(total_tokens(provider_id, s))),
            reporting_period: period.raw(),
            latest_tokens: non_zero_u64(latest_tokens),
            top_model: top_model(provider_id, &thirty_day),
            estimate_note: estimate_note_for(provider_id, &thirty_day, lang),
            token_cost_updated_at_ms: current_unix_ms(),
            incomplete_request_count: period_summary
                .as_ref()
                .and_then(|s| non_zero_u32(s.incomplete_request_count)),
        }),
        unknown_models,
    )
}

/// The Muse report for the selected period, reusing the 30-day scan when the
/// selection is exactly the trailing 30 days.
pub fn muse_period_report(
    period: CostReportingPeriod,
    thirty_day: &crate::providers::muse::local_usage::Report,
    cancel: Option<&AtomicBool>,
) -> crate::providers::muse::local_usage::Report {
    if period == CostReportingPeriod::Rolling(30) {
        return thirty_day.clone();
    }
    crate::providers::muse::local_usage::scan(period.scan_days(Utc::now()), cancel)
}

pub fn muse_local_usage_summary(
    report: &crate::providers::muse::local_usage::Report,
    period_report: &crate::providers::muse::local_usage::Report,
    period: CostReportingPeriod,
    lang: codexbar_base::settings::Language,
) -> Option<ProviderLocalUsageSummary> {
    if !report.is_available() || !report.is_complete() {
        return None;
    }
    let total_tokens = report.total_tokens?;
    Some(ProviderLocalUsageSummary {
        today_cost: None,
        thirty_day_cost: None,
        thirty_day_tokens: Some(total_tokens),
        period_cost: None,
        period_tokens: period_report
            .is_complete()
            .then_some(period_report.total_tokens)
            .flatten(),
        reporting_period: period.raw(),
        latest_tokens: report.today_tokens,
        top_model: report.top_model.clone(),
        estimate_note: locale::get_text(lang, LocaleKey::PanelEstimatedFromLocalLogsMuse),
        token_cost_updated_at_ms: current_unix_ms(),
        incomplete_request_count: None,
    })
}

fn localized_estimate_note(provider_id: &str, lang: codexbar_base::settings::Language) -> String {
    match provider_id {
        "claude" => locale::get_text(lang, LocaleKey::PanelEstimatedFromLocalLogsClaude),
        _ => locale::get_text(lang, LocaleKey::PanelEstimatedFromLocalLogs),
    }
}

/// Recorded OpenCode spend is not a list-price estimate, so a summary that
/// includes it says so (upstream #4786 "Recorded spend").
fn estimate_note_for(
    provider_id: &str,
    summary: &CostSummary,
    lang: codexbar_base::settings::Language,
) -> String {
    if summary.recorded_cost_rows > 0 {
        locale::get_text(lang, LocaleKey::PanelEstimatedFromLocalLogsRecordedSpend)
    } else {
        localized_estimate_note(provider_id, lang)
    }
}

/// Codex "OpenCode local history" (upstream #4786). Only this history view
/// opts in; Usage & Spend keeps the default native-only scan.
pub fn codex_opencode_history_enabled() -> bool {
    codexbar_base::settings::Settings::load()
        .opencode_local_history_enabled(codexbar_base::core::ProviderId::Codex)
}

fn scan_local_cost(
    provider_id: &str,
    period: CostReportingPeriod,
    cancel: Option<&AtomicBool>,
) -> Option<CostSummary> {
    let scanner = CostScanner::for_period(period);
    match provider_id {
        "codex" => {
            let options = CostScanOptions {
                include_opencode_history: codex_opencode_history_enabled(),
                ..CostScanOptions::default()
            };
            Some(scanner.with_options(options).scan_codex_with_cancel(cancel))
        }
        "claude" => Some(scanner.scan_claude_with_cancel(cancel)),
        "pi" => Some(scanner.scan_pi_with_cancel(cancel)),
        "opencodego" => Some(scanner.scan_opencodego_with_cancel(cancel)),
        _ => None,
    }
}

pub fn total_tokens(provider_id: &str, summary: &CostSummary) -> u64 {
    summary.total_tokens_for_provider(provider_id)
}

fn non_zero_f64(value: f64) -> Option<f64> {
    (value > 0.0).then_some(value)
}

fn non_zero_u64(value: u64) -> Option<u64> {
    (value > 0).then_some(value)
}

fn non_zero_u32(value: u32) -> Option<u32> {
    (value > 0).then_some(value)
}

pub fn top_model(provider_id: &str, summary: &CostSummary) -> Option<String> {
    summary
        .by_model_tokens
        .iter()
        .max_by_key(|(_, counts)| counts.total_for_provider(provider_id))
        .map(|(model, _)| model.clone())
        .or_else(|| {
            summary
                .by_model
                .iter()
                .max_by(|a, b| a.1.total_cmp(b.1))
                .map(|(model, _)| model.clone())
        })
}

pub fn load_provider_local_usage_summary(provider_id: &str) -> Option<ProviderLocalUsageSummary> {
    load_local_usage_summary_cached(provider_id, None)
}

struct CachedLocalUsage {
    loaded_at: Instant,
    /// `CostReportingPeriod::identity` the entry was built for; a period or
    /// month change makes the entry stale before its TTL.
    period_identity: String,
    summary: Option<ProviderLocalUsageSummary>,
}

fn local_usage_period_identity() -> String {
    current_reporting_period().identity(Utc::now(), CostTimeZone::Local)
}

/// Cache a completed scan under the reporting window it actually used. The
/// summary timestamp preserves the month for month-to-date identities.
fn local_usage_summary_period_identity(summary: &ProviderLocalUsageSummary) -> Option<String> {
    let period = CostReportingPeriod::parse(&summary.reporting_period)?;
    let scanned_at = DateTime::<Utc>::from_timestamp_millis(summary.token_cost_updated_at_ms)?;
    Some(period.identity(scanned_at, CostTimeZone::Local))
}

fn local_usage_cache() -> &'static Mutex<HashMap<String, CachedLocalUsage>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedLocalUsage>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn clear_provider_local_usage_cache() {
    if let Ok(mut guard) = local_usage_cache().lock() {
        guard.clear();
    }
}

pub fn cached_provider_local_usage_summary(provider_id: &str) -> Option<ProviderLocalUsageSummary> {
    let Ok(guard) = local_usage_cache().lock() else {
        return None;
    };
    guard
        .get(provider_id)
        .and_then(|entry| entry.summary.clone())
}

pub async fn refresh_provider_local_usage_cache(provider_ids: Vec<String>) {
    if provider_ids.is_empty() {
        return;
    }

    let failure_provider_ids = provider_ids.clone();
    let scans = match tokio::task::spawn_blocking(move || {
        provider_ids
            .into_iter()
            .map(|provider_id| {
                let (summary, unknown_models) =
                    load_local_usage_summary_with_unknown_models(&provider_id, None);
                (provider_id, summary, unknown_models)
            })
            .collect::<Vec<_>>()
    })
    .await
    {
        Ok(scans) => scans,
        Err(err) => {
            tracing::warn!("Provider local usage refresh worker failed: {err}");
            for provider_id in failure_provider_ids {
                record_local_usage_fetch_failure(&provider_id, CostFetchFailure::Failed);
            }
            return;
        }
    };

    for (provider_id, mut summary, unknown_models) in scans {
        let pricing_provider = match provider_id.as_str() {
            "codex" => Some("openai"),
            "claude" => Some("anthropic"),
            _ => None,
        };
        if let Some(pricing_provider) = pricing_provider
            && codexbar_base::core::refresh_unknown_models_if_needed(
                pricing_provider,
                &unknown_models,
            )
            .await
        {
            let rescan_provider = provider_id.clone();
            summary = tokio::task::spawn_blocking(move || {
                load_local_usage_summary(&rescan_provider, None)
            })
            .await
            .unwrap_or(summary);
        }
        store_local_usage_summary_if_tracking(&provider_id, summary);
    }
}

pub fn load_local_usage_summary_cached(
    provider_id: &str,
    cancel: Option<&AtomicBool>,
) -> Option<ProviderLocalUsageSummary> {
    // Checked before the cache so an entry from before "Track costs" was
    // turned off is never served.
    if !cost_tracking_enabled() {
        return None;
    }
    let cache = local_usage_cache();
    let period_identity = local_usage_period_identity();
    if let Ok(guard) = cache.lock()
        && let Some(entry) = guard.get(provider_id)
        && entry.period_identity == period_identity
        && token_cost_cache_is_fresh(Some(entry.loaded_at), Instant::now(), LOCAL_USAGE_TTL)
    {
        return entry.summary.clone();
    }

    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return None;
    }

    let summary = load_local_usage_summary(provider_id, cancel);
    if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
        return None;
    }

    store_local_usage_summary_if_tracking(provider_id, summary.clone());
    summary
}

/// A scan can outlive a "Track costs" off switch, which clears the cache; drop
/// its result rather than refill the cache that the PowerToys pipe reads.
fn store_local_usage_summary_if_tracking(
    provider_id: &str,
    summary: Option<ProviderLocalUsageSummary>,
) {
    let tracking = summary.is_none() || cost_tracking_enabled();
    store_scanned_local_usage_summary(provider_id, summary, tracking);
}

fn store_scanned_local_usage_summary(
    provider_id: &str,
    summary: Option<ProviderLocalUsageSummary>,
    cost_tracking_enabled: bool,
) {
    if summary.is_some() && !cost_tracking_enabled {
        return;
    }
    store_local_usage_summary(provider_id, summary);
}

pub fn store_local_usage_summary(provider_id: &str, summary: Option<ProviderLocalUsageSummary>) {
    let period_identity = match summary.as_ref() {
        Some(summary) => {
            let Some(period_identity) = local_usage_summary_period_identity(summary) else {
                tracing::warn!("Skipping local usage cache entry with invalid period metadata");
                return;
            };
            period_identity
        }
        None => local_usage_period_identity(),
    };
    if let Ok(mut guard) = local_usage_cache().lock() {
        guard.insert(
            provider_id.to_string(),
            CachedLocalUsage {
                loaded_at: Instant::now(),
                period_identity,
                summary,
            },
        );
    }
}

pub fn record_local_usage_fetch_failure(provider_id: &str, failure: CostFetchFailure) {
    let loaded_at = if cost_fetch_failure_allows_early_retry(failure) {
        Instant::now() - LOCAL_USAGE_TTL - Duration::from_secs(1)
    } else {
        Instant::now()
    };
    let period_identity = local_usage_period_identity();
    if let Ok(mut guard) = local_usage_cache().lock() {
        guard.insert(
            provider_id.to_string(),
            CachedLocalUsage {
                loaded_at,
                period_identity,
                summary: None,
            },
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(
    dead_code,
    reason = "chart command helper reserved for future dashboard integration"
)]
pub enum CostFetchFailure {
    Failed,
    TimedOut,
}

pub fn token_cost_cache_is_fresh(loaded_at: Option<Instant>, now: Instant, ttl: Duration) -> bool {
    loaded_at
        .and_then(|loaded| now.checked_duration_since(loaded))
        .map(|age| age <= ttl)
        .unwrap_or(false)
}

fn cost_fetch_failure_allows_early_retry(failure: CostFetchFailure) -> bool {
    !matches!(failure, CostFetchFailure::TimedOut)
}

fn current_unix_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;
