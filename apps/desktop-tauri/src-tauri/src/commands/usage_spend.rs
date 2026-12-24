//! Usage & Spend settings tab: 7-day / 30-day compat columns plus the
//! selected reporting period (History window).

use chrono::Utc;
use codexbar::cost_reporting_period::{CostReportingPeriod, CostTimeZone};
use codexbar::cost_scanner::{
    CostScanner, TOKEN_ACTIVITY_DAYS, TokenActivityDay, daily_token_activity,
};
use codexbar::spend_contract::{
    SpendContract, SpendModelRow, build_contract_from_period_summary, build_local_spend_contract,
    build_local_spend_contract_for_period, build_local_spend_contract_from_summary,
};
use codexbar::spend_model_ranking::{SpendModelCurrencyGroup, SpendModelSource};
use codexbar::spend_trend::SpendTrend;
use serde::Serialize;
use tauri::State;

use super::ProviderUsageSnapshot;
use crate::state::AppState;
use std::collections::{BTreeSet, HashMap};
use std::sync::{Condvar, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

mod build;
use build::{
    PeriodModelSource, build_usage_spend_summary, cost_tracking_off_summary, model_groups_for_view,
};
#[cfg(test)]
use build::{
    antigravity_spend_values, cached_spend, include_in_shared_overview, period_cost_from_daily,
    selected_period_scan,
};

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct UsageSpendDailyPoint {
    pub day: String,
    pub amount: f64,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct UsageSpendRow {
    pub provider_id: String,
    pub display_name: String,
    pub seven_day: Option<f64>,
    pub thirty_day: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub seven_day_estimate: Option<codexbar::spend_contract::LocalCostEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub thirty_day_estimate: Option<codexbar::spend_contract::LocalCostEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub period_estimate: Option<codexbar::spend_contract::LocalCostEstimate>,
    #[ts(type = "number | null")]
    pub seven_day_tokens: Option<u64>,
    #[ts(type = "number | null")]
    pub thirty_day_tokens: Option<u64>,
    /// The token figure is a floor from an incomplete scan ("at least N").
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub seven_day_tokens_lower_bound: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub thirty_day_tokens_lower_bound: bool,
    /// Cost over the selected reporting period (History window).
    pub period_cost: Option<f64>,
    /// True when the selected period's local history has no complete total
    /// (unpriced/unmetered requests or a partial scan).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub period_cost_is_partial: bool,
    /// Tokens over the selected reporting period.
    #[ts(type = "number | null")]
    pub period_tokens: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub period_tokens_lower_bound: bool,
    pub currency: String,
    pub source: String,
    /// Included in the shared Overview spend denominator.
    pub included_in_overview: bool,
    #[serde(default)]
    pub daily: Vec<UsageSpendDailyPoint>,
    /// F8 (upstream 0.48.0): true when the totals are served from a stale cache
    /// while a background re-scan rebuilds the artifact. Frontend shows a
    /// "refreshing" indicator.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub refreshing: bool,
    /// ISO 8601 timestamp of the stale snapshot (when `refreshing` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub stale_updated_at: Option<String>,
}

#[derive(Debug, Clone)]
struct SpendValues {
    seven_day: Option<f64>,
    thirty_day: Option<f64>,
    seven_day_tokens: Option<u64>,
    thirty_day_tokens: Option<u64>,
    period_cost: Option<f64>,
    period_tokens: Option<u64>,
    source: String,
    refreshing: bool,
    stale_updated_at: Option<String>,
    /// Model rows the provider's period scan already produced, moved into
    /// `period_model_sources` by the caller after the match.
    model_source: Option<PeriodModelSource>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct UsageSpendSummary {
    pub rows: Vec<UsageSpendRow>,
    pub contract: SpendContract,
    /// Raw reporting period the rows' `period*` columns were built for.
    pub reporting_period: String,
    pub reporting_day: String,
    pub dashboard_timezone: String,
    /// False when "Track costs" is off: nothing was scanned and the summary
    /// is empty, so the pane shows "Cost tracking is off".
    pub cost_tracking_enabled: bool,
    /// The last year of per-day tokens for each local-log row, independent of
    /// the selected period; feeds the token activity grid.
    pub token_activity: Vec<TokenActivitySource>,
    /// Per-source spend series for the trend explorer; absent while
    /// "Track costs" is off.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub trend: Option<SpendTrend>,
    /// Cross-provider Models view: one ranked group per currency, built from
    /// the model rows the period scans already produced.
    pub model_groups: Vec<SpendModelCurrencyGroup>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct TokenActivitySource {
    pub provider_id: String,
    pub days: Vec<TokenActivityDay>,
}

/// Rows whose local logs can establish per-day coverage, keeping only those
/// the pane lists. Pi stays out: its rows can also be projected into Codex or
/// Claude, which would count the same usage twice.
fn token_activity_sources(
    provider_ids: &BTreeSet<String>,
    codex: Vec<TokenActivityDay>,
    claude: Vec<TokenActivityDay>,
) -> Vec<TokenActivitySource> {
    [("codex", codex), ("claude", claude)]
        .into_iter()
        .filter(|(id, days)| provider_ids.contains(*id) && !days.is_empty())
        .map(|(id, days)| TokenActivitySource {
            provider_id: id.to_string(),
            days,
        })
        .collect()
}

#[derive(Debug, Clone)]
struct CachedUsageSpendSummary {
    key: String,
    summary: UsageSpendSummary,
    /// Unfiltered by hidden sources; the hidden list is applied on each read.
    model_sources: Vec<SpendModelSource>,
    refresh_owner: Option<UsageSpendRefreshOwner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UsageSpendRefreshPhase {
    Indexing,
    Paused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct UsageSpendRefreshOwner {
    generation: u64,
    scope: String,
}

#[derive(Default)]
struct UsageSpendCoordinator {
    next_generation: u64,
    current: Option<(UsageSpendRefreshOwner, UsageSpendRefreshPhase)>,
    cache: Option<CachedUsageSpendSummary>,
    /// A summary build (a full local-log scan) is running. Only one runs at a
    /// time: the tray Overview asks again on every `provider-updated` event and
    /// the cache key moves with every provider refresh, so without this guard
    /// slow builds stacked up until the blocking pool and memory ran out.
    building: bool,
}

/// What a request does about the shared summary build.
#[derive(Debug)]
enum UsageSpendBuildClaim {
    /// Serve this summary without scanning.
    Reuse(Box<BuiltUsageSpendSummary>),
    /// This request now owns the build slot and must release it.
    Build,
    /// Another build is running and does not serve this request; wait for it
    /// to finish, then claim again.
    Wait,
}

/// Longest a request waits for another build before giving up.
const USAGE_SPEND_BUILD_WAIT: Duration = Duration::from_secs(10 * 60);

/// Signalled whenever the build slot is released.
static USAGE_SPEND_BUILD_FINISHED: Condvar = Condvar::new();

/// Releases the build slot when the build ends, including by panic.
struct UsageSpendBuildSlot;

impl Drop for UsageSpendBuildSlot {
    fn drop(&mut self) {
        let mut coordinator = usage_spend_coordinator()
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        coordinator.release_build();
        drop(coordinator);
        USAGE_SPEND_BUILD_FINISHED.notify_all();
    }
}

impl UsageSpendCoordinator {
    fn begin(&mut self, scope: String) -> UsageSpendRefreshOwner {
        self.next_generation = self.next_generation.wrapping_add(1).max(1);
        let owner = UsageSpendRefreshOwner {
            generation: self.next_generation,
            scope,
        };
        self.current = Some((owner.clone(), UsageSpendRefreshPhase::Indexing));
        owner
    }

    fn pause(&mut self, owner: &UsageSpendRefreshOwner) {
        if let Some((current, phase)) = self.current.as_mut()
            && current == owner
            && *phase == UsageSpendRefreshPhase::Indexing
        {
            *phase = UsageSpendRefreshPhase::Paused;
        }
    }

    fn is_current(&self, owner: &UsageSpendRefreshOwner) -> bool {
        self.current
            .as_ref()
            .is_some_and(|(current, _)| current == owner)
    }

    fn clear_if_indexing(&mut self, owner: &UsageSpendRefreshOwner) -> bool {
        let Some((current, phase)) = self.current.as_ref() else {
            return false;
        };
        if current != owner || *phase != UsageSpendRefreshPhase::Indexing {
            return false;
        }
        self.current = None;
        true
    }

    /// The cached summary for `key`, unless the caller forces a rebuild.
    fn reusable(&self, key: &str, force_refresh: bool) -> Option<&CachedUsageSpendSummary> {
        self.cache
            .as_ref()
            .filter(|existing| !force_refresh && existing.key == key)
    }

    /// Decide whether this request reuses a summary, builds one, or waits.
    ///
    /// While a build runs, a request that is not forced gets the last summary
    /// when only the provider snapshots differ (stale while revalidate),
    /// instead of queueing a second full scan. A summary built for another
    /// day, period or privacy setting is never served; such a request waits
    /// for the build and then builds its own. The stale summary carries no
    /// refresh owner, so it can never clear the indexing state of the build
    /// that produced it.
    fn claim_build(&mut self, key: &str, force_refresh: bool) -> UsageSpendBuildClaim {
        if let Some(existing) = self.reusable(key, force_refresh) {
            return UsageSpendBuildClaim::Reuse(Box::new(BuiltUsageSpendSummary {
                key: existing.key.clone(),
                summary: existing.summary.clone(),
                model_sources: existing.model_sources.clone(),
                refresh_owner: existing.refresh_owner.clone(),
            }));
        }
        if self.building {
            if !force_refresh
                && let Some(existing) = self
                    .cache
                    .as_ref()
                    .filter(|existing| key_scope(&existing.key) == key_scope(key))
            {
                return UsageSpendBuildClaim::Reuse(Box::new(BuiltUsageSpendSummary {
                    key: existing.key.clone(),
                    summary: existing.summary.clone(),
                    model_sources: existing.model_sources.clone(),
                    refresh_owner: None,
                }));
            }
            return UsageSpendBuildClaim::Wait;
        }
        self.building = true;
        UsageSpendBuildClaim::Build
    }

    fn release_build(&mut self) {
        self.building = false;
    }
}

static USAGE_SPEND_COORDINATOR: OnceLock<Mutex<UsageSpendCoordinator>> = OnceLock::new();

fn usage_spend_coordinator() -> &'static Mutex<UsageSpendCoordinator> {
    USAGE_SPEND_COORDINATOR.get_or_init(|| Mutex::new(UsageSpendCoordinator::default()))
}

fn clear_summary_refreshing(summary: &mut UsageSpendSummary) {
    for row in &mut summary.rows {
        row.refreshing = false;
        row.stale_updated_at = None;
    }
}

fn summary_is_refreshing(summary: &UsageSpendSummary) -> bool {
    summary.rows.iter().any(|row| row.refreshing)
}

fn mark_refresh_paused_if_codex_scan_paused(
    coordinator: &mut UsageSpendCoordinator,
    owner: &UsageSpendRefreshOwner,
    refreshing: bool,
    codex_scan_pause_reason: Option<&codexbar::core::CodexScanPauseReason>,
) {
    if refreshing && codex_scan_pause_reason.is_some() {
        coordinator.pause(owner);
    }
}

/// Retire an invalidated owner without allowing it to clear a replacement.
fn clear_usage_spend_refresh_if_owned(owner: &UsageSpendRefreshOwner) {
    let Ok(mut coordinator) = usage_spend_coordinator().lock() else {
        return;
    };
    if !coordinator.clear_if_indexing(owner) {
        return;
    }
    if let Some(existing) = coordinator.cache.as_mut()
        && existing.refresh_owner.as_ref() == Some(owner)
    {
        clear_summary_refreshing(&mut existing.summary);
        existing.refresh_owner = None;
    }
}

#[derive(Debug)]
struct BuiltUsageSpendSummary {
    key: String,
    summary: UsageSpendSummary,
    model_sources: Vec<SpendModelSource>,
    refresh_owner: Option<UsageSpendRefreshOwner>,
}

#[tauri::command]
pub async fn get_usage_spend_summary(
    state: State<'_, Mutex<AppState>>,
    period: Option<String>,
    force_refresh: Option<bool>,
) -> Result<UsageSpendSummary, String> {
    let cached = {
        let guard = state.lock().map_err(|e| e.to_string())?;
        guard.provider_cache.clone()
    };

    // An explicit `period` wins; otherwise use the saved History window.
    let settings = codexbar::settings::Settings::load();
    let period =
        CostReportingPeriod::resolve_request(period.as_deref(), settings.cost_reporting_period);
    // Checked before any cache read, so a summary built while tracking was on
    // is never served after it is turned off.
    if !settings.cost_usage_enabled {
        return Ok(cost_tracking_off_summary(period));
    }
    let force_refresh = force_refresh.unwrap_or(false);
    refresh_opencodex_pricing_before_build(&cached, period, force_refresh).await;
    let built = tauri::async_runtime::spawn_blocking(move || {
        build_usage_spend_summary_cached(&cached, period, force_refresh)
    })
    .await
    .map_err(|e| format!("usage spend worker failed: {e}"))??;
    let current_cached = state
        .lock()
        .map_err(|e| e.to_string())
        .map(|guard| guard.provider_cache.clone())?;
    let current_settings = codexbar::settings::Settings::load();
    let current_key = usage_spend_cache_key(&current_cached, period, &current_settings);
    // Hidden sources are not part of the cache key. The Models view is ranked from
    // the cached sources on every read, so a hidden-list change never rescans.
    let model_groups = model_groups_for_view(
        &built.model_sources,
        &current_settings.spend_dashboard_hidden_source_ids,
    );
    if current_key != built.key {
        if let Some(owner) = built.refresh_owner.as_ref() {
            clear_usage_spend_refresh_if_owned(owner);
        }
        let mut summary = built.summary;
        clear_summary_refreshing(&mut summary);
        summary.model_groups = model_groups;
        return Ok(summary);
    }
    let mut summary = built.summary;
    summary.model_groups = model_groups;
    Ok(summary)
}

/// Refreshes models.dev prices for the OpenCodex ledger when this request
/// will rebuild the summary (upstream 0.60.4 fresh-load refresh). A cached
/// summary read never starts network work.
async fn refresh_opencodex_pricing_before_build(
    cached: &[ProviderUsageSnapshot],
    period: CostReportingPeriod,
    force_refresh: bool,
) {
    let settings = codexbar::settings::Settings::load();
    if !settings.open_codex_usage_logs_enabled {
        return;
    }
    let key = usage_spend_cache_key(cached, period, &settings);
    let rebuilds = usage_spend_coordinator()
        .lock()
        .is_ok_and(|coordinator| coordinator.reusable(&key, force_refresh).is_none());
    if rebuilds {
        codexbar::spend_contract::refresh_opencodex_pricing_if_needed().await;
    }
}

#[tauri::command]
pub fn write_usage_spend_export(path: String, payload: String) -> Result<(), String> {
    const MAX_EXPORT_BYTES: usize = 8 * 1024 * 1024;
    let path = path.trim();
    if path.is_empty() {
        return Err("Export path must not be empty".to_string());
    }
    if payload.len() > MAX_EXPORT_BYTES {
        return Err("Usage & Spend export exceeds 8 MiB".to_string());
    }
    std::fs::write(path, payload.as_bytes()).map_err(|error| error.to_string())
}

fn build_usage_spend_summary_cached(
    cached: &[ProviderUsageSnapshot],
    period: CostReportingPeriod,
    force_refresh: bool,
) -> Result<BuiltUsageSpendSummary, String> {
    let settings = codexbar::settings::Settings::load();
    let key = usage_spend_cache_key(cached, period, &settings);
    let owner = {
        let mut coordinator = usage_spend_coordinator()
            .lock()
            .map_err(|error| error.to_string())?;
        let deadline = Instant::now() + USAGE_SPEND_BUILD_WAIT;
        loop {
            match coordinator.claim_build(&key, force_refresh) {
                UsageSpendBuildClaim::Reuse(built) => return Ok(*built),
                UsageSpendBuildClaim::Build => break coordinator.begin(key.clone()),
                UsageSpendBuildClaim::Wait => {
                    let remaining = deadline.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(
                            "Usage & Spend is still being built; try again shortly.".to_string()
                        );
                    }
                    coordinator = USAGE_SPEND_BUILD_FINISHED
                        .wait_timeout(coordinator, remaining)
                        .map_err(|error| error.to_string())?
                        .0;
                }
            }
        }
    };
    // Declared before the coordinator guard below, so it is dropped after it.
    let _build_slot = UsageSpendBuildSlot;
    let (summary, model_sources) =
        build_usage_spend_summary(cached, period, &settings, force_refresh);
    let refreshing = summary_is_refreshing(&summary);
    // The owner claim may write codex-v1.owner.json beside the legacy artifact.
    let codex_scan_pause_reason = codexbar::core::JsonlScanner::load_cache_status_at(
        codexbar::core::ProviderId::Codex,
        &codexbar::core::CodexHomeScope::current().map_or_else(
            || codexbar::core::JsonlScanner::cache_path(codexbar::core::ProviderId::Codex, None),
            |scope| scope.artifact_path(None),
        ),
    )
    .codex_scan_pause_reason;

    let mut coordinator = usage_spend_coordinator()
        .lock()
        .map_err(|error| error.to_string())?;
    mark_refresh_paused_if_codex_scan_paused(
        &mut coordinator,
        &owner,
        refreshing,
        codex_scan_pause_reason.as_ref(),
    );
    if !coordinator.is_current(&owner) {
        let mut summary = summary;
        clear_summary_refreshing(&mut summary);
        return Ok(BuiltUsageSpendSummary {
            key,
            summary,
            model_sources,
            refresh_owner: Some(owner),
        });
    }
    if !refreshing {
        coordinator.clear_if_indexing(&owner);
    }
    let refresh_owner = refreshing.then(|| owner.clone());
    coordinator.cache = Some(CachedUsageSpendSummary {
        key: key.clone(),
        summary: summary.clone(),
        model_sources: model_sources.clone(),
        refresh_owner: refresh_owner.clone(),
    });
    Ok(BuiltUsageSpendSummary {
        key,
        summary,
        model_sources,
        refresh_owner,
    })
}

/// Separates the scope of a cache key from its provider revisions. The period
/// identity contains `|`, so the scope cannot be found by counting those.
const KEY_REVISIONS_SEPARATOR: char = '\u{1f}';

/// The part of a cache key before the provider revisions: the day, the
/// reporting period and the hidden-source and privacy settings.
fn key_scope(key: &str) -> &str {
    key.split_once(KEY_REVISIONS_SEPARATOR)
        .map_or(key, |(scope, _)| scope)
}

fn usage_spend_cache_key(
    cached: &[ProviderUsageSnapshot],
    period: CostReportingPeriod,
    settings: &codexbar::settings::Settings,
) -> String {
    usage_spend_cache_key_with_privacy(
        cached,
        &period.identity(Utc::now(), CostTimeZone::Local),
        settings.open_codex_usage_logs_enabled,
        settings.hide_native_codex_cost_when_open_codex_present,
        settings.hide_personal_info,
    )
}

fn usage_spend_cache_key_with_privacy(
    cached: &[ProviderUsageSnapshot],
    period_identity: &str,
    include_opencodex: bool,
    hide_native: bool,
    hide_personal_info: bool,
) -> String {
    let mut revisions: Vec<String> = cached
        .iter()
        .map(|snapshot| {
            let cost = snapshot
                .cost
                .as_ref()
                .map(|cost| {
                    let daily = cost
                        .daily
                        .iter()
                        .map(|point| format!("{}:{:.8}", point.day, point.amount))
                        .collect::<Vec<_>>()
                        .join(",");
                    format!(
                        "{:.8}:{:?}:{:?}:{}:{}:{}",
                        cost.used, cost.limit, cost.balance, cost.currency_code, cost.period, daily
                    )
                })
                .unwrap_or_default();
            format!(
                "{}:{}:{}:{}",
                snapshot.provider_id, snapshot.updated_at, snapshot.source_label, cost
            )
        })
        .collect();
    revisions.sort();
    format!(
        "{}|{}|{}|{}|{}{}{}",
        chrono::Local::now().date_naive(),
        period_identity,
        include_opencodex,
        hide_native,
        hide_personal_info,
        KEY_REVISIONS_SEPARATOR,
        revisions.join(";")
    )
}

#[cfg(test)]
mod cache_key_tests;
#[cfg(test)]
mod tests;
