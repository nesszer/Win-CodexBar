//! Session copies under scan limits, periods and unusual files.

use super::codex_archived_rollouts::CodexHome;
use super::support::partition_dir;
use super::*;
use chrono::{Duration, Local, Utc};

const SESSION: &str = "parent-session";
const PARENT: &str = "rollout-parent.jsonl";
const COPY: &str = "rollout-copy.jsonl";
const WINDOW: Window = Window::Days(90);

#[derive(Clone, Copy, Debug)]
enum Window {
    Days(u32),
    All,
}

#[derive(Clone)]
struct Log {
    day: i64,
    name: String,
    body: String,
    zst: bool,
}

impl Log {
    fn zst(mut self) -> Self {
        self.zst = true;
        self
    }

    fn path(&self, sessions: &Path) -> PathBuf {
        let file = if self.zst {
            format!("{}.zst", self.name)
        } else {
            self.name.clone()
        };
        day_dir(sessions, self.day).join(file)
    }

    fn bytes(&self) -> Vec<u8> {
        if self.zst {
            ruzstd::encoding::compress_to_vec(
                self.body.as_bytes(),
                ruzstd::encoding::CompressionLevel::Fastest,
            )
        } else {
            self.body.clone().into_bytes()
        }
    }
}

fn noon(day: i64) -> String {
    let date = (Local::now() - Duration::days(day)).date_naive();
    date.and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(Local)
        .single()
        .unwrap()
        .with_timezone(&Utc)
        .to_rfc3339()
}

fn body(meta: serde_json::Value, at: &str, totals: &[i64]) -> String {
    let mut text = format!("{meta}\n");
    for total in totals {
        let event = serde_json::json!({
            "timestamp": at,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "model": "gpt-5",
                    "total_token_usage": {"input_tokens": total, "cached_input_tokens": 0, "output_tokens": 5}
                }
            }
        });
        text.push_str(&format!("{event}\n"));
    }
    text
}

fn rollout(day: i64, name: &str, session: &str, totals: &[i64]) -> Log {
    let at = noon(day);
    let meta = serde_json::json!({"timestamp": at, "type": "session_meta", "payload": {"id": session, "timestamp": at, "cwd": "/work"}});
    Log {
        day,
        name: name.into(),
        body: body(meta, &at, totals),
        zst: false,
    }
}

fn exact_copy(day: i64, name: &str, of: &Log) -> Log {
    Log {
        day,
        name: name.into(),
        ..of.clone()
    }
}

fn paginated(day: i64, name: &str, thread: &str, fork: Option<&str>, totals: &[i64]) -> Log {
    let at = noon(day);
    let mut payload = serde_json::json!({
        "id": thread,
        "session_id": thread,
        "history_mode": "paginated",
        "thread_source": "user",
        "history_base": {"thread_id": thread}
    });
    if let Some(parent) = fork {
        payload["forked_from_id"] = serde_json::json!(parent);
    }
    let meta = serde_json::json!({"timestamp": at, "type": "session_meta", "payload": payload});
    Log {
        day,
        name: name.into(),
        body: body(meta, &at, totals),
        zst: false,
    }
}

fn uuid(n: u32) -> String {
    format!("0199a213-81c0-7800-8aa1-{n:012}")
}

fn day_dir(sessions: &Path, day: i64) -> PathBuf {
    partition_dir(sessions, (Local::now() - Duration::days(day)).date_naive())
}

fn put(sessions: &Path, logs: &[Log]) {
    for log in logs {
        std::fs::create_dir_all(day_dir(sessions, log.day)).unwrap();
        std::fs::write(log.path(sessions), log.bytes()).unwrap();
    }
}

fn opts() -> CostScanOptions {
    CostScanOptions::app_driven()
}

fn scan(
    options: CostScanOptions,
    window: Window,
    dirs: &[PathBuf],
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    let scanner = match window {
        Window::Days(days) => CostScanner::new(days),
        Window::All => {
            CostScanner::for_period(crate::cost_reporting_period::CostReportingPeriod::AllAvailable)
        }
    };
    scanner
        .with_cache_root(cache_root)
        .with_sessions_dirs(dirs.to_vec())
        .with_options(options)
        .scan_codex_detailed_with_cache(None)
}

fn rescan(codex: &CodexHome) -> (CostSummary, CostScanStats, CostUsageCache) {
    scan(opts(), WINDOW, &codex.dirs(), &codex.cache_root)
}

/// A fresh home that holds exactly `logs`, so the scan has no earlier cache.
fn control(options: CostScanOptions, window: Window, logs: &[Log]) -> u64 {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    put(&sessions, logs);
    scan(options, window, &[sessions], &root.path().join("cache"))
        .0
        .input_tokens
}

#[test]
fn a_shorter_log_can_replace_the_counted_one() {
    let codex = CodexHome::new();
    let copy = rollout(0, COPY, SESSION, &[100, 150, 180]);
    let parent = rollout(0, PARENT, SESSION, &[100, 150, 180]);
    // Scanned first, so it is the counted one of the two equal logs.
    put(&codex.sessions, std::slice::from_ref(&parent));
    rescan(&codex);
    put(&codex.sessions, std::slice::from_ref(&copy));
    let cache = rescan(&codex).2;
    let counted = parent.path(&codex.sessions).to_string_lossy().to_string();
    assert!(
        cache
            .codex_session_copies
            .values()
            .all(|proof| proof.copy_of == counted)
    );
    assert_eq!(cache.codex_session_copies.len(), 1);
    let smaller = rollout(0, PARENT, SESSION, &[100, 150]);
    put(&codex.sessions, std::slice::from_ref(&smaller));
    let actual = rescan(&codex).0.input_tokens;
    assert_eq!(
        actual,
        control(opts(), WINDOW, &[smaller, copy]),
        "keeper replaced by a smaller log"
    );
}

fn paginated_is_never_a_copy(zst: bool) {
    for fork in [None, Some(uuid(3))] {
        let thread = uuid(1);
        let base = rollout(
            0,
            &format!("rollout-2026-12-26T09-00-00-{thread}.jsonl"),
            &thread,
            &[100, 150],
        );
        let mut continuation = paginated(
            0,
            &format!("rollout-2026-12-26T10-00-00-{thread}_{}.jsonl", uuid(2)),
            &thread,
            fork.as_deref(),
            &[200, 260],
        );
        if zst {
            continuation = continuation.zst();
        }
        let codex = CodexHome::new();
        put(&codex.sessions, &[base.clone(), continuation.clone()]);
        let actual = rescan(&codex).0.input_tokens;
        let expected = control(opts(), WINDOW, &[base]) + control(opts(), WINDOW, &[continuation]);
        assert!(expected > 0, "fixture counts nothing");
        assert_eq!(actual, expected, "zst={zst} fork={}", fork.is_some());
    }
}

#[test]
fn a_plain_continuation_is_not_a_copy() {
    paginated_is_never_a_copy(false);
}

#[test]
fn a_compressed_continuation_is_not_a_copy() {
    paginated_is_never_a_copy(true);
}

#[test]
fn copies_on_other_days_settle_one_log_at_a_time() {
    let codex = CodexHome::new();
    let logs = [
        rollout(0, PARENT, SESSION, &[100, 150]),
        exact_copy(1, COPY, &rollout(0, PARENT, SESSION, &[100, 150])),
        exact_copy(
            2,
            "rollout-copy2.jsonl",
            &rollout(0, PARENT, SESSION, &[100, 150]),
        ),
    ];
    put(&codex.sessions, &logs);
    let expected = control(opts(), WINDOW, &logs[..1]);
    let mut totals = Vec::new();
    let mut incomplete = true;
    for _ in 0..3 {
        let mut options = opts();
        options.codex_candidate_limit = 1;
        let (summary, _, cache) = scan(options, WINDOW, &codex.dirs(), &codex.cache_root);
        totals.push(summary.input_tokens);
        incomplete = cache.codex_scan_incomplete;
    }
    assert_eq!(
        totals.last().copied(),
        Some(expected),
        "totals per scan {totals:?}"
    );
    assert!(!incomplete, "still incomplete after 3 scans");
}

#[test]
fn copies_settle_under_a_tiny_read_limit() {
    let codex = CodexHome::new();
    let logs = [
        rollout(0, PARENT, SESSION, &[100, 150]),
        exact_copy(1, COPY, &rollout(0, PARENT, SESSION, &[100, 150])),
    ];
    put(&codex.sessions, &logs);
    let expected = control(opts(), WINDOW, &logs[..1]);
    let mut totals = Vec::new();
    let mut incomplete = true;
    for _ in 0..4 {
        let mut options = opts();
        options.codex_max_scan_bytes_per_refresh = 1;
        let (summary, _, cache) = scan(options, WINDOW, &codex.dirs(), &codex.cache_root);
        totals.push(summary.input_tokens);
        incomplete = cache.codex_scan_incomplete;
    }
    assert_eq!(
        totals.last().copied(),
        Some(expected),
        "totals per scan {totals:?}"
    );
    assert!(!incomplete, "still incomplete after 4 scans");
}

#[test]
fn every_period_matches_a_fresh_scan() {
    let codex = CodexHome::new();
    let logs = [
        rollout(0, PARENT, SESSION, &[100, 150]),
        exact_copy(9, COPY, &rollout(0, PARENT, SESSION, &[100, 150])),
        exact_copy(
            40,
            "rollout-old-copy.jsonl",
            &rollout(0, PARENT, SESSION, &[100, 150]),
        ),
    ];
    put(&codex.sessions, &logs);
    for window in [
        Window::Days(7),
        Window::Days(30),
        Window::Days(90),
        Window::All,
    ] {
        let actual = scan(opts(), window, &codex.dirs(), &codex.cache_root)
            .0
            .input_tokens;
        assert_eq!(actual, control(opts(), window, &logs), "window {window:?}");
    }
}

#[test]
fn a_copy_of_an_oversized_log_changes_nothing() {
    let codex = CodexHome::new();
    let parent = rollout(0, PARENT, SESSION, &[100, 150]);
    let copy = rollout(0, COPY, SESSION, &[100]);
    put(&codex.sessions, &[parent.clone(), copy.clone()]);
    let cap = i64::try_from(parent.body.len() - 1).unwrap();
    let capped = || {
        let mut options = opts();
        options.codex_max_session_file_bytes = cap;
        options
    };
    let actual = scan(capped(), WINDOW, &codex.dirs(), &codex.cache_root)
        .0
        .input_tokens;
    assert_eq!(
        actual,
        control(capped(), WINDOW, std::slice::from_ref(&parent)),
        "longest log over the cap, control holds only it"
    );
}

#[test]
fn an_unreadable_log_does_not_hide_a_copy() {
    let codex = CodexHome::new();
    let logs = [
        rollout(0, PARENT, SESSION, &[100, 150]),
        rollout(0, "rollout-zcopy.jsonl", SESSION, &[100, 150]).zst(),
    ];
    put(&codex.sessions, &logs);
    std::fs::write(
        day_dir(&codex.sessions, 0).join("rollout-garbage.jsonl.zst"),
        b"not zstd at all",
    )
    .unwrap();
    let actual = rescan(&codex).0.input_tokens;
    assert_eq!(
        actual,
        control(opts(), WINDOW, &logs),
        "garbage zst beside a valid copy"
    );
}

#[test]
fn logs_that_differ_settle_under_a_tiny_read_limit() {
    let codex = CodexHome::new();
    let logs = [
        rollout(0, PARENT, SESSION, &[100, 150]),
        rollout(1, "rollout-differs.jsonl", SESSION, &[100, 160]),
    ];
    put(&codex.sessions, &logs);
    // Without a fork, logs that differ are both counted.
    let expected = 150 + 160;
    assert_eq!(control(opts(), WINDOW, &logs), expected);
    let mut totals = Vec::new();
    for _ in 0..12 {
        let mut options = opts();
        options.codex_max_scan_bytes_per_refresh = 1;
        totals.push(
            scan(options, WINDOW, &codex.dirs(), &codex.cache_root)
                .0
                .input_tokens,
        );
    }
    assert_eq!(
        totals.last().copied(),
        Some(expected),
        "totals per scan {totals:?}"
    );
}

#[test]
fn a_longer_archive_that_breaks_off_does_not_hide_a_readable_log() {
    let codex = CodexHome::new();
    let readable = rollout(0, PARENT, SESSION, &[100, 150]);
    let mut totals = vec![100, 150];
    totals.extend(200..4200);
    let longer = rollout(0, "rollout-damaged.jsonl", SESSION, &totals).zst();
    put(&codex.sessions, &[readable.clone(), longer.clone()]);
    let whole = longer.bytes();
    std::fs::write(longer.path(&codex.sessions), &whole[..whole.len() - 40]).unwrap();
    let expected = control(opts(), WINDOW, std::slice::from_ref(&readable));
    for pass in 0..3 {
        let (summary, stats, cache) = rescan(&codex);
        assert!(pass == 0 || stats.codex_bytes_read == 0, "pass {pass} read");
        assert!(cache.codex_session_copies.is_empty(), "pass {pass}");
        assert_eq!(summary.input_tokens, expected, "pass {pass}");
    }
}

#[test]
fn copies_point_at_the_longest_of_three_logs() {
    let codex = CodexHome::new();
    let logs = [
        rollout(0, "rollout-a.jsonl", SESSION, &[100]),
        rollout(0, "rollout-b.jsonl", SESSION, &[100, 150]),
        rollout(0, "rollout-c.jsonl", SESSION, &[100, 150, 180]),
    ];
    put(&codex.sessions, &logs);
    let longest = logs[2].path(&codex.sessions).to_string_lossy().to_string();
    let (summary, _, cache) = rescan(&codex);
    assert_eq!(summary.input_tokens, 180);
    assert_eq!(cache.codex_session_copies.len(), 2);
    assert!(
        cache
            .codex_session_copies
            .values()
            .all(|proof| proof.copy_of == longest)
    );
    assert_eq!(rescan(&codex).1.codex_bytes_read, 0);
}

#[test]
fn a_cache_cut_down_to_archives_forgets_what_was_compared() {
    let codex = CodexHome::new();
    let archive = rollout(0, "rollout-archive.jsonl", "other", &[70]).zst();
    let logs = [
        archive.clone(),
        rollout(0, PARENT, SESSION, &[100, 150]),
        rollout(0, COPY, SESSION, &[100, 150]),
        rollout(0, "rollout-x.jsonl", "differs", &[100]),
        rollout(0, "rollout-y.jsonl", "differs", &[200]).zst(),
    ];
    put(&codex.sessions, &logs);
    let (summary, _, cache) = rescan(&codex);
    assert_eq!(cache.codex_session_copies.len(), 1);
    assert_eq!(cache.codex_different_logs.len(), 1);
    let mut reduced = crate::cost_scanner::reduced_codex_cache(&cache).unwrap();
    assert!(reduced.codex_session_copies.is_empty());
    assert!(reduced.codex_different_logs.is_empty());
    JsonlScanner::save_cache(ProviderId::Codex, &mut reduced, Some(&codex.cache_root));
    assert_eq!(rescan(&codex).0.input_tokens, summary.input_tokens);
}

#[test]
fn a_damaged_archive_is_compared_again_once_it_is_whole() {
    let codex = CodexHome::new();
    let mut totals = vec![100, 150];
    totals.extend(200..4200);
    let readable = rollout(0, PARENT, SESSION, &totals);
    let archive = exact_copy(0, "rollout-damaged.jsonl", &readable).zst();
    put(&codex.sessions, &[readable.clone(), archive.clone()]);
    let whole = archive.bytes();
    std::fs::write(
        archive.path(&codex.sessions),
        &whole[..whole.len() * 9 / 10],
    )
    .unwrap();
    let limited = || {
        let mut options = opts();
        options.codex_max_scan_bytes_per_refresh =
            i64::try_from(readable.body.len()).unwrap() * 9 / 10;
        scan(options, WINDOW, &codex.dirs(), &codex.cache_root)
    };
    limited();
    // An ordinary pair of copies still gets its turn.
    let other = rollout(0, "rollout-other.jsonl", "other", &[70]);
    let pair = exact_copy(0, "rollout-other-copy.jsonl", &other);
    put(&codex.sessions, &[other.clone(), pair]);
    let settled = (0..6).any(|_| !limited().2.codex_scan_incomplete);
    assert!(settled, "still incomplete after 6 scans");
    let expected = control(opts(), WINDOW, &[readable, other]);
    let (summary, stats, cache) = rescan(&codex);
    assert_eq!(summary.input_tokens, expected);
    assert_eq!(stats.codex_bytes_read, 0);
    assert_eq!(cache.codex_session_copies.len(), 1);
    std::fs::write(archive.path(&codex.sessions), &whole).unwrap();
    let (summary, _, cache) = rescan(&codex);
    assert_eq!(summary.input_tokens, expected);
    assert_eq!(cache.codex_session_copies.len(), 2);
    assert!(cache.codex_different_logs.is_empty());
}
