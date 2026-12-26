//! Two files that hold the same session log are counted once.

use super::codex_archived_rollouts::{
    CodexHome, archive_as_zst, background_scan, explicit_scan, write_fork_pair, write_parent_copy,
};
use super::support::partition_dir;
use super::*;
use chrono::Local;

const PARENT_ONLY: u64 = 150;
const PARENT_AND_FORK: u64 = 180;
/// The longer log goes on to 500.
const LONGER_PARENT: i64 = 500;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fork {
    None,
    Live,
    Archived,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Scan {
    Explicit,
    Background,
}

impl Scan {
    fn total(self, codex: &CodexHome) -> u64 {
        self.run(codex).0.input_tokens
    }

    fn run(self, codex: &CodexHome) -> (CostSummary, CostScanStats, CostUsageCache) {
        let scan = match self {
            Self::Explicit => explicit_scan,
            Self::Background => background_scan,
        };
        scan(90, &codex.dirs(), &codex.cache_root)
    }
}

struct Logs {
    codex: CodexHome,
    parent: PathBuf,
    copy: PathBuf,
    fork_at: DateTime<Utc>,
    alone: u64,
}

fn logs(fork: Fork) -> Logs {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    match fork {
        Fork::None => std::fs::remove_file(&child).unwrap(),
        Fork::Live => {}
        Fork::Archived => archive_as_zst(&codex, &child),
    }
    Logs {
        copy: parent.with_file_name("rollout-parent-copy.jsonl"),
        alone: if fork == Fork::None {
            PARENT_ONLY
        } else {
            PARENT_AND_FORK
        },
        codex,
        parent,
        fork_at,
    }
}

/// One more usage line for `parent-session`, at a running total of 500.
fn later_line(logs: &Logs) -> String {
    let scratch = tempfile::tempdir().unwrap();
    let path = write_codex_fork_session_fixture(
        scratch.path(),
        "rollout-later.jsonl",
        "parent-session",
        None,
        logs.fork_at,
        logs.fork_at + Duration::minutes(5),
        &[LONGER_PARENT],
    );
    let body = std::fs::read_to_string(path).unwrap();
    format!("{}\n", body.lines().last().unwrap())
}

fn append(path: &Path, text: &str) {
    let mut body = std::fs::read_to_string(path).unwrap();
    body.push_str(text);
    std::fs::write(path, body).unwrap();
}

fn every_case(check: impl Fn(Fork, Scan, bool)) {
    for fork in [Fork::None, Fork::Live, Fork::Archived] {
        for scan in [Scan::Explicit, Scan::Background] {
            for scanned_before in [false, true] {
                check(fork, scan, scanned_before);
            }
        }
    }
}

#[test]
fn an_exact_copy_is_counted_once() {
    every_case(|fork, scan, scanned_before| {
        let logs = logs(fork);
        let case = format!("{fork:?} {scan:?} scanned before: {scanned_before}");
        if scanned_before {
            assert_eq!(scan.total(&logs.codex), logs.alone, "{case}");
        }
        std::fs::copy(&logs.parent, &logs.copy).unwrap();
        for pass in 0..3 {
            let (summary, _, cache) = scan.run(&logs.codex);
            assert_eq!(summary.input_tokens, logs.alone, "{case} pass {pass}");
            assert!(!cache.codex_scan_incomplete, "{case} pass {pass}");
            assert_eq!(cache.codex_session_copies.len(), 1, "{case} pass {pass}");
        }
        let (_, _, cache) = scan.run(&logs.codex);
        std::fs::remove_file(cache.codex_session_copies.keys().next().unwrap()).unwrap();
        let (summary, _, cache) = scan.run(&logs.codex);
        assert_eq!(summary.input_tokens, logs.alone, "{case} copy removed");
        assert!(cache.codex_session_copies.is_empty(), "{case} copy removed");
    });
}

#[test]
fn the_remaining_copy_is_counted_when_the_counted_log_goes() {
    every_case(|fork, scan, scanned_before| {
        let logs = logs(fork);
        let case = format!("{fork:?} {scan:?} scanned before: {scanned_before}");
        if scanned_before {
            scan.total(&logs.codex);
        }
        std::fs::copy(&logs.parent, &logs.copy).unwrap();
        let (_, _, cache) = scan.run(&logs.codex);
        let kept = cache.codex_session_copies.values().next().unwrap();
        std::fs::remove_file(&kept.copy_of).unwrap();
        for pass in 0..3 {
            assert_eq!(scan.total(&logs.codex), logs.alone, "{case} pass {pass}");
        }
        assert_eq!(Scan::Explicit.total(&logs.codex), logs.alone, "{case} last");
    });
}

#[test]
fn the_longer_of_two_logs_is_counted() {
    for scan in [Scan::Explicit, Scan::Background] {
        for scanned_before in [false, true] {
            let logs = logs(Fork::None);
            if scanned_before {
                scan.total(&logs.codex);
            }
            std::fs::copy(&logs.parent, &logs.copy).unwrap();
            append(&logs.copy, &later_line(&logs));
            for pass in 0..2 {
                assert_eq!(
                    scan.total(&logs.codex),
                    LONGER_PARENT.unsigned_abs(),
                    "{scan:?} scanned before: {scanned_before} pass {pass}"
                );
            }
        }
    }
}

#[test]
fn a_fork_starts_from_the_longer_of_two_parent_logs() {
    every_case(|fork, scan, scanned_before| {
        let logs = logs(fork);
        let case = format!("{fork:?} {scan:?} scanned before: {scanned_before}");
        if scanned_before {
            scan.total(&logs.codex);
        }
        // The copy stops before the last usage line, where the fork starts.
        let body = std::fs::read_to_string(&logs.parent).unwrap();
        let (shorter, _) = body.trim_end().rsplit_once('\n').unwrap();
        std::fs::write(&logs.copy, format!("{shorter}\n")).unwrap();
        for pass in 0..2 {
            assert_eq!(scan.total(&logs.codex), logs.alone, "{case} pass {pass}");
        }
    });
}

#[test]
fn the_counted_log_and_then_its_copy_can_grow() {
    let logs = logs(Fork::None);
    std::fs::copy(&logs.parent, &logs.copy).unwrap();
    let (_, _, cache) = Scan::Explicit.run(&logs.codex);
    let (copy, proof) = cache.codex_session_copies.iter().next().unwrap();
    let (copy, counted) = (PathBuf::from(copy), PathBuf::from(&proof.copy_of));

    append(&counted, &later_line(&logs));
    assert_eq!(
        Scan::Explicit.total(&logs.codex),
        LONGER_PARENT.unsigned_abs()
    );

    // The copy catches up and then goes on alone.
    append(&copy, &later_line(&logs));
    assert_eq!(
        Scan::Explicit.total(&logs.codex),
        LONGER_PARENT.unsigned_abs()
    );
    append(&copy, &later_line(&logs).replace("500", "700"));
    assert_eq!(Scan::Explicit.total(&logs.codex), 700);
    assert_eq!(Scan::Explicit.total(&logs.codex), 700);
}

#[test]
fn an_archived_copy_is_counted_once() {
    for scanned_before in [false, true] {
        let logs = logs(Fork::Live);
        std::fs::copy(&logs.parent, &logs.copy).unwrap();
        if scanned_before {
            Scan::Explicit.total(&logs.codex);
        }
        archive_as_zst(&logs.codex, &logs.copy);
        for pass in 0..2 {
            assert_eq!(
                Scan::Explicit.total(&logs.codex),
                logs.alone,
                "scanned before: {scanned_before} pass {pass}"
            );
        }
    }
}

#[test]
fn three_copies_are_counted_once() {
    let logs = logs(Fork::Live);
    std::fs::copy(&logs.parent, &logs.copy).unwrap();
    std::fs::copy(&logs.parent, logs.parent.with_file_name("rollout-a.jsonl")).unwrap();
    for _ in 0..2 {
        let (summary, _, cache) = Scan::Explicit.run(&logs.codex);
        assert_eq!(summary.input_tokens, logs.alone);
        assert_eq!(cache.codex_session_copies.len(), 2);
    }
}

#[test]
fn a_known_copy_is_not_read_again() {
    let logs = logs(Fork::Live);
    std::fs::copy(&logs.parent, &logs.copy).unwrap();
    let (_, first, _) = Scan::Explicit.run(&logs.codex);
    assert!(first.codex_bytes_read > 0);
    let (_, second, _) = Scan::Explicit.run(&logs.codex);
    assert_eq!(second.codex_bytes_read, 0);
    assert!(second.codex_metadata_read_paths.is_empty());
}

#[test]
fn copies_an_older_version_counted_twice_are_counted_once() {
    let logs = logs(Fork::None);
    std::fs::copy(&logs.parent, &logs.copy).unwrap();
    let (_, _, mut cache) = Scan::Explicit.run(&logs.codex);
    let (copy, proof) = cache.codex_session_copies.pop_first().unwrap();
    let mut entry = cache.files[&proof.copy_of].clone();
    entry.codex_file_identity = proof.stamp.file_identity;
    entry.mtime_unix_ms = proof.stamp.mtime_unix_ms;
    cache.files.insert(copy, entry);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&logs.codex.cache_root));
    assert_eq!(Scan::Background.total(&logs.codex), PARENT_ONLY);
}

#[test]
fn a_cancelled_scan_drops_nothing() {
    let logs = logs(Fork::Live);
    Scan::Explicit.total(&logs.codex);
    std::fs::copy(&logs.parent, &logs.copy).unwrap();
    let cancel = AtomicBool::new(true);
    let (_, _, cache) = CostScanner::new(90)
        .with_cache_root(&logs.codex.cache_root)
        .with_sessions_dirs(logs.codex.dirs())
        .with_options(CostScanOptions::app_driven())
        .scan_codex_detailed_with_cache(Some(&cancel));
    assert_eq!(cache.files.len(), 2);
    assert_eq!(Scan::Explicit.total(&logs.codex), logs.alone);
}

#[test]
fn logs_that_differ_still_fail_closed() {
    let logs = logs(Fork::Live);
    write_parent_copy(&logs.codex, logs.fork_at);
    for _ in 0..2 {
        let (summary, _, cache) = Scan::Explicit.run(&logs.codex);
        assert_eq!(summary.input_tokens, 0);
        assert!(cache.codex_session_copies.is_empty());
    }
}

#[test]
fn a_fork_follows_when_a_longer_parent_log_turns_up_later() {
    every_case(|fork, scan, scanned_before| {
        if fork == Fork::None {
            return;
        }
        let logs = logs(fork);
        let case = format!("{fork:?} {scan:?} {scanned_before}");
        let whole = std::fs::read_to_string(&logs.parent).unwrap();
        let (shorter, _) = whole.trim_end().rsplit_once('\n').unwrap();
        std::fs::write(&logs.parent, format!("{shorter}\n")).unwrap();
        scan.total(&logs.codex);
        std::fs::write(&logs.copy, &whole).unwrap();
        for pass in 0..3 {
            assert_eq!(scan.total(&logs.codex), logs.alone, "{case} pass {pass}");
        }
    });
}

#[test]
fn a_copy_the_byte_budget_leaves_uncompared_is_not_counted_yet() {
    let codex = CodexHome::new();
    let at = recent_codex_fixture_time();
    let write = |name: &str, session: &str, totals: &[i64]| {
        write_codex_fork_session_fixture(&codex.sessions, name, session, None, at, at, totals)
    };
    let rising: Vec<i64> = (1..=100).collect();
    let large = write("rollout-a1.jsonl", "a", &rising);
    write("rollout-a2.jsonl", "a", &rising);
    write("rollout-b1.jsonl", "b", &[1000]);
    write("rollout-b2.jsonl", "b", &[1000]);
    let size = std::fs::metadata(large).unwrap().len();
    let scan = || {
        CostScanner::new(90)
            .with_cache_root(&codex.cache_root)
            .with_sessions_dirs(codex.dirs())
            .with_options(CostScanOptions {
                codex_max_scan_bytes_per_refresh: i64::try_from(size * 2).unwrap(),
                ..CostScanOptions::app_driven()
            })
            .scan_codex_detailed_with_cache(None)
    };
    let mut totals = Vec::new();
    let cache = loop {
        let (summary, _, cache) = scan();
        totals.push(summary.input_tokens);
        if !cache.codex_scan_incomplete || totals.len() == 8 {
            break cache;
        }
    };
    assert!(!cache.codex_scan_incomplete, "{totals:?}");
    assert!(totals.len() > 1, "the budget left nothing uncompared");
    assert!(totals.iter().all(|total| *total <= 1100), "{totals:?}");
    assert_eq!(totals.last(), Some(&1100), "{totals:?}");
    assert_eq!(cache.codex_session_copies.len(), 2);
}

#[test]
fn a_copy_of_a_grown_log_outside_the_window_is_counted() {
    let logs = logs(Fork::None);
    let old_day = (Local::now() - Duration::days(20)).date_naive();
    let old_dir = partition_dir(&logs.codex.sessions, old_day);
    std::fs::create_dir_all(&old_dir).unwrap();
    let old = old_dir.join("rollout-old.jsonl");
    std::fs::rename(&logs.parent, &old).unwrap();
    let total = |days| {
        explicit_scan(days, &logs.codex.dirs(), &logs.codex.cache_root)
            .0
            .input_tokens
    };
    assert_eq!(total(90), PARENT_ONLY);
    append(&old, &later_line(&logs));
    std::fs::copy(&old, &logs.copy).unwrap();
    for days in [7, 7, 90, 7] {
        assert_eq!(total(days), LONGER_PARENT.unsigned_abs(), "{days} days");
    }
}

#[test]
fn archived_logs_that_differ_are_compared_once() {
    let logs = logs(Fork::None);
    std::fs::copy(&logs.parent, &logs.copy).unwrap();
    append(&logs.parent, &later_line(&logs));
    append(&logs.copy, &later_line(&logs).replace("500", "700"));
    archive_as_zst(&logs.codex, &logs.parent);
    archive_as_zst(&logs.codex, &logs.copy);
    let (first, _, cache) = Scan::Explicit.run(&logs.codex);
    assert_eq!(cache.codex_different_logs.len(), 1);
    assert_eq!(first.input_tokens, 500 + 700, "without a fork both count");
    for _ in 0..2 {
        let (summary, stats, cache) = Scan::Explicit.run(&logs.codex);
        assert_eq!(summary.input_tokens, first.input_tokens);
        assert_eq!(stats.codex_bytes_read, 0);
        assert_eq!(cache.codex_different_logs.len(), 1);
    }
}

/// Move a log into the folder of 20 days ago, outside a 7-day scan.
fn move_out_of_window(codex: &CodexHome, path: &Path) -> PathBuf {
    let day = (Local::now() - Duration::days(20)).date_naive();
    let dir = partition_dir(&codex.sessions, day);
    std::fs::create_dir_all(&dir).unwrap();
    let old = dir.join(path.file_name().unwrap());
    std::fs::rename(path, &old).unwrap();
    old
}

fn scan_with_limit(
    codex: &CodexHome,
    days: u32,
    app_driven: bool,
    byte_limit: Option<i64>,
) -> (u64, CostUsageCache) {
    let mut options = if app_driven {
        CostScanOptions::app_driven()
    } else {
        CostScanOptions {
            refresh_min_interval_secs: 0,
            ..CostScanOptions::default()
        }
    };
    if let Some(limit) = byte_limit {
        options.codex_max_scan_bytes_per_refresh = limit;
    }
    let (summary, _, cache) = CostScanner::new(days)
        .with_cache_root(&codex.cache_root)
        .with_sessions_dirs(codex.dirs())
        .with_options(options)
        .scan_codex_detailed_with_cache(None);
    (summary.input_tokens, cache)
}

/// Scan 7 days once under a one-byte limit, then without one. No pass may call
/// a wrong total complete.
fn assert_settles_after_a_limited_scan(codex: &CodexHome, expected: u64, case: &str) {
    for app_driven in [true, false] {
        let (total, cache) = scan_with_limit(codex, 7, app_driven, Some(1));
        assert!(
            cache.codex_scan_incomplete || total == expected,
            "{case} limited: {total} reported complete"
        );
    }
    for pass in 0..2 {
        let (total, cache) = scan_with_limit(codex, 7, true, None);
        assert_eq!(total, expected, "{case} pass {pass}");
        assert!(!cache.codex_scan_incomplete, "{case} pass {pass}");
    }
}

/// A fork outside the 7-day window whose parent has a longer log inside it,
/// after a 90-day and a 7-day scan that saw only the shorter one.
fn fork_outside_the_window() -> (CodexHome, PathBuf, PathBuf) {
    let codex = CodexHome::new();
    let (parent, child) = write_fork_pair(&codex.sessions, recent_codex_fixture_time());
    move_out_of_window(&codex, &child);
    let whole = std::fs::read_to_string(&parent).unwrap();
    let (shorter, _) = whole.trim_end().rsplit_once('\n').unwrap();
    std::fs::write(&parent, format!("{shorter}\n")).unwrap();
    let before = scan_with_limit(&codex, 90, true, None).0;
    assert_eq!(scan_with_limit(&codex, 7, true, None).0, before);
    let copy = parent.with_file_name("rollout-parent-copy.jsonl");
    std::fs::write(&copy, whole).unwrap();
    (codex, parent, copy)
}

fn assert_wide_scan_counts_the_fork(codex: &CodexHome) {
    let (total, cache) = scan_with_limit(codex, 90, true, None);
    assert_eq!(total, PARENT_AND_FORK);
    assert!(!cache.codex_scan_incomplete);
}

#[test]
fn a_fork_outside_the_window_waits_for_a_wider_scan() {
    let (codex, ..) = fork_outside_the_window();
    assert_settles_after_a_limited_scan(&codex, PARENT_ONLY, "fork");
    assert_wide_scan_counts_the_fork(&codex);
}

#[test]
fn a_missing_sessions_folder_does_not_lose_a_fork_outside_the_window() {
    let (codex, ..) = fork_outside_the_window();
    scan_with_limit(&codex, 7, true, Some(1));
    let away = codex.sessions.with_file_name("away");
    std::fs::rename(&codex.sessions, &away).unwrap();
    scan_with_limit(&codex, 7, true, None);
    std::fs::rename(&away, &codex.sessions).unwrap();
    assert_settles_after_a_limited_scan(&codex, PARENT_ONLY, "folder back");
    assert_wide_scan_counts_the_fork(&codex);
}

#[test]
fn a_fork_outside_the_window_settles_when_its_parent_is_deleted() {
    let (codex, parent, copy) = fork_outside_the_window();
    scan_with_limit(&codex, 7, true, Some(1));
    std::fs::remove_file(parent).unwrap();
    std::fs::remove_file(copy).unwrap();
    assert_settles_after_a_limited_scan(&codex, 0, "parent deleted");
}

#[test]
fn a_fork_outside_the_window_settles_with_an_archived_parent() {
    let (codex, _, copy) = fork_outside_the_window();
    archive_as_zst(&codex, &copy);
    for pass in 0..2 {
        let (total, cache) = scan_with_limit(&codex, 7, true, None);
        assert_eq!(total, PARENT_ONLY, "pass {pass}");
        assert!(!cache.codex_scan_incomplete, "pass {pass}");
    }
    // An archive gives a fork read for the first time no baseline.
    let (total, cache) = scan_with_limit(&codex, 90, true, None);
    assert_eq!(total, PARENT_ONLY);
    assert!(cache.codex_scan_incomplete);
}

#[test]
fn a_grown_log_outside_the_window_gives_way_to_its_copy() {
    let logs = logs(Fork::None);
    let old = move_out_of_window(&logs.codex, &logs.parent);
    assert_eq!(scan_with_limit(&logs.codex, 90, true, None).0, PARENT_ONLY);
    append(&old, &later_line(&logs));
    std::fs::copy(&old, &logs.copy).unwrap();
    assert_settles_after_a_limited_scan(&logs.codex, LONGER_PARENT.unsigned_abs(), "counted log");
}

#[test]
fn a_known_copy_counts_when_its_grown_log_was_not_read_again() {
    let logs = logs(Fork::None);
    let old = move_out_of_window(&logs.codex, &logs.parent);
    scan_with_limit(&logs.codex, 90, true, None);
    append(&old, &later_line(&logs));
    std::fs::copy(&old, &logs.copy).unwrap();
    // The limit is spent on comparing the logs.
    let cache = scan_with_limit(&logs.codex, 90, true, Some(1)).1;
    assert_eq!(cache.codex_session_copies.len(), 1);
    assert!(cache.codex_scan_incomplete);
    assert_settles_after_a_limited_scan(&logs.codex, LONGER_PARENT.unsigned_abs(), "known copy");
}

/// The only file below the 20-day-old folder.
fn log_outside_the_window(codex: &CodexHome) -> PathBuf {
    let day = (Local::now() - Duration::days(20)).date_naive();
    let mut logs = std::fs::read_dir(partition_dir(&codex.sessions, day)).unwrap();
    logs.next().unwrap().unwrap().path()
}

#[test]
fn a_fork_whose_log_is_away_when_its_parent_grows_is_read_again() {
    for app_driven in [true, false] {
        let (codex, ..) = fork_outside_the_window();
        let fork = log_outside_the_window(&codex);
        let away = codex.sessions.with_file_name("away.jsonl");
        std::fs::rename(&fork, &away).unwrap();
        assert_eq!(scan_with_limit(&codex, 7, app_driven, None).0, PARENT_ONLY);
        std::fs::rename(&away, &fork).unwrap();
        assert_settles_after_a_limited_scan(&codex, PARENT_ONLY, "log back");
        assert_wide_scan_counts_the_fork(&codex);
    }
}

#[test]
fn a_copy_replaces_a_log_that_is_gone_from_outside_the_window() {
    for app_driven in [true, false] {
        let logs = logs(Fork::None);
        std::fs::copy(&logs.parent, &logs.copy).unwrap();
        let copy = std::fs::read(&logs.copy).unwrap();
        std::fs::remove_file(&logs.copy).unwrap();
        let old = move_out_of_window(&logs.codex, &logs.parent);
        assert_eq!(scan_with_limit(&logs.codex, 90, true, None).0, PARENT_ONLY);
        std::fs::remove_file(old).unwrap();
        std::fs::write(&logs.copy, copy).unwrap();
        let total = scan_with_limit(&logs.codex, 7, app_driven, None).0;
        assert_eq!(total, PARENT_ONLY, "app driven: {app_driven}");
        assert_settles_after_a_limited_scan(&logs.codex, PARENT_ONLY, "gone");
    }
}

/// An older version counted both copies. The first scan spends its limit on
/// the logs of another session.
#[test]
fn copies_outside_the_window_that_stay_uncompared_are_not_counted_twice() {
    let logs = logs(Fork::None);
    for (name, session) in [("rollout-a", "a-session"), ("rollout-z", "z-session")] {
        let path = write_codex_fork_session_fixture(
            &logs.codex.sessions,
            &format!("{name}.jsonl"),
            session,
            None,
            logs.fork_at,
            logs.fork_at,
            &[1000],
        );
        let copy = path.with_file_name(format!("{name}-copy.jsonl"));
        std::fs::copy(&path, &copy).unwrap();
        move_out_of_window(&logs.codex, &path);
        move_out_of_window(&logs.codex, &copy);
    }
    let expected = 2000 + PARENT_ONLY;
    let (total, mut cache) = scan_with_limit(&logs.codex, 90, true, None);
    assert_eq!(total, expected);
    for (path, copy) in std::mem::take(&mut cache.codex_session_copies) {
        let mut usage = cache.files[&copy.copy_of].clone();
        usage.codex_file_identity = copy.stamp.file_identity;
        usage.mtime_unix_ms = copy.stamp.mtime_unix_ms;
        cache.files.insert(path, usage);
    }
    assert_eq!(cache.files.len(), 5);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&logs.codex.cache_root));
    for pass in 0..3 {
        let (total, cache) = scan_with_limit(&logs.codex, 7, true, Some(1));
        assert!(
            cache.codex_scan_incomplete || total == expected,
            "pass {pass}: {total} reported complete"
        );
    }
    let (total, cache) = scan_with_limit(&logs.codex, 90, true, None);
    assert_eq!(total, expected);
    assert!(!cache.codex_scan_incomplete);
}
