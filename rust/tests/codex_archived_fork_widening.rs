//! Archived Codex forks keep their usage when the cost lookback window widens.

use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use codexbar_base::core::CostScanOptions;
use codexbar_base::cost_scanner::{CostScanStats, CostScanner, CostSummary};
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn local_noon(days_ago: i64) -> DateTime<Utc> {
    let day = Local::now().date_naive() - Duration::days(days_ago);
    Local
        .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
        .earliest()
        .unwrap()
        .with_timezone(&Utc)
}

fn partition_dir(sessions: &Path, day: NaiveDate) -> PathBuf {
    sessions
        .join(day.format("%Y").to_string())
        .join(day.format("%m").to_string())
        .join(day.format("%d").to_string())
}

fn write_plain(sessions: &Path, name: &str, at: DateTime<Utc>, body: &str) -> PathBuf {
    let path = partition_dir(sessions, at.with_timezone(&Local).date_naive()).join(name);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, body).unwrap();
    path
}

fn token_line(at: DateTime<Utc>, input: u64) -> String {
    json!({
        "timestamp": at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": {
                "model": "gpt-5",
                "total_token_usage": {
                    "input_tokens": input,
                    "cached_input_tokens": 0,
                    "output_tokens": 5
                }
            }
        }
    })
    .to_string()
}

fn write_standalone(sessions: &Path, name: &str, at: DateTime<Utc>, input: u64) -> PathBuf {
    let body = format!("{}\n", token_line(at, input));
    write_plain(sessions, name, at, &body)
}

fn write_fork_session(
    sessions: &Path,
    name: &str,
    session_id: &str,
    parent_id: Option<&str>,
    fork_at: DateTime<Utc>,
    token_start: DateTime<Utc>,
    totals: &[u64],
) -> PathBuf {
    let mut body = format!(
        "{{\"type\":\"session_meta\",\"timestamp\":\"{}\",\"payload\":{{\"session_id\":\"{}\"",
        fork_at.to_rfc3339(),
        session_id
    );
    if let Some(parent_id) = parent_id {
        body.push_str(&format!(",\"forked_from_id\":\"{parent_id}\""));
    }
    body.push_str("}}\n");

    for (index, total) in totals.iter().enumerate() {
        let timestamp = (token_start
            + Duration::seconds(i64::try_from(index).expect("fixture index fits i64")))
        .to_rfc3339();
        let line = json!({
            "timestamp": timestamp,
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": {
                    "model": "gpt-5",
                    "total_token_usage": {
                        "input_tokens": total,
                        "cached_input_tokens": 0,
                        "output_tokens": 5
                    }
                }
            }
        });
        body.push_str(&line.to_string());
        body.push('\n');
    }
    write_plain(sessions, name, fork_at, &body)
}

fn write_parent_with_forks(
    sessions: &Path,
    fork_at: DateTime<Utc>,
    children: usize,
) -> Vec<PathBuf> {
    let mut paths = Vec::with_capacity(children + 1);
    paths.push(write_fork_session(
        sessions,
        "parent.jsonl",
        "parent-id",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[100, 150],
    ));
    for index in 0..children {
        paths.push(write_fork_session(
            sessions,
            &format!("child-{index}.jsonl"),
            &format!("child-{index}"),
            Some("parent-id"),
            fork_at,
            fork_at + Duration::seconds(1),
            &[150, 180],
        ));
    }
    paths
}

/// Compress the plain rollout to its `.jsonl.zst` twin, dated `at`, and remove
/// the plain file.
fn archive(plain: &Path, at: DateTime<Utc>) {
    let body = fs::read(plain).unwrap();
    let zst = ruzstd::encoding::compress_to_vec(
        body.as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let zst_path = PathBuf::from(format!("{}.zst", plain.display()));
    fs::write(&zst_path, zst).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&zst_path)
        .unwrap()
        .set_modified(SystemTime::from(at.min(Utc::now())))
        .unwrap();
    fs::remove_file(plain).unwrap();
}

fn scan(
    days: u32,
    sessions: &Path,
    cache_root: &Path,
    limit: Option<usize>,
) -> (CostSummary, CostScanStats) {
    let mut options = CostScanOptions::app_driven();
    if let Some(limit) = limit {
        options.codex_candidate_limit = limit;
    }
    CostScanner::new(days)
        .with_options(options)
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .scan_codex_detailed(None)
}

#[test]
fn archived_forks_survive_widening_from_7_to_8_to_9_and_30_days() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let paths = write_parent_with_forks(&sessions, fork_at, 6);
    write_standalone(&sessions, "standalone-7d.jsonl", local_noon(7), 200);

    let seven = scan(7, &sessions, &cache_root, None).0;
    assert_eq!(seven.input_tokens, 330);

    for path in &paths {
        archive(path, fork_at);
    }

    let seven_archived = scan(7, &sessions, &cache_root, None).0;
    assert_eq!(seven_archived.input_tokens, 330);

    let eight = scan(8, &sessions, &cache_root, None).0;
    assert_eq!(eight.input_tokens, 530);
    assert!(eight.history_coverage_established);

    assert_eq!(scan(9, &sessions, &cache_root, None).0.input_tokens, 530);
    assert_eq!(scan(30, &sessions, &cache_root, None).0.input_tokens, 530);
    assert_eq!(scan(7, &sessions, &cache_root, None).0.input_tokens, 330);
    assert_eq!(scan(8, &sessions, &cache_root, None).0.input_tokens, 530);
}

#[test]
fn archived_forks_converge_when_widening_with_small_candidate_limit() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let paths = write_parent_with_forks(&sessions, fork_at, 6);

    let seven = scan(7, &sessions, &cache_root, None).0;
    assert_eq!(seven.input_tokens, 330);
    for path in &paths {
        archive(path, fork_at);
    }

    let mut converged = None;
    for pass in 1..=5 {
        let (summary, stats) = scan(8, &sessions, &cache_root, Some(4));
        if stats.files_deferred == 0 && summary.history_coverage_established {
            converged = Some((pass, summary));
            break;
        }
    }
    let (pass, summary) =
        converged.expect("8-day widening with candidate limit 4 must converge within 5 passes");
    assert!(pass <= 5);
    assert_eq!(summary.input_tokens, 330);

    let (_, stats) = scan(8, &sessions, &cache_root, Some(4));
    assert_eq!(
        stats.files_parsed, 0,
        "already-decoded archived forks were parsed again"
    );
}

#[test]
fn archived_fork_with_deleted_parent_survives_widening() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let mut paths = write_parent_with_forks(&sessions, fork_at, 1);
    let child = paths.pop().unwrap();
    let parent = paths.pop().unwrap();

    let seven = scan(7, &sessions, &cache_root, None).0;
    assert_eq!(seven.input_tokens, 180);

    fs::remove_file(&parent).unwrap();
    archive(&child, fork_at);

    let reconciled = scan(7, &sessions, &cache_root, None).0;
    assert_eq!(reconciled.input_tokens, 30);

    let eight = scan(8, &sessions, &cache_root, None).0;
    assert_eq!(eight.input_tokens, 30);
    assert!(eight.history_coverage_established);
}

#[test]
fn widening_that_discovers_conflicting_parent_does_not_bill_archived_fork() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let mut paths = write_parent_with_forks(&sessions, fork_at, 1);
    let child = paths.pop().unwrap();
    let parent = paths.pop().unwrap();

    let seven = scan(7, &sessions, &cache_root, None).0;
    assert_eq!(seven.input_tokens, 180);

    archive(&parent, fork_at);
    archive(&child, fork_at);

    let old = local_noon(8);
    write_fork_session(
        &sessions,
        "parent-copy.jsonl",
        "parent-id",
        None,
        old,
        old,
        &[50],
    );

    let ten = scan(10, &sessions, &cache_root, None).0;
    assert_eq!(ten.input_tokens, 0);
}
