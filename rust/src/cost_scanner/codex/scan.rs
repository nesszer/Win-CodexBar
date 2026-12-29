use super::cache_days::days_from_codex_source_rows;
use super::*;
use crate::codex_costs::{add_codex_days_map_to_summary_split, codex_cache_sessions_in_range};
use crate::core::{
    CodexSourceRowCache, CodexSourceUsageRow, codex_rollout_source, read_source_rows, recover_rows,
    row_cache, row_cache_matches, row_cache_needs_recovery,
};
use crate::cost_reporting_period::cost_bucket_zone;
use crate::opencodego_local::codex_history;
use chrono::{Local, NaiveDate};
use std::borrow::Cow;

/// Candidates modified within this window are live and are scheduled ahead of history.
const CODEX_LIVE_WINDOW_MS: i64 = 48 * 60 * 60 * 1000;

/// A complete, non-forked file whose source rows may be (re)priced this pass.
struct CodexSourceRowPlan {
    /// The readable rollout source: the plain file, or its `.zst` twin when
    /// the plain file was archived away. Metadata, identity and prefix hash
    /// describe this file while the evidence stays keyed by the plain path.
    source_path: PathBuf,
    metadata: fs::Metadata,
    source_rows: Vec<CodexSourceUsageRow>,
    recoverable_cache: Option<CodexSourceRowCache>,
}

/// Decide whether a completed file qualifies for source-row evidence, and
/// whether its cached pricing needs recovery. `None` skips the file entirely:
/// the pass was partial, the file keeps an unconsumed tail, or the usage is
/// fork/parent-baseline shaped (whose source rows are not trusted here).
fn codex_source_row_plan(
    cache: &CostUsageCache,
    path: &Path,
    scan_range: &CostUsageDayRange,
    narrow_source_rows: Option<(i64, Vec<CodexSourceUsageRow>)>,
) -> Option<CodexSourceRowPlan> {
    let usage = cache.files.get(&path.to_string_lossy().to_string())?;
    if usage.codex_forked_from_id.is_some()
        || usage.codex_lineage.uses_parent_baseline()
        || usage.codex_unresolved_fork_parent
    {
        return None;
    }
    let (source_path, metadata) = codex_rollout_source(path)?;
    let source_rows = match narrow_source_rows {
        // The entry's modified time and identity were read before the narrow parse.
        // A file that grew or was rewritten since then is read again.
        Some((covered_bytes, rows))
            if covered_bytes == file_len_i64(&metadata)
                && usage.mtime_unix_ms == system_time_to_unix_ms(metadata.modified().ok())
                && usage.codex_file_identity.is_some()
                && usage.codex_file_identity
                    == JsonlScanner::codex_file_identity(&source_path, &metadata) =>
        {
            rows
        }
        _ => read_source_rows(path, scan_range).ok()?,
    };
    let recoverable_cache = cache
        .codex_source_rows
        .get(&path.to_string_lossy().to_string())
        // Source rows are filtered to the reporting partition. Comparing a
        // different window mistakes newly included history for lost pricing
        // evidence and turns otherwise known models into unattributed usage.
        // A changed partition must establish its evidence from the source;
        // durable Priority trace evidence is applied separately below. The
        // range is checked per entry: the cache-wide range keys describe the
        // last completed scan, and a partial pass can replace entries first.
        .filter(|cached| cached.was_read_for(scan_range))
        .filter(|cached| {
            !cached.rows.is_empty() && row_cache_matches(&source_path, &metadata, cached)
        })
        .cloned();
    Some(CodexSourceRowPlan {
        source_path,
        metadata,
        source_rows,
        recoverable_cache,
    })
}

/// Apply a source-row plan: recover cached pricing when required, retain the
/// resulting rows as evidence, and unprice the file's day map when recovery
/// left appended rows unvalidated.
fn apply_codex_source_row_plan(
    cache: &mut CostUsageCache,
    key: &str,
    plan: CodexSourceRowPlan,
    scan_range: &CostUsageDayRange,
) {
    let CodexSourceRowPlan {
        source_path,
        metadata,
        source_rows,
        recoverable_cache,
    } = plan;
    let requires_recovery = recoverable_cache
        .as_ref()
        .is_some_and(|cached| row_cache_needs_recovery(cached, &source_rows));
    let rows = if requires_recovery {
        let cached = recoverable_cache.expect("recovery cache checked above");
        recover_rows(&cached.rows, &source_rows, cached.size)
    } else {
        source_rows
    };
    let Some(mut source_cache) = row_cache(&source_path, &metadata, rows) else {
        return;
    };
    source_cache.record_scan_range(scan_range);
    if requires_recovery && let Some(usage) = cache.files.get_mut(key) {
        // Rebuild from recovered rows even when a new row is intentionally
        // unresolved. Leaving the normal parser's model-priced days in place
        // would silently price an appended row that has no validated
        // historical evidence.
        usage.days = days_from_codex_source_rows(&source_cache.rows);
        usage.codex_parsed_since_key = Some(scan_range.since_key.clone());
        usage.codex_parsed_until_key = Some(scan_range.until_key.clone());
    }
    cache
        .codex_source_rows
        .insert(key.to_string(), source_cache);
}

/// For each candidate, whether it is a cached unresolved fork or descends from one
/// in the same queue. Running it cannot help until that fork resolves. A cached
/// unresolved fork whose live parent can now supply its baseline is not waiting,
/// unless its unchanged file was already rejected against that same baseline.
fn codex_candidates_behind_unresolved_forks(
    work_queue: &[CodexPreparedCandidate],
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
) -> Vec<bool> {
    let cached: Vec<Option<&CostUsageFileUsage>> = work_queue
        .iter()
        .map(|candidate| cache.files.get(candidate.path.to_string_lossy().as_ref()))
        .collect();
    let mut waiting: Vec<bool> = work_queue
        .iter()
        .zip(&cached)
        .map(|(candidate, usage)| {
            usage.is_some_and(|usage| {
                usage.codex_unresolved_fork_parent
                    && codex_live_parent_baseline(candidate, cache, planner).is_none_or(
                        |baseline| {
                            usage.codex_fork_rejected_baseline.as_ref() == Some(&baseline)
                                && codex_source_is_unchanged(&candidate.path, usage)
                        },
                    )
            })
        })
        .collect();
    if !waiting.contains(&true) {
        return waiting;
    }
    let ids: Vec<(Option<&str>, Option<&str>)> = work_queue
        .iter()
        .zip(&cached)
        .map(|(candidate, usage)| {
            let metadata = &candidate.session_metadata;
            let session = metadata
                .session_id
                .as_deref()
                .or_else(|| usage.and_then(|usage| usage.codex_session_id.as_deref()));
            let parent = metadata
                .forked_from_id
                .as_deref()
                .or_else(|| usage.and_then(|usage| usage.codex_forked_from_id.as_deref()));
            (session, parent)
        })
        .collect();
    let mut waiting_sessions: HashSet<&str> = ids
        .iter()
        .zip(&waiting)
        .filter_map(|((session, _), waits)| waits.then_some(*session).flatten())
        .collect();
    // Parents usually come first, so one round settles most queues.
    let mut changed = true;
    while changed {
        changed = false;
        for ((session, parent), waits) in ids.iter().zip(&mut waiting) {
            if !*waits && parent.is_some_and(|parent| waiting_sessions.contains(parent)) {
                *waits = true;
                changed = true;
                waiting_sessions.extend(session);
            }
        }
    }
    waiting
}

/// Whether a rollout's readable source is still the file its cache entry was
/// read from. A source or identity that cannot be read counts as changed.
fn codex_source_is_unchanged(path: &Path, usage: &CostUsageFileUsage) -> bool {
    codex_rollout_source(path).is_some_and(|(source, metadata)| {
        usage.size == file_len_i64(&metadata)
            && usage.mtime_unix_ms == system_time_to_unix_ms(metadata.modified().ok())
            && codex_file_identity_matches(
                usage.codex_file_identity.as_deref(),
                JsonlScanner::codex_file_identity(&source, &metadata).as_deref(),
            )
    })
}

/// The baseline this pass can give a fork from its live, fully read parent.
fn codex_live_parent_baseline(
    candidate: &CodexPreparedCandidate,
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
) -> Option<crate::core::CodexTotals> {
    let metadata = &candidate.session_metadata;
    match planner.decision_for_scan(
        cache,
        metadata.lineage.uses_parent_baseline() || metadata.forked_from_id.is_some(),
        candidate.lineage_gate,
        metadata.forked_from_id.as_deref(),
        metadata.fork_timestamp.as_deref(),
        candidate.parent_owner_expected,
    ) {
        CodexLineageDecision::ParentReady(baseline) => Some(baseline),
        _ => None,
    }
}

/// Process cached unresolved forks, and the candidates that descend from them,
/// after everything else, so a fork that cannot resolve never uses the budget
/// ahead of work that can finish. Stable: both groups keep their lineage order.
fn defer_codex_unresolved_fork_candidates(
    work_queue: &mut Vec<CodexPreparedCandidate>,
    cache: &CostUsageCache,
    planner: &CodexLineagePlanner,
) {
    let waiting = codex_candidates_behind_unresolved_forks(work_queue, cache, planner);
    let mut deferred = Vec::new();
    let mut runnable = Vec::with_capacity(work_queue.len());
    for (candidate, waits) in work_queue.drain(..).zip(waiting) {
        if waits {
            deferred.push(candidate);
        } else {
            runnable.push(candidate);
        }
    }
    runnable.extend(deferred);
    *work_queue = runnable;
}

/// Artifact one Codex home reads and writes: its own when it has a scope, else the
/// unscoped legacy file.
fn codex_artifact_path(
    cache_root: Option<&Path>,
    home: Option<&crate::core::CodexHomeScope>,
) -> std::path::PathBuf {
    match home {
        Some(scope) => scope.artifact_path(cache_root),
        None => JsonlScanner::cache_path(ProviderId::Codex, cache_root),
    }
}

/// Persist the Codex cache. Budget pruning subtracts each dropped file's
/// plain day totals from `days`, which cannot undo a Priority overlay and
/// would leave stale `-priority` totals beside negative base totals. When
/// pruning dropped a file, rebuild the aggregate from the retained files and
/// persist that instead. Returns true when the budget dropped a file.
pub(super) fn save_codex_cache(
    cache: &mut CostUsageCache,
    cache_root: Option<&Path>,
    home: Option<&crate::core::CodexHomeScope>,
) -> bool {
    let files_before = cache.files.len();
    JsonlScanner::save_cache_at(
        ProviderId::Codex,
        cache,
        &codex_artifact_path(cache_root, home),
        crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES,
    );
    let trimmed = cache.files.len() != files_before;
    if trimmed {
        rebuild_cache_days(cache);
        JsonlScanner::save_cache_at(
            ProviderId::Codex,
            cache,
            &codex_artifact_path(cache_root, home),
            crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES,
        );
    }
    trimmed
}

/// True when an incomplete pass has measured more than the retained report
/// (#5732): more input and output tokens at a cost no lower.
fn codex_subtotal_advances(
    rebuilt: &CostSummary,
    retained: &crate::core::CachedCostReport,
) -> bool {
    let retained_tokens =
        u64::try_from(retained.input_tokens.saturating_add(retained.output_tokens)).unwrap_or(0);
    rebuilt.input_tokens.saturating_add(rebuilt.output_tokens) > retained_tokens
        && rebuilt.total_cost_usd >= retained.total_cost_usd
}

/// Path and presence of the configured trace database (upstream
/// `codexPriorityMetadataKey`); `None` when no database is configured.
fn codex_priority_metadata_key(scanner: &CostScanner) -> Option<String> {
    let path = scanner.codex_trace_database_path()?;
    let state = if path.exists() { "sqlite" } else { "missing" };
    Some(format!("{state}:{}", path.to_string_lossy()))
}

/// True when the persisted metadata key says `database_path` existed on the
/// last validated scan (upstream `previouslyObservedDatabase`).
fn codex_priority_database_previously_observed(
    persisted_key: Option<&str>,
    database_path: &Path,
) -> bool {
    persisted_key
        .and_then(|key| key.strip_prefix("sqlite:"))
        .is_some_and(|path| path == database_path.to_string_lossy())
}

/// True when a trace database appeared (or moved) since the last full scan.
/// Its evidence must reprice history even inside the debounce window, while
/// a database that went missing keeps the cached evidence (upstream
/// `codexPriorityMetadataChanged`).
pub(super) fn codex_priority_metadata_appeared(old: Option<&str>, new: Option<&str>) -> bool {
    matches!((old, new), (Some(old), Some(new)) if old != new && new.starts_with("sqlite:"))
}

/// Refresh the durable Priority-trace cursor before day totals are rebuilt.
/// A missing or unreadable trace database keeps the previous evidence, so a
/// transient failure never reprices history. Returns true when validation is
/// pending; the caller then keeps the persisted metadata key so the next scan
/// retries (upstream persists nothing for a pending pass).
fn resolve_codex_priority_evidence(
    scanner: &CostScanner,
    cache: &mut CostUsageCache,
    start_date: NaiveDate,
    cancel: Option<&AtomicBool>,
) -> bool {
    let Some(database_path) = scanner.codex_trace_database_path() else {
        return false;
    };
    // One day of slack covers the local/UTC offset at the window edge.
    let coverage_since_epoch = start_date
        .and_hms_opt(0, 0, 0)
        .and_then(|midnight| midnight.and_local_timezone(Local).earliest())
        .map_or(0, |start| start.timestamp() - 86_400)
        .max(0);
    let previously_observed = codex_priority_database_previously_observed(
        cache.codex_priority_metadata_key.as_deref(),
        &database_path,
    );
    let resolution = super::priority_trace::resolve_priority_turns(
        &database_path,
        cache.codex_priority_turns_cursor.take(),
        coverage_since_epoch,
        previously_observed,
        cancel,
    );
    cache.codex_priority_turns_cursor = resolution.cursor;
    if resolution.validation_pending {
        tracing::debug!("Codex priority trace validation is pending; retrying next scan");
    }
    resolution.validation_pending
}

/// First day of an all-available window: the first existing partition or dated
/// flat rollout. With neither it is just today, so an empty tree costs no
/// directory probes. Other periods need no such day.
fn earliest_codex_day(
    scanner: &CostScanner,
    sessions_dirs: &[PathBuf],
    cache: &CostUsageCache,
    today: NaiveDate,
) -> Option<NaiveDate> {
    (scanner.period == CostReportingPeriod::AllAvailable).then(|| {
        [
            first_codex_partition_date(sessions_dirs),
            earliest_flat_codex_day(sessions_dirs),
            earliest_archived_codex_day(cache),
        ]
        .into_iter()
        .flatten()
        .min()
        .unwrap_or(today)
    })
}

/// Summary of the days from `start` to `end` in a cache that needs no more
/// reading. `coverage_established` says whether the cache proves those days.
fn summary_from_codex_cache(
    scanner: &CostScanner,
    cache: &CostUsageCache,
    (start, end): (NaiveDate, NaiveDate),
    coverage_established: bool,
    cancel: Option<&AtomicBool>,
) -> CostSummary {
    let range = CostUsageDayRange::new(start, end);
    let mut summary = CostSummary {
        period_start: Some(start),
        period_end: Some(end),
        ..CostSummary::default()
    };
    let (cost, _) = add_codex_days_map_to_summary_split(
        &mut summary,
        &cache.days,
        &cache.codex_request_splits,
        &range,
    );
    summary.total_cost_usd += cost;
    // Session count is a display field; the cache holds far fewer files than u32::MAX.
    #[allow(clippy::cast_possible_truncation, reason = "cache file counts fit u32")]
    let sessions_count = codex_cache_sessions_in_range(cache, &range) as u32;
    summary.sessions_count = sessions_count;

    // Pi-compatible sessions are outside the Codex JSONL cache.
    // Skip when tests inject sessions roots — avoid scanning the real home tree.
    append_pi_compatible_costs(scanner, &mut summary, cancel);
    let opencode_complete = append_opencode_history(scanner, &mut summary, start, end);
    summary.history_coverage_established =
        coverage_established && !is_cancelled(cancel) && opencode_complete;
    // Upstream 0.50.1 #2932: a cache hit with coverage established but zero
    // sessions in-range is a known-zero.
    summary.known_zero = summary.history_coverage_established && summary.sessions_count == 0;
    summary
}

impl CostScanner {
    /// This scanner's summary, read from the cache a wider scan just returned.
    /// `None` when that cache does not prove every day of this period; then only
    /// a scan of the period itself can answer.
    pub(in crate::cost_scanner) fn codex_summary_from_wider_scan(
        &self,
        now: DateTime<Utc>,
        cache: &CostUsageCache,
        cancel: Option<&AtomicBool>,
    ) -> Option<CostSummary> {
        let sessions_dirs = self.get_codex_sessions_dirs();
        let earliest =
            earliest_codex_day(self, &sessions_dirs, cache, cost_bucket_zone().date(now));
        let window = self.calendar_window(now, earliest);
        let range = CostUsageDayRange::new(window.start, window.end);
        let covered = if cache.codex_scan_incomplete {
            cache.codex_scan_pause_reason.is_none()
                && codex_current_window_report(cache, &range, Some(&sessions_dirs)).is_some()
        } else {
            cache.previous_report.is_none() && JsonlScanner::cache_covers_range(cache, &range)
        };
        (covered && !self.main_cache_knows_archives_before(window.start, &sessions_dirs)).then(
            || summary_from_codex_cache(self, cache, (window.start, window.end), true, cancel),
        )
    }

    /// Whether this scanner's own cache holds an archived log from before
    /// `start`. When its folder cannot be listed, nothing else gives its day, and
    /// an all-available window would start too late and still look complete.
    fn main_cache_knows_archives_before(
        &self,
        start: NaiveDate,
        sessions_dirs: &[PathBuf],
    ) -> bool {
        self.period == CostReportingPeriod::AllAvailable && {
            let home = self.codex_home_scope(sessions_dirs);
            let path = codex_artifact_path(self.cache_root.as_deref(), home.as_ref());
            earliest_archived_codex_day(&JsonlScanner::load_cache_at(ProviderId::Codex, &path))
                .is_some_and(|day| day < start)
        }
    }
}

pub(super) fn scan_codex_detailed_with_cache(
    scanner: &CostScanner,
    cancel: Option<&AtomicBool>,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    let mut summary = CostSummary::default();
    let mut stats = CostScanStats::default();
    let sessions_dirs = scanner.get_codex_sessions_dirs();
    let now = Utc::now();
    let today = crate::cost_reporting_period::cost_bucket_zone().date(now);
    let cache_root = scanner.cache_root.as_deref();
    let home = scanner.codex_home_scope(&sessions_dirs);
    let mut cache = JsonlScanner::load_cache_at(
        ProviderId::Codex,
        &codex_artifact_path(cache_root, home.as_ref()),
    );
    let earliest = earliest_codex_day(scanner, &sessions_dirs, &cache, today);
    let window = scanner.calendar_window(now, earliest);
    let (start_date, today) = (window.start, window.end);
    let range = CostUsageDayRange::new(start_date, today);
    let window_days = (today - start_date).num_days();
    let now_ms = unix_now_ms();

    // Derive the request-level long-context splits before the debounce gate,
    // which can return before the scan's own rebuild.
    // Splits only: a loaded cache can hold days without files, and the debounce
    // path reads `days` as loaded. A real scan rebuilds days at its end.
    super::cache_days::hydrate_request_splits(&mut cache);
    let priority_metadata_key = codex_priority_metadata_key(scanner);
    let pending_scan = CodexPendingScanContext::new(
        &cache,
        &range,
        &sessions_dirs,
        scanner.options.is_app_driven(),
    );

    // A no-progress or source-error catch-up is terminal for background
    // synchronization. Keep the resumable queue and last validated report
    // intact until the user explicitly requests an app-driven refresh.
    if matches!(
        CodexPendingScanDisposition::before_scan(&cache, scanner.options.is_app_driven()),
        CodexPendingScanDisposition::PreservePause
    ) {
        let mut summary = paused_codex_summary(&cache, start_date, today, &range);
        append_pi_compatible_costs(scanner, &mut summary, cancel);
        let opencode_complete = append_opencode_history(scanner, &mut summary, start_date, today);
        summary.history_coverage_established =
            summary.history_coverage_established && !is_cancelled(cancel) && opencode_complete;
        summary.known_zero = summary.history_coverage_established && summary.sessions_count == 0;
        return (summary, stats, cache);
    }
    if scanner.options.is_app_driven() || pending_scan.is_incompatible {
        cache.codex_scan_pause_reason = None;
    }

    let scan_range = &pending_scan.scan_range;

    // Debounce: rebuild from disk cache without re-walking session files.
    if JsonlScanner::should_skip_cached_scan(&cache, scanner.options, now_ms)
        && !cache.codex_scan_incomplete
        && JsonlScanner::cache_covers_range(&cache, &range)
        && (!cache.days.is_empty() || !cache.files.is_empty())
        && !codex_priority_metadata_appeared(
            cache.codex_priority_metadata_key.as_deref(),
            priority_metadata_key.as_deref(),
        )
    {
        stats.used_cache_debounce = true;
        // A16 (upstream 0.48.0): cache hit within debounce = coverage established
        // when the cache has data and no catch-up is pending.
        let coverage_established = cache.previous_report.is_none();
        let summary = summary_from_codex_cache(
            scanner,
            &cache,
            (start_date, today),
            coverage_established,
            cancel,
        );
        return (summary, stats, cache);
    }

    let established_report_before_scan = (!cache.codex_scan_incomplete
        && cache.previous_report.is_none()
        && (cache.scan_since_key.is_some() || !cache.days.is_empty() || !cache.files.is_empty()))
    .then(|| JsonlScanner::cached_cost_report_for_range(&cache, &range));

    // Persist the source-bound work range before doing bounded work.
    cache.codex_pending_scan_since_key = Some(scan_range.scan_since_key.clone());
    cache.codex_pending_scan_until_key = Some(scan_range.scan_until_key.clone());
    cache.codex_pending_scan_root_paths = pending_scan.root_paths.clone();
    cache.codex_pending_scan_timezone = Some(pending_scan.timezone.clone());

    // Archiving moves a rollout between its date partition and the flat
    // archive. Follow those moves in the cache first, so a moved file keeps
    // its usage without a reread and never looks deleted.
    let flat_listing = CodexFlatListing::read(&sessions_dirs, scan_range, &cache, cancel);
    relocate_moved_codex_rollouts(&mut cache, &sessions_dirs, &flat_listing, scan_range);

    let cached_lineage = CodexLineagePlanner::new(&cache);
    let refresh_byte_limit = if scanner.options.codex_max_scan_bytes_per_refresh <= 0 {
        i64::MAX
    } else {
        scanner.options.codex_max_scan_bytes_per_refresh
    };
    let mut alias_copies = Vec::new();
    let (mut candidates, discovery_complete) = scanner.collect_codex_candidates(
        &sessions_dirs,
        scan_range,
        &cache,
        &cached_lineage,
        &flat_listing,
        cancel,
        &mut stats,
        &mut alias_copies,
    );
    // A cached entry under a path that aliases a file already queued this pass
    // (a root that is now a link to another root) is a stale copy from before
    // the alias existed. Dropping it keeps each physical file counted once, and
    // the lineage planner is rebuilt so it no longer sees the dropped entries.
    let cached_lineage = if alias_copies.is_empty() {
        cached_lineage
    } else {
        for copy in &alias_copies {
            drop_codex_cache_path(&mut cache, copy);
        }
        CodexLineagePlanner::new(&cache)
    };
    let candidate_limit = if scanner.options.codex_candidate_limit == 0 {
        usize::MAX
    } else {
        scanner.options.codex_candidate_limit
    };
    let per_file_limit = if scanner.options.codex_max_session_file_bytes <= 0 {
        i64::MAX
    } else {
        scanner.options.codex_max_session_file_bytes
    };
    let mut bytes_read_this_refresh = 0_i64;
    // Parse bytes or a newly saved fork baseline count as progress; fork replay
    // checks are budgeted but are not progress on their own.
    let mut made_progress = false;
    let mut pending_next = cache.codex_pending_paths.clone();
    let pending_paths_before_pass = cache.codex_pending_paths.clone();
    let mut invalidated_unsafe_lineage = false;
    let scan_window = CodexScanWindow::new(&sessions_dirs, scan_range);
    let copy_scope = CodexCopyScope {
        planner: &cached_lineage,
        window: &scan_window,
        range: scan_range,
    };
    skip_known_codex_session_copies(
        &mut cache,
        &mut candidates,
        &mut pending_next,
        &copy_scope,
        scanner.options.is_app_driven() && discovery_complete && !is_cancelled(cancel),
    );
    prioritize_codex_pending_candidates(&mut candidates, &pending_paths_before_pass);
    defer_codex_locally_inferred_candidates(&mut candidates, &cache);
    // Live candidates (modified within the last 48 h) are scheduled ahead of
    // history so a long backlog cannot starve sessions in progress. Each group
    // keeps its existing order (stable partition).
    let live_cutoff_ms = now_ms.saturating_sub(CODEX_LIVE_WINDOW_MS);
    let (mut live_candidates, history_candidates): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|candidate| candidate.mtime_unix_ms >= live_cutoff_ms);
    let has_history = !live_candidates.is_empty() && !history_candidates.is_empty();
    let live_paths: HashSet<PathBuf> = if has_history {
        live_candidates
            .iter()
            .map(|candidate| candidate.path.clone())
            .collect()
    } else {
        HashSet::new()
    };
    // With both groups present, history keeps max(1, limit / 4) admitted slots;
    // live candidates beyond the rest are deferred.
    let history_reserve = (candidate_limit / 4).max(1);
    let live_quota = candidate_limit.saturating_sub(history_reserve);
    let displaced_live_paths: Vec<PathBuf> =
        if has_history && candidate_limit > 1 && live_candidates.len() > live_quota {
            live_candidates
                .split_off(live_quota)
                .into_iter()
                .map(|candidate| candidate.path)
                .collect()
        } else {
            Vec::new()
        };
    let mut candidates = live_candidates;
    candidates.extend(history_candidates);
    if discovery_complete && !is_cancelled(cancel) {
        pending_next.retain(|path| {
            !cached_codex_file_is_complete_for_range(&cache, &cached_lineage, path, scan_range)
        });
    }

    // Admit one bounded set, inspect each admitted candidate once, and order
    // that set by lineage before reading token history. This makes cold
    // child-before-parent scans parent-first without a second parse pass.
    let deferred_candidates = candidates.split_off(candidate_limit.min(candidates.len()));
    let mut deferred_paths = deferred_candidates
        .into_iter()
        .map(|candidate| candidate.path)
        .collect::<Vec<_>>();
    deferred_paths.extend(displaced_live_paths);
    let mut work_queue = Vec::with_capacity(candidates.len());
    let mut cancelled_during_preparation = Vec::new();
    for candidate in candidates {
        if is_cancelled(cancel) {
            cancelled_during_preparation.push(candidate.path);
            continue;
        }
        let key = candidate.path.to_string_lossy().to_string();
        stats.files_seen = stats.files_seen.saturating_add(1);
        stats.codex_metadata_read_paths.push(key);
        stats.codex_read_receipt.metadata_reads =
            stats.codex_read_receipt.metadata_reads.saturating_add(1);
        work_queue.push(CodexPreparedCandidate {
            session_metadata: JsonlScanner::read_codex_session_metadata(&candidate.path)
                .unwrap_or_default(),
            path: candidate.path,
            lineage_gate: CodexLineageGate::Eligible,
            parent_owner_expected: false,
        });
    }
    let mut unprocessed = Vec::new();
    if cancelled_during_preparation.is_empty() {
        let copies = drop_codex_session_copies(
            &mut cache,
            &mut work_queue,
            &mut pending_next,
            &copy_scope,
            refresh_byte_limit,
            cancel,
            &mut stats,
        );
        if copies.report_is_wrong {
            invalidated_unsafe_lineage = true;
            cache.previous_report = None;
        }
        made_progress |= copies.made_progress;
        bytes_read_this_refresh = bytes_read_this_refresh.saturating_add(copies.settled_bytes);
        unprocessed.extend(copies.uncompared.into_iter().map(PathBuf::from));
    }
    let cancelled_before_plan = !cancelled_during_preparation.is_empty() || is_cancelled(cancel);
    if discovery_complete && !cancelled_before_plan && scanner.options.is_app_driven() {
        drop_vanished_codex_session_copies(&mut cache, &sessions_dirs, scan_range);
    }
    let lineage_planner = if cancelled_before_plan {
        unprocessed.extend(work_queue.drain(..).map(|candidate| candidate.path));
        unprocessed.extend(cancelled_during_preparation);
        cached_lineage
    } else {
        let (planner, unsafe_cached_paths) = CodexLineagePlanner::plan_candidates_by_lineage(
            &cache,
            &mut work_queue,
            &sessions_dirs,
            scan_range,
        );
        if !unsafe_cached_paths.is_empty() {
            invalidated_unsafe_lineage = true;
            cache.previous_report = None;
        }
        invalidate_codex_unsafe_lineage(&mut cache, &unsafe_cached_paths);
        for path in unsafe_cached_paths {
            if !pending_next.contains(&path) {
                pending_next.push(path);
            }
        }
        planner
    };

    defer_codex_unresolved_fork_candidates(&mut work_queue, &cache, &lineage_planner);

    // Live files may use at most three quarters of the refresh byte budget, so
    // history keeps the rest. A live file over that cap waits for a later pass.
    let live_cap = refresh_byte_limit - refresh_byte_limit / 4;
    let mut live_bytes_read = 0_i64;
    let mut incomplete_processed = Vec::new();
    let mut replay_bytes_this_pass = 0_i64;
    let mut budget_skipped = Vec::new();
    for (index, candidate) in work_queue.iter().enumerate() {
        let refresh_remaining = refresh_byte_limit.saturating_sub(bytes_read_this_refresh);
        let is_live = has_history && live_paths.contains(&candidate.path);
        let allowance = if is_live {
            per_file_limit
                .min(refresh_remaining)
                .min(live_cap.saturating_sub(live_bytes_read))
        } else {
            per_file_limit.min(refresh_remaining)
        };
        if is_cancelled(cancel) || allowance <= 0 {
            if is_live && refresh_remaining > 0 && !is_cancelled(cancel) {
                budget_skipped.push(index);
                unprocessed.push(candidate.path.clone());
                continue;
            }
            if !is_cancelled(cancel) {
                budget_skipped.extend(index..work_queue.len());
            }
            unprocessed.extend(
                work_queue[index..]
                    .iter()
                    .map(|candidate| candidate.path.clone()),
            );
            break;
        }

        let outcome = scanner.parse_codex_file_bounded(
            &candidate.path,
            scan_range,
            &mut summary,
            &mut cache,
            cancel,
            &mut stats,
            Some(allowance),
            Some(candidate),
            &lineage_planner,
        );
        bytes_read_this_refresh = bytes_read_this_refresh.saturating_add(outcome.bytes_read.max(0));
        replay_bytes_this_pass = replay_bytes_this_pass.saturating_add(outcome.replay_bytes.max(0));
        if is_live {
            live_bytes_read = live_bytes_read.saturating_add(outcome.bytes_read.max(0));
        }
        made_progress |= outcome.bytes_read > outcome.replay_bytes || outcome.baseline_established;
        stats.codex_bytes_read = stats
            .codex_bytes_read
            .saturating_add(u64::try_from(outcome.bytes_read.max(0)).unwrap_or(u64::MAX));
        let key = candidate.path.to_string_lossy().to_string();
        pending_next.retain(|pending| pending != &key);
        let observed_size = fs::metadata(&candidate.path)
            .ok()
            .map(|metadata| file_len_i64(&metadata))
            .unwrap_or(0);
        let has_unconsumed_tail = cache
            .files
            .get(&key)
            .is_some_and(|usage| codex_logical_target_has_unconsumed_tail(observed_size, usage));
        if !outcome.is_complete || has_unconsumed_tail {
            incomplete_processed.push(key);
            stats.files_deferred = stats.files_deferred.saturating_add(1);
        } else if let Some(plan) =
            codex_source_row_plan(&cache, &candidate.path, scan_range, outcome.source_rows)
        {
            apply_codex_source_row_plan(&mut cache, &key, plan, scan_range);
        }
    }
    let starved_runnable = replay_bytes_this_pass > 0 && {
        let waiting =
            codex_candidates_behind_unresolved_forks(&work_queue, &cache, &lineage_planner);
        budget_skipped.iter().any(|index| !waiting[*index])
    };
    unprocessed.extend(deferred_paths);
    stats.files_deferred = stats.files_deferred.saturating_add(
        u32::try_from(unprocessed.len().min(u32::MAX as usize)).unwrap_or(u32::MAX),
    );
    for path in unprocessed {
        let key = path.to_string_lossy().to_string();
        if !pending_next.contains(&key) {
            pending_next.push(key);
        }
    }
    pending_next.extend(incomplete_processed);
    refresh_codex_archived_markers(
        &mut cache,
        &pending_next,
        discovery_complete && !is_cancelled(cancel),
        &sessions_dirs,
        scan_range,
    );
    let mut pruned_paths_pending = Vec::new();
    if discovery_complete && !is_cancelled(cancel) {
        pruned_paths_pending = missing_codex_cache_paths(&cache, &sessions_dirs, scan_range);
        if scanner.options.is_app_driven() {
            reconcile_missing_codex_cache_files(&mut cache, &sessions_dirs, scan_range);
            for path in &pending_paths_before_pass {
                if !codex_cache_path_present(path) {
                    cache.files.remove(path);
                }
            }
        } else {
            for path in &pruned_paths_pending {
                if !pending_next.contains(path) {
                    pending_next.push(path.clone());
                }
            }
        }
    }
    pending_next.retain(|path| {
        // An incomplete discovery is a source failure, not proof that a
        // queued path was pruned. Preserve the priority cursor verbatim so
        // the next explicit refresh can validate the source and resume it.
        if !discovery_complete
            || is_cancelled(cancel)
            || (!scanner.options.is_app_driven()
                && pruned_paths_pending.iter().any(|pending| pending == path))
        {
            return true;
        }
        codex_cache_path_present(path) && scan_window.contains(Path::new(path))
    });
    if discovery_complete
        && !is_cancelled(cancel)
        && (pruned_paths_pending.is_empty() || scanner.options.is_app_driven())
    {
        pending_next.sort();
        pending_next.dedup();
    } else {
        // Preserve queue order while the source is unavailable or the
        // pass is cancelled; this is the durable priority cursor.
        let mut seen_pending = HashSet::new();
        pending_next.retain(|path| seen_pending.insert(path.clone()));
    }
    cache.codex_pending_paths = pending_next;
    cache.codex_scan_incomplete =
        !discovery_complete || is_cancelled(cancel) || !cache.codex_pending_paths.is_empty();
    let pending_disposition = CodexPendingScanDisposition::after_scan(
        &cache,
        discovery_complete,
        is_cancelled(cancel),
        !pruned_paths_pending.is_empty(),
        made_progress,
        starved_runnable,
    );
    // A resumed wider scan needs the evidence of all its days, not only of the
    // reported ones.
    let evidence_start =
        CostUsageDayRange::parse_day_key(&scan_range.since_key).unwrap_or(start_date);
    let priority_validation_pending =
        resolve_codex_priority_evidence(scanner, &mut cache, evidence_start, cancel);
    if !is_cancelled(cancel) && !priority_validation_pending {
        cache.codex_priority_metadata_key = priority_metadata_key;
    }
    let history_read = !cache.codex_scan_incomplete || pending_disposition.keeps_live_rows();
    let (withheld_forks, withheld_lineage) = codex_forks_to_withhold(&cache, history_read);
    if withheld_forks
        .symmetric_difference(&cache.codex_withheld_forks)
        .any(|path| cache.files.contains_key(path))
    {
        // The saved report counts a fork that is left out from here on, or
        // leaves out one that is counted again.
        invalidated_unsafe_lineage = true;
        cache.previous_report = None;
    }
    cache.codex_withheld_forks = withheld_forks;
    cache.codex_withheld_lineage = withheld_lineage;
    rebuild_cache_days(&mut cache);
    cache.last_scan_unix_ms = now_ms;
    if cache.codex_scan_incomplete {
        if pending_disposition.keeps_live_rows() {
            // Unresolved fork parents remain after complete discovery. The
            // measured totals are published as a lower bound (#5458): the
            // saved report is dropped, and unresolved entries stay empty so
            // inherited usage is not counted.
            cache.previous_report = None;
            // The healthy files in this range are now validated. Keep the
            // incomplete flag as the coverage marker while acknowledging
            // the range so unchanged files stay on the cache fast path.
            cache.scan_since_key = Some(scan_range.scan_since_key.clone());
            cache.scan_until_key = Some(scan_range.scan_until_key.clone());
        } else if cache.previous_report.is_none() && !invalidated_unsafe_lineage {
            cache.codex_previous_report_window_days = established_report_before_scan
                .is_some()
                .then_some(window_days);
            cache.codex_previous_report_since_key = established_report_before_scan
                .is_some()
                .then(|| CostUsageDayRange::day_key(start_date));
            cache.previous_report = established_report_before_scan;
        }
        if !is_cancelled(cancel) {
            cache.codex_scan_pause_reason = if !discovery_complete {
                Some(CodexScanPauseReason::Error(
                    "Codex session source unavailable".to_string(),
                ))
            } else {
                pending_disposition.pause_reason()
            };
        }
    } else {
        cache.scan_since_key = Some(scan_range.scan_since_key.clone());
        cache.scan_until_key = Some(scan_range.scan_until_key.clone());
        cache.codex_pending_scan_since_key = None;
        cache.codex_pending_scan_until_key = None;
        cache.codex_pending_scan_root_paths.clear();
        cache.codex_pending_scan_timezone = None;
        cache.previous_report = None;
        cache.codex_scan_pause_reason = None;
    }
    stats.codex_cache_trimmed |= save_codex_cache(&mut cache, cache_root, home.as_ref());

    // Build the current native summary from the complete decoded cache view,
    // including prior cached files that were not reread in this bounded pass.
    // A cancelled pass retains missing rows on disk for deletion
    // reconciliation, but must not publish those stale rows in its summary.
    let summary_cache = summary_view(&cache, is_cancelled(cancel));
    let mut rebuilt = CostSummary {
        period_start: Some(start_date),
        period_end: Some(today),
        ..CostSummary::default()
    };
    let (native_cost, _) = add_codex_days_map_to_summary_split(
        &mut rebuilt,
        &summary_cache.days,
        &summary_cache.codex_request_splits,
        &range,
    );
    rebuilt.total_cost_usd += native_cost;
    #[allow(clippy::cast_possible_truncation, reason = "cache file counts fit u32")]
    {
        rebuilt.sessions_count = codex_cache_sessions_in_range(&summary_cache, &range) as u32;
    }
    let cancelled_with_missing_cache_rows = is_cancelled(cancel)
        && cache
            .files
            .keys()
            .any(|path| !codex_cache_path_present(path));
    let preserving_previous_report = cache.codex_scan_incomplete
        && cache.previous_report.is_some()
        && !cancelled_with_missing_cache_rows;
    // Rows of vanished files stay cached until an app-driven refresh, so a
    // moved copy could count twice: such a pass must not advance.
    let may_advance = discovery_complete
        && !is_cancelled(cancel)
        && (scanner.options.is_app_driven() || pruned_paths_pending.is_empty());
    let published_current_window = cache.codex_scan_incomplete
        && !is_cancelled(cancel)
        && codex_current_window_report(&cache, &range, Some(&sessions_dirs)).is_some();
    // Upstream #5732: a bounded pass whose measured subtotal has passed the
    // retained report saves the subtotal as the new retained report. It is a
    // lower bound (`partial`), saved only for the window it was built for, and
    // taken before any replacement below.
    let advances_retained_report = preserving_previous_report
        && may_advance
        && cache
            .previous_report
            .as_ref()
            .is_some_and(|report| codex_subtotal_advances(&rebuilt, report));
    if advances_retained_report
        && !published_current_window
        && cache.codex_previous_report_window_days == Some(window_days)
    {
        drop(summary_cache);
        cache.codex_previous_report_since_key = Some(CostUsageDayRange::day_key(start_date));
        cache.previous_report = Some(crate::core::CachedCostReport {
            total_cost_usd: rebuilt.total_cost_usd,
            input_tokens: i64::try_from(rebuilt.input_tokens).unwrap_or(i64::MAX),
            cached_tokens: i64::try_from(rebuilt.cached_tokens).unwrap_or(i64::MAX),
            output_tokens: i64::try_from(rebuilt.output_tokens).unwrap_or(i64::MAX),
            reasoning_tokens: rebuilt
                .reasoning_tokens
                .map(|value| i64::try_from(value).unwrap_or(i64::MAX)),
            sessions_count: i32::try_from(rebuilt.sessions_count).unwrap_or(i32::MAX),
            updated_at: Some(chrono::Utc::now().to_rfc3339()),
            partial: true,
        });
        stats.codex_cache_trimmed |= save_codex_cache(&mut cache, cache_root, home.as_ref());
    }
    summary = if published_current_window {
        rebuilt
    } else if let Some(retained) = retained_summary_for_window(&cache, start_date, today)
        .filter(|_| preserving_previous_report && !advances_retained_report)
    {
        retained
    } else {
        rebuilt
    };

    // OMP / pi-compatible agent sessions (upstream #2269). Dedup by entry id.
    // Skip when tests inject sessions roots — avoid scanning the real home tree.
    // A16 --provider-native-only: skip pi/OMP mirrors when disabled.
    append_pi_compatible_costs(scanner, &mut summary, cancel);
    let opencode_complete = append_opencode_history(scanner, &mut summary, start_date, today);

    // v0.56.1 #3279: only publish authoritative coverage after all
    // cancellable scan work, including Pi/OMP, has completed. Persistence
    // pruning may retain `previous_report`, but that must not make a
    // completed in-memory scan stale or make a cancelled partial scan look
    // complete.
    summary.history_coverage_established = !is_cancelled(cancel)
        && opencode_complete
        && (!cache.codex_scan_incomplete || published_current_window);
    // Upstream 0.50.1 #2932: a completed scan with zero results is a
    // *known* zero. An incomplete scan may publish only a non-empty validated
    // current window; it must not infer zero from historical metadata alone.
    summary.known_zero = summary.history_coverage_established
        && summary.sessions_count == 0
        && (!cache.codex_scan_incomplete || published_current_window);

    (summary, stats, cache)
}

/// Opt-in OpenCode history (upstream #4786). It belongs only to the ambient
/// ledger: injected sessions roots and an explicit `CODEX_HOME` stay excluded.
/// Returns false when the OpenCode database could not be read.
fn append_opencode_history(
    scanner: &CostScanner,
    summary: &mut CostSummary,
    start: NaiveDate,
    end: NaiveDate,
) -> bool {
    if !scanner.options.include_opencode_history
        || scanner.sessions_dirs_override.is_some()
        || !codex_history::codex_home_is_ambient(std::env::var("CODEX_HOME").ok().as_deref())
    {
        return true;
    }
    codex_history::append_to_codex_summary(summary, cost_bucket_zone(), start, end)
}

fn append_pi_compatible_costs(
    scanner: &CostScanner,
    summary: &mut CostSummary,
    cancel: Option<&AtomicBool>,
) {
    if !scanner.options.include_pi_sessions || scanner.sessions_dirs_override.is_some() {
        return;
    }

    let now = Utc::now();
    let cutoff = scanner.transcript_window(now, now.date_naive()).cutoff;
    let mut seen_pi = HashSet::new();
    crate::pi_session_cost::scan_pi_compatible_into(
        summary,
        crate::pi_session_cost::PiMappedProvider::Codex,
        cutoff,
        cancel,
        &mut seen_pi,
    );
}

/// The cache view the native summary is built from. A normal pass reads the
/// cache in place; a cancelled pass copies it, drops rows whose files are gone,
/// and rebuilds the day totals from the rows that remain.
fn summary_view(cache: &CostUsageCache, cancelled: bool) -> Cow<'_, CostUsageCache> {
    if !cancelled {
        return Cow::Borrowed(cache);
    }
    let mut owned = cache.clone();
    owned.files.retain(|path, _| codex_cache_path_present(path));
    rebuild_cache_days(&mut owned);
    Cow::Owned(owned)
}

#[cfg(test)]
mod save_codex_cache_tests {
    use super::*;
    use crate::core::CostUsageCacheBudget;
    use crate::core::test_fixtures::test_file_usage;

    #[test]
    fn a_save_reports_files_dropped_by_the_budget() {
        for (files, trimmed) in [
            (1, false),
            (CostUsageCacheBudget::MAX_FILE_ENTRIES + 1, true),
        ] {
            let root = tempfile::tempdir().unwrap();
            let mut cache = CostUsageCache {
                scan_since_key: Some("2026-06-01".to_string()),
                scan_until_key: Some("2026-06-30".to_string()),
                files: (0..files)
                    .map(|id| {
                        (
                            format!("/logs/{id}.jsonl"),
                            test_file_usage(1, HashMap::new()),
                        )
                    })
                    .collect(),
                ..CostUsageCache::default()
            };
            assert_eq!(
                save_codex_cache(&mut cache, Some(root.path()), None),
                trimmed,
                "{files} files"
            );
        }
    }
}

#[cfg(test)]
mod summary_view_tests {
    use super::*;

    #[test]
    fn summary_view_borrows_when_not_cancelled() {
        let cache = CostUsageCache::default();
        assert!(matches!(summary_view(&cache, false), Cow::Borrowed(_)));
        assert!(matches!(summary_view(&cache, true), Cow::Owned(_)));
    }
}

#[cfg(test)]
mod narrow_source_row_tests {
    use super::*;
    use crate::core::{CostUsageDayRange, read_source_rows};
    use chrono::{Duration, TimeZone, Utc};

    /// One token_count line whose event falls at local noon on `day`.
    fn event_line(day: NaiveDate, input_tokens: i64) -> String {
        let at = Local
            .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
            .unwrap()
            .with_timezone(&Utc)
            .format("%Y-%m-%dT%H:%M:%S%.3fZ");
        format!(
            r#"{{"timestamp":"{at}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{input_tokens},"cached_input_tokens":0,"output_tokens":5}}}}}}}}
"#
        )
    }

    fn fork_meta_line(parent_id: &str) -> String {
        let at = Utc::now().to_rfc3339();
        format!(
            "{{\"type\":\"session_meta\",\"timestamp\":\"{at}\",\"payload\":{{\"session_id\":\"child-session\",\"forked_from_id\":\"{parent_id}\"}}}}\n"
        )
    }

    /// Parses `before`, replaces the file with `after`, then plans its source rows.
    /// `mtime_shift` moves the new modified time relative to the parsed one.
    /// Returns the planned rows and a fresh read.
    fn plan_after_rewrite(
        before: &str,
        after: &str,
        mtime_shift: std::time::Duration,
    ) -> (Vec<CodexSourceUsageRow>, Vec<CodexSourceUsageRow>) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        std::fs::write(&path, before).unwrap();
        let parsed_mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        let today = Local::now().date_naive();
        let range = CostUsageDayRange::new(today - Duration::days(2), today);
        let mut cache = CostUsageCache::default();
        let mut stats = CostScanStats::default();
        let outcome = parse_outcome(
            &CostScanner::new(30),
            &path,
            &range,
            &mut cache,
            None,
            &mut stats,
        );
        assert!(
            outcome.source_rows.is_some(),
            "the narrow parse must offer rows"
        );

        std::fs::write(&path, after).unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(parsed_mtime + mtime_shift)
            .unwrap();
        let plan = codex_source_row_plan(&cache, &path, &range, outcome.source_rows)
            .expect("plan for a complete root file");
        (plan.source_rows, read_source_rows(&path, &range).unwrap())
    }

    fn parse_outcome(
        scanner: &CostScanner,
        path: &Path,
        range: &CostUsageDayRange,
        cache: &mut CostUsageCache,
        max_bytes_to_read: Option<i64>,
        stats: &mut CostScanStats,
    ) -> CodexFileScanOutcome {
        let mut summary = CostSummary::default();
        let planner = CodexLineagePlanner::new(cache);
        scanner.parse_codex_file_bounded(
            path,
            range,
            &mut summary,
            cache,
            None,
            stats,
            max_bytes_to_read,
            None,
            &planner,
        )
    }

    #[test]
    fn source_rows_reread_when_the_file_grew_after_the_narrow_parse() {
        let today = Local::now().date_naive();
        let before = event_line(today, 10);
        let after = format!("{before}{}", event_line(today, 25));
        // The modified time is put back, so only the length shows the change.
        let (planned, fresh) = plan_after_rewrite(&before, &after, std::time::Duration::ZERO);
        assert_eq!(fresh.len(), 2);
        assert_eq!(planned, fresh);
    }

    #[test]
    fn source_rows_reread_when_the_file_was_rewritten_at_the_same_length() {
        let today = Local::now().date_naive();
        let (planned, fresh) = plan_after_rewrite(
            &event_line(today, 10),
            &event_line(today, 90),
            std::time::Duration::from_secs(5),
        );
        assert_eq!(fresh.len(), 1);
        assert_eq!(planned, fresh);
    }

    #[test]
    fn margin_event_outside_the_narrow_range_falls_back_to_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let today = Local::now().date_naive();
        std::fs::write(
            &path,
            format!(
                "{}{}",
                event_line(today - Duration::days(7), 10),
                event_line(today, 25)
            ),
        )
        .unwrap();
        let scanner = CostScanner::new(30);
        let range = CostUsageDayRange::new(today - Duration::days(6), today);
        let mut cache = CostUsageCache::default();
        let mut stats = CostScanStats::default();
        let outcome = parse_outcome(&scanner, &path, &range, &mut cache, None, &mut stats);
        assert!(outcome.is_complete);
        assert!(outcome.source_rows.is_none());
    }

    #[test]
    fn resumed_file_falls_back_to_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let today = Local::now().date_naive();
        let first = event_line(today, 10);
        std::fs::write(&path, format!("{first}{}", event_line(today, 25))).unwrap();
        let scanner = CostScanner::new(30);
        let range = CostUsageDayRange::new(today - Duration::days(2), today);
        let mut cache = CostUsageCache::default();
        let mut stats = CostScanStats::default();
        let partial = parse_outcome(
            &scanner,
            &path,
            &range,
            &mut cache,
            Some(i64::try_from(first.len()).unwrap()),
            &mut stats,
        );
        assert!(!partial.is_complete);

        let mut resume_stats = CostScanStats::default();
        let outcome = parse_outcome(&scanner, &path, &range, &mut cache, None, &mut resume_stats);
        assert_eq!(resume_stats.files_resumed, 1);
        assert!(outcome.source_rows.is_none());
    }

    #[test]
    fn archived_zst_rollout_falls_back_to_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let plain = dir.path().join("rollout.jsonl");
        let today = Local::now().date_naive();
        let body = format!("{}{}", event_line(today, 10), event_line(today, 25));
        let zst = ruzstd::encoding::compress_to_vec(
            body.as_bytes(),
            ruzstd::encoding::CompressionLevel::Fastest,
        );
        std::fs::write(dir.path().join("rollout.jsonl.zst"), zst).unwrap();
        let scanner = CostScanner::new(30);
        let range = CostUsageDayRange::new(today - Duration::days(2), today);
        let mut cache = CostUsageCache::default();
        let mut stats = CostScanStats::default();
        let outcome = parse_outcome(&scanner, &plain, &range, &mut cache, None, &mut stats);
        assert!(outcome.is_complete);
        assert!(outcome.bytes_read > 0, "the archive must decode");
        assert!(outcome.source_rows.is_none());
    }

    #[test]
    fn resolved_fork_falls_back_to_a_reread() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("parent.jsonl");
        let child = dir.path().join("child.jsonl");
        let today = Local::now().date_naive();
        let yesterday = today - Duration::days(1);
        std::fs::write(
            &parent,
            format!(
                "{}{}",
                r#"{"type":"session_meta","payload":{"session_id":"parent-session"}}
"#,
                event_line(yesterday, 10)
            ),
        )
        .unwrap();
        std::fs::write(
            &child,
            format!(
                "{}{}",
                fork_meta_line("parent-session"),
                event_line(today + Duration::days(1), 25)
            ),
        )
        .unwrap();
        let scanner = CostScanner::new(30);
        let range = CostUsageDayRange::new(today - Duration::days(2), today + Duration::days(1));
        let mut cache = CostUsageCache::default();
        let mut stats = CostScanStats::default();
        // The first look at the child, before its parent is known, records the fork.
        let waiting = parse_outcome(&scanner, &child, &range, &mut cache, None, &mut stats);
        assert!(!waiting.is_complete);
        let parsed = parse_outcome(&scanner, &parent, &range, &mut cache, None, &mut stats);
        assert!(parsed.source_rows.is_some());

        let outcome = parse_outcome(&scanner, &child, &range, &mut cache, None, &mut stats);
        assert!(outcome.is_complete, "the parent must resolve");
        assert!(outcome.source_rows.is_none());
    }

    #[test]
    fn auto_review_rows_reread_when_the_creator_flag_is_stale() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let today = NaiveDate::from_ymd_opt(2026, 12, 1).unwrap();
        let meta = |creator: &str| {
            format!(
                r#"{{"type":"session_meta","payload":{{"session_id":"s1","creator_account_id":"{creator}"}}}}
"#
            )
        };
        let review = event_line(today, 10).replace("gpt-5", "codex-auto-review");
        let scanner = CostScanner::new(30);
        let range = CostUsageDayRange::new(today - Duration::days(2), today);
        let scan_with_flag_from = |prepared: &str| {
            std::fs::write(&path, prepared).unwrap();
            let candidate = CodexPreparedCandidate {
                path: path.clone(),
                session_metadata: JsonlScanner::read_codex_session_metadata(&path).unwrap(),
                lineage_gate: CodexLineageGate::Eligible,
                parent_owner_expected: false,
            };
            // The file is replaced after its metadata was read, before the parse.
            std::fs::write(&path, format!("{}{review}", meta(""))).unwrap();
            let mut cache = CostUsageCache::default();
            let planner = CodexLineagePlanner::new(&cache);
            scanner.parse_codex_file_bounded(
                &path,
                &range,
                &mut CostSummary::default(),
                &mut cache,
                None,
                &mut CostScanStats::default(),
                None,
                Some(&candidate),
                &planner,
            )
        };

        let stale = scan_with_flag_from(&meta("account-1"));
        assert!(stale.is_complete);
        assert!(stale.source_rows.is_none());

        let current = scan_with_flag_from(&meta(""));
        let (_, rows) = current.source_rows.expect("a current flag offers rows");
        assert_eq!(rows, read_source_rows(&path, &range).unwrap());
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn unresolved_fork_offers_no_source_rows() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("rollout.jsonl");
        let today = Local::now().date_naive();
        let body = format!(
            "{}{}{}",
            fork_meta_line("parent-session"),
            event_line(today, 10),
            event_line(today, 25)
        );
        std::fs::write(&path, body).unwrap();
        let scanner = CostScanner::new(30);
        let range = CostUsageDayRange::new(today - Duration::days(2), today);
        let mut cache = CostUsageCache::default();
        let mut stats = CostScanStats::default();
        let outcome = parse_outcome(&scanner, &path, &range, &mut cache, None, &mut stats);
        let key = path.to_string_lossy().to_string();
        assert!(cache.files[&key].codex_forked_from_id.is_some());
        assert!(!outcome.is_complete);
        assert!(outcome.source_rows.is_none());
    }
}
