//! Provider chart data commands and DTOs.
//!
//! Cost history comes from the shared JSONL cost scanner and is available for
//! every provider. Credits history + usage breakdowns currently only apply to
//! the Codex / OpenAI dashboard cache and require an `account_email` to scope
//! reads to the right cached bundle.

use crate::commands::bridge::RateWindowSnapshot;
use crate::state::AppState;
use codexbar::core::OpenAIDashboardCacheStore;
use codexbar::cost_scanner::{
    add_opencode_history_to_codex_daily, get_daily_cost_history, get_daily_token_history,
};
pub(crate) use codexbar::local_usage_summary::{
    CostFetchFailure, ProviderLocalUsageSummary, cached_provider_local_usage_summary,
    clear_provider_local_usage_cache, codex_opencode_history_enabled, cost_tracking_enabled,
    current_reporting_period, grok_local_usage_summary, grok_period_summary,
    grok_token_history_slots, load_local_usage_summary_cached, load_provider_local_usage_summary,
    local_usage_summary_from_cost_summary, muse_local_usage_summary, muse_period_report,
    period_summary_for, record_local_usage_fetch_failure, refresh_provider_local_usage_cache,
    store_local_usage_summary,
};
use codexbar::locale;
use codexbar::providers::muse::local_usage as muse_local_usage;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

#[cfg(test)]
pub(crate) fn cache_provider_local_usage_summary_for_test(
    provider_id: &str,
    summary: Option<ProviderLocalUsageSummary>,
) {
    codexbar::local_usage_summary::store_local_usage_summary(provider_id, summary);
}

/// A single (date, value) point for cost or credits history charts.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct DailyCostPoint {
    pub date: String,
    pub value: Option<f64>,
    /// Claude requests that only produced a preliminary proxy usage row that
    /// day (upstream 0.60.5 #3688). Omitted when zero or not applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub incomplete_request_count: Option<u32>,
    /// Grok or Muse requests that day with no known price: `value` leaves
    /// their cost out. Omitted when zero or not applicable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub unpriced_request_count: Option<u32>,
}

impl DailyCostPoint {
    /// A local-log day whose `value` covers only the requests with a price.
    fn local_estimate(date: &str, value: Option<f64>, unpriced: u32) -> Self {
        Self {
            date: date.to_string(),
            value,
            incomplete_request_count: None,
            unpriced_request_count: (unpriced > 0).then_some(unpriced),
        }
    }
}

/// A single (date, tokens) point for the Tokens chart mode (upstream 0.50.0
/// #2930 — exact local token totals).
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct DailyTokenPoint {
    pub date: String,
    #[ts(type = "number")]
    pub tokens: u64,
}

/// A single service's usage within a day for the stacked usage breakdown chart.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ServiceUsagePoint {
    pub service: String,
    pub credits_used: f64,
}

/// One day's stacked usage breakdown.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct DailyUsageBreakdown {
    pub day: String,
    pub services: Vec<ServiceUsagePoint>,
    pub total_credits_used: f64,
}

/// One display-only quota-window history row.  Completeness is tracked per
/// metric so a known token subtotal never makes an unknown cost look exact.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindowHistoryPoint {
    pub offset: usize,
    pub start: String,
    pub end: String,
    #[ts(type = "number | null")]
    pub total_tokens: Option<u64>,
    pub total_cost_usd: Option<f64>,
    pub tokens_are_complete: bool,
    pub cost_is_complete: bool,
    pub entry_count: usize,
    pub boundaries_are_estimated: bool,
}

/// Provider-scoped quota-window history carried alongside the existing chart
/// data.  It never participates in the live provider snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct QuotaWindowHistoryBridge {
    pub provider_id: String,
    pub account_scope: Option<String>,
    pub windows: Vec<QuotaWindowHistoryPoint>,
    pub history_coverage_established: bool,
}

/// Full chart data bundle for one provider.
#[derive(Debug, Clone, Serialize, Deserialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ProviderChartData {
    pub provider_id: String,
    pub cost_history: Vec<DailyCostPoint>,
    pub credits_history: Vec<DailyCostPoint>,
    pub usage_breakdown: Vec<DailyUsageBreakdown>,
    pub local_usage: Option<ProviderLocalUsageSummary>,
    /// Daily exact local token totals for the Tokens mode; incomplete
    /// backfill keeps the marker true so the UI can show "Refreshing".
    pub tokens_history: Vec<DailyTokenPoint>,
    pub tokens_incomplete: bool,
    /// The Grok or Muse log scan behind `cost_history` did not finish. Other
    /// providers leave it false: Codex's `tokens_incomplete` also counts idle
    /// days, so it says nothing about costs.
    #[serde(default)]
    pub cost_incomplete: bool,
    #[serde(default)]
    pub quota_window_history: Option<QuotaWindowHistoryBridge>,
}

#[tauri::command]
pub async fn get_provider_chart_data(
    state: tauri::State<'_, std::sync::Mutex<AppState>>,
    provider_id: String,
    account_email: Option<String>,
) -> Result<ProviderChartData, String> {
    let fallback_provider_id = provider_id.clone();
    let (weekly_window, cached_account_email) =
        current_history_context(&state, &provider_id).unwrap_or((None, None));
    let account_email = account_email.or(cached_account_email);
    let cancel = register_chart_scan(&provider_id);
    tauri::async_runtime::spawn_blocking(move || {
        build_provider_chart_data_with_cancel(
            provider_id,
            account_email,
            Some(cancel),
            weekly_window,
        )
    })
    .await
    .map(Ok)
    .unwrap_or_else(|err| {
        tracing::warn!("Provider chart data worker failed: {}", err);
        Ok(ProviderChartData::empty(fallback_provider_id))
    })
}

#[tauri::command]
pub async fn get_provider_local_usage_summary(
    provider_id: String,
) -> Option<ProviderLocalUsageSummary> {
    let failure_provider_id = provider_id.clone();
    tauri::async_runtime::spawn_blocking(move || load_provider_local_usage_summary(&provider_id))
        .await
        .unwrap_or_else(|err| {
            tracing::warn!("Provider local usage worker failed: {}", err);
            record_local_usage_fetch_failure(&failure_provider_id, CostFetchFailure::Failed);
            None
        })
}

#[cfg(test)]
pub(crate) fn build_provider_chart_data(
    provider_id: String,
    account_email: Option<String>,
) -> ProviderChartData {
    build_provider_chart_data_with_cancel(provider_id, account_email, None, None)
}

/// Builds the chart snapshot on the right side of the local scans. Claude's
/// cost, token and local-usage series come from its snapshot, so it is built
/// first and handed to `local_scan`. Every other snapshot is built after: the
/// Codex quota-window history reads the cost cache that the scan writes, and
/// building it first left a cold start with no current-window totals.
fn snapshot_around_local_scan<S, L>(
    snapshot_feeds_scan: bool,
    build_snapshot: impl FnOnce() -> Option<S>,
    local_scan: impl FnOnce(Option<&S>) -> L,
) -> (Option<S>, L) {
    if snapshot_feeds_scan {
        let snapshot = build_snapshot();
        let local = local_scan(snapshot.as_ref());
        (snapshot, local)
    } else {
        let local = local_scan(None);
        (build_snapshot(), local)
    }
}

/// Whether the cost bars leave requests out. Only for Grok and Muse is
/// `tokens_incomplete` the log scan's own coverage; elsewhere it can be set
/// while the costs are whole.
fn cost_history_incomplete(provider_id: &str, tokens_incomplete: bool) -> bool {
    tokens_incomplete && matches!(provider_id, "grok" | "muse")
}

fn build_provider_chart_data_with_cancel(
    provider_id: String,
    account_email: Option<String>,
    cancel: Option<Arc<AtomicBool>>,
    weekly_window: Option<RateWindowSnapshot>,
) -> ProviderChartData {
    if !cost_tracking_enabled() {
        // Track costs off: no local log scan, so no cost, token, local-usage or
        // quota-window history (all read local logs). OpenAI dashboard data is
        // fetched from the web and stays.
        let (credits_history, usage_breakdown) =
            load_openai_dashboard_chart_data(&provider_id, account_email.as_deref());
        return ProviderChartData {
            credits_history,
            usage_breakdown,
            ..ProviderChartData::empty(provider_id)
        };
    }
    let live_window = weekly_window
        .as_ref()
        .map(RateWindowSnapshot::to_rate_window);
    let build_snapshot = || {
        codexbar::providers::chart::build_chart_snapshot(
            &provider_id,
            account_email.as_deref(),
            live_window.as_ref(),
            cancel.as_deref(),
        )
    };
    let (provider_snapshot, (cost_history, tokens_history, tokens_incomplete, local_usage)) =
        snapshot_around_local_scan(provider_id == "claude", build_snapshot, |claude_snapshot| {
            if let Some(snapshot) = claude_snapshot {
                let cost_history = snapshot
                    .daily_cost
                    .iter()
                    .cloned()
                    .map(|(date, value)| {
                        let incomplete_request_count = snapshot
                            .daily_incomplete
                            .iter()
                            .find(|(day, _)| *day == date)
                            .map(|(_, count)| *count);
                        DailyCostPoint {
                            date,
                            value,
                            incomplete_request_count,
                            unpriced_request_count: None,
                        }
                    })
                    .collect();
                let tokens_history = snapshot
                    .daily_tokens
                    .iter()
                    .cloned()
                    .map(|(date, tokens)| DailyTokenPoint { date, tokens })
                    .collect();
                let period = current_reporting_period();
                let local_usage = snapshot.local_summary.as_ref().and_then(|summary| {
                    let period_summary =
                        period_summary_for(&provider_id, period, summary, cancel.as_deref());
                    local_usage_summary_from_cost_summary(
                        &provider_id,
                        summary,
                        period,
                        period_summary.as_ref(),
                        snapshot.today.as_ref(),
                    )
                });
                store_local_usage_summary(&provider_id, local_usage.clone());
                (
                    cost_history,
                    tokens_history,
                    snapshot.tokens_incomplete,
                    local_usage,
                )
            } else if provider_id == "muse" {
                if cancel
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed))
                {
                    (Vec::new(), Vec::new(), true, None)
                } else {
                    let report = muse_local_usage::scan(30, cancel.as_deref());
                    let cost_history = report
                        .daily
                        .iter()
                        .map(|day| {
                            DailyCostPoint::local_estimate(
                                &day.day,
                                day.cost_usd,
                                day.unpriced_count,
                            )
                        })
                        .collect();
                    let tokens_history = muse_local_usage::token_history_slots(&report, 30)
                        .into_iter()
                        .map(|(date, tokens)| DailyTokenPoint { date, tokens })
                        .collect();
                    let period = current_reporting_period();
                    let period_report = muse_period_report(period, &report, cancel.as_deref());
                    let local_usage = muse_local_usage_summary(
                        &report,
                        &period_report,
                        period,
                        locale::current_language(),
                    );
                    (
                        cost_history,
                        tokens_history,
                        !report.is_complete(),
                        local_usage,
                    )
                }
            } else if provider_id == "grok" {
                if cancel
                    .as_ref()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed))
                {
                    (Vec::new(), Vec::new(), true, None)
                } else {
                    let report = codexbar::providers::grok::local_sessions::summarize(30);
                    let today = codexbar::providers::grok::local_sessions::summarize(1);
                    let cost_history = report
                        .daily
                        .iter()
                        .map(|day| {
                            DailyCostPoint::local_estimate(
                                &day.day,
                                day.cost_usd,
                                day.unpriced_count,
                            )
                        })
                        .collect();
                    let tokens_history = grok_token_history_slots(&report, 30)
                        .into_iter()
                        .map(|(date, tokens)| DailyTokenPoint { date, tokens })
                        .collect();
                    let period = current_reporting_period();
                    let period_report = grok_period_summary(period, &report, cancel.as_deref());
                    let local_usage = grok_local_usage_summary(
                        &report,
                        &today,
                        &period_report,
                        period,
                        locale::current_language(),
                    );
                    (
                        cost_history,
                        tokens_history,
                        report.coverage != codexbar::spend_contract::LocalHistoryCoverage::Complete,
                        local_usage,
                    )
                }
            } else {
                let mut raw_cost = get_daily_cost_history(&provider_id, 30);
                let (mut raw_tokens, mut tokens_incomplete) =
                    get_daily_token_history(&provider_id, 30);
                if provider_id == "codex" && codex_opencode_history_enabled() {
                    tokens_incomplete |=
                        add_opencode_history_to_codex_daily(&mut raw_cost, &mut raw_tokens);
                }
                let cost_history: Vec<DailyCostPoint> = raw_cost
                    .into_iter()
                    .map(|(date, value)| DailyCostPoint {
                        date,
                        value,
                        incomplete_request_count: None,
                        unpriced_request_count: None,
                    })
                    .collect();

                let tokens_history: Vec<DailyTokenPoint> = raw_tokens
                    .into_iter()
                    .map(|(date, tokens)| DailyTokenPoint { date, tokens })
                    .collect();
                let local_usage = if cancel
                    .as_deref()
                    .is_some_and(|flag| flag.load(Ordering::Relaxed))
                {
                    None
                } else {
                    load_local_usage_summary_cached(&provider_id, cancel.as_deref())
                };
                (cost_history, tokens_history, tokens_incomplete, local_usage)
            }
        });

    let (credits_history, usage_breakdown) =
        load_openai_dashboard_chart_data(&provider_id, account_email.as_deref());

    let quota_window_history = provider_snapshot
        .as_ref()
        .and_then(|snapshot| snapshot.quota_window_history.as_ref())
        .map(map_quota_window_history);

    let cost_incomplete = cost_history_incomplete(&provider_id, tokens_incomplete);

    ProviderChartData {
        provider_id,
        cost_history,
        credits_history,
        usage_breakdown,
        local_usage,
        tokens_history,
        tokens_incomplete,
        cost_incomplete,
        quota_window_history,
    }
}

impl ProviderChartData {
    fn empty(provider_id: String) -> Self {
        Self {
            provider_id,
            cost_history: Vec::new(),
            credits_history: Vec::new(),
            usage_breakdown: Vec::new(),
            local_usage: None,
            tokens_history: Vec::new(),
            tokens_incomplete: false,
            cost_incomplete: false,
            quota_window_history: None,
        }
    }
}

fn current_history_context(
    state: &tauri::State<'_, std::sync::Mutex<AppState>>,
    provider_id: &str,
) -> Option<(Option<RateWindowSnapshot>, Option<String>)> {
    let guard = state.lock().ok()?;
    let snapshot = guard
        .provider_cache
        .iter()
        .find(|snapshot| snapshot.provider_id.eq_ignore_ascii_case(provider_id))?;
    let weekly_window = snapshot.secondary.clone().or_else(|| {
        snapshot
            .primary
            .window_minutes
            .filter(|minutes| *minutes >= 7 * 24 * 60)
            .map(|_| snapshot.primary.clone())
    });
    Some((weekly_window, snapshot.account_email.clone()))
}

fn map_quota_window_history(
    history: &codexbar::providers::chart::QuotaWindowHistorySnapshot,
) -> QuotaWindowHistoryBridge {
    QuotaWindowHistoryBridge {
        provider_id: history.provider_id.clone(),
        account_scope: history.account_scope.clone(),
        windows: history
            .windows
            .iter()
            .map(|window| QuotaWindowHistoryPoint {
                offset: window.offset,
                start: window.start.to_rfc3339(),
                end: window.end.to_rfc3339(),
                total_tokens: window.total_tokens,
                total_cost_usd: window.total_cost_usd,
                tokens_are_complete: window.tokens_are_complete,
                cost_is_complete: window.cost_is_complete,
                entry_count: window.entry_count,
                boundaries_are_estimated: window.boundaries_are_estimated,
            })
            .collect(),
        history_coverage_established: history.history_coverage_established,
    }
}

fn active_chart_scans() -> &'static Mutex<HashMap<String, Arc<AtomicBool>>> {
    static ACTIVE: OnceLock<Mutex<HashMap<String, Arc<AtomicBool>>>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn register_chart_scan(provider_id: &str) -> Arc<AtomicBool> {
    let next = Arc::new(AtomicBool::new(false));
    if let Ok(mut active) = active_chart_scans().lock()
        && let Some(previous) = active.insert(provider_id.to_string(), next.clone())
    {
        previous.store(true, Ordering::Relaxed);
    }
    next
}

fn load_openai_dashboard_chart_data(
    provider_id: &str,
    account_email: Option<&str>,
) -> (Vec<DailyCostPoint>, Vec<DailyUsageBreakdown>) {
    if provider_id != "codex" && provider_id != "openai" {
        return (Vec::new(), Vec::new());
    }

    let Some(account_email) = account_email else {
        return (Vec::new(), Vec::new());
    };

    let Some(cache) = OpenAIDashboardCacheStore::load() else {
        return (Vec::new(), Vec::new());
    };

    if !cache.account_email.eq_ignore_ascii_case(account_email) {
        return (Vec::new(), Vec::new());
    }

    let snapshot = &cache.snapshot;

    let breakdown_source = if !snapshot.daily_breakdown.is_empty() {
        &snapshot.daily_breakdown
    } else if !snapshot.usage_breakdown.is_empty() {
        &snapshot.usage_breakdown
    } else {
        return (Vec::new(), Vec::new());
    };

    let credits_history: Vec<DailyCostPoint> = breakdown_source
        .iter()
        .map(|d| DailyCostPoint {
            date: d.day.clone(),
            value: Some(d.total_credits_used),
            incomplete_request_count: None,
            unpriced_request_count: None,
        })
        .collect();

    let usage_breakdown: Vec<DailyUsageBreakdown> = snapshot
        .usage_breakdown
        .iter()
        .map(|d| DailyUsageBreakdown {
            day: d.day.clone(),
            services: d
                .services
                .iter()
                .map(|s| ServiceUsagePoint {
                    service: s.service.clone(),
                    credits_used: s.credits_used,
                })
                .collect(),
            total_credits_used: d.total_credits_used,
        })
        .collect();

    (credits_history, usage_breakdown)
}

#[cfg(test)]
pub(crate) fn load_openai_dashboard_chart_data_for_test(
    provider_id: &str,
    account_email: Option<&str>,
) -> (Vec<DailyCostPoint>, Vec<DailyUsageBreakdown>) {
    load_openai_dashboard_chart_data(provider_id, account_email)
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod snapshot_order_tests {
    use super::snapshot_around_local_scan;
    use std::cell::RefCell;

    #[test]
    fn codex_snapshot_reads_the_cost_cache_the_scan_just_wrote() {
        let cost_cache: RefCell<Option<&str>> = RefCell::new(None);
        let calls = RefCell::new(Vec::new());
        let (snapshot, local) = snapshot_around_local_scan(
            false,
            || {
                calls.borrow_mut().push("snapshot");
                Some(format!(
                    "current window {}",
                    cost_cache.borrow().unwrap_or("—")
                ))
            },
            |seen: Option<&String>| {
                calls.borrow_mut().push("scan");
                assert_eq!(seen, None);
                *cost_cache.borrow_mut() = Some("$2.65 · 1.8M");
                "30d $24.12"
            },
        );
        assert_eq!(*calls.borrow(), vec!["scan", "snapshot"]);
        assert_eq!(snapshot.as_deref(), Some("current window $2.65 · 1.8M"));
        assert_eq!(local, "30d $24.12");
    }

    #[test]
    fn claude_snapshot_is_built_first_and_feeds_the_scan() {
        let calls = RefCell::new(Vec::new());
        let (snapshot, local) = snapshot_around_local_scan(
            true,
            || {
                calls.borrow_mut().push("snapshot");
                Some(1.99_f64)
            },
            |seen: Option<&f64>| {
                calls.borrow_mut().push("scan");
                seen.copied()
            },
        );
        assert_eq!(*calls.borrow(), vec!["snapshot", "scan"]);
        assert_eq!(snapshot, Some(1.99));
        assert_eq!(local, Some(1.99));
    }

    #[test]
    fn a_provider_without_a_snapshot_still_gets_its_scan() {
        let (snapshot, local) =
            snapshot_around_local_scan(false, || None::<u8>, |_seen: Option<&u8>| 30_usize);
        assert_eq!(snapshot, None);
        assert_eq!(local, 30);
    }
}
