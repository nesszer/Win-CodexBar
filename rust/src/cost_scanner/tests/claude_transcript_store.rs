//! The transcript store must round-trip rows exactly and fail soft: a bad
//! file, blob, schema version or lock never stops a scan.

use std::time::Instant;

use super::*;

fn at_secs(secs: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(secs)
}

fn stored(path: &Path, rows: Vec<ClaudeTranscriptRow>) -> StoredTranscript {
    StoredTranscript {
        path: path.to_path_buf(),
        created: Some(at_secs(1_000)),
        modified: Some(at_secs(2_000)),
        len: 42,
        parsed_len: 40,
        fingerprint: Some(u64::MAX),
        full_read_at: Some(at_secs(3_000)),
        resumed: true,
        malformed_lines: 2,
        rows,
    }
}

fn headerless(path: &Path) -> StoredTranscript {
    StoredTranscript {
        path: path.to_path_buf(),
        created: None,
        modified: None,
        len: 0,
        parsed_len: 0,
        fingerprint: None,
        full_read_at: None,
        resumed: false,
        malformed_lines: 0,
        rows: Vec::new(),
    }
}

fn sample_rows() -> Vec<ClaudeTranscriptRow> {
    let timestamp = DateTime::parse_from_rfc3339("2026-01-02T03:04:05.123456789Z")
        .unwrap()
        .with_timezone(&Utc);
    vec![
        ClaudeTranscriptRow::Usage(ClaudeUsageRow {
            model: Arc::from("claude-sonnet-4-6"),
            timestamp: Some(timestamp),
            dedup_key: Some(ClaudeUsageDedupKey::Request {
                message_id: Some("msg_1".to_string()),
                request_id: "req_1".to_string(),
            }),
            input: u64::MAX,
            output: 7,
            cache_create: 0,
            cache_create_1h: 3,
            cache_read: 11,
            session_id: Some(Arc::from("s1")),
            cwd: Some(Arc::from("")),
        }),
        ClaudeTranscriptRow::Usage(ClaudeUsageRow {
            model: Arc::from("claude-haiku-4-5"),
            timestamp: None,
            dedup_key: None,
            input: 0,
            output: 0,
            cache_create: 0,
            cache_create_1h: 0,
            cache_read: 0,
            session_id: None,
            cwd: None,
        }),
        ClaudeTranscriptRow::Usage(ClaudeUsageRow {
            model: Arc::from("claude-haiku-4-5"),
            timestamp: Some(timestamp),
            dedup_key: Some(ClaudeUsageDedupKey::Session {
                session_id: "s2".to_string(),
                message_id: "msg_2".to_string(),
            }),
            input: 1,
            output: 2,
            cache_create: 3,
            cache_create_1h: 4,
            cache_read: 5,
            session_id: None,
            cwd: Some(Arc::from("/work/project-a")),
        }),
        ClaudeTranscriptRow::Preliminary {
            dedup_key: Some(ClaudeUsageDedupKey::Request {
                message_id: None,
                request_id: "req_2".to_string(),
            }),
            model: Arc::from("claude-sonnet-4-6"),
            timestamp: Some(timestamp),
        },
        ClaudeTranscriptRow::Preliminary {
            dedup_key: None,
            model: Arc::from("claude-sonnet-4-6"),
            timestamp: None,
        },
    ]
}

#[test]
fn rows_and_headers_round_trip_exactly_after_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let first_path = dir.path().join("one.jsonl");
    let second_path = dir.path().join("two.jsonl");
    let first = stored(&first_path, sample_rows());
    let second = headerless(&second_path);
    let expected = (format!("{first:?}"), format!("{second:?}"));

    let mut store = TranscriptStore::open(&db).unwrap();
    store.save(&[first, second]).unwrap();
    drop(store);

    let store = TranscriptStore::open(&db).unwrap();
    let loaded_first = store.load(&first_path).unwrap().unwrap();
    let loaded_second = store.load(&second_path).unwrap().unwrap();
    assert_eq!(format!("{loaded_first:?}"), expected.0);
    assert_eq!(format!("{loaded_second:?}"), expected.1);
}

#[test]
fn garbage_or_truncated_blob_loads_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let path = dir.path().join("one.jsonl");
    let mut store = TranscriptStore::open(&db).unwrap();
    store.save(&[stored(&path, sample_rows())]).unwrap();
    drop(store);

    let valid = encode_rows(&sample_rows()).unwrap();
    assert!(decode_rows(b"junk").is_none());
    assert!(decode_rows(&valid[..valid.len() - 1]).is_none());

    let conn = Connection::open(&db).unwrap();
    conn.execute(
        "UPDATE transcripts SET rows = ?1",
        params![b"junk".to_vec()],
    )
    .unwrap();
    let store = TranscriptStore::open(&db).unwrap();
    assert!(store.load(&path).unwrap().is_none());
    drop(store);

    conn.execute(
        "UPDATE transcripts SET rows = ?1",
        params![valid[..valid.len() - 1].to_vec()],
    )
    .unwrap();
    let store = TranscriptStore::open(&db).unwrap();
    assert!(store.load(&path).unwrap().is_none());
}

#[test]
fn damaged_rows_and_columns_load_as_missing() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let path = dir.path().join("one.jsonl");
    let mut store = TranscriptStore::open(&db).unwrap();
    let blob = encode_rows(&sample_rows()).unwrap();
    for position in 0..blob.len() {
        let mut damaged = blob.clone();
        damaged[position] ^= 1;
        store.save(&[stored(&path, sample_rows())]).unwrap();
        store
            .conn
            .execute("UPDATE transcripts SET rows = ?1", params![damaged])
            .unwrap();
        assert!(store.load(&path).unwrap().is_none(), "byte {position}");
    }
    for column in [
        "created",
        "modified",
        "len",
        "parsed_len",
        "fingerprint",
        "full_read_at",
        "malformed_lines",
    ] {
        store.save(&[stored(&path, sample_rows())]).unwrap();
        assert!(store.load(&path).unwrap().is_some());
        store
            .conn
            .execute(
                &format!("UPDATE transcripts SET {column} = {column} + 1"),
                [],
            )
            .unwrap();
        assert!(store.load(&path).unwrap().is_none(), "{column}");
    }
}

#[test]
fn corrupt_database_file_is_recreated() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let path = dir.path().join("one.jsonl");
    fs::write(&db, b"this is not a sqlite database").unwrap();

    let mut store = TranscriptStore::open(&db).unwrap();
    store.save(&[stored(&path, sample_rows())]).unwrap();
    assert!(store.load(&path).unwrap().is_some());
}

#[test]
fn older_schema_version_drops_stored_rows() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let path = dir.path().join("one.jsonl");
    let mut store = TranscriptStore::open(&db).unwrap();
    store.save(&[stored(&path, sample_rows())]).unwrap();
    drop(store);

    Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", STORE_VERSION - 1)
        .unwrap();
    let store = TranscriptStore::open(&db).unwrap();
    assert!(store.load(&path).unwrap().is_none());
    let version: u32 = store
        .conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(version, STORE_VERSION);
}

#[test]
fn newer_schema_version_is_left_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let path = dir.path().join("one.jsonl");
    let mut store = TranscriptStore::open(&db).unwrap();
    store.save(&[stored(&path, sample_rows())]).unwrap();
    drop(store);
    Connection::open(&db)
        .unwrap()
        .pragma_update(None, "user_version", STORE_VERSION + 1)
        .unwrap();
    let before = fs::read(&db).unwrap();

    assert!(matches!(
        TranscriptStore::open(&db),
        Err(StoreError::NewerVersion(version)) if version == STORE_VERSION + 1
    ));
    assert_eq!(fs::read(&db).unwrap(), before);
}

#[test]
fn locked_database_fails_save_within_the_busy_timeout() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let path = dir.path().join("one.jsonl");
    let mut store = TranscriptStore::open(&db).unwrap();

    let blocker = Connection::open(&db).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let started = Instant::now();
    let result = store.save(&[stored(&path, sample_rows())]);
    let elapsed = started.elapsed();
    blocker.execute_batch("ROLLBACK").unwrap();

    assert!(result.is_err());
    assert!(elapsed < Duration::from_secs(5), "save took {elapsed:?}");
}

#[cfg(unix)]
#[test]
fn unwritable_directory_fails_open_without_panicking() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let locked = dir.path().join("cost-usage");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
    let result = TranscriptStore::open(&locked.join("store.sqlite"));
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_err());
}

#[test]
fn prune_removes_missing_files_and_waits_a_day_between_runs() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    let kept = dir.path().join("kept.jsonl");
    fs::write(&kept, "").unwrap();
    let gone_one = dir.path().join("gone-one.jsonl");
    let gone_two = dir.path().join("gone-two.jsonl");
    let gone_three = dir.path().join("gone-three.jsonl");
    let mut store = TranscriptStore::open(&db).unwrap();
    store
        .save(&[
            stored(&kept, sample_rows()),
            stored(&gone_one, sample_rows()),
            stored(&gone_two, sample_rows()),
        ])
        .unwrap();

    let first_run = at_secs(10_000_000);
    store.prune_missing_files(first_run).unwrap();
    assert!(store.load(&kept).unwrap().is_some());
    assert!(store.load(&gone_one).unwrap().is_none());
    assert!(store.load(&gone_two).unwrap().is_none());

    store.save(&[stored(&gone_three, sample_rows())]).unwrap();
    store
        .prune_missing_files(first_run + Duration::from_secs(3600))
        .unwrap();
    assert!(store.load(&gone_three).unwrap().is_some());

    store
        .prune_missing_files(first_run + Duration::from_secs(25 * 3600))
        .unwrap();
    assert!(store.load(&gone_three).unwrap().is_none());
    assert!(store.load(&kept).unwrap().is_some());
}

#[cfg(unix)]
#[test]
fn an_existing_store_file_is_limited_to_its_owner() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("store.sqlite");
    drop(TranscriptStore::open(&db).unwrap());
    fs::set_permissions(&db, fs::Permissions::from_mode(0o644)).unwrap();

    let _store = TranscriptStore::open(&db).unwrap();
    assert_eq!(
        fs::metadata(&db).unwrap().permissions().mode() & 0o777,
        0o600
    );
}
