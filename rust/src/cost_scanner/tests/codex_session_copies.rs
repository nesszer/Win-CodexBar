//! Two files that hold the same session log are counted once.

use super::codex_archived_rollouts::{
    CodexHome, archive_as_zst, background_scan, explicit_scan, write_fork_pair, write_parent_copy,
};
use super::*;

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
