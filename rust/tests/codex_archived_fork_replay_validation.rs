//! Widening the Codex cost lookback revalidates archived fork baselines.

use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};
use codexbar_base::core::CostScanOptions;
use codexbar_base::cost_scanner::{CostScanStats, CostScanner, CostSummary};
use serde_json::{Value, json};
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

fn token_line(at: DateTime<Utc>, total: [u64; 3], last: Option<[u64; 3]>) -> String {
    let mut info = json!({
        "model": "gpt-5",
        "total_token_usage": {
            "input_tokens": total[0],
            "cached_input_tokens": total[1],
            "output_tokens": total[2]
        }
    });
    if let Some(last) = last {
        info["last_token_usage"] = json!({
            "input_tokens": last[0],
            "cached_input_tokens": last[1],
            "output_tokens": last[2]
        });
    }
    json!({
        "timestamp": at.to_rfc3339(),
        "type": "event_msg",
        "payload": {
            "type": "token_count",
            "info": info
        }
    })
    .to_string()
}

fn fork_payload(session_id: &str, parent_id: Option<&str>) -> Value {
    let mut payload = json!({"session_id": session_id});
    if let Some(parent_id) = parent_id {
        payload["forked_from_id"] = json!(parent_id);
    }
    payload
}

fn paginated_payload(session_id: &str, parent_id: &str, history_base_thread_id: &str) -> Value {
    json!({
        "id": session_id,
        "session_id": session_id,
        "forked_from_id": parent_id,
        "history_mode": "paginated",
        "history_base": {"thread_id": history_base_thread_id}
    })
}

type TokenRow = (DateTime<Utc>, [u64; 3], Option<[u64; 3]>);

fn write_session(
    sessions: &Path,
    name: &str,
    meta_at: DateTime<Utc>,
    payload: Value,
    rows: &[TokenRow],
) -> PathBuf {
    let mut body = format!(
        "{}\n",
        json!({
            "type": "session_meta",
            "timestamp": meta_at.to_rfc3339(),
            "payload": payload
        })
    );
    for (at, total, last) in rows {
        body.push_str(&token_line(*at, *total, *last));
        body.push('\n');
    }
    write_plain(sessions, name, meta_at, &body)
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

fn scan(days: u32, sessions: &Path, cache_root: &Path) -> (CostSummary, CostScanStats) {
    CostScanner::new(days)
        .with_options(CostScanOptions::app_driven())
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .scan_codex_detailed(None)
}

#[test]
fn replaced_archived_fork_with_contradicting_pre_fork_row_is_rejected_on_widening() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", None),
        &[(fork_at - Duration::minutes(5), [100, 0, 5], None)],
    );
    let child = write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at, [100, 0, 5], None),
            (fork_at + Duration::seconds(1), [150, 0, 5], None),
        ],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 150);

    fs::remove_file(&parent).unwrap();
    let replacement = write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at, [180, 0, 5], None),
            (fork_at + Duration::seconds(1), [200, 0, 5], None),
        ],
    );
    archive(&replacement, fork_at);

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 0);

    let eight_again = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight_again.input_tokens, 0);
    let _ = child;
}

#[test]
fn replaced_archived_fork_with_contradicting_pre_fork_row_rejected_when_parent_archived() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", None),
        &[(fork_at - Duration::minutes(5), [100, 0, 5], None)],
    );
    write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at, [100, 0, 5], None),
            (fork_at + Duration::seconds(1), [150, 0, 5], None),
        ],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 150);

    archive(&parent, fork_at);
    let replacement = write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at, [180, 0, 5], None),
            (fork_at + Duration::seconds(1), [200, 0, 5], None),
        ],
    );
    archive(&replacement, fork_at);

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 100);
}

#[test]
fn archived_fork_with_matching_pre_fork_row_survives_widening_when_parent_deleted() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", None),
        &[(fork_at - Duration::minutes(5), [100, 0, 5], None)],
    );
    let child = write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at, [100, 0, 5], None),
            (fork_at + Duration::seconds(1), [150, 0, 5], None),
        ],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 150);

    fs::remove_file(&parent).unwrap();
    archive(&child, fork_at);

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 50);
    assert!(eight.history_coverage_established);
}

#[test]
fn archived_fork_without_pre_fork_row_survives_widening_when_parent_deleted() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", None),
        &[
            (fork_at - Duration::minutes(5), [100, 0, 5], None),
            (
                fork_at - Duration::minutes(5) + Duration::seconds(1),
                [150, 0, 5],
                None,
            ),
        ],
    );
    let child = write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at + Duration::seconds(1), [150, 0, 5], None),
            (fork_at + Duration::seconds(2), [180, 0, 5], None),
        ],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 180);

    fs::remove_file(&parent).unwrap();
    archive(&child, fork_at);

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 30);
    assert!(eight.history_coverage_established);
}

#[test]
fn archived_paginated_continuation_without_implied_baseline_survives_widening() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let root_file = write_session(
        &sessions,
        "root.jsonl",
        fork_at,
        fork_payload("root-id", None),
        &[(fork_at - Duration::minutes(5), [50, 0, 5], None)],
    );
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", Some("root-id")),
        &[
            (fork_at, [50, 0, 5], None),
            (fork_at + Duration::seconds(1), [100, 0, 5], None),
        ],
    );
    let continuation = write_session(
        &sessions,
        "continuation.jsonl",
        fork_at + Duration::seconds(2),
        paginated_payload("continuation-id", "parent-id", "root-id"),
        &[(fork_at + Duration::seconds(3), [150, 0, 5], None)],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 150);

    fs::remove_file(&root_file).unwrap();
    fs::remove_file(&parent).unwrap();
    archive(&continuation, fork_at + Duration::seconds(2));

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 50);
    assert!(eight.history_coverage_established);
}

#[test]
fn replaced_archived_paginated_continuation_with_lower_implied_baseline_recomputes_on_widening() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let root_file = write_session(
        &sessions,
        "root.jsonl",
        fork_at,
        fork_payload("root-id", None),
        &[(fork_at - Duration::minutes(5), [50, 0, 5], None)],
    );
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", Some("root-id")),
        &[
            (fork_at, [50, 0, 5], None),
            (fork_at + Duration::seconds(1), [180, 0, 5], None),
        ],
    );
    let continuation = write_session(
        &sessions,
        "continuation.jsonl",
        fork_at + Duration::seconds(2),
        paginated_payload("continuation-id", "parent-id", "root-id"),
        &[(
            fork_at + Duration::seconds(3),
            [200, 0, 10],
            Some([20, 0, 5]),
        )],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 200);

    fs::remove_file(&root_file).unwrap();
    fs::remove_file(&parent).unwrap();
    fs::remove_file(&continuation).unwrap();
    let replacement = write_session(
        &sessions,
        "continuation.jsonl",
        fork_at + Duration::seconds(2),
        paginated_payload("continuation-id", "parent-id", "root-id"),
        &[(
            fork_at + Duration::seconds(3),
            [150, 0, 10],
            Some([30, 0, 5]),
        )],
    );
    archive(&replacement, fork_at + Duration::seconds(2));

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 30);
}

#[test]
fn replaced_archived_fork_with_out_of_order_pre_fork_row_is_rejected_on_widening() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let cache_root = root.path().join("cache");
    fs::create_dir_all(&sessions).unwrap();

    let fork_at = local_noon(3);
    let parent = write_session(
        &sessions,
        "parent.jsonl",
        fork_at,
        fork_payload("parent-id", None),
        &[(fork_at - Duration::minutes(5), [100, 0, 5], None)],
    );
    write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at, [100, 0, 5], None),
            (fork_at + Duration::seconds(1), [150, 0, 5], None),
        ],
    );

    let seven = scan(7, &sessions, &cache_root).0;
    assert_eq!(seven.input_tokens, 150);

    fs::remove_file(&parent).unwrap();
    let replacement = write_session(
        &sessions,
        "child.jsonl",
        fork_at,
        fork_payload("child-id", Some("parent-id")),
        &[
            (fork_at + Duration::seconds(1), [200, 0, 5], None),
            (fork_at - Duration::seconds(1), [180, 0, 5], None),
        ],
    );
    archive(&replacement, fork_at);

    let eight = scan(8, &sessions, &cache_root).0;
    assert_eq!(eight.input_tokens, 0);
}
