//! Persisted Claude transcript store: each scan in a new process must match a scan without the store.

use super::*;
use crate::cost_scanner::claude_transcript_cache::{
    forget_cached_transcripts, take_io_counts, take_queue_wait,
};
use std::sync::atomic::AtomicBool;

fn row(timestamp: &str, id: &str, input: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{timestamp}","requestId":"request-{id}","message":{{"id":"{id}","model":"claude-sonnet-4-5-20250929","usage":{{"input_tokens":{input},"output_tokens":10}}}}}}"#
    )
}

fn transcript_path(config_dir: &Path, name: &str) -> PathBuf {
    let project = config_dir.join("projects").join("sample");
    fs::create_dir_all(&project).unwrap();
    project.join(format!("{name}.jsonl"))
}

fn write_rows(path: &Path, rows: &[String]) {
    fs::write(path, rows.join("\n") + "\n").unwrap();
}

fn store_path(root: &Path) -> PathBuf {
    root.join("store").join("claude-transcripts-v1.sqlite")
}

fn scan_with_store(config_dir: &Path, store: Option<&Path>) -> CostSummary {
    let mut scanner =
        CostScanner::new(30).with_claude_account_config_dir(Some(config_dir.to_path_buf()));
    if let Some(store) = store {
        scanner = scanner.with_claude_transcript_store(store);
    }
    scanner.scan_claude()
}

/// Serializes the tests that reset the process-wide transcript cache, so a reset
/// cannot land in the middle of the walks the counting test checks.
static CACHE_RESET_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn reset_cache() -> std::sync::MutexGuard<'static, ()> {
    let guard = CACHE_RESET_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    forget_cached_transcripts();
    guard
}

/// The answer key: a scan in a new process with no store.
fn fresh_scan_without_store(config_dir: &Path) -> CostSummary {
    let _reset = reset_cache();
    scan_with_store(config_dir, None)
}

/// A scan in a new process that reuses the store file.
fn fresh_scan_with_store(config_dir: &Path, store: &Path) -> CostSummary {
    let _reset = reset_cache();
    scan_with_store(config_dir, Some(store))
}

fn assert_matches_fresh_scan(actual: &CostSummary, expected: &CostSummary) {
    assert!(
        expected.input_tokens > 0,
        "the answer key must count tokens"
    );
    assert_eq!(actual.input_tokens, expected.input_tokens);
    assert_eq!(actual.output_tokens, expected.output_tokens);
    assert_eq!(actual.cached_tokens, expected.cached_tokens);
    assert_eq!(actual.sessions_count, expected.sessions_count);
    assert!((actual.total_cost_usd - expected.total_cost_usd).abs() < 1e-9);
}

#[test]
fn unchanged_scan_in_a_new_process_matches_a_scan_without_store() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    write_rows(
        &transcript_path(&config, "one"),
        &[row(&now, "a", 100), row(&now, "b", 200)],
    );
    write_rows(&transcript_path(&config, "two"), &[row(&now, "c", 300)]);

    let first = fresh_scan_with_store(&config, &store);
    assert_matches_fresh_scan(&first, &fresh_scan_without_store(&config));
    assert!(store.exists());

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn appended_rows_are_read_in_a_new_process() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let path = transcript_path(&config, "grow");
    write_rows(&path, &[row(&now, "a", 100)]);
    fresh_scan_with_store(&config, &store);

    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all((row(&now, "b", 200) + "\n").as_bytes())
        .unwrap();
    drop(file);

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn unterminated_last_line_completes_later() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let path = transcript_path(&config, "partial");
    fs::write(&path, row(&now, "a", 100) + "\n" + &row(&now, "b", 200)).unwrap();
    fresh_scan_with_store(&config, &store);

    let mut file = File::options().append(true).open(&path).unwrap();
    file.write_all(("\n".to_string() + &row(&now, "c", 300) + "\n").as_bytes())
        .unwrap();
    drop(file);

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn truncated_file_is_read_again() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let path = transcript_path(&config, "shrink");
    write_rows(
        &path,
        &[
            row(&now, "a", 100),
            row(&now, "b", 200),
            row(&now, "c", 300),
        ],
    );
    fresh_scan_with_store(&config, &store);

    write_rows(&path, &[row(&now, "a", 100)]);

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn same_length_rewrite_with_a_new_mtime_is_read_again() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let path = transcript_path(&config, "rewrite");
    write_rows(&path, &[row(&now, "a", 100)]);
    let original_mtime = fs::metadata(&path).unwrap().modified().unwrap();
    fresh_scan_with_store(&config, &store);

    write_rows(&path, &[row(&now, "a", 900)]);
    File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(original_mtime + std::time::Duration::from_secs(1))
        .unwrap();

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn replaced_file_is_read_again() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let path = transcript_path(&config, "replace");
    write_rows(
        &path,
        &[
            row(&now, "a", 100),
            row(&now, "b", 200),
            row(&now, "c", 300),
        ],
    );
    fresh_scan_with_store(&config, &store);

    fs::remove_file(&path).unwrap();
    write_rows(&path, &[row(&now, "d", 400)]);

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn deleted_file_is_dropped() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let kept = transcript_path(&config, "kept");
    let deleted = transcript_path(&config, "deleted");
    write_rows(&kept, &[row(&now, "a", 100)]);
    write_rows(&deleted, &[row(&now, "b", 200)]);
    let before = fresh_scan_with_store(&config, &store);

    fs::remove_file(&deleted).unwrap();

    let after = fresh_scan_with_store(&config, &store);
    assert!(after.input_tokens < before.input_tokens);
    assert_matches_fresh_scan(&after, &fresh_scan_without_store(&config));
}

#[test]
fn cancelled_walk_then_resumed_matches() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    write_rows(
        &transcript_path(&config, "one"),
        &[row(&now, "a", 100), row(&now, "b", 200)],
    );
    write_rows(&transcript_path(&config, "two"), &[row(&now, "c", 300)]);

    let expected = fresh_scan_without_store(&config);

    let _reset = reset_cache();
    let cancel = AtomicBool::new(true);
    let _ = mapped_cancelled_scan(&config, &store, &cancel);

    assert_matches_fresh_scan(&scan_with_store(&config, Some(&store)), &expected);
}

#[test]
fn writer_queue_wait_stays_under_300_ms_for_a_full_first_run() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    for index in 0..600 {
        write_rows(
            &transcript_path(&config, &format!("file-{index}")),
            &[row(&now, &format!("id-{index}"), 100 + index)],
        );
    }

    let _reset = reset_cache();
    take_queue_wait();
    let summary = scan_with_store(&config, Some(&store));
    let waited = take_queue_wait();

    assert!(summary.input_tokens > 0);
    assert!(store.exists());
    assert!(
        waited < std::time::Duration::from_millis(300),
        "writer queue wait was {waited:?}"
    );
}

fn mapped_cancelled_scan(config: &Path, store: &Path, cancel: &AtomicBool) -> CostSummary {
    CostScanner::new(30)
        .with_claude_account_config_dir(Some(config.to_path_buf()))
        .with_claude_transcript_store(store)
        .scan_claude_with_cancel(Some(cancel))
}

#[test]
fn concurrent_writers_both_match() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    write_rows(
        &transcript_path(&config, "one"),
        &[row(&now, "a", 100), row(&now, "b", 200)],
    );
    write_rows(&transcript_path(&config, "two"), &[row(&now, "c", 300)]);
    let expected = fresh_scan_without_store(&config);

    let (left, right) = std::thread::scope(|scope| {
        let left = scope.spawn(|| scan_with_store(&config, Some(&store)));
        let right = scope.spawn(|| scan_with_store(&config, Some(&store)));
        (left.join().unwrap(), right.join().unwrap())
    });

    assert_matches_fresh_scan(&left, &expected);
    assert_matches_fresh_scan(&right, &expected);
}

#[test]
fn corrupt_store_file_falls_back_to_a_full_scan() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    write_rows(&transcript_path(&config, "one"), &[row(&now, "a", 100)]);
    fs::create_dir_all(store.parent().unwrap()).unwrap();
    fs::write(&store, b"not a sqlite database at all").unwrap();

    assert_matches_fresh_scan(
        &fresh_scan_with_store(&config, &store),
        &fresh_scan_without_store(&config),
    );
}

#[test]
fn default_store_path_is_under_the_cache_root_only_when_enabled() {
    let root = tempfile::tempdir().unwrap();
    let scanner = CostScanner::new(30).with_cache_root(root.path());
    assert_eq!(
        scanner.claude_transcript_store_path(true),
        Some(
            root.path()
                .join("cost-usage")
                .join("claude-transcripts-v1.sqlite")
        )
    );
    assert_eq!(scanner.claude_transcript_store_path(false), None);
}

#[test]
fn scan_without_the_process_switch_creates_no_store_file() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let now = Utc::now().to_rfc3339();
    write_rows(&transcript_path(&config, "one"), &[row(&now, "a", 100)]);
    let _reset = reset_cache();
    let summary = CostScanner::new(30)
        .with_claude_account_config_dir(Some(config))
        .with_cache_root(root.path())
        .scan_claude();
    assert!(summary.input_tokens > 0);
    assert!(
        !root
            .path()
            .join("cost-usage")
            .join("claude-transcripts-v1.sqlite")
            .exists()
    );
}

fn counts_for(config: &Path) -> Vec<(u32, u32)> {
    take_io_counts()
        .into_iter()
        .filter(|(path, _)| path.starts_with(config))
        .map(|(_, counts)| counts)
        .collect()
}

#[test]
fn concurrent_walks_load_and_save_each_transcript_once() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let store = store_path(root.path());
    let now = Utc::now().to_rfc3339();
    let names = ["one", "two", "three", "four"];
    for (index, name) in names.iter().enumerate() {
        write_rows(
            &transcript_path(&config, name),
            &[row(&now, &format!("id-{index}"), 100 + index as u64)],
        );
    }
    let expected = fresh_scan_without_store(&config);

    let three_walks = || -> Vec<CostSummary> {
        std::thread::scope(|scope| {
            let walks: Vec<_> = (0..3)
                .map(|_| scope.spawn(|| scan_with_store(&config, Some(&store))))
                .collect();
            walks.into_iter().map(|walk| walk.join().unwrap()).collect()
        })
    };

    let _reset = reset_cache();
    take_io_counts();
    for summary in three_walks() {
        assert_matches_fresh_scan(&summary, &expected);
    }
    let first_run = counts_for(&config);
    let stored_rows: i64 = rusqlite::Connection::open(&store)
        .unwrap()
        .query_row("SELECT COUNT(*) FROM transcripts", [], |row| row.get(0))
        .unwrap();
    assert_eq!(
        stored_rows,
        names.len() as i64,
        "every transcript is committed once"
    );
    assert_eq!(first_run.len(), names.len(), "every transcript is loaded");
    for (loads, saves) in &first_run {
        assert!(
            *loads <= 1 && *saves <= 1,
            "first run: loads {loads}, saves {saves}"
        );
    }

    forget_cached_transcripts();
    for summary in three_walks() {
        assert_matches_fresh_scan(&summary, &expected);
    }
    let later_run = counts_for(&config);
    assert_eq!(later_run.len(), names.len(), "every transcript is loaded");
    for (loads, saves) in &later_run {
        assert!(*loads <= 1, "later run: loads {loads}");
        assert_eq!(*saves, 0, "an unchanged transcript is not saved again");
    }
}
