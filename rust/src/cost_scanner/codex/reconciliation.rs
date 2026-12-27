use super::*;
use crate::core::{CodexRolloutPresence, codex_rollout_presence};

pub(super) fn paused_codex_summary(
    cache: &CostUsageCache,
    start_date: NaiveDate,
    today: NaiveDate,
    range: &CostUsageDayRange,
) -> CostSummary {
    // Nothing is read while paused, so logs written since are unseen.
    if let Some(report) = codex_current_window_report(cache, range, None) {
        let mut summary = summary_from_cached_report(&report, start_date, today);
        summary.history_coverage_established = true;
        return summary;
    }

    // Without a retained report, rebuild one for the requested days only; the
    // cache can hold days outside this window (#755: Today showed 30d totals).
    retained_summary_for_window(cache, start_date, today).unwrap_or_else(|| {
        let report = JsonlScanner::cached_cost_report_for_range(cache, range);
        summary_from_cached_report(&report, start_date, today)
    })
}

/// Totals from the retained report, unless it is known to cover days before the requested
/// window: a 30-day total must not stand in for a 7-day one, nor yesterday's 7 days
/// for today's. A report that starts later is still a lower bound. Older caches
/// know only the report's length.
pub(super) fn retained_summary_for_window(
    cache: &CostUsageCache,
    start_date: NaiveDate,
    today: NaiveDate,
) -> Option<CostSummary> {
    let fits = match cache.codex_previous_report_since_key.as_deref() {
        Some(since) => since >= CostUsageDayRange::day_key(start_date).as_str(),
        None => cache
            .codex_previous_report_window_days
            .is_none_or(|days| days <= (today - start_date).num_days()),
    };
    let report = cache.previous_report.as_ref().filter(|_| fits)?;
    Some(CostSummary {
        saved_report_updated_at: report.updated_at.clone(),
        ..summary_from_cached_report(report, start_date, today)
    })
}

/// Whether incomplete Codex work is confined to history older than the
/// requested reporting window. This is deliberately conservative: an unknown
/// queue context, source error, malformed path, or unconsumed file tail keeps
/// the current window incomplete until a later scan proves it. After a pass that
/// just looked for the window's files, `listed_dirs` holds its sessions
/// directories; then a pending file older than the window needs no other proof.
pub(super) fn codex_current_window_is_established(
    cache: &CostUsageCache,
    range: &CostUsageDayRange,
    listed_dirs: Option<&[PathBuf]>,
) -> bool {
    if !cache.codex_scan_incomplete {
        return true;
    }
    if cache.codex_pending_paths.is_empty()
        || matches!(
            cache.codex_scan_pause_reason,
            Some(CodexScanPauseReason::Error(_))
        )
    {
        return false;
    }

    let Some(pending_since) = cache.codex_pending_scan_since_key.as_deref() else {
        return false;
    };
    let Some(pending_until) = cache.codex_pending_scan_until_key.as_deref() else {
        return false;
    };
    if pending_since > range.scan_since_key.as_str()
        || pending_until < range.scan_until_key.as_str()
        || cache.codex_pending_scan_root_paths.is_empty()
        || cache.codex_pending_scan_timezone.is_none()
    {
        return false;
    }

    let window = listed_dirs.map(|dirs| super::CodexScanWindow::new(dirs, range));
    cache.codex_pending_paths.iter().all(|path| {
        window
            .as_ref()
            .is_some_and(|window| codex_pending_path_is_older_than_window(cache, path, window))
            || !codex_pending_path_affects_current_window(cache, path, range)
    })
}

/// Current-window publication requires positive decoded evidence. A missing
/// day is a validated zero only when a pass listed the window's files and every
/// pending file is older than the window.
pub(super) fn codex_current_window_has_evidence(
    cache: &CostUsageCache,
    range: &CostUsageDayRange,
    listed_dirs: Option<&[PathBuf]>,
) -> bool {
    let has_usage = cache
        .days
        .keys()
        .any(|day| CostUsageDayRange::is_in_range(day, &range.since_key, &range.until_key));
    has_usage
        || listed_dirs.is_some_and(|dirs| {
            let window = super::CodexScanWindow::new(dirs, range);
            !cache.codex_pending_paths.is_empty()
                && cache
                    .codex_pending_paths
                    .iter()
                    .all(|path| codex_pending_path_is_older_than_window(cache, path, &window))
        })
}

pub(super) fn codex_current_window_report(
    cache: &CostUsageCache,
    range: &CostUsageDayRange,
    listed_dirs: Option<&[PathBuf]>,
) -> Option<CachedCostReport> {
    (codex_current_window_is_established(cache, range, listed_dirs)
        && codex_current_window_has_evidence(cache, range, listed_dirs))
    .then(|| JsonlScanner::cached_cost_report_for_range(cache, range))
}

/// Whether a pending file, read or not, cannot hold usage of the window: it is
/// filed under an older day, was last written before the window, and no row read
/// from it so far belongs to the window.
fn codex_pending_path_is_older_than_window(
    cache: &CostUsageCache,
    path_key: &str,
    window: &super::CodexScanWindow<'_>,
) -> bool {
    let first_day = window.range.scan_since_key.as_str();
    let path = Path::new(path_key);
    let last_written = fs::metadata(path).and_then(|metadata| metadata.modified());
    !window.contains(path)
        && last_written.is_ok_and(|at| {
            let day = crate::cost_reporting_period::cost_bucket_zone().date(at.into());
            CostUsageDayRange::day_key(day).as_str() < first_day
        })
        && cache
            .files
            .get(path_key)
            .is_none_or(|usage| usage.days.keys().all(|day| day.as_str() < first_day))
}

fn codex_pending_path_affects_current_window(
    cache: &CostUsageCache,
    path_key: &str,
    range: &CostUsageDayRange,
) -> bool {
    let Some(usage) = cache.files.get(path_key) else {
        return true;
    };
    if usage.codex_unresolved_fork_parent || usage.days.is_empty() {
        return true;
    }
    if usage.days.keys().any(|day| {
        CostUsageDayRange::parse_day_key(day).is_none()
            || day >= &range.scan_since_key
            || CostUsageDayRange::is_in_range(day, &range.since_key, &range.until_key)
    }) {
        return true;
    }

    let Ok(metadata) = fs::metadata(path_key) else {
        return true;
    };
    let observed_size = file_len_i64(&metadata);
    if codex_logical_target_has_unconsumed_tail(observed_size, usage) {
        return true;
    }
    let identity_matches = super::codex_file_identity_matches(
        usage.codex_file_identity.as_deref(),
        JsonlScanner::codex_file_identity(Path::new(path_key), &metadata).as_deref(),
    );
    !identity_matches
        || usage.mtime_unix_ms != system_time_to_unix_ms(metadata.modified().ok())
        || usage.size != observed_size
}

/// Return cached Codex files that are provably gone from the portion of the
/// sessions tree covered by this scan. Entries outside the current roots or
/// date directories are intentionally retained for a later scan.
pub(super) fn missing_codex_cache_paths(
    cache: &CostUsageCache,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) -> Vec<String> {
    // Each sessions root and its archive sibling hold dated partitions.
    let dated_roots = codex_dated_roots(sessions_dirs);
    let scanned_date_dirs: Vec<PathBuf> = dated_roots
        .iter()
        .flat_map(|dated_root| {
            codex_scan_dates(range).into_iter().map(|date| {
                dated_root
                    .join(date.format("%Y").to_string())
                    .join(date.format("%m").to_string())
                    .join(date.format("%d").to_string())
            })
        })
        .collect();

    cache
        .files
        .keys()
        .filter(|path_key| {
            let path = Path::new(path_key.as_str());
            let in_scanned_root = dated_roots.iter().any(|root| path.starts_with(root));
            let in_scanned_date = scanned_date_dirs
                .iter()
                .any(|date_dir| path.starts_with(date_dir));
            let in_scanned_flat_dir = is_flat_codex_path_in_scan_window(path, sessions_dirs, range);
            let in_scanned_legacy =
                is_nested_legacy_codex_path_in_scan_window(path, sessions_dirs, range);
            ((in_scanned_root && in_scanned_date) || in_scanned_flat_dir || in_scanned_legacy)
                && !codex_cache_path_present(path_key)
        })
        .cloned()
        .collect()
}

/// Remove cached Codex files that are provably gone after an explicit refresh.
pub(super) fn reconcile_missing_codex_cache_files(
    cache: &mut CostUsageCache,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) {
    for path in missing_codex_cache_paths(cache, sessions_dirs, range) {
        cache.files.remove(&path);
    }
    cache
        .codex_pending_paths
        .retain(|path| codex_cache_path_present(path));
    cache
        .codex_source_rows
        .retain(|path, _| codex_cache_path_present(path));
}

/// Keep the archived marker in step with disk. A cached rollout whose plain
/// file is gone but whose `.jsonl.zst` twin exists is archived. A restored
/// plain file clears the marker. Nothing is reparsed or decompressed.
/// Every entry is stat'ed, even one discovery listed: a file can be archived
/// between discovery and parse. A positively present plain file inside this
/// scan's window clears the marker; outside it, a restored file keeps the
/// marker until a scan that reaches it reparses it. A missing plain file whose
/// twin exists sets the marker, a missing plain file whose twin is confirmed
/// absent clears it (the entry is then a missing file, as on main), and any
/// other I/O error leaves it unchanged.
pub(super) fn refresh_codex_archived_markers(
    cache: &mut CostUsageCache,
    pending: &[String],
    may_clear: bool,
    sessions_dirs: &[PathBuf],
    range: &CostUsageDayRange,
) {
    // A queued restored archive keeps its marker until it is parsed. Clearing
    // needs a complete, uncancelled discovery; setting does not, so an entry kept
    // through an incomplete scan still gets its marker.
    let pending: HashSet<&str> = pending.iter().map(String::as_str).collect();
    let scan_window = super::CodexScanWindow::new(sessions_dirs, range);
    for (path, usage) in &mut cache.files {
        let may_clear_path = may_clear && !pending.contains(path.as_str());
        match codex_rollout_presence(Path::new(path)) {
            CodexRolloutPresence::Plain => {
                if may_clear_path
                    && usage.codex_archived.is_some()
                    && scan_window.contains(Path::new(path))
                {
                    usage.codex_archived = None;
                }
            }
            CodexRolloutPresence::Archived => usage.codex_archived = Some(true),
            CodexRolloutPresence::Absent if may_clear_path => usage.codex_archived = None,
            CodexRolloutPresence::Absent | CodexRolloutPresence::Unknown => {}
        }
    }
}

/// Whether a cached entry's file still exists: the plain rollout, or the
/// archived twin that keeps its usage. A path whose state cannot be told (an
/// I/O error other than NotFound) counts as present, so its rows are kept.
/// The plain file is looked at once, so a file archived between two looks is
/// never taken for a missing one.
pub(super) fn codex_cache_path_present(path: &str) -> bool {
    codex_rollout_presence(Path::new(path)) != CodexRolloutPresence::Absent
}

/// Whether the cache contains a path that depends on this source partition.
/// Missing optional roots are normal; only a root/date partition that has
/// previously contributed a cached or queued path can make discovery
/// incomplete.
pub(super) fn cache_has_codex_path_under(cache: &CostUsageCache, parent: &Path) -> bool {
    cache
        .files
        .keys()
        .chain(cache.codex_pending_paths.iter())
        .any(|path| Path::new(path).starts_with(parent))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(day: &str, input: i64) -> CostUsageFileUsage {
        CostUsageFileUsage {
            mtime_unix_ms: 0,
            size: 100,
            codex_file_identity: None,
            days: HashMap::from([(
                day.to_string(),
                HashMap::from([("gpt-5.6-sol".to_string(), vec![input, 0, 10])]),
            )]),
            parsed_bytes: Some(100),
            codex_scan_target_size: None,
            last_model: Some("gpt-5.6-sol".to_string()),
            last_totals: None,
            codex_token_timestamps_monotonic: Some(true),
            codex_last_token_timestamp: None,
            codex_session_id: None,
            codex_forked_from_id: None,
            codex_fork_accounting_state: None,
            codex_lineage: CodexSessionLineage::Root,
            codex_fork_timestamp: None,
            codex_unresolved_fork_parent: false,
            codex_fork_rejected_baseline: None,
            codex_request_ledger: None,
            codex_archived: None,
            codex_request_split: Default::default(),
            codex_unresolved_decode: None,
            codex_parsed_since_key: None,
            codex_parsed_until_key: None,
            codex_last_row_day: None,
        }
    }

    fn historical_pending_cache(old_path: &str, current_path: &str) -> CostUsageCache {
        CostUsageCache {
            last_scan_unix_ms: 1,
            files: HashMap::from([
                (old_path.to_string(), usage("2026-09-01", 900)),
                (current_path.to_string(), usage("2026-09-19", 100)),
            ]),
            days: HashMap::from([
                (
                    "2026-09-01".to_string(),
                    HashMap::from([("gpt-5.6-sol".to_string(), vec![900, 0, 10])]),
                ),
                (
                    "2026-09-19".to_string(),
                    HashMap::from([("gpt-5.6-sol".to_string(), vec![100, 0, 10])]),
                ),
            ]),
            codex_pending_paths: vec![old_path.to_string()],
            codex_scan_incomplete: true,
            codex_pending_scan_since_key: Some("2026-09-01".to_string()),
            codex_pending_scan_until_key: Some("2026-09-20".to_string()),
            codex_pending_scan_root_paths: vec!["C:\\sessions".to_string()],
            codex_pending_scan_timezone: Some("UTC".to_string()),
            ..CostUsageCache::default()
        }
    }

    fn active_range() -> CostUsageDayRange {
        CostUsageDayRange {
            since_key: "2026-09-19".to_string(),
            until_key: "2026-09-19".to_string(),
            scan_since_key: "2026-09-18".to_string(),
            scan_until_key: "2026-09-20".to_string(),
        }
    }

    #[test]
    fn historical_pending_work_keeps_current_window_publishable() {
        let root = tempfile::tempdir().unwrap();
        let old_path = root.path().join("old.jsonl");
        let current_path = root.path().join("current.jsonl");
        std::fs::write(&old_path, vec![0_u8; 100]).unwrap();
        std::fs::write(&current_path, vec![0_u8; 100]).unwrap();
        let old_key = old_path.to_string_lossy().into_owned();
        let current_key = current_path.to_string_lossy().into_owned();
        let mut cache = historical_pending_cache(&old_key, &current_key);
        let metadata = std::fs::metadata(&old_path).unwrap();
        let old_usage = cache.files.get_mut(&old_key).unwrap();
        old_usage.mtime_unix_ms = system_time_to_unix_ms(metadata.modified().ok());
        old_usage.size = i64::try_from(metadata.len()).unwrap();
        old_usage.codex_file_identity = JsonlScanner::codex_file_identity(&old_path, &metadata);
        let range = active_range();

        assert!(codex_current_window_is_established(
            &cache,
            &range,
            Some(&[])
        ));
        assert!(codex_current_window_has_evidence(&cache, &range, Some(&[])));
        let report = codex_current_window_report(&cache, &range, Some(&[])).unwrap();
        assert_eq!(report.input_tokens, 100);
        assert_eq!(report.sessions_count, 1);
    }

    #[test]
    fn historical_pending_entry_without_or_mismatched_identity_blocks_publication() {
        let root = tempfile::tempdir().unwrap();
        let old_path = root.path().join("old.jsonl");
        let current_path = root.path().join("current.jsonl");
        std::fs::write(&old_path, vec![0_u8; 100]).unwrap();
        std::fs::write(&current_path, vec![0_u8; 100]).unwrap();
        let old_key = old_path.to_string_lossy().into_owned();
        let current_key = current_path.to_string_lossy().into_owned();
        let metadata = std::fs::metadata(&old_path).unwrap();
        let range = active_range();

        for cached_identity in [None, Some("different-file".to_string())] {
            let mut cache = historical_pending_cache(&old_key, &current_key);
            let old_usage = cache.files.get_mut(&old_key).unwrap();
            old_usage.mtime_unix_ms = system_time_to_unix_ms(metadata.modified().ok());
            old_usage.size = i64::try_from(metadata.len()).unwrap();
            old_usage.codex_file_identity = cached_identity;

            assert!(codex_pending_path_affects_current_window(
                &cache, &old_key, &range
            ));
            assert!(!codex_current_window_is_established(
                &cache,
                &range,
                Some(&[])
            ));
        }
    }

    #[test]
    fn metadata_failure_blocks_historical_pending_publication() {
        let old_path = r"C:\sessions\missing-old.jsonl";
        let current_path = r"C:\sessions\current.jsonl";
        let cache = historical_pending_cache(old_path, current_path);
        let range = active_range();

        assert!(!codex_current_window_is_established(
            &cache,
            &range,
            Some(&[])
        ));
        assert!(codex_current_window_report(&cache, &range, Some(&[])).is_none());
    }

    #[test]
    fn current_pending_work_and_source_errors_block_publication() {
        let old_path = r"C:\sessions\old.jsonl";
        let current_path = r"C:\sessions\current.jsonl";
        let range = active_range();

        let mut current_pending = historical_pending_cache(old_path, current_path);
        current_pending.codex_pending_paths = vec![current_path.to_string()];
        assert!(!codex_current_window_is_established(
            &current_pending,
            &range,
            Some(&[])
        ));

        let mut source_error = historical_pending_cache(old_path, current_path);
        source_error.codex_scan_pause_reason = Some(CodexScanPauseReason::Error(
            "source unavailable".to_string(),
        ));
        assert!(!codex_current_window_is_established(
            &source_error,
            &range,
            Some(&[])
        ));
        assert!(codex_current_window_report(&source_error, &range, Some(&[])).is_none());
    }

    #[test]
    fn archived_marker_clears_when_plain_file_and_twin_are_gone() {
        let root = tempfile::tempdir().unwrap();
        let path = root
            .path()
            .join("rollout-2026-01-01T10-00-00-gone.jsonl")
            .to_string_lossy()
            .to_string();
        let archived = || CostUsageFileUsage {
            codex_archived: Some(true),
            codex_request_split: Default::default(),
            codex_unresolved_decode: None,
            codex_parsed_since_key: None,
            codex_parsed_until_key: None,
            ..usage("2026-01-01", 10)
        };
        let mut cache = CostUsageCache {
            files: HashMap::from([(path.clone(), archived())]),
            ..CostUsageCache::default()
        };
        let day = NaiveDate::from_ymd_opt(2026, 1, 1).unwrap();
        let range = CostUsageDayRange::new(day, day);

        // An incomplete or cancelled discovery, or a queued path, keeps the marker.
        refresh_codex_archived_markers(&mut cache, &[], false, &[], &range);
        assert_eq!(cache.files[&path].codex_archived, Some(true));
        refresh_codex_archived_markers(&mut cache, std::slice::from_ref(&path), true, &[], &range);
        assert_eq!(cache.files[&path].codex_archived, Some(true));

        refresh_codex_archived_markers(&mut cache, &[], true, &[], &range);
        assert_eq!(cache.files[&path].codex_archived, None);

        // With the twin back, the marker is set again.
        std::fs::write(format!("{path}.zst"), b"synthetic").unwrap();
        refresh_codex_archived_markers(&mut cache, &[], true, &[], &range);
        assert_eq!(cache.files[&path].codex_archived, Some(true));
    }

    #[test]
    fn one_look_at_the_plain_file_decides_presence() {
        use crate::core::{CodexRolloutPresence, classify_codex_rollout};
        use std::io::{Error, ErrorKind};

        fn missing<T>() -> std::io::Result<T> {
            Err(Error::from(ErrorKind::NotFound))
        }
        fn denied<T>() -> std::io::Result<T> {
            Err(Error::from(ErrorKind::PermissionDenied))
        }
        let twin_unread = || -> std::io::Result<bool> { panic!("plain file decides") };
        // A present or unreadable plain file decides without the twin.
        assert_eq!(
            classify_codex_rollout(Ok(()), twin_unread),
            CodexRolloutPresence::Plain
        );
        assert_eq!(
            classify_codex_rollout(denied(), twin_unread),
            CodexRolloutPresence::Unknown
        );
        // A missing plain file defers to the twin; only NotFound confirms absence.
        assert_eq!(
            classify_codex_rollout(missing(), || Ok(true)),
            CodexRolloutPresence::Archived
        );
        assert_eq!(
            classify_codex_rollout(missing(), || Ok(false)),
            CodexRolloutPresence::Absent
        );
        assert_eq!(
            classify_codex_rollout(missing(), missing),
            CodexRolloutPresence::Absent
        );
        assert_eq!(
            classify_codex_rollout(missing(), denied),
            CodexRolloutPresence::Unknown
        );
        assert_eq!(
            classify_codex_rollout(missing(), || Err(Error::other("device error"))),
            CodexRolloutPresence::Unknown
        );
    }

    #[test]
    fn a_cached_path_is_gone_only_when_plain_file_and_twin_are_gone() {
        let root = tempfile::tempdir().unwrap();
        let plain = root.path().join("rollout-2026-01-01T10-00-00-x.jsonl");
        let key = plain.to_string_lossy().to_string();
        std::fs::write(&plain, b"{}\n").unwrap();
        assert!(codex_cache_path_present(&key));
        std::fs::write(format!("{key}.zst"), b"synthetic").unwrap();
        std::fs::rename(&plain, root.path().join("moved.jsonl")).unwrap();
        assert!(codex_cache_path_present(&key));
        std::fs::rename(format!("{key}.zst"), root.path().join("moved.zst")).unwrap();
        assert!(!codex_cache_path_present(&key));
    }

    #[test]
    fn a_pending_archive_only_path_survives_reconciliation() {
        let root = tempfile::tempdir().unwrap();
        let plain = root.path().join("rollout-2026-01-01T10-00-00-x.jsonl");
        let key = plain.to_string_lossy().to_string();
        // Only the `.zst` twin exists: the plain key still names readable
        // content, so the queued path is not pruned.
        std::fs::write(format!("{key}.zst"), b"synthetic").unwrap();
        let mut cache = CostUsageCache {
            codex_pending_paths: vec![key.clone()],
            ..CostUsageCache::default()
        };

        reconcile_missing_codex_cache_files(&mut cache, &[], &active_range());

        assert_eq!(cache.codex_pending_paths, vec![key]);
    }
}
