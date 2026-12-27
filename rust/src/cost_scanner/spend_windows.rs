//! The Usage & Spend window's periods, answered by one scan per provider.
//!
//! Codex: the year of daily activity is scanned once and every period inside it
//! is read from the same cache. A longer period, or one that cache cannot prove,
//! gets a scan of its own.
//! Claude: the transcripts are walked once and every row goes to each period
//! that counts it.

use chrono::{DateTime, Utc};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use super::claude_scan::ClaudeSummaryBuilder;
use super::daily_history::ClaudeDailyCosts;
use super::token_activity::{
    ClaudeActivity, codex_activity_cache_root, codex_activity_days, window_keys,
};
use super::{
    ClaudeDailyAndHourlyCosts, CostScanStats, CostScanner, CostSummary, TOKEN_ACTIVITY_DAYS,
    TokenActivityDay, is_cancelled,
};
use crate::core::{CostScanOptions, CostUsageCache};
use crate::cost_reporting_period::{CostReportingPeriod, cost_bucket_zone};

/// Codex numbers for the Usage & Spend window.
#[derive(Debug, Clone)]
pub struct CodexSpendWindows {
    pub seven: CostSummary,
    pub thirty: CostSummary,
    /// The period the user picked.
    pub selected: CostSummary,
    /// The last [`TOKEN_ACTIVITY_DAYS`] days, oldest first.
    pub activity: Vec<TokenActivityDay>,
}

/// Where the Codex scans read and keep their files. `None` is the user's own.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct CodexScanRoots<'a> {
    pub cache_root: Option<&'a Path>,
    pub sessions_dirs: Option<&'a [PathBuf]>,
    pub trace_database: Option<&'a Path>,
}

impl CodexScanRoots<'_> {
    fn scanner(&self, period: CostReportingPeriod, options: CostScanOptions) -> CostScanner {
        let mut scanner = CostScanner::for_period(period).with_options(options);
        scanner.cache_root = self.cache_root.map(Path::to_path_buf);
        scanner.sessions_dirs_override = self.sessions_dirs.map(<[PathBuf]>::to_vec);
        scanner.codex_trace_database_override = self.trace_database.map(Path::to_path_buf);
        scanner
    }
}

/// The 7-day, 30-day and selected Codex periods and the daily activity from one
/// scan of the activity year. A period that starts before the year, or that the
/// scan cannot prove, such as one with a fork whose parent log is gone, is
/// scanned on its own. A fork whose parent is older than a short
/// period is counted here, where a scan of that period alone leaves it
/// incomplete.
pub fn scan_codex_spend_windows(
    period: CostReportingPeriod,
    options: CostScanOptions,
) -> CodexSpendWindows {
    scan_codex_spend_windows_in(period, options, CodexScanRoots::default(), None).0
}

/// [`scan_codex_spend_windows`] over explicit roots. The stats are those of the
/// shared scan.
pub(super) fn scan_codex_spend_windows_in(
    period: CostReportingPeriod,
    options: CostScanOptions,
    roots: CodexScanRoots<'_>,
    cancel: Option<&AtomicBool>,
) -> (CodexSpendWindows, CostScanStats) {
    // Taken before the scan, so a midnight during it cannot ask for a day the
    // scan has not seen.
    let now = Utc::now();
    // The year-wide activity cache is scanned, not the main one: a wide scan
    // there would change the coverage the other callers rely on.
    // It never reaches past the year: an older log that cannot be resolved would
    // leave the whole activity chart unproven.
    let mut scanner = roots.scanner(
        CostReportingPeriod::Rolling(TOKEN_ACTIVITY_DAYS),
        CostScanOptions {
            include_pi_sessions: false,
            include_opencode_history: false,
            ..options
        },
    );
    scanner.cache_root = codex_activity_cache_root(roots.cache_root);
    let (_, stats, cache) = scanner.scan_codex_detailed_with_cache(cancel);
    let windows = codex_windows_from_scan(period, options, roots, now, (&stats, &cache), cancel);
    (windows, stats)
}

/// Every period from the cache of the shared scan, or from a scan of its own
/// where that cache does not prove it.
pub(super) fn codex_windows_from_scan(
    period: CostReportingPeriod,
    options: CostScanOptions,
    roots: CodexScanRoots<'_>,
    now: DateTime<Utc>,
    (stats, cache): (&CostScanStats, &CostUsageCache),
    cancel: Option<&AtomicBool>,
) -> CodexSpendWindows {
    let shared = (!is_cancelled(cancel) && !stats.codex_cache_trimmed).then_some(cache);
    let summary = |period| {
        let scanner = roots.scanner(period, options);
        shared
            .and_then(|cache| scanner.codex_summary_from_wider_scan(now, cache, cancel))
            .unwrap_or_else(|| scanner.scan_codex_with_cancel(cancel))
    };
    let seven = summary(CostReportingPeriod::Rolling(7));
    let thirty = summary(CostReportingPeriod::Rolling(30));
    let selected = match period {
        CostReportingPeriod::Rolling(7) => seven.clone(),
        CostReportingPeriod::Rolling(30) => thirty.clone(),
        _ => summary(period),
    };
    let keys = window_keys(cost_bucket_zone().date(now), TOKEN_ACTIVITY_DAYS);
    CodexSpendWindows {
        seven,
        thirty,
        selected,
        activity: codex_activity_days(cache, &keys),
    }
}

/// Claude numbers for the Usage & Spend window.
#[derive(Debug, Clone)]
pub struct ClaudeSpendWindows {
    pub seven: CostSummary,
    pub thirty: CostSummary,
    /// The period the user picked.
    pub selected: CostSummary,
    /// The last [`TOKEN_ACTIVITY_DAYS`] days, oldest first.
    pub activity: Vec<TokenActivityDay>,
    /// Daily and hourly costs of the picked period, as
    /// [`get_claude_daily_and_hourly_cost_history`](super::get_claude_daily_and_hourly_cost_history)
    /// returns them.
    pub trend: ClaudeDailyAndHourlyCosts,
}

/// The 7-day, 30-day and selected Claude periods, the daily activity and the
/// cost trend from one walk. Every number equals a separate scan's.
pub fn scan_claude_spend_windows(
    period: CostReportingPeriod,
    include_pi_sessions: bool,
) -> ClaudeSpendWindows {
    let scanner = CostScanner::for_period(period);
    scan_claude_spend_windows_in(&scanner, Utc::now(), include_pi_sessions, None).0
}

/// [`scan_claude_spend_windows`] for the period and folders of `scanner`. Also
/// returns how many transcripts the walk read, each of them once.
pub(super) fn scan_claude_spend_windows_in(
    scanner: &CostScanner,
    now: DateTime<Utc>,
    include_pi_sessions: bool,
    cancel: Option<&AtomicBool>,
) -> (ClaudeSpendWindows, usize) {
    let window = |period| {
        CostScanner {
            period,
            ..scanner.clone()
        }
        .claude_window(now)
    };
    let windows = [
        window(CostReportingPeriod::Rolling(7)),
        window(CostReportingPeriod::Rolling(30)),
        window(scanner.period),
    ];
    let repeated = matches!(scanner.period, CostReportingPeriod::Rolling(7 | 30));
    let mut summaries = windows.each_ref().map(ClaudeSummaryBuilder::new);
    let keys = window_keys(cost_bucket_zone().date(now), TOKEN_ACTIVITY_DAYS);
    let mut activity = ClaudeActivity::new(now, TOKEN_ACTIVITY_DAYS, &keys);
    let mut trend = ClaudeDailyCosts::new(now, scanner.period.sidecar_days(now));

    let [seven, thirty, selected] = windows.map(|window| window.cutoff);
    let cutoffs = [seven, thirty, selected, activity.cutoff, trend.cutoff];
    let roots = scanner.claude_projects_roots();
    let (walks, transcripts) =
        scanner.walk_claude_windows(&roots, cutoffs, cancel, |index, record| match index {
            3 => activity.add(record),
            4 => trend.add(record),
            // Copied from the 7 or 30 days below.
            2 if repeated => true,
            _ => summaries[index].add(record),
        });

    let [
        seven_walk,
        thirty_walk,
        selected_walk,
        activity_walk,
        trend_walk,
    ] = walks;
    let [seven, thirty, selected] = summaries;
    let seven = seven.finish(seven_walk, include_pi_sessions, cancel);
    let thirty = thirty.finish(thirty_walk, include_pi_sessions, cancel);
    let selected = match scanner.period {
        CostReportingPeriod::Rolling(7) => seven.clone(),
        CostReportingPeriod::Rolling(30) => thirty.clone(),
        _ => selected.finish(selected_walk, include_pi_sessions, cancel),
    };
    let windows = ClaudeSpendWindows {
        seven,
        thirty,
        selected,
        activity: activity.finish(activity_walk, is_cancelled(cancel)).0,
        trend: trend.finish(trend_walk, is_cancelled(cancel)).0,
    };
    (windows, transcripts)
}
