//! Bounded Codex scans: known-zero history, byte and file limits, paused reports.

use super::*;

// ── Upstream 0.50.1 #2932: known-zero history ────────────────────────────

#[test]
fn known_zero_is_set_when_scan_completes_with_no_sessions() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    std::fs::create_dir_all(&sessions).unwrap();

    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _) = scanner.scan_codex_detailed(None);
    assert!(summary.history_coverage_established, "scan completed");
    assert_eq!(summary.sessions_count, 0, "no sessions");
    assert!(summary.known_zero, "completed scan with zero = known-zero");
}

#[test]
fn known_zero_is_not_set_when_scan_has_results() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_codex_session_fixture(&sessions, "a.jsonl", 100);

    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _) = scanner.scan_codex_detailed(None);
    assert!(summary.history_coverage_established);
    assert_eq!(summary.sessions_count, 1);
    assert!(!summary.known_zero, "scan with results is not known-zero");
}

#[test]
fn tiny_candidate_limit_prefers_newest_dirty_file_and_persists_older_pending() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let older = write_codex_session_fixture(&sessions, "a-older.jsonl", 100);
    let newer = write_codex_session_fixture(&sessions, "z-newer.jsonl", 200);

    let mut options = CostScanOptions::app_driven();
    options.codex_candidate_limit = 1;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    let (first, first_stats, first_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(first_stats.files_parsed, 1);
    assert_eq!(
        first.input_tokens, 200,
        "newest dirty file is processed first"
    );
    assert!(first_cache.codex_scan_incomplete);
    assert_eq!(
        first_cache.codex_pending_paths,
        vec![older.to_string_lossy().to_string()]
    );
    assert!(
        !first_cache
            .codex_pending_paths
            .contains(&newer.to_string_lossy().to_string())
    );

    let (second, _, second_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(second.input_tokens, 300);
    assert!(!second_cache.codex_scan_incomplete);
    assert!(second_cache.codex_pending_paths.is_empty());
}

#[test]
fn tiny_byte_limit_resumes_and_drains_to_unbounded_totals() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("bounded-cache");
    let path = write_codex_session_fixture_with_inputs(&sessions, "multi.jsonl", &[100, 200, 300]);
    let first_line_bytes = i64::try_from(
        std::fs::read(&path)
            .unwrap()
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap()
            .len(),
    )
    .expect("fixture line length fits i64")
        + 1;

    let mut bounded_options = CostScanOptions::app_driven();
    bounded_options.codex_max_session_file_bytes = first_line_bytes;
    bounded_options.codex_max_scan_bytes_per_refresh = first_line_bytes;
    let bounded = CostScanner::new(7)
        .with_options(bounded_options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);

    let (first, first_stats, first_cache) = bounded.scan_codex_detailed_with_cache(None);
    assert_eq!(first_stats.codex_bytes_read, first_line_bytes as u64);
    assert!(first_stats.files_deferred > 0);
    assert!(first_cache.codex_scan_incomplete);
    assert!(
        first_cache
            .files
            .get(&path.to_string_lossy().to_string())
            .expect("partial cache entry")
            .parsed_bytes
            .unwrap_or(0)
            < i64::try_from(std::fs::metadata(&path).unwrap().len())
                .expect("fixture file length fits i64")
    );
    assert!(!first.history_coverage_established);

    let mut final_bounded = None;
    let mut saw_resume = false;
    for _ in 0..8 {
        let (summary, stats, cache) = bounded.scan_codex_detailed_with_cache(None);
        saw_resume |= stats.files_resumed > 0;
        if !cache.codex_scan_incomplete {
            final_bounded = Some(summary);
            break;
        }
    }
    let final_bounded = final_bounded.expect("bounded passes drain");
    assert!(saw_resume, "later passes resume the cached prefix");

    let full = app_scanner(7, root.path().join("full-cache"), &sessions);
    let (full_summary, _, full_cache) = full.scan_codex_detailed_with_cache(None);
    assert!(!full_cache.codex_scan_incomplete);
    assert_eq!(final_bounded.input_tokens, full_summary.input_tokens);
    assert_eq!(final_bounded.cached_tokens, full_summary.cached_tokens);
    assert_eq!(final_bounded.output_tokens, full_summary.output_tokens);
    assert_eq!(final_bounded.sessions_count, full_summary.sessions_count);
    assert_eq!(final_bounded.by_model_tokens, full_summary.by_model_tokens);
    assert!((final_bounded.total_cost_usd - full_summary.total_cost_usd).abs() < 1e-12);
}

#[test]
fn incomplete_summary_preserves_previous_report_and_marks_it_non_authoritative() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_codex_session_fixture_with_inputs(&sessions, "multi.jsonl", &[100, 200]);

    let report = CachedCostReport {
        total_cost_usd: 42.5,
        input_tokens: 11,
        cached_tokens: 2,
        output_tokens: 3,
        reasoning_tokens: Some(7),
        sessions_count: 7,
        updated_at: Some("2026-09-06T00:00:00Z".to_string()),
        partial: false,
    };
    let mut cache = CostUsageCache {
        previous_report: Some(report.clone()),
        codex_scan_incomplete: true,
        ..Default::default()
    };
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let scanner = app_scanner(7, &cache_root, &sessions);
    let cancel = AtomicBool::new(true);
    let (summary, _, saved) = scanner.scan_codex_detailed_with_cache(Some(&cancel));

    assert_eq!(summary.total_cost_usd, report.total_cost_usd);
    assert_eq!(summary.input_tokens, report.input_tokens as u64);
    assert_eq!(summary.cached_tokens, report.cached_tokens as u64);
    assert_eq!(summary.output_tokens, report.output_tokens as u64);
    assert_eq!(summary.reasoning_tokens, Some(7));
    assert_eq!(summary.sessions_count, report.sessions_count as u32);
    assert!(!summary.history_coverage_established);
    assert!(!summary.known_zero);
    assert!(summary.model_pricing_completeness.is_partial());
    assert_eq!(
        saved.previous_report.map(|saved| saved.total_cost_usd),
        Some(42.5)
    );
    assert!(saved.codex_scan_incomplete);
}

#[test]
fn failed_catch_up_pause_preserves_cursor_and_report_until_explicit_refresh() {
    let (root, sessions, cache_root) = codex_scan_dirs();
    let pending = write_codex_session_fixture(&sessions, "pending.jsonl", 100);
    let report = CachedCostReport {
        total_cost_usd: 42.5,
        input_tokens: 11,
        cached_tokens: 2,
        output_tokens: 3,
        reasoning_tokens: Some(7),
        sessions_count: 7,
        updated_at: Some("2026-09-06T00:00:00Z".to_string()),
        partial: false,
    };
    let mut cache = CostUsageCache {
        previous_report: Some(report.clone()),
        codex_pending_paths: vec![pending.to_string_lossy().to_string()],
        codex_scan_incomplete: true,
        ..Default::default()
    };
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let failed = CostScanner::new(7)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![root.path().join("temporarily-unavailable")]);
    let (failed_summary, _, failed_cache) = failed.scan_codex_detailed_with_cache(None);
    assert_eq!(
        failed_cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::Error(
            "Codex session source unavailable".to_string()
        ))
    );
    assert_eq!(failed_cache.codex_pending_paths, cache.codex_pending_paths);
    assert_eq!(
        failed_cache
            .previous_report
            .as_ref()
            .map(|saved| saved.total_cost_usd),
        Some(report.total_cost_usd)
    );
    assert_eq!(failed_summary.total_cost_usd, report.total_cost_usd);

    let background = CostScanner::new(7)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (background_summary, background_stats, background_cache) =
        background.scan_codex_detailed_with_cache(None);
    assert_eq!(background_stats.files_parsed, 0);
    assert_eq!(background_summary.total_cost_usd, report.total_cost_usd);
    assert_eq!(
        background_cache.codex_pending_paths,
        failed_cache.codex_pending_paths
    );
    assert_eq!(
        background_cache.codex_scan_pause_reason,
        failed_cache.codex_scan_pause_reason
    );

    let explicit = app_scanner(7, &cache_root, &sessions);
    let (resumed_summary, _, resumed_cache) = explicit.scan_codex_detailed_with_cache(None);
    assert!(resumed_cache.codex_scan_pause_reason.is_none());
    assert!(!resumed_cache.codex_scan_incomplete);
    assert!(resumed_cache.codex_pending_paths.is_empty());
    assert!(resumed_summary.history_coverage_established);
    assert_eq!(resumed_summary.input_tokens, 100);
    assert!(resumed_cache.previous_report.is_none());
}

#[test]
fn missing_unobserved_sessions_root_does_not_pause_validated_cache() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let missing = root.path().join("optional-sessions");
    let cache_root = root.path().join("cache");
    write_codex_session_fixture(&sessions, "observed.jsonl", 100);

    let initial = app_scanner(7, &cache_root, &sessions);
    let (initial_summary, _) = initial.scan_codex_detailed(None);
    assert!(initial_summary.history_coverage_established);

    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let background = CostScanner::new(7)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions, missing]);
    let (summary, _, saved) = background.scan_codex_detailed_with_cache(None);

    assert!(summary.history_coverage_established);
    assert_eq!(summary.input_tokens, 100);
    assert!(!saved.codex_scan_incomplete);
    assert!(saved.codex_scan_pause_reason.is_none());
}

#[test]
fn trace_pruning_preserves_cursor_and_validated_history_until_refresh() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let path = write_codex_session_fixture(&sessions, "pruned.jsonl", 100);

    let initial = app_scanner(7, &cache_root, &sessions);
    let (initial_summary, _, initial_cache) = initial.scan_codex_detailed_with_cache(None);
    assert_eq!(initial_summary.input_tokens, 100);
    assert!(!initial_cache.codex_scan_incomplete);

    // Keep the next pass outside the scanner debounce while simulating Codex
    // retention pruning the same trace file down to a smaller valid payload.
    let mut initial_cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    initial_cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut initial_cache, Some(&cache_root));
    let _ = write_codex_session_fixture(&sessions, "pruned.jsonl", 1);

    let background = CostScanner::new(7)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (paused_summary, _, paused_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(paused_summary.input_tokens, 100);
    assert_eq!(
        paused_cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::NoProgress)
    );
    assert_eq!(
        paused_cache.codex_pending_paths,
        vec![path.to_string_lossy().to_string()]
    );
    assert!(paused_cache.previous_report.is_some());

    let explicit = app_scanner(7, &cache_root, &sessions);
    let (resumed_summary, _, resumed_cache) = explicit.scan_codex_detailed_with_cache(None);
    assert_eq!(resumed_summary.input_tokens, 1);
    assert!(resumed_cache.codex_scan_pause_reason.is_none());
    assert!(resumed_cache.codex_pending_paths.is_empty());
    assert!(resumed_cache.previous_report.is_none());
}

/// #755: a background scan paused with `no_progress` and no retained report
/// used to sum every cached day, so Today and 30d showed the same totals.
#[test]
fn paused_scan_without_previous_report_reports_only_the_requested_days() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let cache_root = root.path().join("cache");
    let today = Local::now().date_naive();
    let older = (today - chrono::Duration::days(10))
        .format("%Y-%m-%d")
        .to_string();
    let today = today.format("%Y-%m-%d").to_string();
    let mut cache = CostUsageCache {
        files: HashMap::from([
            (
                "today".to_string(),
                cached_usage_with_packed(&today, "gpt-5.6-sol", vec![1_000, 400, 10]),
            ),
            (
                "older".to_string(),
                cached_usage_with_packed(&older, "gpt-5.6-sol", vec![5_000, 2_000, 50]),
            ),
        ]),
        // A queued file whose fork parent never resolved keeps the current
        // window unestablished, as in the reported cache.
        codex_pending_paths: vec![root.path().join("gone.jsonl").to_string_lossy().to_string()],
        codex_scan_incomplete: true,
        codex_scan_pause_reason: Some(CodexScanPauseReason::NoProgress),
        ..Default::default()
    };
    rebuild_cache_days(&mut cache);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let scan = |days| {
        CostScanner::new(days)
            .with_cache_root(&cache_root)
            .with_sessions_dirs(vec![sessions.clone()])
            .scan_codex_detailed_with_cache(None)
    };
    let (today_summary, today_stats, _) = scan(1);
    let (month_summary, month_stats, _) = scan(30);

    assert_eq!(today_stats.files_parsed, 0);
    assert_eq!(month_stats.files_parsed, 0);
    assert_eq!(today_summary.input_tokens, 1_000);
    assert_eq!(today_summary.output_tokens, 10);
    assert_eq!(month_summary.input_tokens, 6_000);
    assert_eq!(month_summary.output_tokens, 60);
    assert!(today_summary.total_cost_usd < month_summary.total_cost_usd);
}

#[test]
fn live_session_is_admitted_ahead_of_history_backlog_under_budget() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("bounded-cache");
    let history =
        write_codex_session_fixture_with_inputs(&sessions, "history.jsonl", &[100_u64; 10]);
    // Ten days old by mtime: history, not a live session.
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&history)
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let history_key = history.to_string_lossy().to_string();
    let line_bytes = i64::try_from(
        std::fs::read(&history)
            .unwrap()
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap()
            .len(),
    )
    .expect("fixture line length fits i64")
        + 1;

    let mut options = CostScanOptions::app_driven();
    options.codex_max_session_file_bytes = line_bytes;
    options.codex_max_scan_bytes_per_refresh = line_bytes;
    let bounded = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (_, _, first_cache) = bounded.scan_codex_detailed_with_cache(None);
    assert!(first_cache.codex_pending_paths.contains(&history_key));

    let live = write_codex_session_fixture(&sessions, "live.jsonl", 200);
    let live_key = live.to_string_lossy().to_string();
    let mut options = CostScanOptions::app_driven();
    options.codex_max_session_file_bytes = 4 * line_bytes;
    options.codex_max_scan_bytes_per_refresh = 4 * line_bytes;
    let bounded = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);
    let (summary, _, second_cache) = bounded.scan_codex_detailed_with_cache(None);
    assert!(
        !second_cache.codex_pending_paths.contains(&live_key),
        "live session is fully parsed ahead of the backlog"
    );
    assert!(
        second_cache.codex_pending_paths.contains(&history_key),
        "history backlog stays pending"
    );
    assert!(!summary.history_coverage_established);
}

fn advance_past_retained_report(window_days: Option<i64>) -> (CostSummary, CachedCostReport) {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("advance-cache");
    let history =
        write_codex_session_fixture_with_inputs(&sessions, "history.jsonl", &[100_u64; 10]);
    // Ten days old by mtime: history, not a live session.
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&history)
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let history_key = history.to_string_lossy().to_string();
    let line_bytes = i64::try_from(
        std::fs::read(&history)
            .unwrap()
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap()
            .len(),
    )
    .expect("fixture line length fits i64")
        + 1;

    let mut options = CostScanOptions::app_driven();
    options.codex_max_session_file_bytes = line_bytes;
    options.codex_max_scan_bytes_per_refresh = line_bytes;
    let bounded = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (_, _, first_cache) = bounded.scan_codex_detailed_with_cache(None);
    assert!(first_cache.codex_pending_paths.contains(&history_key));

    // A saved report that the pending scan has already outgrown.
    let mut preset = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    preset.previous_report = Some(CachedCostReport {
        total_cost_usd: 0.0,
        input_tokens: 1,
        cached_tokens: 0,
        output_tokens: 0,
        reasoning_tokens: None,
        sessions_count: 1,
        updated_at: None,
        partial: false,
    });
    preset.codex_previous_report_window_days = window_days;
    JsonlScanner::save_cache(ProviderId::Codex, &mut preset, Some(&cache_root));

    write_codex_session_fixture(&sessions, "live.jsonl", 200);
    let mut options = CostScanOptions::app_driven();
    options.codex_max_session_file_bytes = 4 * line_bytes;
    options.codex_max_scan_bytes_per_refresh = 4 * line_bytes;
    let bounded = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);
    let (summary, _, second_cache) = bounded.scan_codex_detailed_with_cache(None);
    assert!(
        second_cache.codex_pending_paths.contains(&history_key),
        "history backlog stays pending"
    );
    assert!(
        summary.input_tokens > 1,
        "summary publishes the advanced totals"
    );
    assert!(!summary.history_coverage_established);

    let saved = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root))
        .previous_report
        .expect("previous report stays saved");
    (summary, saved)
}

#[test]
fn incomplete_scan_publishes_advanced_totals_past_pending_history() {
    // A 7-day scan is today minus 6.
    let (summary, saved) = advance_past_retained_report(Some(6));
    assert_eq!(
        saved.input_tokens,
        i64::try_from(summary.input_tokens).unwrap(),
        "the advanced subtotal is saved as the retained report"
    );
    assert!(saved.partial, "the advanced report is a lower bound");
}

#[test]
fn incomplete_scan_keeps_a_report_retained_for_another_window() {
    for window_days in [Some(29), None] {
        let (_, saved) = advance_past_retained_report(window_days);
        assert_eq!(
            saved.input_tokens, 1,
            "a report built for another window ({window_days:?}) stays as saved"
        );
    }
}

#[test]
fn one_slot_scan_progresses_pending_history_despite_repeatedly_growing_live_file() {
    use std::io::Write as _;

    let (_root, sessions, cache_root) = codex_scan_dirs();
    let history = write_codex_session_fixture(&sessions, "history.jsonl", 100);
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&history)
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let history_key = history.to_string_lossy().to_string();

    let live = write_codex_session_fixture(&sessions, "live.jsonl", 200);
    let live_key = live.to_string_lossy().to_string();

    let mut options = CostScanOptions::app_driven();
    options.codex_candidate_limit = 1;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    // Pass 1: neither file is pending yet; live takes the single slot and history is queued.
    let (first, _, first_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(first.input_tokens, 200);
    assert_eq!(first_cache.codex_pending_paths, vec![history_key.clone()]);

    // Grow the live file before pass 2 so it becomes dirty again.
    let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let extra = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":350,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(&live)
        .unwrap()
        .write_all(extra.as_bytes())
        .unwrap();

    // Pass 2: pending history must take the single slot rather than starving behind live.
    let (second, _, second_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(
        second.input_tokens, 300,
        "history (100) + previously cached live (200)"
    );
    assert!(
        !second_cache.codex_pending_paths.contains(&history_key),
        "pending historical file must make progress when candidate_limit == 1"
    );
    assert_eq!(second_cache.codex_pending_paths, vec![live_key]);

    // Pass 3: deferred live file finishes cleanly.
    let (third, _, third_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(third.input_tokens, 450);
    assert!(!third_cache.codex_scan_incomplete);
    assert!(third_cache.codex_pending_paths.is_empty());
}

#[test]
fn one_slot_scan_alternates_to_history_while_live_file_stays_streaming_incomplete() {
    use std::io::Write as _;

    let (_root, sessions, cache_root) = codex_scan_dirs();
    let history = write_codex_session_fixture(&sessions, "history.jsonl", 100);
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&history)
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let history_key = history.to_string_lossy().to_string();

    let live = write_codex_session_fixture(&sessions, "live-streaming.jsonl", 200);
    let live_key = live.to_string_lossy().to_string();
    // Unfinished trailing line keeps the live file permanently in codex_pending_paths.
    std::fs::OpenOptions::new()
        .append(true)
        .open(&live)
        .unwrap()
        .write_all(br#"{"timestamp":"2026-01-01T00:00:00.000Z","type":"event_msg""#)
        .unwrap();

    let mut options = CostScanOptions::app_driven();
    options.codex_candidate_limit = 1;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    let (_, _, first_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert!(first_cache.codex_pending_paths.contains(&history_key));
    assert!(first_cache.codex_pending_paths.contains(&live_key));
    assert_eq!(
        first_cache.codex_one_slot_turn,
        Some(crate::core::CodexOneSlotTurn::PreferHistory)
    );

    let (second, _, second_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(second.input_tokens, 300);
    assert!(
        !second_cache.codex_pending_paths.contains(&history_key),
        "history must finish even while a streaming live file remains pending"
    );
    assert_eq!(second_cache.codex_pending_paths, vec![live_key]);
    assert_eq!(
        second_cache.codex_one_slot_turn,
        Some(crate::core::CodexOneSlotTurn::PreferLive)
    );
}

#[test]
fn one_slot_non_progressing_pruned_history_does_not_pause_live_background_updates() {
    use std::io::Write as _;

    let (_root, sessions, cache_root) = codex_scan_dirs();
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    let age_history = |path: &Path| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(ten_days_ago)
            .unwrap();
    };
    let history = write_codex_session_fixture(&sessions, "history.jsonl", 100);
    age_history(&history);
    let history_key = history.to_string_lossy().to_string();
    let live = write_codex_session_fixture(&sessions, "live.jsonl", 200);
    let live_key = live.to_string_lossy().to_string();

    // Establish a clean complete baseline cache.
    let (initial, _, initial_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert_eq!(initial.input_tokens, 300);
    assert!(!initial_cache.codex_scan_incomplete);

    // Move outside debounce, shrink history (so background scan makes 0 progress
    // on it via `trace_was_pruned`), and grow the live session.
    let mut aged = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    aged.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut aged, Some(&cache_root));
    let _ = write_codex_session_fixture(&sessions, "history.jsonl", 1);
    age_history(&history);

    let append_live = |total_input: u64| {
        let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
        let line = format!(
            r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{total_input},"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
        );
        std::fs::OpenOptions::new()
            .append(true)
            .open(&live)
            .unwrap()
            .write_all(line.as_bytes())
            .unwrap();
    };
    append_live(350);

    let bg_options = CostScanOptions {
        codex_candidate_limit: 1,
        ..CostScanOptions::default()
    };
    let background = CostScanner::new(7)
        .with_options(bg_options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    // Pass 1 (background): live takes the slot and progresses; history is deferred.
    let (pass1, _, pass1_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(pass1.input_tokens, 450);
    assert_eq!(pass1_cache.codex_pending_paths, vec![history_key.clone()]);
    assert!(pass1_cache.codex_scan_pause_reason.is_none());
    assert_eq!(
        pass1_cache.codex_one_slot_turn,
        Some(crate::core::CodexOneSlotTurn::PreferHistory)
    );

    // Grow live again before Pass 2.
    append_live(500);

    // Pass 2 (background): history takes the slot, makes 0 progress (pruned),
    // and live is deferred. Must NOT store `NoProgress` pause; must yield next
    // turn back to live.
    let (_, pass2_stats, pass2_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(pass2_stats.files_seen, 1);
    assert!(
        pass2_cache.codex_scan_pause_reason.is_none(),
        "non-progressing history file must not pause live background updates"
    );
    assert!(pass2_cache.codex_pending_paths.contains(&history_key));
    assert!(pass2_cache.codex_pending_paths.contains(&live_key));
    assert_eq!(
        pass2_cache.codex_one_slot_turn,
        Some(crate::core::CodexOneSlotTurn::PreferLive)
    );

    // Pass 3 (background): runs without explicit refresh and advances live to 500.
    let (pass3, _, pass3_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(pass3.input_tokens, 600);
    assert!(!pass3_cache.codex_pending_paths.contains(&live_key));
    assert_eq!(pass3_cache.codex_pending_paths, vec![history_key.clone()]);
    assert!(pass3_cache.codex_scan_pause_reason.is_none());

    // Pass 4 (background, no further live growth): only pruned history remains,
    // so it now pauses cleanly with `NoProgress`.
    let (_, _, pass4_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(
        pass4_cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::NoProgress)
    );
    assert_eq!(pass4_cache.codex_pending_paths, vec![history_key]);
}

#[test]
fn one_slot_non_progressing_unresolved_fork_history_does_not_pause_live_background_updates() {
    use std::io::Write as _;

    let (_root, sessions, cache_root) = codex_scan_dirs();
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    let base = recent_codex_fixture_time();
    let history_fork = write_codex_fork_session_fixture(
        &sessions,
        "history-fork.jsonl",
        "child-id",
        Some("missing-parent-id"),
        base,
        base,
        &[100],
    );
    std::fs::OpenOptions::new()
        .write(true)
        .open(&history_fork)
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let fork_key = history_fork.to_string_lossy().to_string();

    let live = write_codex_session_fixture(&sessions, "live.jsonl", 200);
    let live_key = live.to_string_lossy().to_string();

    let bg_options = CostScanOptions {
        codex_candidate_limit: 1,
        ..CostScanOptions::default()
    };
    let background = CostScanner::new(7)
        .with_options(bg_options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    // Pass 1 (background): live progresses, history fork is deferred.
    let (pass1, _, pass1_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(pass1.input_tokens, 200);
    assert_eq!(pass1_cache.codex_pending_paths, vec![fork_key.clone()]);
    assert!(pass1_cache.codex_scan_pause_reason.is_none());

    // Grow live before Pass 2.
    let ts = Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let extra = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":350,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    std::fs::OpenOptions::new()
        .append(true)
        .open(&live)
        .unwrap()
        .write_all(extra.as_bytes())
        .unwrap();

    // Pass 2 (background): history fork runs, stays unresolved (0 progress),
    // and defers live. Must not pause live updates.
    let (_, _, pass2_cache) = background.scan_codex_detailed_with_cache(None);
    assert!(pass2_cache.codex_scan_pause_reason.is_none());
    assert!(pass2_cache.codex_pending_paths.contains(&fork_key));
    assert!(pass2_cache.codex_pending_paths.contains(&live_key));

    // Pass 3 (background): live progresses to 350 and only the unresolved fork stays queued.
    let (pass3, _, pass3_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(pass3.input_tokens, 350);
    assert_eq!(pass3_cache.codex_pending_paths, vec![fork_key]);
    assert!(pass3_cache.codex_scan_pause_reason.is_none());
}

#[test]
fn one_slot_both_history_and_live_non_progressing_still_pauses() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    let age_history = |path: &Path| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(ten_days_ago)
            .unwrap();
    };
    let history = write_codex_session_fixture(&sessions, "history.jsonl", 100);
    age_history(&history);
    let _live = write_codex_session_fixture(&sessions, "live.jsonl", 200);

    app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);

    // Seed history-first turn, move outside debounce, and shrink BOTH files so
    // neither can make progress in background.
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    cache.last_scan_unix_ms = 1;
    cache.codex_one_slot_turn = Some(crate::core::CodexOneSlotTurn::PreferHistory);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));
    let _ = write_codex_session_fixture(&sessions, "history.jsonl", 1);
    age_history(&history);
    let _ = write_codex_session_fixture(&sessions, "live.jsonl", 1);

    let bg_options = CostScanOptions {
        codex_candidate_limit: 1,
        ..CostScanOptions::default()
    };
    let background = CostScanner::new(7)
        .with_options(bg_options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    // Pass 1: history makes no progress -> yields next turn to live without pausing.
    let (_, _, pass1_cache) = background.scan_codex_detailed_with_cache(None);
    assert!(pass1_cache.codex_scan_pause_reason.is_none());
    assert_eq!(
        pass1_cache.codex_one_slot_turn,
        Some(crate::core::CodexOneSlotTurn::PreferLive)
    );

    // Pass 2: live also makes no progress -> pauses with `NoProgress`.
    let (_, _, pass2_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(
        pass2_cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::NoProgress)
    );

    // Pass 3: stays paused without reparsing.
    let (_, pass3_stats, _) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(pass3_stats.files_parsed, 0);
}

#[test]
fn equal_token_equal_cost_incomplete_pass_keeps_validated_report_unpromoted() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_codex_session_fixture(&sessions, "stable.jsonl", 100);
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (first, _, _) = scanner.scan_codex_detailed_with_cache(None);
    assert!(first.history_coverage_established);

    // An unfinished fragment adds 0 tokens and 0 cost while making pass 2 incomplete.
    let today = Local::now().date_naive();
    let dir = partition_dir(&sessions, today);
    std::fs::write(
        dir.join("unfinished.jsonl"),
        br#"{"timestamp":"2026-01-01T00:00:00Z","type":"event_msg""#,
    )
    .unwrap();

    let (second, _, second_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert!(second_cache.codex_scan_incomplete);
    assert_eq!(second.input_tokens, first.input_tokens);
    let saved = second_cache
        .previous_report
        .as_ref()
        .expect("validated report retained while incomplete");
    assert!(
        !saved.partial,
        "equal tokens and equal cost must not replace a validated report with a partial promotion"
    );
    assert!(!second_cache.codex_previous_report_is_promoted);
}

#[test]
fn incomplete_scan_binds_promotion_and_fallback_to_exact_reporting_dates() {
    let today = crate::cost_reporting_period::cost_bucket_zone().date(Utc::now());
    let yesterday_end = today - chrono::Duration::days(1);
    let yesterday_start = yesterday_end - chrono::Duration::days(6);
    let prior_since = CostUsageDayRange::day_key(yesterday_start);
    let prior_until = CostUsageDayRange::day_key(yesterday_end);

    for (retained_tokens, label) in [
        (1_i64, "smaller prior-day"),
        (50_000_i64, "larger prior-day"),
    ] {
        let root = tempfile::tempdir().unwrap();
        let sessions = root.path().join("sessions");
        let cache_root = root.path().join("cache");
        let history =
            write_codex_session_fixture_with_inputs(&sessions, "history.jsonl", &[100_u64; 10]);
        let ten_days_ago =
            std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&history)
            .unwrap()
            .set_modified(ten_days_ago)
            .unwrap();
        let line_bytes = i64::try_from(
            std::fs::read(&history)
                .unwrap()
                .split(|byte| *byte == b'\n')
                .next()
                .unwrap()
                .len(),
        )
        .expect("fixture line length fits i64")
            + 1;

        let mut options = CostScanOptions::app_driven();
        options.codex_max_session_file_bytes = line_bytes;
        options.codex_max_scan_bytes_per_refresh = line_bytes;
        let bounded = CostScanner::new(7)
            .with_options(options)
            .with_cache_root(&cache_root)
            .with_sessions_dirs(vec![sessions.clone()]);
        bounded.scan_codex_detailed_with_cache(None);

        // Same window length (6 days = 7-day rolling window), but for yesterday's dates.
        let mut preset = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
        preset.previous_report = Some(CachedCostReport {
            total_cost_usd: retained_tokens as f64 * 1e-5,
            input_tokens: retained_tokens,
            cached_tokens: 0,
            output_tokens: 0,
            reasoning_tokens: None,
            sessions_count: 1,
            updated_at: None,
            partial: false,
        });
        preset.codex_previous_report_window_days = Some(6);
        preset.codex_previous_report_since_key = Some(prior_since.clone());
        preset.codex_previous_report_until_key = Some(prior_until.clone());
        JsonlScanner::save_cache(ProviderId::Codex, &mut preset, Some(&cache_root));

        write_codex_session_fixture(&sessions, "live.jsonl", 200);
        let mut options = CostScanOptions::app_driven();
        options.codex_max_session_file_bytes = 4 * line_bytes;
        options.codex_max_scan_bytes_per_refresh = 4 * line_bytes;
        let bounded = CostScanner::new(7)
            .with_options(options)
            .with_cache_root(&cache_root)
            .with_sessions_dirs(vec![sessions]);
        let (summary, _, _) = bounded.scan_codex_detailed_with_cache(None);
        let saved = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root))
            .previous_report
            .expect("prior-period report stays saved");

        assert_eq!(
            saved.input_tokens, retained_tokens,
            "{label}: equal-length prior-period report must not be overwritten on disk"
        );
        assert!(
            summary.input_tokens >= 200 && summary.input_tokens < 50_000,
            "{label}: summary must reflect current window rebuilt subtotal, got {}",
            summary.input_tokens
        );
    }
}

#[test]
fn paused_scan_ignores_previous_report_scoped_to_another_window() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let cache_root = root.path().join("cache");
    let today = crate::cost_reporting_period::cost_bucket_zone().date(Utc::now());
    let today_key = CostUsageDayRange::day_key(today);
    let mut cache = CostUsageCache {
        files: HashMap::from([(
            "today".to_string(),
            cached_usage_with_packed(&today_key, "gpt-5.6-sol", vec![1_000, 0, 10]),
        )]),
        previous_report: Some(CachedCostReport {
            total_cost_usd: 999.0,
            input_tokens: 99_000,
            cached_tokens: 0,
            output_tokens: 990,
            reasoning_tokens: None,
            sessions_count: 10,
            updated_at: None,
            partial: false,
        }),
        codex_previous_report_window_days: Some(29),
        codex_pending_paths: vec![root.path().join("gone.jsonl").to_string_lossy().to_string()],
        codex_scan_incomplete: true,
        codex_scan_pause_reason: Some(CodexScanPauseReason::NoProgress),
        ..Default::default()
    };
    rebuild_cache_days(&mut cache);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let (summary, stats, _) = CostScanner::new(7)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions])
        .scan_codex_detailed_with_cache(None);
    assert_eq!(stats.files_parsed, 0);
    assert_eq!(
        summary.input_tokens, 1_000,
        "paused 7d scan must not return a 30d retained report"
    );
}

#[test]
fn promoted_subtotal_replaces_itself_downward_when_contributing_file_is_retracted() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    let history =
        write_codex_session_fixture_with_inputs(&sessions, "history.jsonl", &[100_u64; 10]);
    let ten_days_ago =
        std::time::SystemTime::now() - std::time::Duration::from_secs(10 * 24 * 60 * 60);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&history)
        .unwrap()
        .set_modified(ten_days_ago)
        .unwrap();
    let history_key = history.to_string_lossy().to_string();
    let line_bytes = i64::try_from(
        std::fs::read(&history)
            .unwrap()
            .split(|byte| *byte == b'\n')
            .next()
            .unwrap()
            .len(),
    )
    .expect("fixture line length fits i64")
        + 1;

    // Pass 1: queue history under a 1-line budget.
    let mut options = CostScanOptions::app_driven();
    options.codex_max_session_file_bytes = line_bytes;
    options.codex_max_scan_bytes_per_refresh = line_bytes;
    CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()])
        .scan_codex_detailed_with_cache(None);

    // Seed a last-validated report for today's 7-day window.
    let today = crate::cost_reporting_period::cost_bucket_zone().date(Utc::now());
    let start = today - chrono::Duration::days(6);
    let mut preset = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    preset.previous_report = Some(CachedCostReport {
        total_cost_usd: 0.0,
        input_tokens: 1,
        cached_tokens: 0,
        output_tokens: 0,
        reasoning_tokens: None,
        sessions_count: 1,
        updated_at: None,
        partial: false,
    });
    preset.codex_previous_report_window_days = Some(6);
    preset.codex_previous_report_since_key = Some(CostUsageDayRange::day_key(start));
    preset.codex_previous_report_until_key = Some(CostUsageDayRange::day_key(today));
    JsonlScanner::save_cache(ProviderId::Codex, &mut preset, Some(&cache_root));

    // Pass 2: a large live file advances and promotes the interim subtotal while history stays pending.
    let active = write_codex_session_fixture(&sessions, "active.jsonl", 500);
    let mut pass2_options = CostScanOptions::app_driven();
    pass2_options.codex_max_session_file_bytes = 4 * line_bytes;
    pass2_options.codex_max_scan_bytes_per_refresh = 4 * line_bytes;
    let (promoted_summary, _, promoted_cache) = CostScanner::new(7)
        .with_options(pass2_options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()])
        .scan_codex_detailed_with_cache(None);
    assert!(promoted_cache.codex_pending_paths.contains(&history_key));
    assert!(promoted_cache.codex_previous_report_is_promoted);
    assert!(promoted_summary.input_tokens >= 500);

    // Retract the active file completely while history is still pending (1-line budget keeps history incomplete).
    std::fs::remove_file(&active).unwrap();
    let mut pass3_options = CostScanOptions::app_driven();
    pass3_options.codex_max_session_file_bytes = line_bytes;
    pass3_options.codex_max_scan_bytes_per_refresh = line_bytes;
    let (retracted_summary, _, retracted_cache) = CostScanner::new(7)
        .with_options(pass3_options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions])
        .scan_codex_detailed_with_cache(None);
    assert!(retracted_cache.codex_pending_paths.contains(&history_key));
    assert!(
        retracted_summary.input_tokens < promoted_summary.input_tokens,
        "retracted summary must drop below promoted subtotal ({} vs {})",
        retracted_summary.input_tokens,
        promoted_summary.input_tokens
    );
    let saved = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root))
        .previous_report
        .expect("promoted report stays saved while incomplete");
    assert_eq!(
        saved.input_tokens,
        i64::try_from(retracted_summary.input_tokens).unwrap(),
        "saved promoted subtotal must update downward after contributing evidence is retracted"
    );
}
