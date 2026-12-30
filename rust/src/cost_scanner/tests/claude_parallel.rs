//! The parallel Claude replay must match the serial scan exactly: the same
//! records in the same order and the same per-file results, even when workers
//! parse files ahead of the replay.

use super::*;
use crate::cost_scanner::claude_incomplete::ClaudeIncompleteTracker;
use crate::cost_scanner::claude_pricing::ClaudeScanPricingResolver;
use crate::cost_scanner::claude_read_ahead::replay_in_order;
use crate::cost_scanner::claude_transcript_cache::wait_until_read;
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
    scan_paths_with(paths, workers, cancel, || {})
}

/// Like `scan_paths`, and runs `before_first` once, just before the first file is replayed.
fn scan_paths_with(
    paths: &[PathBuf],
    workers: usize,
    cancel: Option<&AtomicBool>,
    mut before_first: impl FnMut(),
) -> (Vec<String>, Vec<ClaudeFileScanResult>) {
    let cutoff = cutoff();
    let mut seen = HashSet::new();
    let mut pricing = ClaudeScanPricingResolver::default();
    let mut incomplete = ClaudeIncompleteTracker::default();
    let mut records = Vec::new();
    let mut results = Vec::new();
    let mut first = true;
    replay_in_order(paths, workers, cancel, |path| {
        if std::mem::take(&mut first) {
            before_first();
        }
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

/// A file that grows after read-ahead started.
fn grow_file(paths: &[PathBuf]) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&paths[3])
        .unwrap();
    writeln!(file, "{}", completed(70)).unwrap();
}

/// A file that shrinks after read-ahead started.
fn shrink_file(paths: &[PathBuf]) {
    std::fs::write(&paths[5], format!("{}\n", completed(15))).unwrap();
}

/// A file that disappears after read-ahead started.
fn delete_file(paths: &[PathBuf]) {
    std::fs::remove_file(&paths[6]).unwrap();
}

/// Applies `change` to the live tree while the parallel replay is running.
/// With `Some(index)`, the change waits until a read-ahead worker has parsed
/// that file, so the cache holds old contents when the ordered pass reaches it.
/// `None` applies the change before the ordered pass reads anything. The totals
/// must equal a serial scan of the changed tree, never a mix of old and new.
fn assert_live_change_matches_serial(change: fn(&[PathBuf]), cached_index: Option<usize>) {
    let live_dir = tempfile::tempdir().unwrap();
    let old_dir = tempfile::tempdir().unwrap();
    let new_dir = tempfile::tempdir().unwrap();
    let live_paths = write_tree(live_dir.path());
    let old_paths = write_tree(old_dir.path());
    let new_paths = write_tree(new_dir.path());
    change(&new_paths);

    let old = scan_paths(&old_paths, 1, None);
    let expected = scan_paths(&new_paths, 1, None);
    assert_ne!(old, expected, "the change must alter the scan");

    let live = scan_paths_with(&live_paths, 4, None, || {
        if let Some(index) = cached_index {
            wait_until_read(&live_paths[index]);
        }
        change(&live_paths);
    });
    assert_eq!(live, expected);
}

#[test]
fn grown_file_during_read_ahead_matches_serial_scan() {
    assert_live_change_matches_serial(grow_file, None);
    assert_live_change_matches_serial(grow_file, Some(3));
}

#[test]
fn shrunk_file_during_read_ahead_matches_serial_scan() {
    assert_live_change_matches_serial(shrink_file, None);
    assert_live_change_matches_serial(shrink_file, Some(5));
}

#[test]
fn deleted_file_during_read_ahead_matches_serial_scan() {
    assert_live_change_matches_serial(delete_file, None);
    assert_live_change_matches_serial(delete_file, Some(6));
}
