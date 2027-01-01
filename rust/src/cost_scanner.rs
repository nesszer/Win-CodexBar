//! Local cost-usage scanner for Codex and Claude
//!
//! Scans local JSONL log files to aggregate token usage and calculate costs.
//!
//! Codex production path loads/saves [`crate::core::CostUsageCache`] under
//! `{cache}/CodexBar/cost-usage/`, skips unchanged files by mtime+size, resumes
//! partial files from `parsed_bytes`, honors [`crate::core::CostScanOptions`]
//! debounce (default 60s; `app_driven` forces a fresh inspection), and checks
//! cancel flags between files.

use chrono::{DateTime, NaiveDate, Utc};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::agent_sessions::claude_desktop::{
    ClaudeDesktopCostRoots, ClaudeDesktopProjectsLocator, cost_scan_budget,
};
use crate::claude_quota_history::ClaudeQuotaHistoryRecord;
#[cfg(test)]
use crate::codex_costs::tests::scan_codex_file_cost;
use crate::codex_costs::{
    add_codex_days_map_to_summary, add_codex_records_to_summary, codex_scan_dates,
    merge_codex_records_into_days, merge_codex_records_into_request_split,
    unmerge_codex_records_from_days,
};
use crate::core::{
    CachedCostReport, CodexScanPauseReason, CostScanOptions, CostUsageCache, CostUsageDayRange,
    CostUsageFileUsage, JsonlScanner, ProviderId,
};
use crate::cost_reporting_period::{CostReportingPeriod, MAX_ROLLING_DAYS};
use crate::opencodego_local;
use claude_read_ahead::{replay_in_order, worker_count};
mod claude_breakdowns;
mod claude_events;
mod claude_incomplete;
mod claude_pricing;
mod claude_read_ahead;
mod claude_roots;
mod claude_scan;
mod claude_transcript_cache;
mod claude_transcript_store;
mod claude_usage;
mod codex;
pub(crate) use codex::archived_only_cache as reduced_codex_cache;
pub use codex::hydrate_request_splits as hydrate_codex_request_splits;
mod daily_history;
mod hourly;
mod read_receipt;
mod spend_windows;
mod stats;
mod today;
mod token_activity;
mod window;
pub use claude_breakdowns::{
    ClaudeBreakdowns, ClaudeProjectBreakdown, ClaudeSessionBreakdown, ClaudeUsageTotals,
};
use claude_events::{ClaudeEvent, is_preliminary_claude_usage};
pub use claude_incomplete::ClaudeIncompleteReport;
use claude_incomplete::ClaudeIncompleteTracker;
use claude_pricing::ClaudeScanPricingResolver;
#[cfg(test)]
use claude_scan::scan_claude_file_with_pricing;
use claude_scan::{
    ClaudeFileWindow, ClaudeSummaryBuilder, add_claude_record_to_daily_costs,
    add_claude_record_to_summary, checked_add_assign, finalize_claude_summary,
    quota_history_record_from_usage, scan_claude_file_windows,
    zero_fill_uninitialized_claude_daily_costs,
};
use claude_transcript_cache::{TranscriptPersistence, prune_existing_store};
use claude_usage::{ClaudeCountedKeys, ClaudeUsageDedupKey};
pub use daily_history::{
    ClaudeDailyAndHourlyCosts, DailyCostAndIncomplete, add_opencode_history_to_codex_daily,
    get_claude_daily_and_hourly_cost_history, get_daily_cost_and_incomplete_history,
    get_daily_cost_history, get_daily_token_history, has_cost_usage_sources,
};
use daily_history::{add_claude_record_to_daily_tokens, day_slots, sorted_days};
pub use hourly::HourlyCostPoint;
pub use read_receipt::CodexScanReadReceipt;
pub use spend_windows::{
    ClaudeSpendWindows, CodexSpendWindows, scan_claude_spend_windows, scan_codex_spend_windows,
};
pub use stats::CostScanStats;
pub use today::TodayUsage;
pub use token_activity::{TOKEN_ACTIVITY_DAYS, TokenActivityDay, daily_token_activity};

/// Completeness of the pricing coverage in a [`CostSummary`] (upstream 0.48.0 F18).
///
/// `Complete` means every billed model resolved a canonical or fast-rate price.
/// `Partial` means at least one model was deliberately unpriced (routing rows like
/// `codex-auto-review`) or fell back to a legacy default; the breakdown is still
/// shown but the total is labeled partial.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ModelPricingCompleteness {
    /// Every model resolved a canonical price.
    #[default]
    Complete,
    /// At least one model was unpriced or used a fallback rate.
    Partial {
        /// Model IDs that were deliberately unpriced (routing rows).
        unpriced_models: Vec<String>,
    },
}

impl ModelPricingCompleteness {
    pub fn is_partial(&self) -> bool {
        matches!(self, Self::Partial { .. })
    }

    /// Record `model` as unpriced, which makes the breakdown partial.
    pub(crate) fn mark_unpriced(&mut self, model: &str) {
        match self {
            Self::Complete => {
                *self = Self::Partial {
                    unpriced_models: vec![model.to_string()],
                };
            }
            Self::Partial { unpriced_models } => {
                if !unpriced_models.iter().any(|known| known == model) {
                    unpriced_models.push(model.to_string());
                }
            }
        }
    }
}

/// Cost summary from scanning local logs
#[derive(Debug, Clone, Default)]
pub struct CostSummary {
    /// Total cost in USD for the period
    pub total_cost_usd: f64,
    /// Total input tokens
    pub input_tokens: u64,
    /// Total output tokens
    pub output_tokens: u64,
    /// Total cached input tokens
    pub cached_tokens: u64,
    /// Total reasoning tokens when every contributing row reports them
    pub reasoning_tokens: Option<u64>,
    /// Number of sessions/conversations scanned
    pub sessions_count: u32,
    /// Cost breakdown by model
    pub by_model: HashMap<String, f64>,
    /// Token breakdown by model
    pub by_model_tokens: HashMap<String, ModelTokenCounts>,
    /// Codex cost split by speed/tier when local logs expose it.
    pub by_speed: HashMap<String, f64>,
    /// Codex token split by speed/tier when local logs expose it.
    pub by_speed_tokens: HashMap<String, ModelTokenCounts>,
    /// Model IDs that were priced with fallback rates because no canonical rate is available.
    pub unknown_models: HashSet<String>,
    /// Completeness of pricing coverage (Complete vs Partial). Surfaced in the CLI
    /// cost JSON so callers can label a partial breakdown (upstream 0.48.0 F18).
    pub model_pricing_completeness: ModelPricingCompleteness,
    /// Whether the scan's coverage of the requested history window is established
    /// (not pending a catch-up re-scan). `true` when the cache is fresh (within the
    /// debounce window) or the scan just completed; `false` when the cache is stale
    /// or empty and a re-scan would be required (upstream 0.48.0 A16).
    pub history_coverage_established: bool,
    /// True when the scan completed with zero results — a *known* zero, not a
    /// missing scan. Set only when `history_coverage_established` is true and
    /// the scan found no sessions/tokens (upstream 0.50.1 #2932). Never
    /// fabricated on incomplete scans.
    pub known_zero: bool,
    /// When the saved Codex report behind these totals was built. None when the
    /// totals were measured by this scan, and for every other provider.
    pub saved_report_updated_at: Option<String>,
    /// Claude preliminary proxy rows (null stop reason, input only) that were
    /// excluded from cost and tokens and never superseded by a completed row
    /// (upstream 0.60.5 #3688). Zero for every other provider.
    pub incomplete_request_count: u32,
    /// Incomplete Claude request counts per model.
    pub incomplete_by_model: HashMap<String, u32>,
    /// Recorded rows whose input/output token counts were missing, malformed or
    /// unusable (OpenCode local history). Any non-zero value makes the window's
    /// token fields unknown rather than zero, because a sum that skipped such a row
    /// is not exact. Costs are unaffected. Zero for every other provider.
    pub unknown_token_rows: u32,
    /// Unknown-token row counts per model, keyed like `by_model`. Zero for every
    /// other provider.
    pub unknown_token_rows_by_model: HashMap<String, u32>,
    /// Rows whose cost the source recorded instead of CodexBar estimating it
    /// from list prices (opt-in OpenCode history in the Codex view, upstream
    /// #4786). Zero everywhere else.
    pub recorded_cost_rows: u32,
    /// Pi conversations (upstream #5025), one row per session, built from the
    /// same rows as the totals. Empty for every other provider.
    pub pi_sessions: Vec<crate::pi_session_cost::PiSessionBreakdown>,
    /// Pi projects: sessions grouped by working directory. Empty for every other provider.
    pub pi_projects: Vec<crate::pi_session_cost::PiProjectBreakdown>,
    /// Claude conversations (upstream #5026), one row per session, built
    /// from the same de-duplicated rows as the totals. Empty for every
    /// other provider.
    pub claude_sessions: Vec<ClaudeSessionBreakdown>,
    /// Claude projects: sessions grouped by their first recorded working
    /// directory; Pi/OMP-compatible merged usage lands in the unnamed
    /// project. Empty for every other provider.
    pub claude_projects: Vec<ClaudeProjectBreakdown>,
    /// Pi/OMP-compatible rows merged into this Claude summary. They have no
    /// native session, so session grouping omits them (the text report
    /// warns) while project grouping folds them into the unnamed project.
    pub claude_pi_merged: bool,
    /// Period start date
    pub period_start: Option<NaiveDate>,
    /// Period end date
    pub period_end: Option<NaiveDate>,
}

/// Per-model token counts
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelTokenCounts {
    pub input_tokens: u64,
    pub output_tokens: u64,
    /// Cache bucket: the cached share inside `input_tokens` plus the
    /// separate `cache_read_tokens` + `cache_creation_tokens` lanes.
    /// Codex-convention sources keep every cached token inside
    /// `input_tokens` and leave the lane fields at 0; Claude/Pi/OpenCode
    /// sources keep the lanes outside `input_tokens` and set
    /// `cached_tokens` to their sum. Every writer adds to all fields, so
    /// merged counts stay additive and
    /// `cached_tokens - cache_read_tokens - cache_creation_tokens` is always
    /// the inside-input share.
    pub cached_tokens: u64,
    /// Cache-read lane, recorded only by sources that keep it outside
    /// `input_tokens`.
    pub cache_read_tokens: u64,
    /// Cache-creation lane, recorded only by sources that keep it outside
    /// `input_tokens`.
    pub cache_creation_tokens: u64,
    pub reasoning_tokens: Option<u64>,
}

impl ModelTokenCounts {
    pub fn total(&self) -> u64 {
        self.input_tokens.saturating_add(self.output_tokens)
    }

    /// Total for sources that report cache reads/writes as classes separate
    /// from `input_tokens` (Claude JSONL). Codex already includes cached input
    /// in `input_tokens`, so use [`Self::total`] there.
    pub fn total_with_separate_cache(&self) -> u64 {
        self.total().saturating_add(self.cached_tokens)
    }

    /// Provider-aware total; see [`cache_is_separate_from_input`].
    pub fn total_for_provider(&self, provider: &str) -> u64 {
        if cache_is_separate_from_input(provider) {
            self.total_with_separate_cache()
        } else {
            self.total()
        }
    }
}

/// Local JSONL sources disagree about whether cache reads are already part of
/// `input_tokens`. Codex reports `input_tokens` with cached input included
/// (`CodexTokenCounts::from_values` clamps `cached` to `input`, and codex
/// pricing subtracts it back out); Claude reports cache read/creation as
/// separate classes. A total must not add the cache bucket for the former.
/// OpenCodex imports are not native rows and keep their own resolved totals
/// (see `spend_contract::opencodex`).
pub fn cache_is_separate_from_input(provider: &str) -> bool {
    provider != "codex"
}

impl CostSummary {
    pub fn format_total(&self) -> String {
        format!("${:.2}", self.total_cost_usd)
    }

    /// False when some contributing row had no usable token counts, so the token
    /// fields are unknown rather than exact. Costs are unaffected.
    pub fn tokens_known(&self) -> bool {
        self.unknown_token_rows == 0
    }

    /// Provider-aware window total, same rule as
    /// [`ModelTokenCounts::total_for_provider`].
    pub fn total_tokens_for_provider(&self, provider: &str) -> u64 {
        let total = self.input_tokens.saturating_add(self.output_tokens);
        if cache_is_separate_from_input(provider) {
            total.saturating_add(self.cached_tokens)
        } else {
            total
        }
    }
}

fn is_cancelled(cancel: Option<&AtomicBool>) -> bool {
    cancel.is_some_and(|flag| flag.load(Ordering::Relaxed))
}

fn unix_now_ms() -> i64 {
    system_time_to_unix_ms(Some(SystemTime::now()))
}

/// Milliseconds since the Unix epoch, clamped to `i64::MAX`; 0 when unknown.
fn system_time_to_unix_ms(modified: Option<SystemTime>) -> i64 {
    modified
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

/// File length as the cache stores it, clamped to `i64::MAX`.
fn file_len_i64(metadata: &fs::Metadata) -> i64 {
    i64::try_from(metadata.len()).unwrap_or(i64::MAX)
}

#[derive(Debug)]
struct ClaudeUsageRecord {
    model: String,
    pricing_known: bool,
    timestamp: Option<DateTime<Utc>>,
    dedup_key: Option<ClaudeUsageDedupKey>,
    input: u64,
    output: u64,
    cache_create: u64,
    cache_read: u64,
    /// `None` means pricing was unavailable or produced a non-finite value.
    /// Keep that distinct from a real zero-dollar row.
    cost: Option<f64>,
    /// The line's session id, or the transcript-path fallback. Set only on
    /// records that passed de-duplication, for the group breakdowns.
    session_id: Option<String>,
    /// The line's working directory, trimmed. Set only on counted records.
    cwd: Option<String>,
}

/// Exact Claude request rows retained for quota-window projection.
///
/// This is intentionally separate from [`CostSummary`].  The summary is a
/// presentation aggregate, while quota history needs timestamps, dedup keys,
/// and independent completeness for tokens and pricing.
#[derive(Debug, Clone, Default)]
pub struct ClaudeQuotaHistoryScan {
    pub records: Vec<ClaudeQuotaHistoryRecord>,
    pub history_coverage_established: bool,
}

/// All chart-facing Claude history derived from one project-tree traversal.
///
/// The result keeps provider parsing and aggregation in Rust so callers can
/// render daily cost, daily tokens, local summary, and quota windows without
/// starting independent Claude scans. Transcript rows are deliberately marked
/// as unattributed until a trustworthy historical account signal exists.
#[derive(Debug, Clone)]
pub struct ClaudeChartSnapshot {
    /// Totals for the day the scan bucketed against (the window's last day).
    pub today: TodayUsage,
    pub summary: CostSummary,
    pub daily_cost: Vec<(String, Option<f64>)>,
    pub daily_tokens: Vec<(String, u64)>,
    /// Incomplete request count per local day; only days with a count appear.
    pub daily_incomplete: Vec<(String, u32)>,
    pub quota_history: ClaudeQuotaHistoryScan,
}
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct ClaudeFileScanResult {
    counted: usize,
    malformed_lines: u32,
    incomplete_requests: u32,
    read_failures: u32,
    aggregation_failures: u32,
}

impl ClaudeFileScanResult {
    fn absorb(&mut self, other: Self) {
        self.counted += other.counted;
        self.malformed_lines = self.malformed_lines.saturating_add(other.malformed_lines);
        self.incomplete_requests = self
            .incomplete_requests
            .saturating_add(other.incomplete_requests);
        self.read_failures = self.read_failures.saturating_add(other.read_failures);
        self.aggregation_failures = self
            .aggregation_failures
            .saturating_add(other.aggregation_failures);
    }

    fn is_complete(self) -> bool {
        self.malformed_lines == 0
            && self.incomplete_requests == 0
            && self.read_failures == 0
            && self.aggregation_failures == 0
    }
}

/// One de-duplicated pass over every Claude transcript root.
#[derive(Debug, Default)]
struct ClaudeRecordWalk {
    roots_present: bool,
    /// The walk read only a token account's mapped config directory.
    account_mapped: bool,
    scan: ClaudeFileScanResult,
    incomplete: ClaudeIncompleteReport,
    /// Files that contributed at least one record.
    files_with_usage: u32,
}

#[derive(Debug, Clone)]
pub struct CostScanner {
    /// The window every scan resolves at its own start (never cached as dates).
    period: CostReportingPeriod,
    options: CostScanOptions,
    cache_root: Option<PathBuf>,
    /// Scope the Codex cache to the home of injected sessions roots as well (tests).
    codex_home_scoped: bool,
    /// When set, bypass normal sessions-dir discovery (tests / inject roots).
    sessions_dirs_override: Option<Vec<PathBuf>>,
    /// Explicit Codex trace database (tests / inject roots). Without it the
    /// ambient `CODEX_HOME` database is used, unless sessions dirs are injected.
    codex_trace_database_override: Option<PathBuf>,
    claude_account_directory: ClaudeAccountDirectory,
    claude_desktop_app_data: ClaudeDesktopAppData,
    /// Opt-in on-disk store for parsed Claude transcripts; None keeps the scan in memory.
    claude_transcript_store: Option<PathBuf>,
}

/// Set once per process by an app's `main`. When on, Claude scans that have no
/// explicit store path persist parsed transcripts under the cache root.
static CLAUDE_TRANSCRIPT_STORE_ENABLED: AtomicBool = AtomicBool::new(false);

/// Turn on the on-disk Claude transcript store for this process. Call once at
/// startup in the CLI, GPUI and Tauri `main`; tests never call it.
pub fn enable_claude_transcript_store() {
    CLAUDE_TRANSCRIPT_STORE_ENABLED.store(true, Ordering::Relaxed);
}

/// Where a Claude scan learns the config directory mapped to the active token
/// account (upstream 0.77.0 #4556).
#[derive(Debug, Clone)]
enum ClaudeAccountDirectory {
    /// Read the active Claude token account when the scan resolves its roots.
    ActiveTokenAccount,
    /// An explicit mapping; None keeps the combined history.
    Fixed(Option<PathBuf>),
}

impl Default for ClaudeAccountDirectory {
    fn default() -> Self {
        // Unit tests never read the developer's real token-accounts file.
        if cfg!(any(test, feature = "test-support")) {
            Self::Fixed(None)
        } else {
            Self::ActiveTokenAccount
        }
    }
}

/// Where a Claude scan finds Claude Desktop application data, which holds
/// Cowork audit transcripts and Desktop project stores (upstream 0.77.1 #3209).
#[derive(Debug, Clone)]
enum ClaudeDesktopAppData {
    /// The per-user Claude Desktop folders: classic `%APPDATA%\Claude` and the
    /// Microsoft Store package stores.
    Discover,
    /// Explicit application-data roots. Unit tests use this so the developer's
    /// real Desktop folders never reach a fixture.
    Fixed(Vec<PathBuf>),
}

impl Default for ClaudeDesktopAppData {
    fn default() -> Self {
        // Unit tests never read the developer's real Claude Desktop folders.
        if cfg!(any(test, feature = "test-support")) {
            Self::Fixed(Vec::new())
        } else {
            Self::Discover
        }
    }
}

impl CostScanner {
    /// Create a new scanner for the last N days (default 60s cache debounce).
    pub fn new(days: u32) -> Self {
        Self::for_period(CostReportingPeriod::Rolling(days))
    }

    /// Create a scanner for a reporting period. `new(days)` is
    /// `for_period(CostReportingPeriod::Rolling(days))`.
    pub fn for_period(period: CostReportingPeriod) -> Self {
        Self {
            period,
            options: CostScanOptions::default(),
            cache_root: None,
            codex_home_scoped: false,
            sessions_dirs_override: None,
            codex_trace_database_override: None,
            claude_account_directory: ClaudeAccountDirectory::default(),
            claude_desktop_app_data: ClaudeDesktopAppData::default(),
            claude_transcript_store: None,
        }
    }

    /// The reporting period this scanner resolves on every scan.
    pub fn period(&self) -> CostReportingPeriod {
        self.period
    }

    /// Override scan options (e.g. [`CostScanOptions::app_driven`] for force refresh).
    pub fn with_options(mut self, options: CostScanOptions) -> Self {
        self.options = options;
        self
    }

    /// Override on-disk cache root (`{root}/cost-usage/…`).
    pub fn with_cache_root(mut self, root: impl Into<PathBuf>) -> Self {
        self.cache_root = Some(root.into());
        self
    }

    /// Persist parsed Claude transcripts to the SQLite store at `path`, so a later
    /// process re-parses only the files that changed. Without it the scan stays in memory.
    pub fn with_claude_transcript_store(mut self, path: impl Into<PathBuf>) -> Self {
        self.claude_transcript_store = Some(path.into());
        self
    }

    /// The store file for a Claude walk: the explicit path when set, else the default
    /// under the cache root when the process switch is on, else none.
    fn claude_transcript_store_path(&self, enabled: bool) -> Option<PathBuf> {
        if let Some(path) = &self.claude_transcript_store {
            return Some(path.clone());
        }
        if !enabled {
            return None;
        }
        self.cache_root
            .clone()
            .or_else(JsonlScanner::default_cache_root)
            .map(|root| root.join("cost-usage").join("claude-transcripts-v1.sqlite"))
    }

    /// Override Codex sessions roots (primarily for tests).
    pub fn with_sessions_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.sessions_dirs_override = Some(dirs);
        self
    }

    /// Scope the Codex cache to the home of injected sessions roots, as production scans
    /// already do for the ambient home (upstream #4773).
    #[cfg(test)]
    pub(crate) fn with_codex_home_scope(mut self) -> Self {
        self.codex_home_scoped = true;
        self
    }

    /// Codex cache scope for a scan of `sessions_dirs` (the first is the primary home).
    /// Injected roots keep the unscoped artifact unless they opt in with
    /// `with_codex_home_scope`.
    pub(crate) fn codex_home_scope(
        &self,
        sessions_dirs: &[PathBuf],
    ) -> Option<crate::core::CodexHomeScope> {
        if self.sessions_dirs_override.is_some() && !self.codex_home_scoped {
            return None;
        }
        if self.sessions_dirs_override.is_some() {
            crate::core::CodexHomeScope::for_walk(sessions_dirs)
        } else {
            // Ambient scans share the process-wide walk snapshot that the readers use.
            sessions_dirs
                .first()
                .map(|primary| crate::core::CodexHomeScope::ambient(primary))
        }
    }

    /// Override the Codex Priority trace database (primarily for tests).
    pub fn with_codex_trace_database(mut self, path: impl Into<PathBuf>) -> Self {
        self.codex_trace_database_override = Some(path.into());
        self
    }

    /// Scan only <dir>\projects for Claude, as if dir were mapped to the
    /// active Claude token account; None keeps the combined history.
    pub fn with_claude_account_config_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.claude_account_directory = ClaudeAccountDirectory::Fixed(dir);
        self
    }

    /// Discover Claude Desktop cost roots below these application-data
    /// directories instead of the per-user Desktop folders.
    #[cfg(test)]
    pub(crate) fn with_claude_desktop_app_data(mut self, roots: Vec<PathBuf>) -> Self {
        self.claude_desktop_app_data = ClaudeDesktopAppData::Fixed(roots);
        self
    }

    /// Scan standalone Pi and OMP local history.
    ///
    /// Pi session rows can represent either Codex or Claude models. They are
    /// priced with the mapped provider's table but owned by the standalone Pi
    /// source, so this path never adds native Codex/Claude transcripts.
    pub fn scan_pi(&self) -> CostSummary {
        self.scan_pi_with_cancel(None)
    }

    pub fn scan_pi_with_cancel(&self, cancel: Option<&AtomicBool>) -> CostSummary {
        let now = Utc::now();
        let window = self.transcript_window(now, now.date_naive());
        let mut summary = CostSummary {
            period_start: Some(window.start),
            period_end: Some(window.end),
            ..CostSummary::default()
        };
        let mut seen_entries = HashSet::new();
        let mut breakdowns = crate::pi_session_cost::PiBreakdowns::default();
        let evidence = crate::pi_session_cost::scan_pi_into(
            &mut summary,
            window.cutoff,
            cancel,
            &mut seen_entries,
            &mut breakdowns,
        );
        let (pi_sessions, pi_projects) = breakdowns.into_rows();
        summary.pi_sessions = pi_sessions;
        summary.pi_projects = pi_projects;
        summary.history_coverage_established = evidence.complete && !is_cancelled(cancel);
        summary.known_zero = summary.history_coverage_established
            && summary.sessions_count == 0
            && summary.input_tokens == 0
            && summary.output_tokens == 0
            && summary.cached_tokens == 0;
        summary
    }

    /// Scan Codex local logs
    pub fn scan_claude(&self) -> CostSummary {
        self.scan_claude_with_cancel(None)
    }

    /// Scan Claude local logs, stopping early when the caller cancels the scan.
    pub fn scan_claude_with_cancel(&self, cancel: Option<&AtomicBool>) -> CostSummary {
        self.scan_claude_with_cancel_and_pi_sessions(cancel, true)
    }

    /// Scan Claude local logs with optional Pi/OMP-compatible history.
    ///
    /// The default scanner remains inclusive for backwards compatibility. A
    /// combined Codex/Claude/Pi selection can turn this off so the standalone
    /// Pi row owns those mirrored events exactly once.
    pub fn scan_claude_with_cancel_and_pi_sessions(
        &self,
        cancel: Option<&AtomicBool>,
        include_pi_sessions: bool,
    ) -> CostSummary {
        let window = self.claude_window(Utc::now());
        let mut summary = ClaudeSummaryBuilder::new(&window);
        let walk = self.walk_claude_records(&window.cutoff, cancel, |record| summary.add(record));
        summary.finish(walk, include_pi_sessions, cancel)
    }

    /// Scan Claude chart evidence once and derive every chart input from the
    /// same de-duplicated record stream.
    pub fn scan_claude_chart_snapshot_with_cancel(
        &self,
        cancel: Option<&AtomicBool>,
    ) -> ClaudeChartSnapshot {
        let now = Utc::now();
        let window = self.claude_window(now);
        let cutoff = window.cutoff;
        let mut summary = CostSummary {
            period_start: Some(window.start),
            period_end: Some(window.end),
            ..CostSummary::default()
        };
        // The chart never shows more than a year of daily slots, so an
        // all-available window does not allocate one per day since 1970.
        let slot_days = match self.period {
            CostReportingPeriod::Rolling(days) => days,
            CostReportingPeriod::MonthToDate | CostReportingPeriod::AllAvailable => {
                window.days.min(MAX_ROLLING_DAYS)
            }
        };
        let mut daily_cost = day_slots(window.end, slot_days, None);
        let mut daily_tokens = day_slots(window.end, slot_days, 0);
        let mut unknown_cost_dates = HashSet::new();

        let mut quota_records = Vec::new();
        let roots = self.claude_projects_roots();
        let ([walk], _) =
            self.walk_claude_windows_with(&roots, [cutoff], cancel, true, |_, record| {
                let summary_ok = add_claude_record_to_summary(&mut summary, record);
                let cost_ok = add_claude_record_to_daily_costs(
                    &mut daily_cost,
                    &mut unknown_cost_dates,
                    record,
                );
                let tokens_ok = add_claude_record_to_daily_tokens(&mut daily_tokens, record);
                if let Some(quota_record) = quota_history_record_from_usage(record) {
                    quota_records.push(quota_record);
                }
                summary_ok && cost_ok && tokens_ok
            });
        summary.sessions_count = walk.files_with_usage;
        walk.incomplete.apply_to(&mut summary);

        if !walk.account_mapped {
            crate::pi_session_cost::scan_pi_compatible_into(
                &mut summary,
                crate::pi_session_cost::PiMappedProvider::Claude,
                cutoff,
                cancel,
                &mut HashSet::new(),
            );
        }

        let complete = walk.roots_present && !is_cancelled(cancel) && walk.scan.is_complete();
        finalize_claude_summary(
            &mut summary,
            walk.roots_present,
            walk.scan,
            is_cancelled(cancel),
        );
        if complete {
            zero_fill_uninitialized_claude_daily_costs(&mut daily_cost, &unknown_cost_dates);
        }

        let today = TodayUsage::from_buckets(window.end, &daily_cost, &daily_tokens);
        ClaudeChartSnapshot {
            today,
            summary,
            daily_cost: sorted_days(daily_cost),
            daily_tokens: sorted_days(daily_tokens),
            daily_incomplete: walk.incomplete.daily_sorted(),
            quota_history: ClaudeQuotaHistoryScan {
                records: quota_records,
                history_coverage_established: complete,
            },
        }
    }

    /// Scan OpenCode Go local SQLite usage (upstream #2649 per-model cost breakdown).
    ///
    /// Reads the local `opencode.db` and maps rows onto the shared `CostSummary`
    /// (`total_cost_usd`, `by_model`, `sessions_count`, period) so the chart's
    /// local-usage summary treats OpenCode Go like Codex/Claude. Recorded token
    /// counts fill the token fields and `by_model_tokens` (costs stay the recorded
    /// `cost`, never derived from tokens). Rows without usable tokens add nothing
    /// to the sums, and `reasoning_tokens` stays `None` unless every row reports it.
    fn scan_opencodego_model_cost_summary_with_cancel(
        &self,
        cancel: Option<&AtomicBool>,
    ) -> Option<opencodego_local::ModelCostSummary> {
        if is_cancelled(cancel) {
            return None;
        }
        let now = Utc::now();
        let days = self.calendar_window(now, None).days;
        opencodego_local::model_cost_summary_scan(now, days)
    }

    pub fn scan_opencodego_with_cancel(&self, cancel: Option<&AtomicBool>) -> CostSummary {
        let Some(local) = self.scan_opencodego_model_cost_summary_with_cancel(cancel) else {
            return CostSummary::default();
        };
        local.into_cost_summary()
    }

    /// Return the exact local input + output token total for Usage & Spend.
    /// `None` when any contributing row lacks usable input/output counts.
    pub fn scan_opencodego_usage_tokens_with_cancel(
        &self,
        cancel: Option<&AtomicBool>,
    ) -> Option<u64> {
        self.scan_opencodego_model_cost_summary_with_cancel(cancel)?
            .tokens
            .complete_input_output()
    }

    /// Existing Claude transcript roots: the profile root plus claude-swap
    /// session homes, de-duplicated by resolved path, or only the projects
    /// directory of the config directory mapped to the active token account.
    ///
    /// Claude Desktop roots (Cowork audit files and Desktop project stores) are
    /// part of the default history only. A mapped token account and a set
    /// `CLAUDE_CONFIG_DIR` both leave them out, as upstream's `costProjectsRoots`.
    fn claude_projects_roots(&self) -> claude_roots::ClaudeProjectsRoots {
        let account_dir = match &self.claude_account_directory {
            ClaudeAccountDirectory::ActiveTokenAccount => {
                crate::claude_cost_account::active_config_directory()
            }
            ClaudeAccountDirectory::Fixed(dir) => dir.clone(),
        };
        if let Some(dir) = account_dir {
            return claude_roots::claude_account_projects_roots(&dir);
        }
        let config_dir = std::env::var("CLAUDE_CONFIG_DIR").ok();
        let mut roots = claude_roots::claude_projects_roots(
            config_dir.as_deref(),
            crate::pi_session_cost::scan_home().as_deref(),
        );
        if claude_roots::config_dir_is_unset(config_dir.as_deref()) {
            let desktop = self.claude_desktop_cost_roots();
            roots.add_desktop_roots(desktop.paths, desktop.complete);
        }
        roots
    }

    /// Claude Desktop cost roots from the configured application-data source.
    fn claude_desktop_cost_roots(&self) -> ClaudeDesktopCostRoots {
        let mut budget = cost_scan_budget();
        match &self.claude_desktop_app_data {
            ClaudeDesktopAppData::Discover => ClaudeDesktopProjectsLocator::cost_roots(&mut budget),
            ClaudeDesktopAppData::Fixed(roots) => {
                ClaudeDesktopProjectsLocator::cost_roots_under(roots, &mut budget)
            }
        }
    }

    /// Stream every in-window Claude usage record, de-duplicated across all
    /// transcript roots, into `on_record`. A record `on_record` cannot
    /// aggregate (it returns `false`), or one without a timestamp, leaves the
    /// walk incomplete.
    fn walk_claude_records(
        &self,
        cutoff: &DateTime<Utc>,
        cancel: Option<&AtomicBool>,
        mut on_record: impl FnMut(&ClaudeUsageRecord) -> bool,
    ) -> ClaudeRecordWalk {
        let roots = self.claude_projects_roots();
        let ([walk], _) =
            self.walk_claude_windows(&roots, [*cutoff], cancel, |_, record| on_record(record));
        walk
    }

    /// Walk the transcripts once for several windows. Each result equals a walk
    /// of its own with that cutoff; `on_record` gets the window's index with
    /// each record that window counts. Also returns how many transcripts the
    /// walk read, each of them once.
    fn walk_claude_windows<const N: usize>(
        &self,
        roots: &claude_roots::ClaudeProjectsRoots,
        cutoffs: [DateTime<Utc>; N],
        cancel: Option<&AtomicBool>,
        on_record: impl FnMut(usize, &ClaudeUsageRecord) -> bool,
    ) -> ([ClaudeRecordWalk; N], usize) {
        self.walk_claude_windows_with(roots, cutoffs, cancel, false, on_record)
    }

    fn walk_claude_windows_with<const N: usize>(
        &self,
        roots: &claude_roots::ClaudeProjectsRoots,
        cutoffs: [DateTime<Utc>; N],
        cancel: Option<&AtomicBool>,
        keep_keys: bool,
        mut on_record: impl FnMut(usize, &ClaudeUsageRecord) -> bool,
    ) -> ([ClaudeRecordWalk; N], usize) {
        const {
            assert!(N <= 8, "one window bit per byte");
        }
        let mut walks: [ClaudeRecordWalk; N] = std::array::from_fn(|_| ClaudeRecordWalk {
            roots_present: !roots.paths.is_empty(),
            account_mapped: roots.account_mapped,
            ..ClaudeRecordWalk::default()
        });
        let store_path = self
            .claude_transcript_store_path(CLAUDE_TRANSCRIPT_STORE_ENABLED.load(Ordering::Relaxed));
        let earliest = match cutoffs.iter().min() {
            Some(earliest) if !roots.paths.is_empty() => *earliest,
            _ => {
                if let Some(path) = &store_path {
                    prune_existing_store(path);
                }
                return (walks, 0);
            }
        };
        let mut pricing = ClaudeScanPricingResolver::default();
        let mut counted = ClaudeCountedKeys::default();
        let mut incomplete: [ClaudeIncompleteTracker; N] =
            std::array::from_fn(|_| ClaudeIncompleteTracker::default());
        let mut paths = Vec::new();
        let traversal_read_failures =
            self.walk_claude_roots(&roots.paths, &earliest, cancel, &mut |path| {
                paths.push(path.to_path_buf());
            });
        let mut transcripts = 0;
        std::thread::scope(|scope| {
            let mut persistence = TranscriptPersistence::open(scope, store_path.as_deref());
            for path in &paths {
                if is_cancelled(cancel) {
                    break;
                }
                persistence.prepare(path);
            }
            replay_in_order(&paths, worker_count(), cancel, |path| {
                transcripts += 1;
                // The file is inside the earliest window. A later one takes it
                // under the same rule, see `visit_transcript`.
                let modified: Option<DateTime<Utc>> = cutoffs
                    .iter()
                    .any(|cutoff| *cutoff > earliest)
                    .then(|| {
                        fs::metadata(path)
                            .and_then(|metadata| metadata.modified())
                            .ok()
                    })
                    .flatten()
                    .map(Into::into);
                let mut windows: Vec<_> = cutoffs
                    .iter()
                    .zip(&mut walks)
                    .zip(&mut incomplete)
                    .enumerate()
                    .filter_map(|(index, ((cutoff, _), tracker))| {
                        (*cutoff == earliest || modified.is_none_or(|at| at >= *cutoff)).then_some(
                            ClaudeFileWindow {
                                index,
                                cutoff,
                                incomplete: tracker,
                                result: ClaudeFileScanResult::default(),
                            },
                        )
                    })
                    .collect();
                scan_claude_file_windows(
                    path,
                    &mut windows,
                    &mut counted,
                    cancel,
                    &mut pricing,
                    keep_keys,
                    |index, record| on_record(index, record) && record.timestamp.is_some(),
                );
                let results: Vec<_> = windows
                    .into_iter()
                    .map(|window| (window.index, window.result))
                    .collect();
                for (index, result) in results {
                    if result.counted > 0 {
                        walks[index].files_with_usage += 1;
                    }
                    walks[index].scan.absorb(result);
                }
                persistence.finish(path);
            });
            persistence.close();
        });
        for (index, tracker) in incomplete.into_iter().enumerate() {
            walks[index].incomplete = tracker.resolve_with(|key| {
                counted
                    .get(&key.id())
                    .is_some_and(|bits| bits & (1u8 << index) != 0)
            });
        }
        for walk in &mut walks {
            walk.scan.read_failures = walk
                .scan
                .read_failures
                .saturating_add(roots.read_failures)
                .saturating_add(traversal_read_failures);
        }
        (walks, transcripts)
    }

    /// Walk every root with one caller-owned `seen` set behind `on_file`, so a
    /// row copied between homes is counted once. Returns read failures.
    fn walk_claude_roots<F>(
        &self,
        roots: &[PathBuf],
        cutoff: &DateTime<Utc>,
        cancel: Option<&AtomicBool>,
        on_file: &mut F,
    ) -> u32
    where
        F: FnMut(&Path),
    {
        roots.iter().fold(0u32, |failures, root| {
            failures.saturating_add(self.walk_claude_root(root, cutoff, cancel, on_file))
        })
    }

    /// Walk one root. A directory is walked for transcripts. A file root is
    /// read directly when it is a `.jsonl` transcript, as Cowork audit files
    /// are. Any other file cannot be a transcript root and counts as unreadable.
    fn walk_claude_root<F>(
        &self,
        root: &Path,
        cutoff: &DateTime<Utc>,
        cancel: Option<&AtomicBool>,
        on_file: &mut F,
    ) -> u32
    where
        F: FnMut(&Path),
    {
        match fs::metadata(root) {
            Ok(metadata) if metadata.is_file() => {
                if root.extension().is_some_and(|e| e == "jsonl") {
                    visit_transcript(root, &metadata, cutoff, on_file)
                } else {
                    1
                }
            }
            _ => self.walk_claude_files(root, cutoff, cancel, on_file),
        }
    }

    fn walk_claude_files<F>(
        &self,
        dir: &Path,
        cutoff: &DateTime<Utc>,
        cancel: Option<&AtomicBool>,
        on_file: &mut F,
    ) -> u32
    where
        F: FnMut(&Path),
    {
        if is_cancelled(cancel) {
            return 0;
        }
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(_) => return 1,
        };

        let mut read_failures = 0u32;
        // Collect first, then visit transcript files before descending into
        // subdirectories: a session's parent transcript records its first
        // working directory before the `<sessionId>/subagents/` files do
        // (upstream `claudeProjectPathsBySession` orders parents first).
        let mut children: Vec<(PathBuf, fs::Metadata)> = Vec::new();
        let mut pending_dirs: Vec<(PathBuf, bool)> = Vec::new();
        for entry in entries {
            if is_cancelled(cancel) {
                break;
            }
            let entry = match entry {
                Ok(entry) => entry,
                Err(_) => {
                    read_failures = read_failures.saturating_add(1);
                    continue;
                }
            };
            let path = entry.path();
            // A nested directory link (symlink or junction) is not traversed:
            // it can point outside the projects tree or back into it, and
            // upstream #4985 keeps this exclusion. Links to transcript files
            // are still read. Symlinked roots are followed in `walk_claude_root`.
            let is_link = entry.file_type().is_ok_and(|kind| kind.is_symlink());
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_dir() => pending_dirs.push((path, is_link)),
                Ok(metadata) => children.push((path, metadata)),
                Err(_) => read_failures = read_failures.saturating_add(1),
            }
        }
        children.sort_by(|lhs, rhs| lhs.0.cmp(&rhs.0));
        pending_dirs.sort_by(|lhs, rhs| lhs.0.cmp(&rhs.0));
        for (path, metadata) in children {
            if is_cancelled(cancel) {
                break;
            }
            if path.extension().is_some_and(|e| e == "jsonl") {
                read_failures = read_failures
                    .saturating_add(visit_transcript(&path, &metadata, cutoff, on_file));
            }
        }
        for (path, is_link) in pending_dirs {
            if is_cancelled(cancel) {
                break;
            }
            if is_link {
                continue;
            }
            read_failures = read_failures
                .saturating_add(self.walk_claude_files(&path, cutoff, cancel, on_file));
        }
        read_failures
    }
}

/// Hands a transcript to `on_file` when it was modified inside the window.
/// Returns 1 when its modification time cannot be read.
fn visit_transcript<F>(
    path: &Path,
    metadata: &fs::Metadata,
    cutoff: &DateTime<Utc>,
    on_file: &mut F,
) -> u32
where
    F: FnMut(&Path),
{
    match metadata.modified() {
        Ok(modified) => {
            let modified_dt: DateTime<Utc> = modified.into();
            if modified_dt >= *cutoff {
                on_file(path);
            }
            0
        }
        Err(_) => 1,
    }
}
