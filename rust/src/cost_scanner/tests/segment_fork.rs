//! Forks of a paginated thread that was continued in a second physical log.
//!
//! `rollout-<time>-<thread>_<segment>.jsonl` continues the thread's cumulative
//! counters, so a fork inherits the counters of every segment written before
//! it, not only those of the unsuffixed rollout (#1401).
use super::direct_fork::{billed_input, timestamp, token_count, write_rows};
use super::*;
use serde_json::{Value, json};

const ROOT: &str = "00000000-0000-4000-8000-00000000000a";
const THREAD: &str = "00000000-0000-4000-8000-000000000001";
const SEGMENT: &str = "00000000-0000-4000-8000-000000000002";
const SECOND_SEGMENT: &str = "00000000-0000-4000-8000-000000000003";
const FORK: &str = "00000000-0000-4000-8000-000000000004";

struct Thread {
    _root: tempfile::TempDir,
    sessions: PathBuf,
    cache_root: PathBuf,
    day_dir: PathBuf,
    base: DateTime<Utc>,
}

impl Thread {
    fn new() -> Self {
        let (root, sessions, cache_root) = codex_scan_dirs();
        let base = recent_codex_fixture_time();
        let day_dir = partition_dir(&sessions, base.with_timezone(&Local).date_naive());
        Self {
            _root: root,
            sessions,
            cache_root,
            day_dir,
            base,
        }
    }

    /// Write one paginated log named `name_id`, created at `created`, with
    /// `(second, total, last)` token rows.
    fn write(
        &self,
        name_id: &str,
        thread: &str,
        forked_from: Option<&str>,
        history_base: Option<&str>,
        created: i64,
        rows: &[(i64, i64, i64)],
    ) -> PathBuf {
        let at = |second| self.base + Duration::seconds(second);
        let mut payload = json!({
            "id": thread, "session_id": thread, "thread_source": "user",
            "history_mode": "paginated",
        });
        if let Some(parent) = forked_from {
            payload["forked_from_id"] = json!(parent);
        }
        if let Some(base) = history_base {
            payload["history_base"] = json!({"thread_id": base});
        }
        let mut lines: Vec<Value> = vec![json!({
            "type": "session_meta", "timestamp": timestamp(at(created)), "payload": payload,
        })];
        lines.extend(
            rows.iter()
                .map(|(second, total, last)| token_count(at(*second), *total, *last)),
        );
        write_rows(
            &self.day_dir,
            &format!("rollout-2026-10-10T10-00-00-{name_id}.jsonl"),
            &lines,
        )
    }

    fn thread(&self) -> PathBuf {
        self.write(THREAD, THREAD, None, None, 0, &[(1, 100, 100)])
    }

    fn segment(&self, id: &str, created: i64, rows: &[(i64, i64, i64)]) -> PathBuf {
        let name = format!("{THREAD}_{id}");
        self.write(&name, THREAD, None, Some(THREAD), created, rows)
    }

    fn fork(&self, created: i64, rows: &[(i64, i64, i64)]) -> PathBuf {
        self.write(FORK, FORK, Some(THREAD), Some(THREAD), created, rows)
    }

    fn scan(&self) -> (CostSummary, CostUsageCache) {
        let scanner = app_scanner(7, &self.cache_root, &self.sessions);
        let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
        (summary, cache)
    }
}

fn assert_unresolved(cache: &CostUsageCache, path: &Path) {
    let usage = &cache.files[&path.to_string_lossy().to_string()];
    assert!(usage.codex_unresolved_fork_parent);
    assert!(usage.days.is_empty());
}

#[test]
fn fork_after_a_continuation_subtracts_every_earlier_segment() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);

    // Cold scan, then an unchanged scan from the cache.
    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 135);
        assert!(!cache.codex_scan_incomplete);
    }
}

#[test]
fn fork_uses_the_latest_of_several_segments() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    thread.segment(SECOND_SEGMENT, 4, &[(5, 170, 40)]);
    let fork = thread.fork(6, &[(7, 170, 40), (8, 175, 5)]);

    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 175);
}

#[test]
fn fork_before_a_continuation_ignores_the_later_segment() {
    let thread = Thread::new();
    thread.thread();
    let fork = thread.fork(2, &[(3, 100, 100), (4, 105, 5)]);
    thread.segment(SEGMENT, 5, &[(6, 130, 30)]);

    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 135);
    }
}

#[test]
fn a_segment_without_tokens_keeps_the_earlier_counters() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[]);
    let fork = thread.fork(4, &[(5, 100, 100), (6, 105, 5)]);

    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 105);
}

/// Only a log's last counters are cached, so a segment that went on past the
/// fork cannot prove the counters at the fork. The first segment's stale 100
/// must not stand in for them.
#[test]
fn a_segment_that_continues_past_the_fork_leaves_it_unresolved() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30), (7, 150, 20)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);

    let (summary, cache) = thread.scan();
    assert_unresolved(&cache, &fork);
    assert_eq!(summary.input_tokens, 150);
}

/// A fork counted before its parent's segment was scanned, or by a build that
/// ignored segments, is counted again on the first refresh that starts with the
/// segment in the cache.
#[test]
fn a_segment_found_later_corrects_a_counted_fork() {
    let thread = Thread::new();
    thread.thread();
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    let (_, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 35);

    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    thread.scan();
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}

/// The continued thread is itself a fork, so its segment also names the root.
#[test]
fn fork_of_a_continued_fork_subtracts_the_segment() {
    let thread = Thread::new();
    thread.write(ROOT, ROOT, None, None, 0, &[(1, 100, 100)]);
    let rows = [(3, 100, 100), (4, 110, 10)];
    thread.write(THREAD, THREAD, Some(ROOT), Some(ROOT), 2, &rows);
    let segment = thread.write(
        &format!("{THREAD}_{SEGMENT}"),
        THREAD,
        Some(ROOT),
        Some(THREAD),
        5,
        &[(6, 140, 30)],
    );
    let fork = thread.fork(7, &[(8, 140, 30), (9, 145, 5)]);

    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &segment), 30);
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 145);
    }
}

#[test]
fn an_archived_segment_keeps_a_counted_forks_baseline() {
    let thread = Thread::new();
    thread.thread();
    let segment = thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    let (_, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);

    std::fs::write(segment.with_extension("jsonl.zst"), b"synthetic frame").unwrap();
    std::fs::rename(&segment, thread.cache_root.with_file_name("moved.jsonl")).unwrap();
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}

#[test]
fn a_bounded_scan_reaches_the_same_total() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    let mut options = CostScanOptions::app_driven();
    options.codex_max_scan_bytes_per_refresh = 512;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&thread.cache_root)
        .with_sessions_dirs(vec![thread.sessions.clone()]);

    let (summary, cache, _) = super::direct_fork::scan_to_completion_with_passes(&scanner);
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}
