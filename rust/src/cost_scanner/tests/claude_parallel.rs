//! The parallel Claude replay must match the serial scan exactly: the same
//! records in the same order and the same per-file results, even when workers
//! parse files ahead of the replay.

use super::*;
use crate::cost_scanner::claude_incomplete::ClaudeIncompleteTracker;
use crate::cost_scanner::claude_pricing::ClaudeScanPricingResolver;
use crate::cost_scanner::claude_read_ahead::replay_in_order;
use chrono::{DateTime, TimeZone, Utc};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

const TS: &str = "2026-12-20T10:00:00Z";

fn completed(id: usize) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{TS}","requestId":"req_{id}","message":{{"id":"msg_{id}","model":"claude-sonnet-4-6","usage":{{"input_tokens":1000,"output_tokens":500}}}}}}"#
    )
}

fn cutoff() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2020, 1, 1, 0, 0, 0).unwrap()
}

/// Writes one tree under `root` and returns its files in visit order. Message
/// ids overlap between neighbouring files, so later files lose duplicates.
fn write_tree(root: &Path) -> Vec<PathBuf> {
    let project = root.join("projects").join("proj");
    std::fs::create_dir_all(&project).unwrap();
    let mut paths = Vec::new();
    let mut write = |name: &str, body: String| {
        let path = project.join(name);
        std::fs::write(&path, body).unwrap();
        paths.push(path);
    };
    for index in 0..12 {
        let lines: Vec<String> = (index * 3..index * 3 + 5).map(completed).collect();
        write(
            &format!("session-{index:02}.jsonl"),
            format!("{}\n", lines.join("\n")),
        );
    }
    write("empty.jsonl", String::new());
    write(
        "tail.jsonl",
        format!("{}\n{}", completed(40), &completed(41)[..40]),
    );
    write("locked.jsonl", format!("{}\n", completed(50)));
    write(
        "big.jsonl",
        format!(
            "{}\n",
            (2000..4000).map(completed).collect::<Vec<_>>().join("\n")
        ),
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            project.join("locked.jsonl"),
            std::fs::Permissions::from_mode(0o000),
        )
        .unwrap();
    }
    paths
}

/// Replays `paths` with `workers` threads and returns every record (Debug
/// text) and every per-file result, in replay order.
fn scan_paths(
    paths: &[PathBuf],
    workers: usize,
    cancel: Option<&AtomicBool>,
) -> (Vec<String>, Vec<ClaudeFileScanResult>) {
    let cutoff = cutoff();
    let mut seen = HashSet::new();
    let mut pricing = ClaudeScanPricingResolver::default();
    let mut incomplete = ClaudeIncompleteTracker::default();
    let mut records = Vec::new();
    let mut results = Vec::new();
    replay_in_order(paths, workers, cancel, |path| {
        let result = scan_claude_file_with_pricing(
            path,
            &cutoff,
            &mut seen,
            cancel,
            &mut pricing,
            &mut incomplete,
            |record| records.push(format!("{record:?}")),
        );
        results.push(result);
    });
    (records, results)
}

#[test]
fn parallel_replay_matches_serial_scan() {
    let serial_dir = tempfile::tempdir().unwrap();
    let parallel_dir = tempfile::tempdir().unwrap();
    let serial_paths = write_tree(serial_dir.path());
    let parallel_paths = write_tree(parallel_dir.path());

    let serial = scan_paths(&serial_paths, 1, None);
    let parallel = scan_paths(&parallel_paths, 4, None);

    assert!(!serial.0.is_empty());
    assert_eq!(serial, parallel);
}

#[test]
fn cancel_midway_stops_the_parallel_replay() {
    let dir = tempfile::tempdir().unwrap();
    let paths: Vec<PathBuf> = (0..20)
        .map(|index| {
            let path = dir.path().join(format!("session-{index:02}.jsonl"));
            std::fs::write(&path, format!("{}\n", completed(index))).unwrap();
            path
        })
        .collect();
    let cancel = AtomicBool::new(false);
    let mut replays = 0;

    replay_in_order(&paths, 3, Some(&cancel), |_| {
        replays += 1;
        if replays == 3 {
            cancel.store(true, Ordering::Relaxed);
        }
    });

    assert_eq!(replays, 3);
}

#[test]
fn two_parallel_scans_at_once_match_serial() {
    let baseline_dir = tempfile::tempdir().unwrap();
    let shared_dir = tempfile::tempdir().unwrap();
    let baseline_paths = write_tree(baseline_dir.path());
    let shared_paths = write_tree(shared_dir.path());
    let expected = scan_paths(&baseline_paths, 1, None);

    let (first, second) = std::thread::scope(|scope| {
        let first = scope.spawn(|| scan_paths(&shared_paths, 4, None));
        let second = scope.spawn(|| scan_paths(&shared_paths, 4, None));
        (first.join().unwrap(), second.join().unwrap())
    });

    assert_eq!(first, expected);
    assert_eq!(second, expected);
}
