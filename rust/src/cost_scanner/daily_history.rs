//! Per-day cost and token series for the charts, plus the day-slot helpers they share.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Duration, NaiveDate, Utc};

use super::{
    ClaudeFileScanResult, ClaudeRecordWalk, ClaudeUsageRecord, CostScanner, CostSummary,
    checked_add_assign, claude_scan::add_claude_cost_to_day, today,
    zero_fill_uninitialized_claude_daily_costs,
};
use crate::core::CostUsageDayRange;
use crate::cost_reporting_period::cost_bucket_zone;
use crate::opencodego_local;
use crate::opencodego_local::codex_history;

use super::hourly::{HourlyCostAccumulator, HourlyCostPoint};

/// Check if any cost usage sources are available
#[allow(
    dead_code,
    reason = "utility probe for cost-usage availability; not yet wired into all call sites"
)]
pub fn has_cost_usage_sources() -> bool {
    let scanner = CostScanner::new(1);
    scanner
        .get_codex_sessions_dirs()
        .iter()
        .any(|dir| dir.exists())
        || scanner.claude_projects_roots().has_possible_roots()
        || crate::pi_session_cost::pi_compatible_session_roots(crate::pi_session_cost::scan_home())
            .iter()
            .any(|dir| dir.exists())
}

/// One `init` slot per day key, from `end` back over `days` days.
pub(super) fn day_slots<T: Clone>(end: NaiveDate, days: u32, init: T) -> HashMap<String, T> {
    (0..days)
        .map(|days_ago| {
            let date = end - Duration::days(i64::from(days_ago));
            (today::day_key(date), init.clone())
        })
        .collect()
}

pub(super) fn sorted_days<T>(days: HashMap<String, T>) -> Vec<(String, T)> {
    let mut days: Vec<_> = days.into_iter().collect();
    days.sort_by(|left, right| left.0.cmp(&right.0));
    days
}

/// One packed Codex cache day summarized on its own, with its cost.
pub(super) fn codex_day_summary(
    day_key: &str,
    models: &HashMap<String, Vec<i64>>,
    splits: &crate::core::CodexRequestSplits,
) -> Option<(CostSummary, f64)> {
    let day = CostUsageDayRange::parse_day_key(day_key)?;
    let one_day = HashMap::from([(day_key.to_string(), models.clone())]);
    let one_splits: crate::core::CodexRequestSplits = splits
        .get(day_key)
        .map(|models| HashMap::from([(day_key.to_string(), models.clone())]))
        .unwrap_or_default();
    let mut summary = CostSummary::default();
    let (cost, _) = crate::codex_costs::add_codex_days_map_to_summary_split(
        &mut summary,
        &one_day,
        &one_splits,
        &CostUsageDayRange::new(day, day),
    );
    Some((summary, cost))
}

/// Get daily cost history for the last N days
/// Returns calendar-preserving daily costs sorted by date. `None` means the day
/// is unscanned or contains unpriced Codex usage; `Some(0)` is a known zero.
pub fn get_daily_cost_history(provider: &str, days: u32) -> Vec<(String, Option<f64>)> {
    get_daily_cost_and_incomplete_history(provider, days).0
}

/// Daily cost series plus per-day incomplete request counts.
pub type DailyCostAndIncomplete = (Vec<(String, Option<f64>)>, Vec<(String, u32)>);

/// Daily cost history plus, for Claude, the per-day count of incomplete proxy
/// requests (upstream 0.60.5 #3688). Days with no incomplete request are
/// absent from the second vector; it is empty for every other provider.
pub fn get_daily_cost_and_incomplete_history(provider: &str, days: u32) -> DailyCostAndIncomplete {
    if provider == "claude" {
        let ((daily, _, _), incomplete) = claude_daily_cost_history(days);
        return (daily, incomplete);
    }
    (daily_cost_history(provider, days), Vec::new())
}

/// Daily costs, local-hour costs, and whether the Claude walk was complete.
pub type ClaudeDailyAndHourlyCosts = (Vec<(String, Option<f64>)>, Vec<HourlyCostPoint>, bool);

/// Claude daily costs plus local-hour costs from one de-duplicated log walk.
/// The hourly series is empty unless the walk read every file completely, so
/// a partial scan never draws an hour lower than it was. The flag reports
/// whether the walk was complete.
pub fn get_claude_daily_and_hourly_cost_history(days: u32) -> ClaudeDailyAndHourlyCosts {
    claude_daily_cost_history(days).0
}

fn claude_daily_cost_history(days: u32) -> (ClaudeDailyAndHourlyCosts, Vec<(String, u32)>) {
    let now = Utc::now();
    let mut costs = ClaudeDailyCosts::new(now, days);
    let cutoff = costs.cutoff;
    let walk =
        CostScanner::new(days).walk_claude_records(&cutoff, None, |record| costs.add(record));
    costs.finish(walk, false)
}

/// Builds the daily and local-hour cost series from the rows of a Claude walk.
pub(super) struct ClaudeDailyCosts {
    /// Where the walk that supplies the rows starts.
    pub(super) cutoff: DateTime<Utc>,
    daily: HashMap<String, Option<f64>>,
    unknown_dates: HashSet<String>,
    hourly: HourlyCostAccumulator,
    day: LastDayKey,
}

/// The day key of the last date asked for. Neighbouring rows mostly share one,
/// and writing it out for every row is slow.
#[derive(Default)]
pub(super) struct LastDayKey(Option<(NaiveDate, String)>);

impl LastDayKey {
    pub(super) fn key(&mut self, date: NaiveDate) -> &str {
        let (last, text) = self
            .0
            .get_or_insert_with(|| (date, String::with_capacity(10)));
        if *last != date || text.is_empty() {
            *last = date;
            text.clear();
            if today::write_day_key(text, date).is_err() {
                *text = today::day_key(date);
            }
        }
        text
    }
}

impl ClaudeDailyCosts {
    pub(super) fn new(now: DateTime<Utc>, days: u32) -> Self {
        Self {
            cutoff: now - Duration::days(i64::from(days)),
            daily: day_slots(cost_bucket_zone().date(now), days, None),
            unknown_dates: HashSet::new(),
            hourly: HourlyCostAccumulator::default(),
            day: LastDayKey::default(),
        }
    }

    pub(super) fn add(&mut self, record: &ClaudeUsageRecord) -> bool {
        let Some(timestamp) = record.timestamp else {
            return true;
        };
        let zone = cost_bucket_zone();
        let day = self.day.key(zone.date(timestamp));
        if self.daily.contains_key(day) {
            self.hourly.add(zone, timestamp, record.cost);
        }
        add_claude_cost_to_day(&mut self.daily, &mut self.unknown_dates, day, record)
    }

    /// The series and the incomplete requests per day. Unless the walk read
    /// every file, no day is a known zero and there are no hours.
    pub(super) fn finish(
        mut self,
        walk: ClaudeRecordWalk,
        cancelled: bool,
    ) -> (ClaudeDailyAndHourlyCosts, Vec<(String, u32)>) {
        let complete = walk.roots_present && !cancelled && walk.scan.is_complete();
        let mut hourly = Vec::new();
        if complete {
            zero_fill_uninitialized_claude_daily_costs(&mut self.daily, &self.unknown_dates);
            hourly = self.hourly.into_points();
        }
        (
            (sorted_days(self.daily), hourly, complete),
            walk.incomplete.daily_sorted(),
        )
    }
}

fn daily_cost_history(provider: &str, days: u32) -> Vec<(String, Option<f64>)> {
    let scanner = CostScanner::new(days);
    let today = cost_bucket_zone().date(Utc::now());
    let mut daily_costs = day_slots(
        today,
        days,
        (provider != "codex" && provider != "pi").then_some(0.0),
    );

    match provider {
        "codex" => {
            // Warm/refresh the disk cache, then price from packed days. v0.56.1
            // preserves every calendar slot and distinguishes covered zero from
            // unscanned/unpriced history.
            let (_summary, _stats, cache) = scanner.scan_codex_detailed_with_cache(None);
            if cache.previous_report.is_none() && !cache.codex_scan_incomplete {
                for (day_key, slot) in &mut daily_costs {
                    if cache
                        .scan_since_key
                        .as_deref()
                        .is_some_and(|since| day_key.as_str() >= since)
                        && cache
                            .scan_until_key
                            .as_deref()
                            .is_some_and(|until| day_key.as_str() <= until)
                    {
                        *slot = Some(0.0);
                    }
                }
            }
            for (day_key, models) in &cache.days {
                let Some(slot) = daily_costs.get_mut(day_key) else {
                    continue;
                };
                let Some((day, cost)) =
                    codex_day_summary(day_key, models, &cache.codex_request_splits)
                else {
                    continue;
                };
                *slot = (!day.model_pricing_completeness.is_partial()).then_some(cost);
            }
        }
        "opencodego" => {
            // Per-day cost from the local OpenCode SQLite reader (upstream #2649).
            // Rows are grouped by local calendar day to match Codex/Claude keying.
            for (day_key, cost) in opencodego_local::daily_cost_series(Utc::now(), days) {
                if let Some(slot) = daily_costs.get_mut(&day_key) {
                    *slot = Some(slot.unwrap_or(0.0) + cost);
                }
            }
        }
        "pi" => {
            let scan = crate::pi_session_cost::scan_pi_daily(days, None);
            for (day_key, cost) in &scan.costs {
                if let Some(slot) = daily_costs.get_mut(day_key) {
                    *slot = (!scan.unpriced_days.contains(day_key)).then_some(*cost);
                }
            }
            if scan.history_coverage_established {
                for (day_key, slot) in &mut daily_costs {
                    if slot.is_none() && !scan.unpriced_days.contains(day_key) {
                        *slot = Some(0.0);
                    }
                }
            }
        }
        _ => {}
    }

    sorted_days(daily_costs)
}

/// Add this device's opt-in OpenCode recorded spend (upstream #4786) to the
/// Codex series from [`get_daily_cost_history`] and [`get_daily_token_history`].
/// Those stay native-only, so Usage & Spend never sees it. Under an explicit
/// `CODEX_HOME` nothing is added. Returns true when the token series is no
/// longer exact.
pub fn add_opencode_history_to_codex_daily(
    costs: &mut [(String, Option<f64>)],
    tokens: &mut [(String, u64)],
) -> bool {
    if !codex_history::codex_home_is_ambient(std::env::var("CODEX_HOME").ok().as_deref()) {
        return false;
    }
    codex_history::append_to_codex_daily(cost_bucket_zone(), costs, tokens)
}

/// Daily token totals (provider-aware, see [`cache_is_separate_from_input`])
/// for the Tokens chart mode, plus
/// whether local history looks incomplete at the old edge of the window
/// (Codex backfill still in progress → the chart shows a "Refreshing"
/// marker; upstream 0.50.0 #2930).
pub fn get_daily_token_history(provider: &str, days: u32) -> (Vec<(String, u64)>, bool) {
    let scanner = CostScanner::new(days);
    let today = cost_bucket_zone().date(Utc::now());
    let mut daily_tokens = day_slots(today, days, 0u64);
    let mut covered_days: HashSet<String> = HashSet::new();
    let mut opencodego_unknown = false;

    match provider {
        "codex" => {
            // Warm/refresh the disk cache, then read exact local token totals
            // from packed days through the same summary path the cost chart
            // uses.
            let (_summary, _stats, cache) = scanner.scan_codex_detailed_with_cache(None);
            for (day_key, models) in &cache.days {
                let Some(slot) = daily_tokens.get_mut(day_key) else {
                    continue;
                };
                let Some((day, _)) =
                    codex_day_summary(day_key, models, &cache.codex_request_splits)
                else {
                    continue;
                };
                *slot = day.total_tokens_for_provider("codex");
                covered_days.insert(day_key.clone());
            }
        }
        "claude" => {
            // Per-day token breakdown from the same de-duplicated record walk
            // as the cost chart. Only a complete valid walk establishes
            // authoritative coverage of the requested history window.
            let cutoff = Utc::now() - Duration::days(days as i64);
            let walk = scanner.walk_claude_records(&cutoff, None, |record| {
                add_claude_record_to_daily_tokens(&mut daily_tokens, record)
            });
            if walk.roots_present {
                mark_claude_daily_token_coverage(&mut covered_days, &daily_tokens, walk.scan);
            }
        }
        "pi" => {
            let scan = crate::pi_session_cost::scan_pi_daily(days, None);
            for (day_key, tokens) in scan.tokens {
                if let Some(slot) = daily_tokens.get_mut(&day_key) {
                    *slot = tokens;
                }
            }
            if scan.history_coverage_established {
                covered_days.extend(daily_tokens.keys().cloned());
            }
        }
        "opencodego" => match opencodego_local::daily_token_series(Utc::now(), days) {
            Some(series) => {
                for (day_key, tokens) in series {
                    if let Some(slot) = daily_tokens.get_mut(&day_key) {
                        *slot = tokens;
                    }
                }
            }
            None => opencodego_unknown = true,
        },
        _ => {}
    }

    let result = sorted_days(daily_tokens);

    let incomplete = if opencodego_unknown {
        true
    } else if matches!(provider, "claude" | "pi") {
        // A complete filesystem scan covers the requested window even when
        // the roots contain no sessions; failed scans leave coverage empty.
        covered_days.is_empty()
    } else {
        // Codex catch-up may not have reached the oldest quarter of the window.
        provider == "codex"
            && !covered_days.is_empty()
            && covered_days.len() < days as usize
            && result[..(result.len() / 4).max(1)]
                .iter()
                .any(|(date, _)| !covered_days.contains(date))
    };

    (result, incomplete)
}

pub(super) fn add_claude_record_to_daily_tokens(
    daily_tokens: &mut HashMap<String, u64>,
    record: &ClaudeUsageRecord,
) -> bool {
    let Some(timestamp) = record.timestamp else {
        return true;
    };
    let day = today::day_key(cost_bucket_zone().date(timestamp));
    add_claude_tokens_to_day(daily_tokens, &day, record)
}

/// Add the tokens of a record that falls on `day`.
pub(super) fn add_claude_tokens_to_day(
    daily_tokens: &mut HashMap<String, u64>,
    day: &str,
    record: &ClaudeUsageRecord,
) -> bool {
    if let Some(slot) = daily_tokens.get_mut(day) {
        // Claude reports cache reads and writes separately from input, so the
        // day total includes them (same rule as the window and model totals).
        let Some(tokens) = record
            .input
            .checked_add(record.output)
            .and_then(|tokens| tokens.checked_add(record.cache_read))
            .and_then(|tokens| tokens.checked_add(record.cache_create))
        else {
            return false;
        };
        return checked_add_assign(slot, tokens);
    }
    true
}

pub(super) fn mark_claude_daily_token_coverage(
    covered_days: &mut HashSet<String>,
    daily_tokens: &HashMap<String, u64>,
    scan_result: ClaudeFileScanResult,
) {
    if scan_result.is_complete() {
        covered_days.extend(daily_tokens.keys().cloned());
    } else {
        covered_days.clear();
    }
}
