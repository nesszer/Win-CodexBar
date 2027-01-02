use super::*;
use crate::core::codex_included_pricing::{
    is_included_model_key, is_included_request, mark_included_records,
};
use crate::core::{
    CodexForkAccountingState, CodexParseMode, CodexRequestLedgerState, CodexSessionLineage,
    CodexSessionMetadata, CodexUnresolvedDecode, CodexUsageRecord, codex_listing_rollout_path,
    codex_rollout_source,
};

mod cache_days;
pub use cache_days::hydrate_request_splits;
mod flat_sources;
mod fork_resume;
mod logical_target;
mod pending_range;
mod priority_trace;
mod reconciliation;
mod scan;
mod session_copies;
pub(crate) use cache_days::archived_only_cache;
use cache_days::rebuild_cache_days;
use flat_sources::{
    CodexFlatListing, CodexPhysicalKeys, codex_dated_roots, drop_codex_cache_path,
    earliest_archived_codex_day, earliest_flat_codex_day, is_flat_codex_path_in_scan_window,
    is_nested_legacy_codex_path_in_scan_window, relocate_moved_codex_rollouts,
};
use fork_resume::CodexForkResume;
use logical_target::*;
use pending_range::{
    CodexPendingScanContext, CodexPendingScanDisposition, codex_cache_has_validated_state,
};
use reconciliation::*;
use session_copies::{CodexCopyScope, drop_codex_session_copies, skip_known_codex_session_copies};

#[cfg(test)]
thread_local! {
    pub(crate) static ARCHIVE_DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static UNRESOLVED_SKIP_DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
fn unresolved_skip_disabled() -> bool {
    UNRESOLVED_SKIP_DISABLED.with(std::cell::Cell::get)
}

#[cfg(not(test))]
const fn unresolved_skip_disabled() -> bool {
    false
}

#[derive(Debug)]
enum CodexAccountingMode {
    Standard,
    Baseline {
        baseline: crate::core::CodexTotals,
        paginated_continuation: bool,
        provenance: CodexBaselineProvenance,
    },
    InferSubagent {
        start_ordinal: Option<i64>,
    },
    Unresolved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodexBaselineProvenance {
    ValidatedParent { replaces_cached_state: bool },
    CachedValidatedParent,
}

impl CodexAccountingMode {
    fn is_unresolved(&self) -> bool {
        matches!(self, Self::Unresolved)
    }

    fn infers_subagent_baseline(&self) -> bool {
        matches!(self, Self::InferSubagent { .. })
    }

    fn requires_cached_reparse(&self) -> bool {
        matches!(
            self,
            Self::Baseline {
                provenance: CodexBaselineProvenance::ValidatedParent {
                    replaces_cached_state: true
                },
                ..
            }
        )
    }
}

fn summary_from_cached_report(
    report: &CachedCostReport,
    period_start: NaiveDate,
    period_end: NaiveDate,
) -> CostSummary {
    CostSummary {
        total_cost_usd: report.total_cost_usd,
        input_tokens: u64::try_from(report.input_tokens.max(0)).unwrap_or(0),
        cached_tokens: u64::try_from(report.cached_tokens.max(0)).unwrap_or(0),
        output_tokens: u64::try_from(report.output_tokens.max(0)).unwrap_or(0),
        reasoning_tokens: report
            .reasoning_tokens
            .map(|reasoning| u64::try_from(reasoning.max(0)).unwrap_or(0)),
        sessions_count: u32::try_from(report.sessions_count.max(0)).unwrap_or(0),
        // The persisted report has no model-level breakdown. A catch-up
        // summary must not claim that its newly rebuilt partial breakdown is
        // complete, even when the validated report itself was fully priced.
        model_pricing_completeness: ModelPricingCompleteness::Partial {
            unpriced_models: Vec::new(),
        },
        history_coverage_established: false,
        known_zero: false,
        period_start: Some(period_start),
        period_end: Some(period_end),
        ..CostSummary::default()
    }
}

fn codex_usage_uses_parent(usage: &CostUsageFileUsage) -> bool {
    usage.codex_lineage.uses_parent_baseline()
        || (matches!(usage.codex_lineage, CodexSessionLineage::Root)
            && usage.codex_forked_from_id.is_some())
}

fn codex_fork_uses_local_inference(usage: &CostUsageFileUsage) -> bool {
    usage
        .codex_fork_accounting_state
        .as_ref()
        .is_some_and(|state| state.locally_resolved)
}

/// Whether an archived rollout's cached entry may be reused this pass: the
/// entry covers the requested range, it is not waiting on an unresolved fork
/// parent, and a locally inferred fork baseline is still authoritative under
/// the lineage planner — the same parent-readiness check the plain path
/// applies. The archive must also be the file the entry was read from: a
/// rollout can grow after its last parse and then be archived, so an entry read
/// from the plain file is decoded again once from its archive. An entry that
/// already read more than a decode can reach is kept, because decoding again
/// would lose rows, and so is one whose archive cannot be opened. A fork is kept
/// while the whole cache covers the range: its parent may be gone, and then
/// decoding again would lose the baseline its rows are billed from. Otherwise the
/// archive is a scan candidate and is decoded from byte zero.
fn cached_archive_is_reusable(
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
    path_key: &str,
    range: &CostUsageDayRange,
    max_decompressed_bytes: u64,
) -> bool {
    cache.files.get(path_key).is_some_and(|entry| {
        let read_past_cap = entry
            .parsed_bytes
            .and_then(|bytes| u64::try_from(bytes).ok())
            .is_some_and(|bytes| bytes > max_decompressed_bytes);
        codex_source_entry_covers_range(cache, entry, true, range)
            && (read_past_cap
                || codex_usage_uses_parent(entry)
                || codex_entry_matches_source(Path::new(path_key), entry)
                || !JsonlScanner::codex_archive_opens(Path::new(path_key)))
            && !entry.codex_unresolved_fork_parent
            && (!codex_fork_uses_local_inference(entry)
                || planner.cached_usage_is_safe(cache, entry))
    })
}

/// A validated baseline of an archived fork that is being decoded again only
/// because the requested window widened. Its parent may be gone, so the baseline
/// must survive the re-decode; the preserved baseline is still checked against
/// the current archive's fork-point replay before use.
fn preserved_archived_fork_state(
    cache: &CostUsageCache,
    path_key: &str,
    range: &CostUsageDayRange,
) -> Option<CodexForkAccountingState> {
    let entry = cache.files.get(path_key)?;
    if entry.codex_unresolved_fork_parent
        || !codex_usage_uses_parent(entry)
        || !codex_fork_cached_state_validated(entry)
        || codex_source_entry_covers_range(cache, entry, true, range)
    {
        return None;
    }
    entry.codex_fork_accounting_state.clone()
}

/// Collection-time reuse of an archived rollout's cached entry. Like the
/// plain path's `cached_codex_file_is_complete_for_range`, a locally inferred
/// baseline always becomes a candidate again so the full lineage planner can
/// re-decide it against this pass's files.
fn keep_cached_archive_entry(
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
    path: &Path,
    path_key: &str,
    range: &CostUsageDayRange,
    max_decompressed_bytes: u64,
) -> bool {
    codex_rollout_source(path).is_some_and(|(source, _)| source.as_path() != path)
        && cached_archive_is_reusable(cache, planner, path_key, range, max_decompressed_bytes)
        && !cache
            .files
            .get(path_key)
            .is_some_and(codex_fork_uses_local_inference)
}

/// `<CODEX_HOME>/logs_2.sqlite`, else `~/.codex/logs_2.sqlite`.
///
/// Deliberate Windows deviation: upstream pins the trace database to
/// `~/.codex` and ignores `CODEX_HOME`. Here the scanned session roots come
/// from `CODEX_HOME`, and the Priority overlay only prices session files under
/// the database's own home, so both must resolve the same home or a
/// `CODEX_HOME` user would never see Priority pricing.
fn ambient_codex_trace_database_path(
    codex_home: Option<String>,
    home_dir: Option<PathBuf>,
) -> Option<PathBuf> {
    let home = codex_home
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| home_dir.map(|home| home.join(".codex")))?;
    Some(home.join(priority_trace::CODEX_TRACE_DATABASE_FILE))
}

/// First day that can hold a Codex date partition: January 1 of the earliest
/// `YYYY` directory under any sessions root (upstream `firstPartitionDate`).
///
/// An all-available window starts here so the `YYYY/MM/DD` walk never probes
/// empty history. Years before 1970 are stray directories, not sessions.
pub(super) fn first_codex_partition_date(sessions_dirs: &[PathBuf]) -> Option<NaiveDate> {
    codex_dated_roots(sessions_dirs)
        .iter()
        .filter_map(|root| fs::read_dir(root).ok())
        .flat_map(|entries| entries.flatten())
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name();
            let name = name.to_str()?;
            (name.len() == 4 && name.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| name.parse::<i32>().ok())
                .flatten()
        })
        .filter(|year| *year >= 1970)
        .min()
        .and_then(|year| NaiveDate::from_ymd_opt(year, 1, 1))
}

/// Scan-window membership for many paths. The dated directories are built once per scan.
struct CodexScanWindow<'a> {
    sessions_dirs: &'a [PathBuf],
    range: &'a CostUsageDayRange,
    date_dirs: HashSet<PathBuf>,
}

impl<'a> CodexScanWindow<'a> {
    fn new(sessions_dirs: &'a [PathBuf], range: &'a CostUsageDayRange) -> Self {
        let dates = codex_scan_dates(range);
        let date_dirs = codex_dated_roots(sessions_dirs)
            .iter()
            .flat_map(|sessions_dir| {
                dates.iter().map(move |date| {
                    sessions_dir
                        .join(date.format("%Y").to_string())
                        .join(date.format("%m").to_string())
                        .join(date.format("%d").to_string())
                })
            })
            .collect();
        Self {
            sessions_dirs,
            range,
            date_dirs,
        }
    }

    fn contains(&self, path: &Path) -> bool {
        is_flat_codex_path_in_scan_window(path, self.sessions_dirs, self.range)
            || is_nested_legacy_codex_path_in_scan_window(path, self.sessions_dirs, self.range)
            || path
                .ancestors()
                .any(|ancestor| self.date_dirs.contains(ancestor))
    }
}

#[cfg(test)]
fn is_codex_path_in_scan_window(
    path: &Path,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) -> bool {
    if is_flat_codex_path_in_scan_window(path, sessions_dirs, range)
        || is_nested_legacy_codex_path_in_scan_window(path, sessions_dirs, range)
    {
        return true;
    }
    codex_dated_roots(sessions_dirs).iter().any(|sessions_dir| {
        codex_scan_dates(range).into_iter().any(|date| {
            let date_dir = sessions_dir
                .join(date.format("%Y").to_string())
                .join(date.format("%m").to_string())
                .join(date.format("%d").to_string());
            path.starts_with(date_dir)
        })
    })
}

#[cfg(test)]
mod scan_window_tests {
    use super::*;
    use chrono::NaiveDate;

    fn day(year: i32, month: u32, date: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(year, month, date).expect("valid test date")
    }

    fn candidate_paths(roots: &[PathBuf], dates: &[NaiveDate]) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        for root in roots {
            paths.push(root.clone());
            for date in dates {
                let year = date.format("%Y").to_string();
                let month = date.format("%m").to_string();
                let day = date.format("%d").to_string();
                let month_dir = root.join(&year).join(&month);
                let day_dir = month_dir.join(&day);
                paths.push(root.join(&year));
                paths.push(month_dir.clone());
                paths.push(day_dir.clone());
                paths.push(day_dir.join("rollout-a.jsonl"));
                paths.push(day_dir.join("rollout-a.jsonl.zst"));
                paths.push(day_dir.join("nested").join("rollout-b.jsonl"));
                paths.push(month_dir.join(format!("{day}x")).join("rollout-c.jsonl"));
                paths.push(month_dir.join("rollout-d.jsonl"));
                paths.push(root.join(format!("rollout-{year}-{month}-{day}T10-00-00-abc.jsonl")));
                paths.push(root.join(format!(
                    "rollout-{year}-{month}-{day}T10-00-00-abc.jsonl.zst"
                )));
                paths.push(PathBuf::from(format!(
                    "{}\\{year}\\{month}\\{day}\\rollout-w.jsonl",
                    root.display()
                )));
            }
        }
        paths
    }

    #[test]
    fn indexed_window_matches_per_path_window_check() {
        let ranges = [
            (day(2027, 12, 28), day(2028, 1, 3)),
            (day(2028, 2, 27), day(2028, 3, 2)),
            (day(2027, 2, 27), day(2027, 3, 2)),
            (day(2027, 1, 1), day(2027, 1, 1)),
            (day(2027, 3, 3), day(2027, 3, 1)),
        ];
        let sessions_dirs = vec![
            PathBuf::from("/work/project-a/.codex/sessions"),
            PathBuf::from("/work/project-b/sessions"),
        ];
        let mut roots = codex_dated_roots(&sessions_dirs);
        roots.push(PathBuf::from("/work/other/archived_sessions"));

        for (since, until) in ranges {
            let range = CostUsageDayRange::new(since, until);
            let dates: Vec<NaiveDate> = (-4..=4)
                .map(|offset| since + chrono::Duration::days(offset))
                .chain((-4..=4).map(|offset| until + chrono::Duration::days(offset)))
                .collect();
            let window = CodexScanWindow::new(&sessions_dirs, &range);
            let paths = candidate_paths(&roots, &dates);
            let mut inside = 0;
            for path in &paths {
                let expected = is_codex_path_in_scan_window(path, &sessions_dirs, &range);
                assert_eq!(window.contains(path), expected, "{}", path.display());
                inside += usize::from(expected);
            }
            if since <= until {
                assert!(inside > 0, "range {since} to {until} matched no path");
            }
        }
    }
}

/// Claude cost calculation for the usage scanner.
///
/// Per-token rates come from the canonical `CostUsagePricing::claude_cost_usd`
/// table (the single source of truth for Claude pricing). The only
/// scanner-specific piece is the one-hour cache-write premium, which the
/// canonical cost function doesn't model: one-hour cache writes bill at 2x the
struct CodexScanCandidate {
    path: PathBuf,
    mtime_unix_ms: i64,
}

/// Whether `records` were marked with the creator flag `path` has now. The flag is
/// read while candidates are prepared, before the file's time and identity are
/// sampled, so the file can be replaced in between. Only Auto-review requests
/// depend on it; every other rollout skips the read.
fn creator_flag_is_current(
    path: &Path,
    records: &[(CodexUsageRecord, i64)],
    has_creator_account: bool,
) -> bool {
    let depends_on_creator = records.iter().any(|(record, _)| {
        is_included_model_key(&record.model)
            || is_included_request(&record.model, record.timestamp, true)
    });
    !depends_on_creator
        || JsonlScanner::read_codex_session_metadata(path)
            .unwrap_or_default()
            .has_creator_account
            == has_creator_account
}

struct CodexPreparedCandidate {
    path: PathBuf,
    session_metadata: CodexSessionMetadata,
    lineage_gate: CodexLineageGate,
    parent_owner_expected: bool,
}

#[derive(Debug, Clone, Default)]
struct CodexFileScanOutcome {
    bytes_read: i64,
    is_complete: bool,
    /// Part of `bytes_read` spent checking a fork's replay before any parse.
    /// It is charged to the byte budget but is not scan progress.
    replay_bytes: i64,
    /// Complete narrow-range records as source rows, with the bytes the parse
    /// covered. Set only for a cold, non-fork, non-archived pass whose scan window
    /// adds no event outside the narrow range. The rows are reused only while the
    /// file still has exactly those bytes.
    source_rows: Option<(i64, Vec<crate::core::CodexSourceUsageRow>)>,
    /// A fork's archived-parent baseline was accepted and saved. That is
    /// progress even when no byte was left to parse.
    baseline_established: bool,
}

/// Cost usage scanner
impl CostScanner {
    pub fn scan_codex(&self) -> CostSummary {
        self.scan_codex_with_cancel(None)
    }

    /// Scan Codex local logs, stopping early when the caller cancels the scan.
    pub fn scan_codex_with_cancel(&self, cancel: Option<&AtomicBool>) -> CostSummary {
        self.scan_codex_detailed(cancel).0
    }

    /// Scan Codex and return cache/resume stats alongside the summary.
    pub fn scan_codex_detailed(&self, cancel: Option<&AtomicBool>) -> (CostSummary, CostScanStats) {
        let (summary, stats, _cache) = self.scan_codex_detailed_with_cache(cancel);
        (summary, stats)
    }

    /// Scan Codex and retain the decoded cache baseline for same-cycle readers.
    ///
    /// The returned cache is the exact in-memory value used for publication,
    /// including any persistence-budget pruning.  Callers that only need the
    /// summary should use [`Self::scan_codex_detailed`]; daily history readers
    /// use this seam to avoid decoding the same native cache a second time.
    pub(crate) fn scan_codex_detailed_with_cache(
        &self,
        cancel: Option<&AtomicBool>,
    ) -> (CostSummary, CostScanStats, CostUsageCache) {
        scan::scan_codex_detailed_with_cache(self, cancel)
    }

    /// Scan Claude local logs
    pub(super) fn get_codex_sessions_dirs(&self) -> Vec<PathBuf> {
        if let Some(dirs) = &self.sessions_dirs_override {
            return dirs.clone();
        }
        crate::codex_sessions::ambient_codex_sessions_dirs()
    }

    /// The Codex trace database that supplies Priority evidence.
    ///
    /// An explicit fixture is authoritative. Like upstream's test isolation,
    /// unit tests and injected sessions roots never fall back to the ambient
    /// user database, so no test reads (or caches a cursor for) real traces.
    pub(super) fn codex_trace_database_path(&self) -> Option<PathBuf> {
        if let Some(path) = &self.codex_trace_database_override {
            return Some(path.clone());
        }
        if self.sessions_dirs_override.is_some() || cfg!(any(test, feature = "test-support")) {
            return None;
        }
        ambient_codex_trace_database_path(std::env::var("CODEX_HOME").ok(), dirs::home_dir())
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "candidate discovery carries the shared scan state"
    )]
    fn collect_codex_candidates(
        &self,
        sessions_dirs: &[PathBuf],
        range: &CostUsageDayRange,
        cache: &CostUsageCache,
        planner: &CodexLineagePlanner,
        flat_listing: &CodexFlatListing,
        cancel: Option<&AtomicBool>,
        stats: &mut CostScanStats,
        copies: &mut Vec<String>,
    ) -> (Vec<CodexScanCandidate>, bool) {
        let max_decompressed_bytes = JsonlScanner::codex_zst_decompressed_limit(
            self.options.codex_zst_max_decompressed_bytes,
        );
        let mut candidates = Vec::new();
        let mut seen = HashSet::new();
        // Physical files already queued, so a file reached through two
        // configured roots is scanned once.
        let mut seen_physical: HashSet<String> = HashSet::new();
        let physical_keys = CodexPhysicalKeys::default();
        let mut discovery_complete = true;
        let cache_has_validated_state = codex_cache_has_validated_state(cache);
        let mut dates = codex_scan_dates(range);
        if self.options.prefer_newest_codex_sessions_first {
            dates.reverse();
        }

        for sessions_dir in sessions_dirs {
            if !sessions_dir.is_dir() {
                if cache_has_codex_path_under(cache, sessions_dir)
                    || (sessions_dirs.len() == 1 && cache_has_validated_state)
                {
                    discovery_complete = false;
                }
                continue;
            }
            for date in &dates {
                if is_cancelled(cancel) {
                    return (candidates, false);
                }
                let day_dir = sessions_dir
                    .join(date.format("%Y").to_string())
                    .join(date.format("%m").to_string())
                    .join(date.format("%d").to_string());
                if !day_dir.exists() {
                    if cache_has_codex_path_under(cache, &day_dir) {
                        discovery_complete = false;
                    }
                    continue;
                }
                let Ok(entries) = fs::read_dir(&day_dir) else {
                    if cache_has_codex_path_under(cache, &day_dir) {
                        discovery_complete = false;
                    }
                    continue;
                };
                for entry in entries.flatten() {
                    if is_cancelled(cancel) {
                        return (candidates, false);
                    }
                    let Some(path) = codex_listing_rollout_path(&entry.path()) else {
                        continue;
                    };
                    let path_key = path.to_string_lossy().to_string();
                    if !seen.insert(path_key.clone()) {
                        continue;
                    }
                    let Ok(metadata) = entry.metadata() else {
                        continue;
                    };
                    if !seen_physical.insert(physical_keys.key(&path)) {
                        copies.push(path_key.clone());
                        continue;
                    }
                    let mtime_unix_ms = system_time_to_unix_ms(metadata.modified().ok());
                    let unchanged_complete =
                        cached_codex_file_is_complete_for_range(cache, planner, &path_key, range);
                    // Same archived-reuse rule as the flat listing below.
                    let keep_cached_archive = !unchanged_complete
                        && keep_cached_archive_entry(
                            cache,
                            planner,
                            &path,
                            &path_key,
                            range,
                            max_decompressed_bytes,
                        );
                    if unchanged_complete || keep_cached_archive {
                        stats.files_seen = stats.files_seen.saturating_add(1);
                        stats.files_skipped = stats.files_skipped.saturating_add(1);
                        continue;
                    }
                    candidates.push(CodexScanCandidate {
                        path,
                        mtime_unix_ms,
                    });
                }
            }
        }

        // Archived and legacy flat rollouts, listed once per pass.
        discovery_complete &= flat_listing.complete;
        for (path, mtime_unix_ms) in &flat_listing.files {
            if is_cancelled(cancel) {
                return (candidates, false);
            }
            let path_key = path.to_string_lossy().to_string();
            if !seen.insert(path_key.clone()) {
                continue;
            }
            // Backstop: a physical file already queued through a dated partition
            // is not scanned twice.
            if !seen_physical.insert(physical_keys.key(path)) {
                copies.push(path_key.clone());
                continue;
            }
            let unchanged_complete =
                cached_codex_file_is_complete_for_range(cache, planner, &path_key, range);
            // Same archived-reuse rule as the dated walk above.
            let keep_cached_archive = !unchanged_complete
                && keep_cached_archive_entry(
                    cache,
                    planner,
                    path,
                    &path_key,
                    range,
                    max_decompressed_bytes,
                );
            if unchanged_complete || keep_cached_archive {
                stats.files_seen = stats.files_seen.saturating_add(1);
                stats.files_skipped = stats.files_skipped.saturating_add(1);
                continue;
            }
            candidates.push(CodexScanCandidate {
                path: path.clone(),
                mtime_unix_ms: *mtime_unix_ms,
            });
        }

        let scan_window = CodexScanWindow::new(sessions_dirs, range);
        // Persisted paths are retried even if their directory partition was not
        // rediscovered this pass, as long as they remain in the requested scan
        // window. Missing paths are pruned after a complete discovery pass.
        for path_key in &cache.codex_pending_paths {
            if seen.contains(path_key) {
                continue;
            }
            let path = PathBuf::from(path_key);
            if !scan_window.contains(&path) {
                continue;
            }
            let Ok(metadata) = fs::metadata(&path) else {
                continue;
            };
            if !seen_physical.insert(physical_keys.key(&path)) {
                copies.push(path_key.clone());
                continue;
            }
            candidates.push(CodexScanCandidate {
                path,
                mtime_unix_ms: system_time_to_unix_ms(metadata.modified().ok()),
            });
        }

        if self.options.prefer_newest_codex_sessions_first {
            candidates.sort_by(|lhs, rhs| {
                rhs.mtime_unix_ms
                    .cmp(&lhs.mtime_unix_ms)
                    .then_with(|| rhs.path.cmp(&lhs.path))
            });
        } else {
            candidates.sort_by(|lhs, rhs| {
                lhs.mtime_unix_ms
                    .cmp(&rhs.mtime_unix_ms)
                    .then_with(|| lhs.path.cmp(&rhs.path))
            });
        }
        (candidates, discovery_complete)
    }

    #[cfg(test)]
    fn parse_codex_file(
        &self,
        path: &Path,
        range: &CostUsageDayRange,
        summary: &mut CostSummary,
        cache: &mut CostUsageCache,
        cancel: Option<&AtomicBool>,
        stats: &mut CostScanStats,
    ) {
        let planner = CodexLineagePlanner::new(cache);
        let _ = self.parse_codex_file_bounded(
            path, range, summary, cache, cancel, stats, None, None, &planner,
        );
    }

    #[allow(
        clippy::too_many_arguments,
        reason = "bounded file scan carries shared scan state"
    )]
    fn parse_codex_file_bounded(
        &self,
        path: &Path,
        range: &CostUsageDayRange,
        summary: &mut CostSummary,
        cache: &mut CostUsageCache,
        cancel: Option<&AtomicBool>,
        stats: &mut CostScanStats,
        max_bytes_to_read: Option<i64>,
        prepared_candidate: Option<&CodexPreparedCandidate>,
        planner: &CodexLineagePlanner,
    ) -> CodexFileScanOutcome {
        if is_cancelled(cancel) {
            return CodexFileScanOutcome::default();
        }
        if prepared_candidate.is_none() {
            stats.files_seen = stats.files_seen.saturating_add(1);
        }

        // The rollout's readable source is the plain file, or its `.zst` twin
        // when the plain file was archived away. Size, mtime and file identity
        // then describe the twin, so freshness checks stay consistent.
        let (source_path, metadata) = match codex_rollout_source(path) {
            Some(source) => source,
            None => return CodexFileScanOutcome::default(),
        };
        let archived_source = (source_path.as_path() != path).then_some(source_path);
        let size = file_len_i64(&metadata);
        let mtime_ms = system_time_to_unix_ms(metadata.modified().ok());
        let path_key = path.to_string_lossy().to_string();
        let file_identity = JsonlScanner::codex_file_identity(
            archived_source.as_deref().unwrap_or(path),
            &metadata,
        );
        let codex_archived = archived_source.as_ref().map(|_| true);
        let cached = cache.files.get(&path_key).cloned();
        // An archived rollout reuses its cache entry only while the cache
        // covers the requested range, the entry is not waiting on an
        // unresolved fork parent, and its baseline is still authoritative
        // under the lineage planner; otherwise the cached entry is ignored
        // and the archive is decoded from byte zero.
        let cached = cached.filter(|_| {
            archived_source.is_none()
                || cached_archive_is_reusable(
                    cache,
                    planner,
                    &path_key,
                    range,
                    JsonlScanner::codex_zst_decompressed_limit(
                        self.options.codex_zst_max_decompressed_bytes,
                    ),
                )
        });
        if archived_source.is_some() && cached.is_some() {
            return CodexFileScanOutcome {
                is_complete: true,
                ..CodexFileScanOutcome::default()
            };
        }
        let archived_fork_cached_state = archived_source
            .is_some()
            .then(|| preserved_archived_fork_state(cache, &path_key, range))
            .flatten();
        let has_preserved_archived_fork_state = archived_fork_cached_state.is_some();
        let trace_was_pruned = cached.as_ref().is_some_and(|entry| {
            entry.size > size
                && (entry.parsed_bytes.unwrap_or(0) > size || codex_scan_target_size(entry) > size)
        });
        // A restored archive is reparsed from zero: its cached prefix is stale even
        // when the file grew or shrank. Any other smaller file, even a replacement
        // with a new identity, is deferred to an explicit refresh as on main.
        let restored_from_archive = cached
            .as_ref()
            .is_some_and(|entry| entry.codex_archived == Some(true));
        let identity_allows_resume = cached.as_ref().is_some_and(|entry| {
            codex_identity_allows_resume(
                entry.codex_file_identity.as_deref(),
                file_identity.as_deref(),
            )
        });
        if trace_was_pruned && !self.options.is_app_driven() && !restored_from_archive {
            // A shrinking trace invalidates the append cursor. Preserve the
            // validated cache and queue the path for an explicit cold refresh
            // instead of silently replacing history during synchronization.
            return CodexFileScanOutcome {
                bytes_read: 0,
                is_complete: false,
                replay_bytes: 0,
                source_rows: None,
                baseline_established: false,
            };
        }
        let cache_entry_is_fresh = |entry: &CostUsageFileUsage| {
            cached_codex_file_is_fresh(cache, planner, entry, range, mtime_ms, size)
        };
        let identity_matches_cached = |entry: &CostUsageFileUsage| {
            codex_file_identity_matches(
                entry.codex_file_identity.as_deref(),
                file_identity.as_deref(),
            )
        };

        // The compact cache is authoritative for an unchanged file. Do this
        // before reading even the bounded metadata prefix; raw token history
        // is only needed after freshness fails or a fork needs reconciliation.
        if let Some(entry) = cached.as_ref()
            && prepared_candidate
                .is_none_or(|candidate| candidate.lineage_gate == CodexLineageGate::Eligible)
            && cache_entry_is_fresh(entry)
            && identity_matches_cached(entry)
        {
            return skip_fresh_codex_file(summary, stats, entry, range);
        }

        let session_metadata = if let Some(prepared) = prepared_candidate {
            prepared.session_metadata.clone()
        } else {
            stats.codex_metadata_read_paths.push(path_key.clone());
            stats.codex_read_receipt.metadata_reads =
                stats.codex_read_receipt.metadata_reads.saturating_add(1);
            JsonlScanner::read_codex_session_metadata(path).unwrap_or_default()
        };
        // Upstream #4452: a ChatGPT-created rollout's Auto-review requests are
        // keyed apart so their day aggregates price at $0 (see codex_included_pricing).
        let has_creator_account = session_metadata.has_creator_account;
        // Cached lineage metadata belongs to a physical file, not merely a
        // path/size/mtime tuple. Missing identity evidence fails closed.
        let cached_identity_matches = cached.as_ref().is_some_and(identity_matches_cached);
        let codex_session_id = session_metadata.session_id.clone().or_else(|| {
            cached_identity_matches
                .then(|| cached.as_ref()?.codex_session_id.clone())
                .flatten()
        });
        let codex_forked_from_id = session_metadata.forked_from_id.clone().or_else(|| {
            // A parsed identity makes the metadata authoritative: an absent
            // billing parent must clear any dependency cached by older parsers.
            (cached_identity_matches && session_metadata.session_id.is_none())
                .then(|| cached.as_ref()?.codex_forked_from_id.clone())
                .flatten()
        });
        let cached_fork_accounting_state = cached
            .as_ref()
            .and_then(|entry| entry.codex_fork_accounting_state.clone())
            .or(archived_fork_cached_state);
        let codex_fork_timestamp = session_metadata.fork_timestamp.clone().or_else(|| {
            cached_identity_matches
                .then(|| cached.as_ref()?.codex_fork_timestamp.clone())
                .flatten()
        });
        let history_base_thread_id =
            session_metadata.history_base_thread_id.clone().or_else(|| {
                cached_identity_matches
                    .then(|| {
                        cached_fork_accounting_state
                            .as_ref()?
                            .history_base_thread_id
                            .clone()
                    })
                    .flatten()
            });
        let codex_lineage = if session_metadata.session_id.is_some() {
            session_metadata.lineage
        } else if cached_identity_matches {
            cached
                .as_ref()
                .map(|entry| entry.codex_lineage)
                .unwrap_or_default()
        } else {
            CodexSessionLineage::Root
        };
        let cached_identity_changed = cached.as_ref().is_some_and(|entry| {
            session_metadata
                .session_id
                .as_ref()
                .zip(entry.codex_session_id.as_ref())
                .is_some_and(|(current, previous)| current != previous)
                || session_metadata
                    .forked_from_id
                    .as_ref()
                    .zip(entry.codex_forked_from_id.as_ref())
                    .is_some_and(|(current, previous)| current != previous)
                || (session_metadata.session_id.is_some()
                    && session_metadata.forked_from_id.is_none()
                    && entry.codex_forked_from_id.is_some())
                || (session_metadata.session_id.is_some()
                    && session_metadata.lineage != entry.codex_lineage)
                || (session_metadata.session_id.is_some()
                    && cached_fork_accounting_state.as_ref().is_some_and(|state| {
                        state.history_base_thread_id != session_metadata.history_base_thread_id
                    }))
        });
        let mark_unresolved_fork =
            |cache: &mut CostUsageCache,
             stats: &mut CostScanStats,
             path_key: String,
             bytes_read: i64,
             rejected_baseline: Option<crate::core::CodexTotals>| {
                // Priority evidence lives in `codex_fork_rows`; a fork whose parent
                // baseline is unresolved or ambiguous must not keep stale rows.
                cache.codex_fork_rows.remove(&path_key);
                cache.files.insert(
                    path_key,
                    CostUsageFileUsage {
                        mtime_unix_ms: mtime_ms,
                        size,
                        codex_file_identity: file_identity.clone(),
                        days: HashMap::new(),
                        parsed_bytes: Some(0),
                        codex_scan_target_size: None,
                        last_model: None,
                        last_totals: None,
                        codex_token_timestamps_monotonic: None,
                        codex_last_token_timestamp: None,
                        codex_session_id: codex_session_id.clone(),
                        codex_forked_from_id: codex_forked_from_id.clone(),
                        codex_fork_accounting_state: None,
                        codex_lineage,
                        codex_fork_timestamp: codex_fork_timestamp.clone(),
                        codex_unresolved_fork_parent: true,
                        codex_fork_rejected_baseline: rejected_baseline,
                        codex_request_ledger: None,
                        codex_archived,
                        codex_request_split: Default::default(),
                        codex_unresolved_decode: None,
                        codex_parsed_since_key: None,
                        codex_parsed_until_key: None,
                        codex_last_row_day: None,
                    },
                );
                stats.files_parsed = stats.files_parsed.saturating_add(1);
                CodexFileScanOutcome {
                    bytes_read,
                    is_complete: false,
                    replay_bytes: 0,
                    source_rows: None,
                    baseline_established: false,
                }
            };
        let is_fork = codex_lineage.uses_parent_baseline();
        let cached_fork_state_matches =
            cached_fork_accounting_state.as_ref().is_some_and(|state| {
                state.session_id == codex_session_id
                    && state.forked_from_id == codex_forked_from_id
                    && state.history_base_thread_id == history_base_thread_id
                    && state.fork_timestamp == codex_fork_timestamp
            });
        let matching_cached_fork_state = cached_fork_accounting_state
            .as_ref()
            .filter(|_| cached_fork_state_matches);
        let paginated_continuation = is_fork
            && codex_forked_from_id.is_some()
            && history_base_thread_id
                .as_deref()
                .is_some_and(|history_base| Some(history_base) != codex_forked_from_id.as_deref());
        let lineage_gate = prepared_candidate
            .map(|candidate| candidate.lineage_gate)
            .unwrap_or_default();
        let parent_owner_expected =
            prepared_candidate.is_some_and(|candidate| candidate.parent_owner_expected);
        let lineage_decision = planner.decision_for_scan(
            cache,
            is_fork,
            lineage_gate,
            codex_forked_from_id.as_deref(),
            codex_fork_timestamp.as_deref(),
            parent_owner_expected,
        );
        // A cached baseline of a child whose parent is archived (or whose state
        // cannot be told) was validated against one physical file. Another file
        // at the same path, or a cached entry without an identity, keeps it only
        // as far as the current file proves it. A fork keeps it when its own
        // fork-point replay still gives the cached inherited counters: a restored
        // copy of the same child does, a replacement with another history does
        // not. A paginated continuation's counters do not replay the baseline;
        // its first row with total and last usage implies one (total minus last).
        // A file without such a row proves nothing and drops the cached baseline.
        // It keeps the cached baseline when that is not above the implied one,
        // as for an unchanged copy whose baseline the parser raised from that
        // same row. Otherwise it bills from the implied one, since the parser
        // only raises a baseline. (An unchanged copy whose parent's counters were
        // above that row's implied baseline then bills more than before, never
        // less.) A file that cannot be
        // identified, or a read cut short by the byte allowance, is deferred
        // with its cache entry kept.
        let same_counters = |left: &crate::core::CodexTotals, right: &crate::core::CodexTotals| {
            (left.input, left.cached, left.output) == (right.input, right.cached, right.output)
        };
        // An archived fork re-decoded only because the window widened keeps its
        // validated baseline even when the cached identity came from the
        // pre-archive plain file and the fork has no pre-fork token row.
        let identity_check_needed = !has_preserved_archived_fork_state
            && !cached_identity_matches
            && lineage_decision == CodexLineageDecision::ParentAbsent
            && matching_cached_fork_state.is_some_and(|state| {
                state.archived_replay
                    || planner.parent_may_be_archived(codex_forked_from_id.as_deref())
            });
        let preserved_archived_fork_check_needed = has_preserved_archived_fork_state
            && lineage_decision == CodexLineageDecision::ParentAbsent
            && matching_cached_fork_state.is_some();
        let replay_check_needed = identity_check_needed || preserved_archived_fork_check_needed;
        let deferred = |bytes: i64| CodexFileScanOutcome {
            bytes_read: bytes,
            is_complete: false,
            replay_bytes: bytes,
            source_rows: None,
            baseline_established: false,
        };
        let cached_inherited =
            matching_cached_fork_state.and_then(|state| state.inherited_totals.as_ref());
        let mut replay_bytes = 0_i64;
        let mut fork_replay = None;
        let mut implied_paginated_baseline = None;
        let mut reusable_cached_fork_state = matching_cached_fork_state;
        if replay_check_needed {
            if identity_check_needed && file_identity.is_none() {
                return deferred(0);
            }
            let replay_limit = if archived_source.is_some() {
                i64::try_from(JsonlScanner::codex_zst_decompressed_limit(
                    self.options.codex_zst_max_decompressed_bytes,
                ))
                .ok()
            } else {
                max_bytes_to_read
            };
            if paginated_continuation {
                let (implied, bytes) =
                    crate::core::codex_paginated_implied_baseline(path, replay_limit, cancel);
                if implied.is_none()
                    && replay_limit.is_some_and(|limit| bytes >= limit)
                    && !has_preserved_archived_fork_state
                {
                    return deferred(bytes);
                }
                replay_bytes = bytes;
                if implied.is_none() && !has_preserved_archived_fork_state {
                    reusable_cached_fork_state = None;
                }
                implied_paginated_baseline =
                    implied.zip(cached_inherited).and_then(|(implied, cached)| {
                        let within = cached.input <= implied.input
                            && cached.cached <= implied.cached
                            && cached.output <= implied.output;
                        (!within).then_some(implied)
                    });
            } else {
                let (replayed, bytes) = codex_fork_timestamp.as_deref().map_or((None, 0), |fork| {
                    crate::core::codex_fork_inherited_totals(path, fork, replay_limit, cancel)
                });
                if replayed.is_none()
                    && replay_limit.is_some_and(|limit| bytes >= limit)
                    && !has_preserved_archived_fork_state
                {
                    return deferred(bytes);
                }
                replay_bytes = bytes;
                let keep_cached = if has_preserved_archived_fork_state {
                    replayed.as_ref().is_none_or(|replayed| {
                        cached_inherited.is_some_and(|inherited| same_counters(replayed, inherited))
                    })
                } else {
                    replayed
                        .as_ref()
                        .zip(cached_inherited)
                        .is_some_and(|(replayed, inherited)| same_counters(replayed, inherited))
                };
                if !keep_cached {
                    reusable_cached_fork_state = None;
                }
                fork_replay = Some(replayed);
            }
        }
        if is_cancelled(cancel) {
            return deferred(replay_bytes);
        }
        // A cached baseline kept only through the current file's own evidence.
        let kept_by_current_file = identity_check_needed && reusable_cached_fork_state.is_some();
        let preserved_fork_replay_checked =
            preserved_archived_fork_check_needed && reusable_cached_fork_state.is_some();
        let preserved_fork_replay_matched = preserved_fork_replay_checked
            && !paginated_continuation
            && matches!(fork_replay, Some(Some(_)));
        let mut accounting_mode = lineage_decision.accounting_mode(
            reusable_cached_fork_state,
            &session_metadata,
            paginated_continuation,
        );
        if let Some(implied) = implied_paginated_baseline
            && let CodexAccountingMode::Baseline { baseline, .. } = &mut accounting_mode
        {
            *baseline = implied;
        }
        // A new child of an archived parent bills against the parent's cached
        // counters only when its last token row at or before the fork replays
        // exactly those counters. A parent that grew after its last scan replays
        // higher counters there, and a child with no row at or before the fork
        // proves nothing, so either stays unresolved, as on main. The replay read
        // is charged to this refresh's byte budget.
        let mut accepted_archived_replay = false;
        if accounting_mode.is_unresolved()
            && lineage_decision == CodexLineageDecision::ParentAbsent
            && !paginated_continuation
            && let Some(baseline) = planner.archived_parent_baseline(
                cache,
                codex_forked_from_id.as_deref(),
                codex_fork_timestamp.as_deref(),
            )
            && let Some(fork_timestamp) = codex_fork_timestamp.as_deref()
        {
            // Reuse the identity check's replay of this file when there was one.
            let replayed = fork_replay.take().unwrap_or_else(|| {
                let (replayed, bytes) = crate::core::codex_fork_inherited_totals(
                    path,
                    fork_timestamp,
                    max_bytes_to_read,
                    cancel,
                );
                replay_bytes = bytes;
                replayed
            });
            if replayed.is_some_and(|replayed| same_counters(&replayed, &baseline)) {
                accepted_archived_replay = true;
                accounting_mode = CodexAccountingMode::Baseline {
                    baseline,
                    paginated_continuation: false,
                    provenance: CodexBaselineProvenance::ValidatedParent {
                        replaces_cached_state: matching_cached_fork_state.is_some(),
                    },
                };
            }
        }
        if is_cancelled(cancel) {
            return deferred(replay_bytes);
        }
        // A baseline accepted from an archived replay, or kept through this file's
        // own evidence, now or on an earlier pass, holds only while the fork's
        // token timestamps stay in order. A preserved fork baseline matched by a
        // non-paginated replay also carries this provenance so a later restore
        // keeps the check.
        let archived_replay_baseline = accepted_archived_replay
            || (matches!(
                accounting_mode,
                CodexAccountingMode::Baseline {
                    provenance: CodexBaselineProvenance::CachedValidatedParent,
                    ..
                }
            ) && (kept_by_current_file
                || preserved_fork_replay_matched
                || matching_cached_fork_state.is_some_and(|state| state.archived_replay)));
        let max_bytes_to_read =
            max_bytes_to_read.map(|limit| limit.saturating_sub(replay_bytes).max(0));
        let charge_replay = |mut outcome: CodexFileScanOutcome| {
            outcome.bytes_read = outcome.bytes_read.saturating_add(replay_bytes);
            outcome.replay_bytes = replay_bytes;
            outcome
        };

        if accounting_mode.is_unresolved() {
            return charge_replay(mark_unresolved_fork(cache, stats, path_key, 0, None));
        }

        if let Some(entry) = &cached
            && cached_codex_file_is_fresh(cache, planner, entry, range, mtime_ms, size)
            && identity_matches_cached(entry)
            && !cached_identity_changed
            && !accounting_mode.requires_cached_reparse()
        {
            return charge_replay(skip_fresh_codex_file(summary, stats, entry, range));
        }

        // An archived subagent whose parent is still archived gets the same
        // rejected baseline on every refresh. Skip the decode while the file,
        // its lineage and the scan inputs that shaped that decode are unchanged.
        // The entry is read unfiltered: the lineage filter above drops entries
        // waiting on an unresolved fork parent, which is the state this marks.
        if let Some(entry) = cache.files.get(&path_key)
            && let Some(marker) = &entry.codex_unresolved_decode
            && archived_source.is_some()
            && matches!(&accounting_mode, CodexAccountingMode::InferSubagent { start_ordinal } if *start_ordinal == marker.start_ordinal)
            && marker.scan_since_key == range.scan_since_key
            && marker.scan_until_key == range.scan_until_key
            && entry.size == size
            && entry.mtime_unix_ms == mtime_ms
            && entry.codex_file_identity.is_some()
            && identity_matches_cached(entry)
            && entry.codex_session_id == codex_session_id
            && entry.codex_forked_from_id == codex_forked_from_id
            && entry.codex_fork_timestamp == codex_fork_timestamp
            && entry.codex_lineage == codex_lineage
            && entry.codex_archived == codex_archived
            && !unresolved_skip_disabled()
        {
            let marker = marker.clone();
            stats.token_timestamp_comparisons = stats
                .token_timestamp_comparisons
                .saturating_add(marker.token_timestamp_comparisons);
            let stored_path_key = path_key.clone();
            let outcome = mark_unresolved_fork(cache, stats, path_key, marker.bytes_read, None);
            // mark_unresolved_fork rewrites the entry without a marker; keep this one.
            if let Some(entry) = cache.files.get_mut(&stored_path_key) {
                entry.codex_unresolved_decode = Some(marker);
            }
            return charge_replay(outcome);
        }

        stats.codex_history_read_paths.push(path_key.clone());
        stats.codex_read_receipt.history_reads =
            stats.codex_read_receipt.history_reads.saturating_add(1);

        // Resume only for the same physical file. A restored replacement at
        // the same path can be larger than the cached entry, so the size check
        // alone is not enough.
        if !is_fork
            && !cached_identity_changed
            && let Some(entry) = &cached
            && !restored_from_archive
            && identity_allows_resume
            && archived_source.is_none()
        {
            let start_offset = entry.parsed_bytes.unwrap_or(0);
            let same_partial =
                size == entry.size && mtime_ms == entry.mtime_unix_ms && start_offset < size;
            let growing = size > entry.size;
            let parser_state_safe = entry.codex_token_timestamps_monotonic.is_some();
            if codex_entry_covers_range(cache, entry, range)
                && (same_partial || growing)
                && !codex_cached_entry_is_complete_empty_fragment(entry)
                && start_offset > 0
                && start_offset <= size
                && parser_state_safe
                && JsonlScanner::is_line_boundary_offset(path, start_offset)
            {
                let resumable_target_size = codex_resumable_scan_target_size(size, entry);
                let mut parse_result = match JsonlScanner::parse_codex(
                    path,
                    range,
                    CodexParseMode::Standard {
                        start_offset,
                        initial_model: entry.last_model.clone(),
                        initial_totals: entry.last_totals.clone(),
                        previous_token_timestamp: entry.codex_last_token_timestamp.clone(),
                        token_timestamps_monotonic: entry.codex_token_timestamps_monotonic,
                        request_ledger: Some(
                            entry.codex_request_ledger.clone().unwrap_or_default(),
                        ),
                    },
                    cancel,
                    resumable_target_size,
                    max_bytes_to_read,
                ) {
                    Ok(result) => result,
                    Err(_) => return CodexFileScanOutcome::default(),
                };
                stats.token_timestamp_comparisons = stats
                    .token_timestamp_comparisons
                    .saturating_add(parse_result.token_timestamp_comparisons);
                mark_included_records(&mut parse_result.records, has_creator_account);
                mark_included_records(&mut parse_result.retracted_records, has_creator_account);
                let mut days = entry.days.clone();
                unmerge_codex_records_from_days(&mut days, &parse_result.retracted_records);
                merge_codex_records_into_days(&mut days, &parse_result.records);
                let mut codex_request_split = crate::core::CodexFileRequestSplits::new();
                if codex_forked_from_id.is_none() && !codex_lineage.uses_parent_baseline() {
                    codex_request_split = entry.codex_request_split.clone();
                    merge_codex_records_into_request_split(
                        &mut codex_request_split,
                        &parse_result.retracted_records,
                        true,
                    );
                    merge_codex_records_into_request_split(
                        &mut codex_request_split,
                        &parse_result.records,
                        false,
                    );
                }
                if codex_forked_from_id.is_some() {
                    // Only extend rows that already cover the parsed prefix;
                    // a partial row set could never match the day totals.
                    if let Some(rows) = cache.codex_fork_rows.get_mut(&path_key) {
                        let retracted = &parse_result.retracted_records;
                        rows.retain(|row| {
                            !retracted
                                .iter()
                                .any(|(_, offset)| *offset == row.source_end_offset)
                        });
                        rows.extend(codex_fork_rows_from_records(&parse_result.records));
                    }
                } else {
                    cache.codex_fork_rows.remove(&path_key);
                }
                let billed = add_codex_days_map_to_summary(summary, &days, range);
                bill_codex_session(summary, billed);
                let outcome = CodexFileScanOutcome {
                    bytes_read: parse_result.bytes_read,
                    is_complete: parse_result.is_complete,
                    replay_bytes: 0,
                    source_rows: None,
                    baseline_established: false,
                };
                cache.files.insert(
                    path_key,
                    CostUsageFileUsage {
                        mtime_unix_ms: mtime_ms,
                        size,
                        codex_file_identity: file_identity
                            .clone()
                            .or(entry.codex_file_identity.clone()),
                        days,
                        parsed_bytes: Some(parse_result.parsed_bytes),
                        codex_scan_target_size: Some(parse_result.scan_target_size),
                        last_model: parse_result.last_model.or_else(|| entry.last_model.clone()),
                        last_totals: parse_result
                            .last_totals
                            .or_else(|| entry.last_totals.clone()),
                        codex_token_timestamps_monotonic: parse_result
                            .token_timestamps_monotonic
                            .or(entry.codex_token_timestamps_monotonic),
                        codex_last_token_timestamp: parse_result
                            .last_token_timestamp
                            .or_else(|| entry.codex_last_token_timestamp.clone()),
                        codex_session_id: codex_session_id.clone(),
                        codex_forked_from_id: codex_forked_from_id.clone(),
                        codex_fork_accounting_state: None,
                        codex_lineage,
                        codex_fork_timestamp: codex_fork_timestamp.clone(),
                        codex_unresolved_fork_parent: false,
                        codex_fork_rejected_baseline: None,
                        codex_request_ledger: persisted_request_ledger(parse_result.request_ledger),
                        codex_archived: None,
                        codex_request_split,
                        codex_unresolved_decode: None,
                        codex_parsed_since_key: Some(range.since_key.clone()),
                        codex_parsed_until_key: Some(range.until_key.clone()),
                        codex_last_row_day: codex_resumed_last_row_day(
                            entry,
                            parse_result.last_row_day,
                            mtime_ms,
                        ),
                    },
                );
                stats.files_resumed = stats.files_resumed.saturating_add(1);
                return outcome;
            }
        }

        let fork_resume = cached
            .as_ref()
            .filter(|entry| {
                is_fork
                    && codex_entry_covers_range(cache, entry, range)
                    && !cached_identity_changed
                    && identity_matches_cached(entry)
                    && archived_source.is_none()
            })
            .zip(matching_cached_fork_state)
            .and_then(|(entry, state)| {
                CodexForkResume::for_entry(path, entry, state, &accounting_mode, size, mtime_ms)
            });
        let resumed = fork_resume.is_some();
        let parse_target_size = (!accounting_mode.requires_cached_reparse())
            .then(|| {
                cached
                    .as_ref()
                    .and_then(|entry| codex_resumable_scan_target_size(size, entry))
            })
            .flatten();
        let (parse_mode, target_size) = match &accounting_mode {
            CodexAccountingMode::Standard => (
                CodexParseMode::Standard {
                    start_offset: 0,
                    initial_model: None,
                    initial_totals: None,
                    previous_token_timestamp: None,
                    token_timestamps_monotonic: None,
                    request_ledger: Some(CodexRequestLedgerState::default()),
                },
                None,
            ),
            CodexAccountingMode::Baseline {
                baseline,
                paginated_continuation,
                ..
            } => match fork_resume {
                Some(resume) => (
                    CodexParseMode::ResumeParentBaseline(resume.parse),
                    Some(resume.target_size),
                ),
                None => (
                    CodexParseMode::ParentBaseline {
                        baseline: baseline.clone(),
                        paginated_continuation: *paginated_continuation,
                        // A parse from byte zero replays the inherited counters
                        // itself. Only a resumed parse carries their used-up
                        // remainder, as upstream restores fork state only then.
                        remaining_inherited_totals: None,
                        fork_timestamp: codex_fork_timestamp.clone(),
                    },
                    parse_target_size,
                ),
            },
            CodexAccountingMode::InferSubagent { start_ordinal } => (
                CodexParseMode::InferSubagent {
                    start_ordinal: *start_ordinal,
                },
                parse_target_size,
            ),
            CodexAccountingMode::Unresolved => {
                unreachable!("unresolved forks return before parsing")
            }
        };
        #[cfg(test)]
        if archived_source.is_some() {
            ARCHIVE_DECODES.with(|count| count.set(count.get() + 1));
        }
        let parse_outcome = match archived_source.as_deref() {
            // An archive is decoded whole, once: its decompressed stream has
            // no byte cursor to resume from, so the per-refresh allowance
            // would leave a large archive partial forever. The decompressed
            // cap bounds the one-time cost instead.
            Some(zst_path) => match JsonlScanner::parse_codex_zst(
                zst_path,
                range,
                parse_mode,
                cancel,
                None,
                None,
                self.options.codex_zst_max_decompressed_bytes,
            ) {
                Ok(result) => Ok(result),
                // An archive that cannot be decoded is treated like an
                // unseen one: whatever the cache already holds stays, and
                // the pass does not stall on it.
                Err(_) => {
                    return charge_replay(CodexFileScanOutcome {
                        is_complete: true,
                        ..CodexFileScanOutcome::default()
                    });
                }
            },
            None => JsonlScanner::parse_codex(
                path,
                range,
                parse_mode,
                cancel,
                target_size,
                max_bytes_to_read,
            ),
        };
        let mut parse_result = match parse_outcome {
            Ok(result) => result,
            Err(_) => return charge_replay(CodexFileScanOutcome::default()),
        };
        // A cancelled archive decode stores nothing: a partial entry would be
        // kept as authoritative and never decoded again.
        if archived_source.is_some() && !parse_result.is_complete && is_cancelled(cancel) {
            return charge_replay(CodexFileScanOutcome::default());
        }
        stats.token_timestamp_comparisons = stats
            .token_timestamp_comparisons
            .saturating_add(parse_result.token_timestamp_comparisons);
        mark_included_records(&mut parse_result.records, has_creator_account);
        // The replay check stops at the first row after the fork, so a pre-fork
        // row written later is only seen here, in this parse or a resumed one.
        // Out-of-order token timestamps make the fork point unprovable, so the
        // archived baseline is dropped.
        if parse_result.fork_baseline_ambiguous
            || (accounting_mode.infers_subagent_baseline()
                && !parse_result.fork_baseline_locally_resolved)
            || ((archived_replay_baseline
                || (preserved_fork_replay_checked && !paginated_continuation))
                && parse_result.token_timestamps_monotonic == Some(false))
        {
            let rejected_baseline = match lineage_decision {
                CodexLineageDecision::ParentReady(baseline) => Some(baseline),
                _ => None,
            };
            // Only a complete inferred-baseline rejection is replayed on skip; a
            // third-disjunct (monotonic) rejection is left to decode again.
            let unresolved_decode = (accounting_mode.infers_subagent_baseline()
                && archived_source.is_some()
                && parse_result.is_complete
                && (parse_result.fork_baseline_ambiguous
                    || !parse_result.fork_baseline_locally_resolved))
                .then(|| CodexUnresolvedDecode {
                    start_ordinal: match &accounting_mode {
                        CodexAccountingMode::InferSubagent { start_ordinal } => *start_ordinal,
                        _ => None,
                    },
                    scan_since_key: range.scan_since_key.clone(),
                    scan_until_key: range.scan_until_key.clone(),
                    bytes_read: parse_result.bytes_read,
                    token_timestamp_comparisons: parse_result.token_timestamp_comparisons,
                });
            let stored_path_key = path_key.clone();
            let outcome = mark_unresolved_fork(
                cache,
                stats,
                path_key,
                parse_result.bytes_read,
                rejected_baseline,
            );
            if let Some(entry) = cache.files.get_mut(&stored_path_key) {
                entry.codex_unresolved_decode = unresolved_decode;
            }
            return charge_replay(outcome);
        }
        // A resumed parse returns only the suffix; its prefix is the cached day
        // map, which is billed as the non-fork resume path bills it.
        let mut days = match (resumed, cached.as_ref()) {
            (true, Some(entry)) => entry.days.clone(),
            _ => HashMap::new(),
        };
        merge_codex_records_into_days(&mut days, &parse_result.records);
        let mut codex_request_split = crate::core::CodexFileRequestSplits::new();
        if !is_fork && codex_forked_from_id.is_none() {
            if let (true, Some(entry)) = (resumed, cached.as_ref()) {
                codex_request_split = entry.codex_request_split.clone();
            }
            merge_codex_records_into_request_split(
                &mut codex_request_split,
                &parse_result.records,
                false,
            );
        } else if parse_result.retracted_records.is_empty() {
            if let (true, Some(entry)) = (resumed, cached.as_ref()) {
                codex_request_split = entry.codex_request_split.clone();
            }
            crate::codex_costs::merge_codex_fork_records_into_request_split(
                &mut codex_request_split,
                &parse_result.records,
                &parse_result.full_request_inputs,
            );
        }
        if is_fork || codex_forked_from_id.is_some() {
            // Priority evidence for fork-shaped files is tracked separately
            // (source-row evidence skips them), so rebuild the row set from
            // the same parsed records that fed the day totals.
            cache.codex_fork_rows.insert(
                path_key.clone(),
                codex_fork_rows_from_records(&parse_result.records),
            );
        } else {
            cache.codex_fork_rows.remove(&path_key);
        }
        let billed = if resumed {
            add_codex_days_map_to_summary(summary, &days, range)
        } else {
            add_codex_records_to_summary(summary, &parse_result.records, range)
        };
        bill_codex_session(summary, billed);
        // An archived decode has no resume cursor: a pass that stops short of
        // the decompressed end — the size cap or an unterminated tail — hits
        // the same wall on every retry, so it is terminal rather than pending
        // work. The entry keeps `parsed_bytes == 0` as its partial-coverage
        // marker (see the insert below).
        let terminal_archive_truncation = archived_source.is_some() && !parse_result.is_complete;
        // Margin-free: no in-window event fell outside the narrow range, so the
        // narrow records equal what the source-row path would re-read.
        let margin_free = parse_result
            .scan_day_bounds
            .as_ref()
            .is_none_or(|(low, high)| {
                low.as_str() >= range.since_key.as_str()
                    && high.as_str() <= range.until_key.as_str()
            });
        let source_rows = (!is_fork
            && !resumed
            && archived_source.is_none()
            && parse_result.is_complete
            && margin_free
            && creator_flag_is_current(path, &parse_result.records, has_creator_account))
        .then(|| {
            (
                parse_result.parsed_bytes,
                crate::core::rows_from_records(&parse_result.records),
            )
        });
        let outcome = charge_replay(CodexFileScanOutcome {
            bytes_read: parse_result.bytes_read,
            is_complete: parse_result.is_complete || terminal_archive_truncation,
            replay_bytes: 0,
            source_rows,
            // A baseline kept through this file's own evidence is saved below
            // with its new identity, so the next scan resumes from it even when
            // the check used the whole allowance.
            baseline_established: accepted_archived_replay || kept_by_current_file,
        });
        let locally_resolved = parse_result.fork_baseline_locally_resolved;
        let codex_fork_accounting_state = if is_fork
            && (parse_result.fork_baseline.is_some() || parse_result.fork_baseline_locally_resolved)
        {
            Some(CodexForkAccountingState {
                session_id: codex_session_id.clone(),
                forked_from_id: codex_forked_from_id.clone(),
                history_base_thread_id: history_base_thread_id.clone(),
                fork_timestamp: codex_fork_timestamp.clone(),
                inherited_totals: parse_result.fork_baseline.clone(),
                first_token_timestamp: parse_result.first_token_timestamp.clone(),
                remaining_inherited_totals: parse_result.remaining_inherited_totals.clone(),
                locally_resolved,
                resume: parse_result.fork_resume_state.clone(),
                archived_replay: archived_replay_baseline,
            })
        } else {
            None
        };
        let codex_last_row_day = match cached.as_ref().filter(|_| resumed) {
            Some(entry) => codex_resumed_last_row_day(entry, parse_result.last_row_day, mtime_ms),
            None => codex_read_last_row_day(parse_result.last_row_day, mtime_ms),
        };
        cache.files.insert(
            path_key,
            CostUsageFileUsage {
                mtime_unix_ms: mtime_ms,
                size,
                codex_file_identity: file_identity,
                days,
                // An archived parse counts decompressed bytes against a
                // compressed twin size, so the byte cursor cannot express
                // completeness. A decode stopped short of the decompressed
                // end is terminal — the next pass would hit the same cap —
                // so the zero cursor marks kept partial coverage, not work
                // left to resume.
                parsed_bytes: Some(if archived_source.is_some() && !parse_result.is_complete {
                    0
                } else {
                    parse_result.parsed_bytes
                }),
                codex_scan_target_size: if archived_source.is_some() {
                    None
                } else {
                    Some(parse_result.scan_target_size)
                },
                last_model: parse_result.last_model,
                last_totals: parse_result.last_totals,
                codex_token_timestamps_monotonic: parse_result.token_timestamps_monotonic,
                codex_last_token_timestamp: parse_result.last_token_timestamp,
                codex_session_id,
                codex_forked_from_id,
                codex_fork_accounting_state,
                codex_lineage,
                codex_fork_timestamp,
                codex_unresolved_fork_parent: false,
                codex_fork_rejected_baseline: None,
                codex_request_ledger: persisted_request_ledger(parse_result.request_ledger),
                codex_archived,
                codex_request_split,
                codex_unresolved_decode: None,
                codex_parsed_since_key: Some(range.since_key.clone()),
                codex_parsed_until_key: Some(range.until_key.clone()),
                codex_last_row_day,
            },
        );
        if resumed {
            stats.files_resumed = stats.files_resumed.saturating_add(1);
        } else {
            stats.files_parsed = stats.files_parsed.saturating_add(1);
        }
        outcome
    }
}

/// Typed-request state worth keeping with a cache entry.
fn persisted_request_ledger(
    state: Option<CodexRequestLedgerState>,
) -> Option<CodexRequestLedgerState> {
    state.filter(|state| *state != CodexRequestLedgerState::default())
}

/// Count one file's billed (cost, has_tokens) as a session when it has tokens.
fn bill_codex_session(summary: &mut CostSummary, (cost, has_tokens): (f64, bool)) {
    if has_tokens {
        summary.total_cost_usd += cost;
        summary.sessions_count += 1;
    }
}

/// Bill a fresh cached file from its day map without reading it.
fn skip_fresh_codex_file(
    summary: &mut CostSummary,
    stats: &mut CostScanStats,
    entry: &CostUsageFileUsage,
    range: &CostUsageDayRange,
) -> CodexFileScanOutcome {
    let billed = add_codex_days_map_to_summary(summary, &entry.days, range);
    bill_codex_session(summary, billed);
    stats.files_skipped = stats.files_skipped.saturating_add(1);
    CodexFileScanOutcome {
        bytes_read: 0,
        is_complete: true,
        replay_bytes: 0,
        source_rows: None,
        baseline_established: false,
    }
}

/// Request rows for a fork-shaped file, keeping exactly the records that
/// [`merge_codex_records_into_days`] folds into its day totals.
fn codex_fork_rows_from_records(
    records: &[(crate::core::CodexUsageRecord, i64)],
) -> Vec<crate::core::CodexSourceUsageRow> {
    crate::core::rows_from_records(records)
        .into_iter()
        .filter(|row| crate::core::CostUsagePricing::counts_toward_codex_subscription(&row.model))
        .collect()
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
