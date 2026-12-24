//! Copied from the Tauri shell's commands/usage_spend/build.rs; only the
//! bridge type path and the background spawn differ.

use super::*;
use codexbar::cost_reporting_period::CostTimeZone;
use codexbar::cost_scanner::CostSummary;
use codexbar::spend_model_ranking::{
    SpendModelCurrencyGroup, SpendModelSource, build_model_currency_groups,
};
use std::sync::Mutex;

pub(super) fn build_usage_spend_summary(
    cached: &[ProviderUsageSnapshot],
    period: CostReportingPeriod,
    settings: &codexbar::settings::Settings,
    force_refresh: bool,
) -> (UsageSpendSummary, Vec<SpendModelSource>) {
    let now = Utc::now();
    let period_scan_days = period.scan_days(now);
    let include_opencodex = settings.open_codex_usage_logs_enabled;
    let hide_native = settings.hide_native_codex_cost_when_open_codex_present;
    // Pi rows are model sources too. The native Codex and Claude scans skip Pi
    // sessions whenever a Pi row exists, so no usage appears in two model lists.
    let include_pi_in_native = !session_replaying_row_selected(&settings.enabled_providers, cached);

    // Upstream 0.55.0 #3105: independent provider baselines load in parallel.
    // Keep each provider's 7d/30d scans serial so they can safely share that
    // provider's incremental cache, while Codex and Claude run concurrently.
    let codex_scan_options = if force_refresh {
        codexbar::core::CostScanOptions::app_driven()
    } else {
        codexbar::core::CostScanOptions::default()
    };
    let mut codex_scan_options = codex_scan_options;
    codex_scan_options.include_pi_sessions = include_pi_in_native;
    // Any period other than 7d/30d costs one extra scan per provider.
    let (
        (codex_7_summary, codex_30_summary, codex_period_summary, codex_activity),
        (claude_7_summary, claude_30_summary, claude_period_summary, claude_activity),
        (pi_7_summary, pi_30_summary, pi_period_summary),
    ) = std::thread::scope(|scope| {
        let codex = scope.spawn(move || {
            let seven = CostScanner::new(7)
                .with_options(codex_scan_options)
                .scan_codex();
            let thirty = CostScanner::new(30)
                .with_options(codex_scan_options)
                .scan_codex();
            let selected = selected_period_scan(period, &seven, &thirty, || {
                CostScanner::for_period(period)
                    .with_options(codex_scan_options)
                    .scan_codex()
            });
            let activity = daily_token_activity("codex", TOKEN_ACTIVITY_DAYS);
            (seven, thirty, selected, activity)
        });
        let claude = scope.spawn(|| {
            let seven = CostScanner::new(7)
                .scan_claude_with_cancel_and_pi_sessions(None, include_pi_in_native);
            let thirty = CostScanner::new(30)
                .scan_claude_with_cancel_and_pi_sessions(None, include_pi_in_native);
            let selected = selected_period_scan(period, &seven, &thirty, || {
                CostScanner::for_period(period)
                    .scan_claude_with_cancel_and_pi_sessions(None, include_pi_in_native)
            });
            let activity = daily_token_activity("claude", TOKEN_ACTIVITY_DAYS);
            (seven, thirty, selected, activity)
        });
        let pi = scope.spawn(|| {
            let seven = CostScanner::new(7).scan_pi();
            let thirty = CostScanner::new(30).scan_pi();
            let selected = selected_period_scan(period, &seven, &thirty, || {
                CostScanner::for_period(period).scan_pi()
            });
            (seven, thirty, selected)
        });
        (
            codex.join().expect("Codex spend scan worker panicked"),
            claude.join().expect("Claude spend scan worker panicked"),
            pi.join().expect("Pi spend scan worker panicked"),
        )
    });

    let codex_stale = !codex_30_summary.history_coverage_established;
    let codex_stale_updated_at = codex_stale
        .then(|| {
            // The owner claim may write codex-v1.owner.json beside the legacy artifact.
            codexbar::core::JsonlScanner::load_cache_status_at(
                codexbar::core::ProviderId::Codex,
                &codexbar::core::CodexHomeScope::current().map_or_else(
                    || {
                        codexbar::core::JsonlScanner::cache_path(
                            codexbar::core::ProviderId::Codex,
                            None,
                        )
                    },
                    |scope| scope.artifact_path(None),
                ),
            )
            .previous_report
            .and_then(|report| report.updated_at)
        })
        .flatten();

    let codex_7_contract = build_local_spend_contract_from_summary(
        "codex",
        7,
        include_opencodex,
        hide_native,
        settings.hide_personal_info,
        codex_7_summary.clone(),
    );
    let codex_30_contract = build_local_spend_contract_from_summary(
        "codex",
        30,
        include_opencodex,
        hide_native,
        settings.hide_personal_info,
        codex_30_summary.clone(),
    );
    let codex_period_lower_bound = !codex_period_summary.history_coverage_established;
    let codex_period_contract = build_contract_from_period_summary(
        "codex",
        period,
        include_opencodex,
        hide_native,
        settings.hide_personal_info,
        codex_period_summary,
    );
    let pi_period_contract = build_contract_from_period_summary(
        "pi",
        period,
        false,
        false,
        settings.hide_personal_info,
        pi_period_summary,
    );
    let pi_7_contract = build_local_spend_contract_from_summary(
        "pi",
        7,
        false,
        false,
        settings.hide_personal_info,
        pi_7_summary.clone(),
    );
    let pi_30_contract = build_local_spend_contract_from_summary(
        "pi",
        30,
        false,
        false,
        settings.hide_personal_info,
        pi_30_summary.clone(),
    );

    let mut provider_ids: BTreeSet<String> = settings.enabled_providers.iter().cloned().collect();
    provider_ids.extend(cached.iter().map(|snapshot| snapshot.provider_id.clone()));
    if include_opencodex {
        // OpenCodex is an enrichment source, never a standalone provider row.
        // Publish routed subscriptions even when no live provider snapshot exists.
        for id in ["codex", "opencodego", "kimi", "deepseek", "nous"] {
            let contract = match id {
                "codex" => None,
                _ => Some(build_local_spend_contract(id, 30, true)),
            };
            if contract
                .as_ref()
                .is_some_and(|contract| !contract.imports.is_empty())
            {
                provider_ids.insert(id.to_string());
            }
        }
    }

    let token_activity = token_activity_sources(&provider_ids, codex_activity, claude_activity);

    let cached_by_id: HashMap<&str, &ProviderUsageSnapshot> = cached
        .iter()
        .map(|snapshot| (snapshot.provider_id.as_str(), snapshot))
        .collect();

    // Model rows each period scan already produced, keyed by provider id. Nothing
    // here scans again; a provider without an entry has no model rows.
    let mut period_model_sources: HashMap<String, PeriodModelSource> = HashMap::new();

    let mut rows = Vec::new();
    for provider_id in provider_ids {
        let cached_snapshot = cached_by_id.get(provider_id.as_str()).copied();
        let display_name = cached_snapshot
            .map(|snapshot| snapshot.display_name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .or_else(|| {
                codexbar::core::ProviderId::from_cli_name(&provider_id).map(|id| {
                    codexbar::providers::instantiate_provider(id)
                        .metadata()
                        .display_name
                        .to_string()
                })
            })
            .unwrap_or_else(|| provider_id.clone());

        let mut local_cost_estimates = None;
        let mut local_period_estimate = None;
        let mut period_cost_is_partial = false;
        let mut token_lower_bounds = (false, false, false);
        let mut spend = match provider_id.as_str() {
            "codex" => {
                token_lower_bounds = (
                    !codex_7_summary.history_coverage_established,
                    !codex_30_summary.history_coverage_established,
                    codex_period_lower_bound,
                );
                contract_spend_values(
                    &codex_7_contract,
                    &codex_30_contract,
                    &codex_period_contract,
                    &provider_id,
                    if include_opencodex && !codex_30_contract.imports.is_empty() {
                        "local logs + OpenCodex".to_string()
                    } else {
                        "local logs".to_string()
                    },
                    codex_stale,
                    codex_stale_updated_at.clone(),
                )
            }
            "claude" => claude_spend_values(
                &claude_7_summary,
                &claude_30_summary,
                &claude_period_summary,
                &provider_id,
            ),
            "pi" => contract_spend_values(
                &pi_7_contract,
                &pi_30_contract,
                &pi_period_contract,
                &provider_id,
                "local Pi/OMP history".to_string(),
                !pi_30_summary.history_coverage_established,
                None,
            ),
            "opencodego" | "kimi" | "deepseek" | "nous" if include_opencodex => {
                let seven = build_local_spend_contract(&provider_id, 7, true);
                let thirty = build_local_spend_contract(&provider_id, 30, true);
                if !thirty.imports.is_empty() {
                    let selected =
                        build_local_spend_contract_for_period(&provider_id, period, true);
                    contract_spend_values(
                        &seven,
                        &thirty,
                        &selected,
                        &provider_id,
                        if provider_id == "opencodego" {
                            "local logs + OpenCodex".to_string()
                        } else {
                            "OpenCodex".to_string()
                        },
                        false,
                        None,
                    )
                } else {
                    cached_spend(cached_snapshot, period, now)
                }
            }
            "opencodego" => {
                // Cost stays the provider's; recorded local tokens fill the token columns.
                let mut spend = cached_spend(cached_snapshot, period, now);
                let seven = CostScanner::new(7).scan_opencodego_usage_tokens_with_cancel(None);
                let thirty = CostScanner::new(30).scan_opencodego_usage_tokens_with_cancel(None);
                spend.period_tokens = selected_period_scan(period, &seven, &thirty, || {
                    CostScanner::for_period(period).scan_opencodego_usage_tokens_with_cancel(None)
                });
                spend.seven_day_tokens = seven;
                spend.thirty_day_tokens = thirty;
                spend
            }
            "cursor" => {
                let seven = codexbar::providers::cursor::local_csv::summarize(7);
                let thirty = codexbar::providers::cursor::local_csv::summarize(30);
                if thirty.row_count > 0 {
                    let selected =
                        codexbar::providers::cursor::local_csv::summarize(period_scan_days);
                    SpendValues {
                        seven_day: (seven.row_count > 0).then_some(seven.total_cost_usd),
                        thirty_day: Some(thirty.total_cost_usd),
                        seven_day_tokens: (seven.row_count > 0).then_some(seven.total_tokens),
                        thirty_day_tokens: Some(thirty.total_tokens),
                        period_cost: (selected.row_count > 0).then_some(selected.total_cost_usd),
                        period_tokens: (selected.row_count > 0).then_some(selected.total_tokens),
                        source: "local Cursor tokscale cache".to_string(),
                        refreshing: false,
                        stale_updated_at: None,
                        model_source: None,
                    }
                } else {
                    cached_spend(cached_snapshot, period, now)
                }
            }
            "grok" => {
                let seven = codexbar::providers::grok::local_sessions::summarize(7).history();
                let thirty = codexbar::providers::grok::local_sessions::summarize(30).history();
                let selected =
                    codexbar::providers::grok::local_sessions::summarize(period_scan_days)
                        .history();
                let (spend, state) = local_history_spend_values(
                    cached_spend(cached_snapshot, period, now),
                    &seven,
                    &thirty,
                    &selected,
                    "local Grok sessions",
                );
                if let Some(state) = state {
                    token_lower_bounds = state.lower_bounds;
                    local_cost_estimates = Some(state.estimates);
                    local_period_estimate = Some(state.period_estimate);
                    period_cost_is_partial = state.period_cost_is_partial;
                }
                spend
            }
            "muse" => {
                let seven: codexbar::spend_contract::LocalTokenHistorySummary =
                    codexbar::providers::muse::local_usage::scan(7, None).into();
                let thirty: codexbar::spend_contract::LocalTokenHistorySummary =
                    codexbar::providers::muse::local_usage::scan(30, None).into();
                let selected: codexbar::spend_contract::LocalTokenHistorySummary =
                    codexbar::providers::muse::local_usage::scan(period_scan_days, None).into();
                let (spend, state) = local_history_spend_values(
                    cached_spend(cached_snapshot, period, now),
                    &seven,
                    &thirty,
                    &selected,
                    "local Muse logs",
                );
                if let Some(state) = state {
                    token_lower_bounds = state.lower_bounds;
                    local_cost_estimates = Some(state.estimates);
                    local_period_estimate = Some(state.period_estimate);
                    period_cost_is_partial = state.period_cost_is_partial;
                }
                spend
            }
            "antigravity" => {
                use codexbar::providers::antigravity::local_sessions;
                let seven = local_sessions::summarize(7);
                let thirty = local_sessions::summarize(30);
                let selected = local_sessions::summarize(period_scan_days);
                let mut spend = cached_spend(cached_snapshot, period, now);
                // A provider-reported period cost is exact and stays authoritative.
                let provider_reported_period_cost = spend.period_cost.is_some();
                // Upstream 0.64: the app refreshes unknown-model pricing in the
                // background; a later read (provider refresh or Refresh) reprices.
                if let Some(refresh) = local_sessions::background_pricing_refresh(&thirty) {
                    super::spawn_background(refresh);
                }
                let local_history_available =
                    thirty.coverage != local_sessions::LocalHistoryCoverage::Unavailable;
                {
                    use codexbar::providers::antigravity::local_sessions::LocalHistoryCoverage;
                    spend.seven_day_tokens =
                        matches!(seven.coverage, LocalHistoryCoverage::Complete)
                            .then_some(seven.total_tokens);
                    spend.thirty_day_tokens =
                        matches!(thirty.coverage, LocalHistoryCoverage::Complete)
                            .then_some(thirty.total_tokens);
                    spend.period_tokens =
                        matches!(selected.coverage, LocalHistoryCoverage::Complete)
                            .then_some(selected.total_tokens);
                    if !provider_reported_period_cost {
                        spend.period_cost = selected.total_usd();
                    }
                    if matches!(thirty.coverage, LocalHistoryCoverage::Complete) {
                        spend.source = "local Antigravity history".to_string();
                    }
                }
                let spend = antigravity_spend_values(spend, &seven, &thirty);
                token_lower_bounds = (seven.lower_bound, thirty.lower_bound, false);
                local_cost_estimates =
                    Some((seven.cost_estimate.clone(), thirty.cost_estimate.clone()));
                if local_history_available && !provider_reported_period_cost {
                    local_period_estimate = Some(selected.cost_estimate.clone());
                    period_cost_is_partial = selected.total_usd().is_none();
                }
                spend
            }
            _ => cached_spend(cached_snapshot, period, now),
        };
        if let Some(model_source) = spend.model_source.take() {
            period_model_sources.insert(provider_id.clone(), model_source);
        }

        let currency = cached_snapshot
            .and_then(|snapshot| snapshot.cost.as_ref())
            .map(|cost| cost.currency_code.clone())
            .unwrap_or_else(|| "USD".to_string());
        let daily = cached_snapshot
            .and_then(|snapshot| snapshot.cost.as_ref())
            .map(|cost| {
                cost.daily
                    .iter()
                    .map(|point| UsageSpendDailyPoint {
                        day: point.day.clone(),
                        amount: point.amount,
                    })
                    .collect()
            })
            .unwrap_or_default();
        let (seven_day_estimate, thirty_day_estimate) = local_cost_estimates
            .map(|(seven, thirty)| (Some(seven), Some(thirty)))
            .unwrap_or((None, None));
        rows.push(UsageSpendRow {
            provider_id: provider_id.clone(),
            display_name,
            seven_day: spend.seven_day,
            thirty_day: spend.thirty_day,
            seven_day_estimate,
            thirty_day_estimate,
            period_estimate: local_period_estimate,
            seven_day_tokens: spend.seven_day_tokens,
            thirty_day_tokens: spend.thirty_day_tokens,
            seven_day_tokens_lower_bound: token_lower_bounds.0,
            thirty_day_tokens_lower_bound: token_lower_bounds.1,
            period_cost: spend.period_cost,
            period_cost_is_partial,
            period_tokens: spend.period_tokens,
            period_tokens_lower_bound: token_lower_bounds.2,
            currency,
            source: spend.source,
            included_in_overview: include_in_shared_overview(
                &provider_id,
                settings.enabled_providers.contains(&provider_id),
                cached_snapshot.is_some(),
            ),
            daily,
            refreshing: spend.refreshing,
            stale_updated_at: spend.stale_updated_at,
        });
    }

    // The unfiltered sources are returned to the caller, and the hidden list is
    // applied on every read of the cached summary (see usage_spend.rs).
    let row_facts: Vec<RowFacts> = rows
        .iter()
        .map(|row| RowFacts {
            provider_id: row.provider_id.clone(),
            display_name: row.display_name.clone(),
            currency: row.currency.clone(),
            period_cost: row.period_cost,
            period_tokens: row.period_tokens,
            included_in_overview: row.included_in_overview,
        })
        .collect();
    let model_sources = model_sources_for_rows(&row_facts, &period_model_sources);
    let model_groups =
        model_groups_for_view(&model_sources, &settings.spend_dashboard_hidden_source_ids);
    let contract = codex_period_contract;
    let claude_trend = rows.iter().any(|row| row.provider_id == "claude").then(|| {
        let (daily, hourly) = claude_trend_history(period.sidecar_days(now), now);
        (claude_period_summary.known_zero, daily, hourly)
    });
    let trend = build_spend_trend(&rows, &contract, claude_trend, period, now);
    let reporting_day = last_included_reporting_day(&contract);
    let dashboard_timezone = codexbar::core::local_timezone_name();
    let summary = UsageSpendSummary {
        rows,
        contract,
        reporting_period: period.raw(),
        reporting_day,
        dashboard_timezone,
        cost_tracking_enabled: true,
        token_activity,
        trend: Some(trend),
        model_groups,
    };
    (summary, model_sources)
}

/// The summary while "Track costs" is off: no rows, no scan.
pub(super) fn cost_tracking_off_summary(period: CostReportingPeriod) -> UsageSpendSummary {
    UsageSpendSummary {
        rows: Vec::new(),
        contract: SpendContract::empty("codex", period),
        reporting_period: period.raw(),
        reporting_day: chrono::Local::now()
            .date_naive()
            .format("%Y-%m-%d")
            .to_string(),
        dashboard_timezone: codexbar::core::local_timezone_name(),
        cost_tracking_enabled: false,
        token_activity: Vec::new(),
        trend: None,
        model_groups: Vec::new(),
    }
}

type DailyCosts = Vec<(String, Option<f64>)>;
type HourlyCosts = Vec<codexbar::cost_scanner::HourlyCostPoint>;

/// Window length, local reporting day, and cost bucket zone of one Claude
/// trend walk.
type ClaudeTrendKey = (u32, chrono::NaiveDate, String);

struct ClaudeTrendMemo {
    key: ClaudeTrendKey,
    stored_at: std::time::Instant,
    daily: DailyCosts,
    hourly: HourlyCosts,
}

/// The last complete Claude trend walk. Keyed by window, zone and day only, so
/// a change of the mapped config directory must call `clear_claude_trend_memo`.
static CLAUDE_TREND_MEMO: Mutex<Option<ClaudeTrendMemo>> = Mutex::new(None);

/// Drops the Claude trend memo so the next rebuild re-walks the transcripts.
/// Called when the active account's Claude config directory mapping changes.
pub(crate) fn clear_claude_trend_memo() {
    *CLAUDE_TREND_MEMO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
}

/// The Claude trend walk reads every transcript in the window with no
/// incremental cache, so a complete result is reused for the cost scan
/// debounce interval instead of re-walking on every summary rebuild.
fn claude_trend_history(days: u32, now: chrono::DateTime<Utc>) -> (DailyCosts, HourlyCosts) {
    let zone = codexbar::cost_reporting_period::cost_bucket_zone();
    let key: ClaudeTrendKey = (days, zone.date(now), zone.identifier());
    let ttl = std::time::Duration::from_secs(
        codexbar::core::CostScanOptions::default().refresh_min_interval_secs,
    );
    if let Some(memo) = CLAUDE_TREND_MEMO
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .as_ref()
        .filter(|memo| memo.key == key && memo.stored_at.elapsed() <= ttl)
    {
        return (memo.daily.clone(), memo.hourly.clone());
    }
    let (daily, hourly, complete) =
        codexbar::cost_scanner::get_claude_daily_and_hourly_cost_history(days);
    // A partial walk is never reused, so the next rebuild retries it.
    if complete {
        *CLAUDE_TREND_MEMO
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(ClaudeTrendMemo {
            key,
            stored_at: std::time::Instant::now(),
            daily: daily.clone(),
            hourly: hourly.clone(),
        });
    }
    (daily, hourly)
}
/// Claude's window known-zero flag with its daily and hourly cost series.
type ClaudeTrendSeries = (bool, DailyCosts, HourlyCosts);

/// Recorded daily (and, where the source keeps timestamps, hourly) spend per
/// source over the selected window. Local-log providers use their own scans;
/// every other USD row contributes its provider-reported daily costs.
pub(super) fn build_spend_trend(
    rows: &[UsageSpendRow],
    codex: &SpendContract,
    claude: Option<ClaudeTrendSeries>,
    period: CostReportingPeriod,
    now: chrono::DateTime<Utc>,
) -> SpendTrend {
    use codexbar::spend_trend::{SpendTrendBuilder, SpendTrendSource};
    let mut series: Vec<(SpendTrendSource, DailyCosts, HourlyCosts)> = Vec::new();
    for row in rows {
        let source = |known_zero: bool| SpendTrendSource {
            id: row.provider_id.clone(),
            provider_id: row.provider_id.clone(),
            display_name: row.display_name.clone(),
            known_zero,
        };
        match row.provider_id.as_str() {
            "codex" => series.push((
                source(codex.known_zero),
                codex
                    .daily
                    .iter()
                    .map(|point| (point.day.clone(), point.cost_usd))
                    .collect(),
                Vec::new(),
            )),
            "claude" => {
                if let Some((known_zero, daily, hourly)) = claude.clone() {
                    series.push((source(known_zero), daily, hourly));
                }
            }
            _ if row.included_in_overview
                && row.currency.eq_ignore_ascii_case("USD")
                && !row.daily.is_empty() =>
            {
                series.push((
                    source(false),
                    row.daily
                        .iter()
                        .map(|point| (point.day.clone(), Some(point.amount)))
                        .collect(),
                    Vec::new(),
                ));
            }
            _ => {}
        }
    }
    // All available history opens at the first recorded spend, not at 1970.
    let earliest = series
        .iter()
        .flat_map(|(_, daily, _)| daily.iter())
        .filter(|(_, cost)| cost.is_some_and(|cost| cost > 0.0))
        .filter_map(|(day, _)| chrono::NaiveDate::parse_from_str(day, "%Y-%m-%d").ok())
        .min();
    let zone = codexbar::cost_reporting_period::cost_bucket_zone();
    let bounds = period.bounds(now, zone, earliest.or(Some(zone.date(now))));
    let mut builder = SpendTrendBuilder::new(bounds, zone);
    for (source, daily, hourly) in series {
        builder.add_source(source, daily, &hourly);
    }
    builder.finish()
}

/// Reuse the fixed scan when it already covers the selected period.
pub(super) fn selected_period_scan<T: Clone>(
    period: CostReportingPeriod,
    seven: &T,
    thirty: &T,
    scan: impl FnOnce() -> T,
) -> T {
    match period {
        CostReportingPeriod::Rolling(7) => seven.clone(),
        CostReportingPeriod::Rolling(30) => thirty.clone(),
        _ => scan(),
    }
}

/// Whether the provider's local history replays sessions that other providers'
/// native scanners also read, per the provider spec.
fn replays_other_provider_sessions(provider_id: &str) -> bool {
    codexbar::core::ProviderId::from_cli_name(provider_id)
        .is_some_and(codexbar::core::ProviderId::replays_other_provider_sessions)
}

/// A session-replaying provider (Pi) is an alternate local-history view over
/// rows that may already be projected into Codex or Claude. Keep it out of the
/// shared denominator so enabling it cannot double-count the same physical
/// usage.
pub(super) fn include_in_shared_overview(provider_id: &str, enabled: bool, cached: bool) -> bool {
    !replays_other_provider_sessions(provider_id) && (enabled || cached)
}

fn last_included_reporting_day(contract: &SpendContract) -> String {
    contract
        .daily
        .iter()
        .filter_map(|point| chrono::NaiveDate::parse_from_str(&point.day, "%Y-%m-%d").ok())
        .max()
        .unwrap_or_else(|| chrono::Local::now().date_naive())
        .format("%Y-%m-%d")
        .to_string()
}

struct LocalHistorySpendState {
    lower_bounds: (bool, bool, bool),
    estimates: (
        codexbar::spend_contract::LocalCostEstimate,
        codexbar::spend_contract::LocalCostEstimate,
    ),
    period_estimate: codexbar::spend_contract::LocalCostEstimate,
    period_cost_is_partial: bool,
}

fn local_history_spend_values(
    cached: SpendValues,
    seven: &codexbar::spend_contract::LocalTokenHistorySummary,
    thirty: &codexbar::spend_contract::LocalTokenHistorySummary,
    selected: &codexbar::spend_contract::LocalTokenHistorySummary,
    source_name: &str,
) -> (SpendValues, Option<LocalHistorySpendState>) {
    use codexbar::spend_contract::LocalHistoryCoverage;

    if thirty.coverage == LocalHistoryCoverage::Unavailable {
        return (cached, None);
    }
    let mut spend = local_estimate_spend_values(cached, seven, thirty, source_name);
    spend.period_tokens = selected.published_tokens();
    let period_cost = selected.total_usd();
    spend.period_cost = period_cost;
    (
        spend,
        Some(LocalHistorySpendState {
            lower_bounds: (seven.lower_bound, thirty.lower_bound, selected.lower_bound),
            estimates: (seven.cost_estimate.clone(), thirty.cost_estimate.clone()),
            period_estimate: selected.cost_estimate.clone(),
            period_cost_is_partial: period_cost.is_none(),
        }),
    )
}

pub(super) fn local_estimate_spend_values(
    mut spend: SpendValues,
    seven: &codexbar::spend_contract::LocalTokenHistorySummary,
    thirty: &codexbar::spend_contract::LocalTokenHistorySummary,
    source_name: &str,
) -> SpendValues {
    use codexbar::spend_contract::LocalHistoryCoverage;

    spend.seven_day = seven.total_usd();
    spend.thirty_day = thirty.total_usd();
    // Exact for a complete scan, a floor for a lower bound, unknown otherwise.
    spend.seven_day_tokens = seven.published_tokens();
    spend.thirty_day_tokens = thirty.published_tokens();
    if spend.thirty_day.is_some() {
        spend.source = format!("{source_name} · API list-price estimate");
    } else if thirty.cost_estimate.known_subtotal_usd.is_some() {
        spend.source = format!("{source_name} · known API list-price subtotal");
    } else if thirty.coverage == LocalHistoryCoverage::Complete {
        spend.source = format!("{source_name} · unpriced");
    }
    spend
}

pub(super) fn antigravity_spend_values(
    spend: SpendValues,
    seven: &codexbar::spend_contract::LocalTokenHistorySummary,
    thirty: &codexbar::spend_contract::LocalTokenHistorySummary,
) -> SpendValues {
    local_estimate_spend_values(spend, seven, thirty, "local Antigravity history")
}

/// Provider-reported daily costs bucket by UTC day, so the selected period is
/// resolved in UTC here. `None` when no day falls inside the window.
pub(super) fn period_cost_from_daily(
    daily: &[super::CostDailyPointBridge],
    period: CostReportingPeriod,
    now: chrono::DateTime<Utc>,
) -> Option<f64> {
    let earliest = daily
        .iter()
        .filter_map(|point| chrono::NaiveDate::parse_from_str(&point.day, "%Y-%m-%d").ok())
        .min();
    let bounds = period.bounds(now, CostTimeZone::UTC, earliest);
    let mut total = 0.0;
    let mut saw = false;
    for point in daily {
        if bounds.contains_day_key(&point.day) {
            total += point.amount;
            saw = true;
        }
    }
    saw.then_some(total)
}

pub(super) fn cached_spend(
    snapshot: Option<&ProviderUsageSnapshot>,
    reporting_period: CostReportingPeriod,
    now: chrono::DateTime<Utc>,
) -> SpendValues {
    let Some(snapshot) = snapshot else {
        return SpendValues {
            seven_day: None,
            thirty_day: None,
            seven_day_tokens: None,
            thirty_day_tokens: None,
            period_cost: None,
            period_tokens: None,
            source: "unavailable".to_string(),
            refreshing: false,
            stale_updated_at: None,
            model_source: None,
        };
    };
    let Some(cost) = snapshot.cost.as_ref() else {
        return SpendValues {
            seven_day: None,
            thirty_day: None,
            seven_day_tokens: None,
            thirty_day_tokens: None,
            period_cost: None,
            period_tokens: None,
            source: if snapshot.error.is_some() {
                "unavailable".to_string()
            } else {
                snapshot.source_label.clone()
            },
            refreshing: false,
            stale_updated_at: None,
            model_source: None,
        };
    };
    let period = cost.period.trim();
    let period_lower = period.to_ascii_lowercase();
    let (seven_day, thirty_day) = if cost.daily.is_empty() {
        (
            None,
            (period_lower.contains("30 day") || period_lower.contains("30-day"))
                .then_some(cost.used),
        )
    } else {
        let today = chrono::Utc::now().date_naive();
        let seven_cutoff = today - chrono::Duration::days(6);
        let thirty_cutoff = today - chrono::Duration::days(29);
        let mut seven = 0.0;
        let mut thirty = 0.0;
        let mut saw_seven = false;
        let mut saw_thirty = false;
        for point in &cost.daily {
            let Ok(day) = chrono::NaiveDate::parse_from_str(&point.day, "%Y-%m-%d") else {
                continue;
            };
            // Providers with long daily history (Bedrock keeps 14 months) must
            // not widen the fixed 30-day column.
            if day > today || day < thirty_cutoff {
                continue;
            }
            thirty += point.amount;
            saw_thirty = true;
            if day >= seven_cutoff {
                seven += point.amount;
                saw_seven = true;
            }
        }
        (saw_seven.then_some(seven), saw_thirty.then_some(thirty))
    };
    let period_cost = if cost.daily.is_empty() {
        // A provider-reported 30-day total only answers a 30-day selection.
        (reporting_period == CostReportingPeriod::Rolling(30))
            .then_some(thirty_day)
            .flatten()
    } else {
        period_cost_from_daily(&cost.daily, reporting_period, now)
    };
    SpendValues {
        seven_day,
        thirty_day,
        seven_day_tokens: None,
        thirty_day_tokens: None,
        period_cost,
        period_tokens: None,
        source: if period.is_empty() {
            snapshot.source_label.clone()
        } else {
            format!("period ({period})")
        },
        refreshing: false,
        stale_updated_at: None,
        model_source: None,
    }
}

/// Whether the provider's own native scanner covers this row, per the spec
/// flag. Import-only providers have no native gap to report.
fn native_cost_scanned(provider_id: &str) -> bool {
    codexbar::core::ProviderId::from_cli_name(provider_id)
        .is_some_and(|id| id.has_native_cost_history())
}

/// Spend values for a provider whose 7-day, 30-day and selected-period figures
/// all come from spend contracts. The period contract's model rows ride along
/// as the row's `model_source`.
fn contract_spend_values(
    seven: &SpendContract,
    thirty: &SpendContract,
    period: &SpendContract,
    provider_id: &str,
    source: String,
    refreshing: bool,
    stale_updated_at: Option<String>,
) -> SpendValues {
    SpendValues {
        seven_day: seven.known_cost_usd,
        thirty_day: thirty.known_cost_usd,
        seven_day_tokens: seven.token_total,
        thirty_day_tokens: thirty.token_total,
        period_cost: period.known_cost_usd,
        period_tokens: period.token_total,
        source,
        refreshing,
        stale_updated_at,
        model_source: Some(PeriodModelSource {
            models: period.models.clone(),
            history_partial: model_history_partial(
                native_cost_scanned(provider_id),
                period.history_coverage_established,
            ),
            unpriced_requests: period.price_coverage.unpriced > 0,
        }),
    }
}

/// Spend values for Claude, whose windows come from `CostSummary` scans rather
/// than spend contracts. The period summary's model rows ride along as the
/// row's `model_source`.
fn claude_spend_values(
    seven: &CostSummary,
    thirty: &CostSummary,
    period: &CostSummary,
    provider_id: &str,
) -> SpendValues {
    SpendValues {
        seven_day: Some(seven.total_cost_usd),
        thirty_day: Some(thirty.total_cost_usd),
        seven_day_tokens: Some(seven.total_tokens_for_provider(provider_id)),
        thirty_day_tokens: Some(thirty.total_tokens_for_provider(provider_id)),
        period_cost: Some(period.total_cost_usd),
        period_tokens: Some(period.total_tokens_for_provider(provider_id)),
        source: "local logs".to_string(),
        refreshing: false,
        stale_updated_at: None,
        model_source: Some(PeriodModelSource {
            models: codexbar::spend_contract::model_rows_for_period_summary(provider_id, period),
            history_partial: model_history_partial(
                native_cost_scanned(provider_id),
                period.history_coverage_established,
            ),
            unpriced_requests: false,
        }),
    }
}

/// Model rows are USD by construction: native scans and OpenCodex imports both
/// report cost_usd, whatever currency the provider's own summary uses.
const MODEL_SOURCE_CURRENCY: &str = "USD";

/// Model rows one period scan produced for a provider, with its partiality flags.
#[derive(Debug, Clone)]
pub(super) struct PeriodModelSource {
    pub(super) models: Vec<SpendModelRow>,
    pub(super) history_partial: bool,
    pub(super) unpriced_requests: bool,
}

/// What the model view needs from one summary row. Built from the row; nothing is scanned.
pub(super) struct RowFacts {
    pub(super) provider_id: String,
    pub(super) display_name: String,
    pub(super) currency: String,
    pub(super) period_cost: Option<f64>,
    pub(super) period_tokens: Option<u64>,
    /// Whether the row feeds the shared spend totals. Models ranks only these rows.
    pub(super) included_in_overview: bool,
}

/// Whether a provider's native history is incomplete for the period. Only a
/// provider with its own native scanner can have a native gap. Imported rows
/// never hide a native gap, and an import-only provider has none to report.
pub(super) fn model_history_partial(
    native_scanned: bool,
    history_coverage_established: bool,
) -> bool {
    native_scanned && !history_coverage_established
}

/// A session-replaying provider has a summary row when it is enabled or has a
/// cached snapshot. When it does, the native Codex and Claude scans skip its
/// sessions (see the caller).
pub(super) fn session_replaying_row_selected(
    enabled_providers: &std::collections::HashSet<String>,
    cached: &[ProviderUsageSnapshot],
) -> bool {
    enabled_providers
        .iter()
        .any(|id| replays_other_provider_sessions(id))
        || cached
            .iter()
            .any(|snapshot| replays_other_provider_sessions(&snapshot.provider_id))
}

/// One unranked source per overview row, before hidden sources are removed. A row
/// with model rows takes them in USD; any other row keeps its own currency and has none.
/// Rows outside the shared overview (Pi) are skipped: the Models view shares the
/// overview's denominator, like upstream, so Pi's repeated Codex/Claude usage can't
/// be counted twice.
pub(super) fn model_sources_for_rows(
    rows: &[RowFacts],
    period_sources: &HashMap<String, PeriodModelSource>,
) -> Vec<SpendModelSource> {
    rows.iter()
        .filter(|row| row.included_in_overview)
        .map(|row| {
            let (currency, history_partial, unpriced_requests, models, period_cost) =
                match period_sources.get(row.provider_id.as_str()) {
                    Some(period) => {
                        let (models, blank_unpriced) = view_model_rows(&period.models);
                        let period_cost = view_period_cost(row.period_cost, &models);
                        (
                            MODEL_SOURCE_CURRENCY.to_string(),
                            period.history_partial,
                            period.unpriced_requests || blank_unpriced,
                            models,
                            period_cost,
                        )
                    }
                    None => (
                        row.currency.clone(),
                        false,
                        false,
                        Vec::new(),
                        row.period_cost,
                    ),
                };
            SpendModelSource {
                provider_id: row.provider_id.clone(),
                provider_name: row.display_name.clone(),
                currency,
                history_partial,
                unpriced_requests,
                period_cost,
                period_tokens: row.period_tokens,
                models,
            }
        })
        .collect()
}

/// Models view rows for one source. Names are trimmed and equal names merged: costs
/// and token counts sum, and an unknown part makes the sum unknown. Blank names are
/// dropped; the returned flag is set when a dropped row's cost is not a proven $0.
pub(super) fn view_model_rows(models: &[SpendModelRow]) -> (Vec<SpendModelRow>, bool) {
    let mut merged: Vec<SpendModelRow> = Vec::new();
    let mut blank_unpriced = false;
    for row in models {
        let name = row.model.trim();
        if name.is_empty() {
            blank_unpriced |= row.cost_usd != Some(0.0);
            continue;
        }
        match merged.iter_mut().find(|existing| existing.model == name) {
            Some(existing) => {
                existing.cost_usd = match (existing.cost_usd, row.cost_usd) {
                    (Some(left), Some(right)) => Some(left + right),
                    _ => None,
                };
                existing.input_tokens = add_known_tokens(existing.input_tokens, row.input_tokens);
                existing.output_tokens =
                    add_known_tokens(existing.output_tokens, row.output_tokens);
                existing.cache_read_tokens =
                    add_known_tokens(existing.cache_read_tokens, row.cache_read_tokens);
                existing.total_tokens = add_known_tokens(existing.total_tokens, row.total_tokens);
                existing.custom_pricing |= row.custom_pricing;
            }
            None => merged.push(SpendModelRow {
                model: name.to_string(),
                ..row.clone()
            }),
        }
    }
    merged.sort_by(|left, right| match (left.cost_usd, right.cost_usd) {
        (Some(a), Some(b)) => b
            .partial_cmp(&a)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.model.cmp(&right.model)),
        (Some(_), None) => std::cmp::Ordering::Less,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (None, None) => left.model.cmp(&right.model),
    });
    (merged, blank_unpriced)
}

fn add_known_tokens(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    Some(left?.saturating_add(right?))
}

/// The Models view's cost for a source. With custom pricing on any model row, the
/// source cost is the sum of those rows, so the shares add up to the same basis.
fn view_period_cost(row_cost: Option<f64>, models: &[SpendModelRow]) -> Option<f64> {
    if !models.iter().any(|model| model.custom_pricing) {
        return row_cost;
    }
    models
        .iter()
        .try_fold(0.0, |total, model| model.cost_usd.map(|cost| total + cost))
}

/// Sources left once hidden ones are removed. Ids match case-insensitively.
pub(super) fn visible_model_sources(
    sources: &[SpendModelSource],
    hidden_source_ids: &[String],
) -> Vec<SpendModelSource> {
    let hidden: std::collections::HashSet<String> = hidden_source_ids
        .iter()
        .map(|id| id.trim().to_ascii_lowercase())
        .collect();
    sources
        .iter()
        .filter(|source| !hidden.contains(&source.provider_id.trim().to_ascii_lowercase()))
        .cloned()
        .collect()
}

/// The Models view for the current hidden list. It runs on every read of the
/// cached summary, so a hidden-list change re-ranks without rescanning.
pub(super) fn model_groups_for_view(
    sources: &[SpendModelSource],
    hidden_source_ids: &[String],
) -> Vec<SpendModelCurrencyGroup> {
    build_model_currency_groups(&visible_model_sources(sources, hidden_source_ids))
}

#[cfg(test)]
mod model_source_tests {
    use super::*;
    use codexbar::spend_model_ranking::SpendModelShareBasis;

    fn model(name: &str, cost: Option<f64>, tokens: Option<u64>) -> SpendModelRow {
        SpendModelRow {
            model: name.to_string(),
            cost_usd: cost,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            total_tokens: tokens,
            custom_pricing: false,
        }
    }

    fn row(provider_id: &str, currency: &str, cost: Option<f64>, tokens: Option<u64>) -> RowFacts {
        RowFacts {
            provider_id: provider_id.to_string(),
            display_name: provider_id.to_string(),
            currency: currency.to_string(),
            period_cost: cost,
            period_tokens: tokens,
            included_in_overview: true,
        }
    }

    fn period(models: Vec<SpendModelRow>, history_partial: bool) -> PeriodModelSource {
        PeriodModelSource {
            models,
            history_partial,
            unpriced_requests: false,
        }
    }

    fn groups(
        rows: &[RowFacts],
        sources: &HashMap<String, PeriodModelSource>,
        hidden: &[String],
    ) -> Vec<SpendModelCurrencyGroup> {
        model_groups_for_view(&model_sources_for_rows(rows, sources), hidden)
    }

    fn custom_model(name: &str, cost: Option<f64>) -> SpendModelRow {
        SpendModelRow {
            custom_pricing: true,
            ..model(name, cost, Some(1))
        }
    }

    #[test]
    fn blank_model_rows_drop_out_and_flag_only_an_unproven_cost() {
        let (kept, flagged) = view_model_rows(&[
            model("  ", Some(0.0), None),
            model("gpt", Some(1.0), Some(10)),
        ]);
        assert_eq!(kept.len(), 1);
        assert!(
            !flagged,
            "a blank row with a proven $0 cost keeps the breakdown complete"
        );
        let (_, flagged) = view_model_rows(&[model("", Some(2.0), Some(5))]);
        assert!(flagged, "blank spend is not part of the ranking");
        let (_, flagged) = view_model_rows(&[model(" ", None, Some(5))]);
        assert!(flagged, "a blank row without a known cost is unattributed");
    }

    #[test]
    fn names_equal_after_trimming_merge_into_one_row() {
        let (rows, _) = view_model_rows(&[
            model("gpt-5", Some(1.0), Some(10)),
            model(" gpt-5", Some(2.0), Some(20)),
        ]);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].model, "gpt-5");
        assert_eq!(rows[0].cost_usd, Some(3.0));
        assert_eq!(rows[0].total_tokens, Some(30));
        let (rows, _) =
            view_model_rows(&[model("a", Some(1.0), Some(1)), model("a", None, Some(1))]);
        assert_eq!(
            rows[0].cost_usd, None,
            "an unknown part keeps the merged cost unknown"
        );
    }

    #[test]
    fn custom_priced_source_takes_its_cost_from_the_model_rows() {
        let rows = [row("claude", "USD", Some(10.0), Some(100))];
        let mut sources = HashMap::new();
        sources.insert(
            "claude".to_string(),
            period(
                vec![
                    custom_model("sonnet", Some(3.0)),
                    model("haiku", Some(2.0), Some(20)),
                ],
                false,
            ),
        );
        let built = model_sources_for_rows(&rows, &sources);
        assert_eq!(built[0].period_cost, Some(5.0));
    }

    #[test]
    fn native_gap_stays_partial_even_when_imports_back_the_rows() {
        assert!(model_history_partial(true, false));
        assert!(!model_history_partial(true, true));
        // Import-only providers have no native scanner, so nothing is partial for them.
        assert!(!model_history_partial(false, false));
    }

    #[test]
    fn import_only_provider_does_not_strip_codex_shares() {
        let rows = [
            row("codex", "USD", Some(60.0), Some(100)),
            row("deepseek", "USD", Some(40.0), Some(500)),
        ];
        let mut sources = HashMap::new();
        sources.insert(
            "codex".to_string(),
            period(vec![model("gpt", Some(60.0), Some(100))], false),
        );
        sources.insert(
            "deepseek".to_string(),
            PeriodModelSource {
                models: vec![model("v3", Some(40.0), Some(500))],
                history_partial: model_history_partial(false, false),
                unpriced_requests: false,
            },
        );
        let shown = groups(&rows, &sources, &[]);
        assert_eq!(shown.len(), 1);
        assert!(!shown[0].partial);
        assert_eq!(shown[0].rows[0].share, Some(0.6));
        assert_eq!(shown[0].rows[1].share, Some(0.4));
    }

    #[test]
    fn a_provider_with_spend_and_no_model_rows_partials_its_currency_group() {
        let rows = [
            row("claude", "USD", Some(3.0), Some(30)),
            row("cursor", "USD", Some(5.0), Some(100)),
        ];
        let mut sources = HashMap::new();
        sources.insert(
            "claude".to_string(),
            period(vec![model("sonnet", Some(3.0), Some(30))], false),
        );
        let shown = groups(&rows, &sources, &[]);
        assert!(shown[0].partial);
        assert!(shown[0].rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn pi_row_outside_the_overview_stays_out_of_the_model_ranking() {
        let rows = [
            row("codex", "USD", Some(60.0), Some(100)),
            RowFacts {
                included_in_overview: false,
                ..row("pi", "USD", Some(40.0), Some(500))
            },
        ];
        let mut sources = HashMap::new();
        sources.insert(
            "codex".to_string(),
            period(vec![model("gpt", Some(60.0), Some(100))], false),
        );
        sources.insert(
            "pi".to_string(),
            period(vec![model("gpt", Some(40.0), Some(500))], false),
        );
        let shown = groups(&rows, &sources, &[]);
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].rows.len(), 1);
        assert_eq!(shown[0].rows[0].share, Some(1.0));
    }

    #[test]
    fn model_sources_are_usd_whatever_the_provider_currency() {
        let rows = [row("kimik2", "EUR", Some(1.0), Some(10))];
        let mut sources = HashMap::new();
        sources.insert(
            "kimik2".to_string(),
            period(vec![model("k2", Some(1.0), Some(10))], false),
        );
        let built = model_sources_for_rows(&rows, &sources);
        assert_eq!(built[0].currency, "USD");
    }

    #[test]
    fn hidden_provider_leaves_the_ranking_and_restores_the_token_basis() {
        let rows = [
            row("claude", "USD", Some(0.0), Some(400)),
            row("codex", "USD", Some(50.0), Some(900)),
        ];
        let mut sources = HashMap::new();
        sources.insert(
            "claude".to_string(),
            period(
                vec![
                    model("unpriced-a", None, Some(100)),
                    model("unpriced-b", None, Some(300)),
                ],
                false,
            ),
        );
        sources.insert(
            "codex".to_string(),
            period(vec![model("gpt", Some(50.0), Some(900))], false),
        );
        let shown = groups(&rows, &sources, &[]);
        assert_eq!(shown[0].basis, None);
        assert!(shown[0].rows.iter().all(|row| row.share.is_none()));

        let hidden = groups(&rows, &sources, &[" CODEX ".to_string()]);
        assert_eq!(hidden[0].model_count, 2);
        assert_eq!(hidden[0].basis, Some(SpendModelShareBasis::Tokens));
        assert!(!hidden[0].partial);
        assert_eq!(hidden[0].rows[0].share, Some(0.75));
        assert_eq!(hidden[0].rows[1].share, Some(0.25));
    }

    #[test]
    fn hiding_one_of_seven_models_shows_all_six_without_a_control() {
        let rows = [
            row("claude", "USD", Some(6.0), Some(6)),
            row("codex", "USD", Some(1.0), Some(1)),
        ];
        let mut sources = HashMap::new();
        sources.insert(
            "claude".to_string(),
            period(
                (1..=6)
                    .map(|n| model(&format!("m{n}"), Some(1.0), Some(1)))
                    .collect(),
                false,
            ),
        );
        sources.insert(
            "codex".to_string(),
            period(vec![model("gpt", Some(1.0), Some(1))], false),
        );
        let shown = groups(&rows, &sources, &["codex".to_string()]);
        assert_eq!(shown[0].model_count, 6);
        assert_eq!(shown[0].collapsed_row_count, 6);
        assert_eq!(shown[0].rows.len(), 6);
    }

    #[test]
    fn pi_row_is_selected_when_pi_is_enabled() {
        assert!(session_replaying_row_selected(
            &std::collections::HashSet::from(["pi".to_string()]),
            &[]
        ));
        assert!(!session_replaying_row_selected(
            &std::collections::HashSet::from(["codex".to_string()]),
            &[]
        ));
    }

    #[test]
    fn pi_row_is_selected_when_a_pi_snapshot_is_cached() {
        // Pi is disabled now, but its cached snapshot still has a summary row.
        let cached = ProviderUsageSnapshot {
            provider_id: "pi".to_string(),
            ..ProviderUsageSnapshot::default()
        };
        assert!(session_replaying_row_selected(
            &std::collections::HashSet::new(),
            std::slice::from_ref(&cached)
        ));
        let other = ProviderUsageSnapshot {
            provider_id: "codex".to_string(),
            ..ProviderUsageSnapshot::default()
        };
        assert!(!session_replaying_row_selected(
            &std::collections::HashSet::new(),
            std::slice::from_ref(&other)
        ));
    }

    fn cached_spend_values() -> SpendValues {
        SpendValues {
            seven_day: None,
            thirty_day: None,
            seven_day_tokens: None,
            thirty_day_tokens: None,
            period_cost: None,
            period_tokens: None,
            source: "unavailable".to_string(),
            refreshing: false,
            stale_updated_at: None,
            model_source: None,
        }
    }

    fn partial_history(
        total_tokens: u64,
        known_subtotal_usd: Option<f64>,
    ) -> codexbar::spend_contract::LocalTokenHistorySummary {
        use codexbar::spend_contract::{LocalCostEstimate, LocalHistoryCoverage};

        codexbar::spend_contract::LocalTokenHistorySummary {
            total_tokens,
            session_count: 1,
            coverage: LocalHistoryCoverage::Partial,
            cost_estimate: LocalCostEstimate {
                known_subtotal_usd,
                ..LocalCostEstimate::default()
            },
            lower_bound: true,
        }
    }

    #[test]
    fn partial_local_history_keeps_the_estimate_and_marks_lower_bounds() {
        use codexbar::spend_contract::LocalHistoryCoverage;

        let seven = partial_history(100, Some(0.10));
        let thirty = partial_history(300, Some(0.25));
        let selected = partial_history(50, Some(0.04));
        let (spend, state) = local_history_spend_values(
            cached_spend_values(),
            &seven,
            &thirty,
            &selected,
            "local Muse logs",
        );
        let state = state.expect("partial history still publishes an estimate");
        assert_eq!(spend.seven_day, None);
        assert_eq!(spend.thirty_day, None);
        assert_eq!(spend.period_cost, None);
        assert_eq!(spend.seven_day_tokens, Some(100));
        assert_eq!(spend.thirty_day_tokens, Some(300));
        assert_eq!(spend.period_tokens, Some(50));
        assert_eq!(
            spend.source,
            "local Muse logs · known API list-price subtotal"
        );
        assert_eq!(state.lower_bounds, (true, true, true));
        assert_eq!(state.estimates.0, seven.cost_estimate);
        assert_eq!(state.estimates.1, thirty.cost_estimate);
        assert_eq!(state.period_estimate, selected.cost_estimate);
        assert!(state.period_cost_is_partial);

        let unavailable = codexbar::spend_contract::LocalTokenHistorySummary {
            coverage: LocalHistoryCoverage::Unavailable,
            ..codexbar::spend_contract::LocalTokenHistorySummary::default()
        };
        let (spend, state) = local_history_spend_values(
            cached_spend_values(),
            &unavailable,
            &unavailable,
            &unavailable,
            "local Grok sessions",
        );
        assert!(state.is_none());
        assert_eq!(spend.seven_day, None);
        assert_eq!(spend.thirty_day, None);
        assert_eq!(spend.source, "unavailable");
    }

    #[test]
    fn unpriced_local_history_row_keeps_the_known_subtotal_and_marks_partial() {
        use codexbar::spend_contract::{
            CostCoverageCounts, LocalCostEstimate, LocalHistoryCoverage, LocalTokenHistorySummary,
        };

        let complete = LocalTokenHistorySummary {
            total_tokens: 100,
            session_count: 1,
            coverage: LocalHistoryCoverage::Complete,
            cost_estimate: LocalCostEstimate {
                known_subtotal_usd: Some(5.0),
                coverage: CostCoverageCounts {
                    priced: 1,
                    unpriced: 0,
                    unmetered: 0,
                    estimated: 1,
                },
                ..LocalCostEstimate::default()
            },
            lower_bound: false,
        };
        let unpriced = LocalTokenHistorySummary {
            total_tokens: 100,
            session_count: 1,
            coverage: LocalHistoryCoverage::Complete,
            cost_estimate: LocalCostEstimate {
                known_subtotal_usd: Some(5.0),
                coverage: CostCoverageCounts {
                    priced: 0,
                    unpriced: 1,
                    unmetered: 0,
                    estimated: 1,
                },
                ..LocalCostEstimate::default()
            },
            lower_bound: false,
        };
        let (spend, state) = local_history_spend_values(
            cached_spend_values(),
            &complete,
            &complete,
            &unpriced,
            "local Grok sessions",
        );
        let state = state.expect("unpriced history still publishes an estimate");
        assert_eq!(spend.period_cost, None);
        assert_eq!(state.period_estimate.known_subtotal_usd, Some(5.0));
        assert!(state.period_cost_is_partial);

        let (spend, state) = local_history_spend_values(
            cached_spend_values(),
            &complete,
            &complete,
            &complete,
            "local Grok sessions",
        );
        let state = state.expect("complete history publishes an estimate");
        assert_eq!(spend.period_cost, Some(5.0));
        assert_eq!(state.period_estimate.known_subtotal_usd, Some(5.0));
        assert!(!state.period_cost_is_partial);
    }
}
