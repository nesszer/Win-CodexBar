//! Usage & Spend summary for the GPUI Settings pane. The summary types and
//! the builder (build.rs) are copied from the Tauri shell's
//! commands/usage_spend.rs; the snapshot adapter reads GPUI's provider model
//! instead of the webview bridge cache. One build runs at a time.

use chrono::Utc;
use codexbar::cost_reporting_period::CostReportingPeriod;
use codexbar::cost_scanner::{
    CostScanner, TOKEN_ACTIVITY_DAYS, TokenActivityDay, daily_token_activity,
};
use codexbar::spend_contract::{
    SpendContract, SpendModelRow, build_contract_from_period_summary, build_local_spend_contract,
    build_local_spend_contract_for_period, build_local_spend_contract_from_summary,
};
use codexbar::spend_model_ranking::SpendModelCurrencyGroup;
use codexbar::spend_trend::SpendTrend;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};

mod build;
pub(crate) use build::clear_claude_trend_memo;
use build::{
    PeriodModelSource, build_usage_spend_summary, cost_tracking_off_summary, model_groups_for_view,
};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSpendDailyPoint {
    pub day: String,
    pub amount: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageSpendRow {
    pub provider_id: String,
    pub display_name: String,
    pub seven_day: Option<f64>,
    pub thirty_day: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seven_day_estimate: Option<codexbar::spend_contract::LocalCostEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thirty_day_estimate: Option<codexbar::spend_contract::LocalCostEstimate>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub period_estimate: Option<codexbar::spend_contract::LocalCostEstimate>,
    pub seven_day_tokens: Option<u64>,
    pub thirty_day_tokens: Option<u64>,
    /// The token figure is a floor from an incomplete scan ("at least N").
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub seven_day_tokens_lower_bound: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub thirty_day_tokens_lower_bound: bool,
    /// Cost over the selected reporting period (History window).
    pub period_cost: Option<f64>,
    /// True when the selected period's local history has no complete total
    /// (unpriced/unmetered requests or a partial scan).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub period_cost_is_partial: bool,
    /// Tokens over the selected reporting period.
    pub period_tokens: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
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
    pub refreshing: bool,
    /// ISO 8601 timestamp of the stale snapshot (when `refreshing` is true).
    #[serde(skip_serializing_if = "Option::is_none")]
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

#[derive(Debug, Clone, Serialize)]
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
    pub trend: Option<SpendTrend>,
    /// Cross-provider Models view: one ranked group per currency, built from
    /// the model rows the period scans already produced.
    pub model_groups: Vec<SpendModelCurrencyGroup>,
}

#[derive(Debug, Clone, Serialize)]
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

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostDailyPointBridge {
    pub day: String,
    pub amount: f64,
}

/// The cost fields of the bridge's CostSnapshotBridge the builder reads.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostSnapshotBridge {
    pub used: f64,
    #[serde(default = "default_currency")]
    pub currency_code: String,
    #[serde(default = "default_cost_period")]
    pub period: String,
    #[serde(default)]
    pub daily: Vec<CostDailyPointBridge>,
}

fn default_currency() -> String {
    "USD".to_string()
}

fn default_cost_period() -> String {
    "month".to_string()
}

impl CostSnapshotBridge {
    /// bridge.rs `cost_snapshot_bridge`, reduced to the fields above.
    pub fn from_core(c: &codexbar::core::CostSnapshot) -> Self {
        let c = &c.for_card();
        Self {
            used: c.used,
            currency_code: c.currency_code.clone(),
            period: c.period.clone(),
            daily: c
                .daily
                .iter()
                .map(|p| CostDailyPointBridge {
                    day: p.day.clone(),
                    amount: p.amount,
                })
                .collect(),
        }
    }
}

/// The ProviderUsageSnapshot fields the builder reads.
#[derive(Debug, Clone, Default)]
pub struct ProviderUsageSnapshot {
    pub provider_id: String,
    pub display_name: String,
    pub cost: Option<CostSnapshotBridge>,
    pub error: Option<String>,
    pub source_label: String,
}

impl ProviderUsageSnapshot {
    pub fn from_provider(p: &crate::model::Provider) -> Self {
        Self {
            provider_id: p.id.clone(),
            display_name: p.name.clone(),
            cost: p.cost.clone(),
            error: p.error.clone(),
            source_label: p.source_label.clone(),
        }
    }
}

/// Runs a background future (pricing refresh) on its own thread.
fn spawn_background<F>(future: F)
where
    F: std::future::Future + Send + 'static,
{
    std::thread::spawn(move || {
        if let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        {
            rt.block_on(future);
        }
    });
}

/// `get_usage_spend_summary` without the cache coordinator: blocking, run it
/// off the UI thread. `period` None uses the saved History window.
pub fn summary(
    providers: &[crate::model::Provider],
    period: Option<&str>,
    force_refresh: bool,
) -> UsageSpendSummary {
    let cached: Vec<ProviderUsageSnapshot> = providers
        .iter()
        .map(ProviderUsageSnapshot::from_provider)
        .collect();
    let settings = codexbar::settings::Settings::load();
    let period = CostReportingPeriod::resolve_request(period, settings.cost_reporting_period);
    if !settings.cost_usage_enabled {
        return cost_tracking_off_summary(period);
    }
    if settings.open_codex_usage_logs_enabled
        && let Ok(rt) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
    {
        rt.block_on(codexbar::spend_contract::refresh_opencodex_pricing_if_needed());
    }
    let (mut summary, sources) =
        build_usage_spend_summary(&cached, period, &settings, force_refresh);
    summary.model_groups =
        model_groups_for_view(&sources, &settings.spend_dashboard_hidden_source_ids);
    summary
}

/// `write_usage_spend_export`.
pub fn write_export(path: &std::path::Path, payload: &str) -> Result<(), String> {
    const MAX_EXPORT_BYTES: usize = 8 * 1024 * 1024;
    if payload.len() > MAX_EXPORT_BYTES {
        return Err("Usage & Spend export exceeds 8 MiB".to_string());
    }
    std::fs::write(path, payload.as_bytes()).map_err(|error| error.to_string())
}
