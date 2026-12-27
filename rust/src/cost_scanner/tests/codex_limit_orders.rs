//! A scan stopped by a limit keeps its unread logs pending. A narrower scan that
//! runs next must neither claim them as read nor look incomplete because of them.

use super::*;

const WINDOWS_90_FIRST: &[u32] = &[90, 7, 90, 90, 90];
const WINDOWS_ROTATING: &[u32] = &[7, 30, 90, 7, 30, 90, 7, 30, 90];
const WINDOWS_90_ONLY: &[u32] = &[90, 90, 90];

#[derive(Debug, Clone, Copy)]
enum Limit {
    Logs(usize),
    /// Room for this many and a half of the equal-sized logs.
    BytesOfLogs(i64),
}

/// One 100-token log in the partition of its own day, last written on that day.
fn write_aged_log(sessions: &Path, age: i64) -> PathBuf {
    let at = Local::now() - Duration::days(age);
    let dir = partition_dir(sessions, at.date_naive());
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("rollout-{age:02}.jsonl"));
    let timestamp = at
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    let meta = serde_json::json!({
        "timestamp": timestamp,
        "type": "session_meta",
        "payload": {"id": format!("session-{age:02}"), "timestamp": timestamp, "cwd": "/w"},
    });
    let usage = serde_json::json!({
        "timestamp": timestamp,
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": "gpt-5",
                "total_token_usage": {
                    "input_tokens": 100,
                    "cached_input_tokens": 0,
                    "output_tokens": 5
                }
            }
        }
    });
    std::fs::write(&path, format!("{meta}\n{usage}\n")).unwrap();
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(at.into())
        .unwrap();
    path
}

fn scan(
    days: u32,
    sessions: &Path,
    cache_root: &Path,
    options: CostScanOptions,
) -> (CostSummary, CostUsageCache) {
    let (summary, _, cache) = CostScanner::new(days)
        .with_options(options)
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .scan_codex_detailed_with_cache(None);
    (summary, cache)
}

fn limited(mut options: CostScanOptions, limit: Limit, log: &Path) -> CostScanOptions {
    match limit {
        Limit::Logs(count) => options.codex_candidate_limit = count,
        Limit::BytesOfLogs(count) => {
            let size = i64::try_from(std::fs::metadata(log).unwrap().len()).unwrap();
            options.codex_max_scan_bytes_per_refresh = size * count + size / 2;
        }
    }
    options
}

/// Moves the last scan out of the debounce period.
fn pass_debounce(cache_root: &Path) {
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
}

fn assert_order_converges(
    order: &[u32],
    options: CostScanOptions,
    limit: Limit,
    wait_for_debounce: bool,
) {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let log = write_aged_log(&sessions, 1);
    for age in [40, 50, 60] {
        write_aged_log(&sessions, age);
    }
    let options = limited(options, limit, &log);
    let mut last_90 = 0;
    for (step, &days) in order.iter().enumerate() {
        let label = format!(
            "{order:?}, {limit:?}, app-driven {}, step {step}: {days} days",
            options.is_app_driven()
        );
        let (summary, _) = scan(days, &sessions, &cache_root, options);
        if days == 90 {
            last_90 = summary.input_tokens;
            assert_eq!(
                summary.history_coverage_established,
                last_90 == 400,
                "{label}: {last_90} tokens"
            );
        } else {
            assert_eq!(summary.input_tokens, 100, "{label}");
            assert_eq!(summary.sessions_count, 1, "{label}");
            assert!(summary.history_coverage_established, "{label}");
        }
        if wait_for_debounce {
            pass_debounce(&cache_root);
        }
    }
    assert_eq!(last_90, 400, "{order:?}, {limit:?}");
}

#[test]
fn every_scan_order_converges_under_both_limits() {
    for limit in [Limit::Logs(3), Limit::BytesOfLogs(3)] {
        for options in [CostScanOptions::default(), CostScanOptions::app_driven()] {
            for order in [WINDOWS_90_FIRST, WINDOWS_ROTATING, WINDOWS_90_ONLY] {
                assert_order_converges(order, options, limit, true);
            }
        }
    }
}

#[test]
fn every_scan_order_converges_within_the_debounce() {
    for limit in [Limit::Logs(3), Limit::BytesOfLogs(3)] {
        for order in [WINDOWS_90_FIRST, WINDOWS_ROTATING, WINDOWS_90_ONLY] {
            assert_order_converges(order, CostScanOptions::default(), limit, false);
        }
    }
}

#[test]
fn narrow_scan_during_a_wider_backlog_equals_a_fresh_narrow_scan() {
    let (root, sessions, cache_root) = codex_scan_dirs();
    let log = write_aged_log(&sessions, 1);
    for age in [3, 40, 45, 50, 55, 60] {
        write_aged_log(&sessions, age);
    }
    let options = limited(CostScanOptions::default(), Limit::Logs(2), &log);
    let (wide, _) = scan(90, &sessions, &cache_root, options);
    assert!(!wide.history_coverage_established);

    let (narrow, cache) = scan(7, &sessions, &cache_root, options);
    assert!(cache.codex_scan_incomplete, "older logs are still unread");
    let (fresh, _) = scan(
        7,
        &sessions,
        &root.path().join("fresh-cache"),
        CostScanOptions::default(),
    );

    assert!(narrow.history_coverage_established);
    assert_eq!(narrow.input_tokens, 200);
    assert_eq!(narrow.input_tokens, fresh.input_tokens);
    assert_eq!(narrow.output_tokens, fresh.output_tokens);
    assert_eq!(narrow.cached_tokens, fresh.cached_tokens);
    assert_eq!(narrow.sessions_count, fresh.sessions_count);
    assert!((narrow.total_cost_usd - fresh.total_cost_usd).abs() < 1e-12);
    assert!(!fresh.by_model.is_empty());
    assert_eq!(narrow.by_model, fresh.by_model);
    assert_eq!(narrow.by_model_tokens, fresh.by_model_tokens);
    assert_eq!(
        narrow.model_pricing_completeness,
        fresh.model_pricing_completeness
    );
}

#[test]
fn narrow_scan_without_usage_is_a_known_zero_only_when_unread_logs_are_older() {
    for resumed_today in [false, true] {
        let (_root, sessions, cache_root) = codex_scan_dirs();
        let logs = [40, 45, 50, 55, 60].map(|age| write_aged_log(&sessions, age));
        let options = limited(CostScanOptions::default(), Limit::Logs(1), &logs[0]);
        scan(90, &sessions, &cache_root, options);
        if resumed_today {
            // Old sessions written to today may hold usage of the last 7 days. One
            // log is read per scan, so one of these two stays unread.
            for log in &logs[3..] {
                File::options()
                    .write(true)
                    .open(log)
                    .unwrap()
                    .set_modified(std::time::SystemTime::now())
                    .unwrap();
            }
        }
        let (narrow, cache) = scan(7, &sessions, &cache_root, options);
        assert!(cache.codex_scan_incomplete);
        assert_eq!(narrow.input_tokens, 0);
        assert_eq!(narrow.history_coverage_established, !resumed_today);
        assert_eq!(narrow.known_zero, !resumed_today);
    }
}

/// A paused scan reads nothing, so a log written after the pause must not be
/// missing from a total that claims to be complete.
#[test]
fn a_paused_backlog_never_hides_a_new_log_from_a_complete_total() {
    for has_recent_usage in [false, true] {
        let (_root, sessions, cache_root) = codex_scan_dirs();
        if has_recent_usage {
            write_aged_log(&sessions, 2);
        }
        // An old session that stopped in the middle of a line.
        let cut_off = write_aged_log(&sessions, 60);
        let written = std::fs::metadata(&cut_off).unwrap().modified().unwrap();
        let mut file = File::options().append(true).open(&cut_off).unwrap();
        file.write_all(b"{\"timestamp\":").unwrap();
        file.set_modified(written).unwrap();
        drop(file);

        let options = CostScanOptions::default();
        let mut cache = CostUsageCache::default();
        for _ in 0..3 {
            (_, cache) = scan(90, &sessions, &cache_root, options);
        }
        assert_eq!(
            cache.codex_scan_pause_reason,
            Some(CodexScanPauseReason::NoProgress)
        );

        write_aged_log(&sessions, 1);
        let expected = if has_recent_usage { 200 } else { 100 };
        let (narrow, _) = scan(7, &sessions, &cache_root, options);
        assert!(
            narrow.input_tokens == expected || !narrow.history_coverage_established,
            "{} tokens reported as complete",
            narrow.input_tokens
        );
        let (forced, _) = scan(7, &sessions, &cache_root, CostScanOptions::app_driven());
        assert_eq!(forced.input_tokens, expected);
        assert!(forced.history_coverage_established);
    }
}

/// Earlier versions could mark 90 days complete while an old log was unread, or
/// read only for the narrower period that ran in between.
#[test]
fn a_saved_cache_that_wrongly_claims_the_wide_period_recovers() {
    for keep_narrow_entry in [false, true] {
        let (_root, sessions, cache_root) = codex_scan_dirs();
        for age in [1, 40, 50] {
            write_aged_log(&sessions, age);
        }
        let oldest = write_aged_log(&sessions, 60).to_string_lossy().to_string();
        let options = CostScanOptions::default();
        let (wide, mut cache) = scan(90, &sessions, &cache_root, options);
        assert_eq!(wide.input_tokens, 400);

        if keep_narrow_entry {
            let today = Local::now().date_naive();
            let entry = cache.files.get_mut(&oldest).unwrap();
            entry.days.clear();
            entry.codex_parsed_since_key =
                Some(CostUsageDayRange::day_key(today - Duration::days(6)));
        } else {
            cache.files.remove(&oldest);
        }
        cache.codex_source_rows.remove(&oldest);
        rebuild_cache_days(&mut cache);
        cache.last_scan_unix_ms = 1;
        assert!(!cache.codex_scan_incomplete);
        JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

        let (summary, _) = scan(90, &sessions, &cache_root, options);
        assert_eq!(
            summary.input_tokens, 400,
            "narrow entry {keep_narrow_entry}"
        );
        assert!(summary.history_coverage_established);
    }
}
