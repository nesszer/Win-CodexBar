//! Each scan window keeps its own coverage. A shorter window scanned earlier must
//! not decide which files a longer window re-reads, and the reverse. Every window is
//! checked against a fresh-cache scan of the same sessions.

use super::*;
use chrono::{DateTime, Duration, Local, Utc};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

#[derive(Debug, Clone, PartialEq)]
struct Totals {
    input: u64,
    output: u64,
    cached: u64,
    sessions: u32,
    cost: String,
}

impl Totals {
    fn of(summary: &CostSummary) -> Self {
        Self {
            input: summary.input_tokens,
            output: summary.output_tokens,
            cached: summary.cached_tokens,
            sessions: summary.sessions_count,
            cost: format!("{:.9}", summary.total_cost_usd),
        }
    }
}

fn scanner(days: u32, sessions: &Path, cache_root: &Path, limit: Option<usize>) -> CostScanner {
    let mut options = CostScanOptions::app_driven();
    if let Some(limit) = limit {
        options.codex_candidate_limit = limit;
    }
    CostScanner::new(days)
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .with_options(options)
}

/// A scan with a fresh cache: what every window must equal.
fn oracle(days: u32, sessions: &Path) -> Totals {
    let root = tempfile::tempdir().unwrap();
    let (summary, _) = scanner(days, sessions, root.path(), None).scan_codex_detailed(None);
    Totals::of(&summary)
}

/// Scan through the saved cache, as the app does between refreshes.
fn scan_saved(
    days: u32,
    sessions: &Path,
    cache_root: &Path,
    limit: Option<usize>,
) -> (Totals, CostScanStats) {
    let (summary, stats, mut cache) =
        scanner(days, sessions, cache_root, limit).scan_codex_detailed_with_cache(None);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
    (Totals::of(&summary), stats)
}

fn assert_window_matches(days: u32, sessions: &Path, cache_root: &Path, label: &str) {
    let expected = oracle(days, sessions);
    let (totals, _) = scan_saved(days, sessions, cache_root, None);
    assert_eq!(totals, expected, "{label}: window {days} days");
}

fn token_line(at: DateTime<Utc>, input: u64) -> String {
    serde_json::json!({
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

fn write_file(path: &Path, body: &str, mtime: DateTime<Utc>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = fs::File::create(path).unwrap();
    file.write_all(body.as_bytes()).unwrap();
    file.set_modified(SystemTime::from(mtime.min(Utc::now())))
        .unwrap();
}

fn append_line(path: &Path, line: &str, mtime: DateTime<Utc>) {
    let mut file = fs::OpenOptions::new().append(true).open(path).unwrap();
    writeln!(file, "{line}").unwrap();
    file.set_modified(SystemTime::from(mtime.min(Utc::now())))
        .unwrap();
}

/// One single-line session in the partition of its own local day.
fn write_offset_file(sessions: &Path, name: &str, at: DateTime<Utc>, input: u64) -> PathBuf {
    let path = partition_dir(sessions, at.with_timezone(&Local).date_naive()).join(name);
    write_file(&path, &format!("{}\n", token_line(at, input)), at);
    path
}

/// Files k = 0..count, each one day older than the last.
fn write_spread(sessions: &Path, count: u64) -> Vec<PathBuf> {
    (0..count)
        .map(|k| {
            let at = Utc::now() - Duration::days(k.cast_signed()) - Duration::minutes(1);
            write_offset_file(sessions, &format!("s-{k}.jsonl"), at, 100_000 + k)
        })
        .collect()
}

/// The issue #1456 table: two unchanged sessions, today and seven days ago.
#[test]
fn widening_the_lookback_by_one_day_includes_that_days_usage() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let today = recent_codex_fixture_time();
    write_offset_file(&sessions, "today.jsonl", today, 100);
    write_offset_file(
        &sessions,
        "seven-days-ago.jsonl",
        today - Duration::days(7),
        100,
    );
    let scan = |days: u32| {
        CostScanner::new(days)
            .with_cache_root(&cache_root)
            .with_sessions_dirs(vec![sessions.clone()])
            .scan_codex_detailed(None)
            .0
            .input_tokens
    };

    assert_eq!(scan(7), 100);
    assert_eq!(scan(8), 200);
    assert_eq!(scan(9), 200);
}

#[test]
fn legacy_cache_without_window_stamps_is_read_again() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_spread(&sessions, 12);
    let expected = oracle(8, &sessions);
    scan_saved(8, &sessions, &cache_root, None);

    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    cache.scan_since_key = None;
    cache.scan_until_key = None;
    for entry in cache.files.values_mut() {
        entry.codex_parsed_since_key = None;
        entry.codex_parsed_until_key = None;
    }
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let loaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert!(loaded.scan_since_key.is_none());
    assert!(loaded.scan_until_key.is_none());
    let (summary, stats) = CostScanner::new(8)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()])
        .scan_codex_detailed(None);
    assert!(!stats.used_cache_debounce, "unknown coverage was reused");
    assert_eq!(Totals::of(&summary), expected);
    assert!(
        stats.files_parsed > 0,
        "unknown coverage must re-read files"
    );
}

#[test]
fn cache_range_is_compared_with_the_padded_range_at_both_ends() {
    let day = |year: i32, month: u32, day: u32| {
        chrono::NaiveDate::from_ymd_opt(year, month, day).unwrap()
    };
    let range = CostUsageDayRange::new(day(2026, 12, 2), day(2026, 12, 20));
    let mut cache = CostUsageCache {
        days: HashMap::from([("2026-12-02".to_string(), HashMap::new())]),
        ..Default::default()
    };
    assert!(!JsonlScanner::cache_covers_range(&cache, &range));

    cache.scan_since_key = Some("2026-12-01".to_string());
    cache.scan_until_key = Some("2026-12-21".to_string());
    assert!(JsonlScanner::cache_covers_range(&cache, &range));

    cache.scan_since_key = Some("2026-12-02".to_string());
    assert!(!JsonlScanner::cache_covers_range(&cache, &range));

    cache.scan_since_key = Some("2026-12-01".to_string());
    cache.scan_until_key = Some("2026-12-20".to_string());
    assert!(!JsonlScanner::cache_covers_range(&cache, &range));

    cache.scan_since_key = Some("2026-12-01".to_string());
    cache.scan_until_key = None;
    assert!(!JsonlScanner::cache_covers_range(&cache, &range));

    cache.scan_since_key = None;
    cache.scan_until_key = Some("2026-12-21".to_string());
    assert!(!JsonlScanner::cache_covers_range(&cache, &range));

    cache.scan_since_key = None;
    cache.scan_until_key = None;
    assert!(!JsonlScanner::cache_covers_range(&cache, &range));
}

#[test]
fn shorter_window_scan_does_not_make_the_next_longer_scan_reparse() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_spread(&sessions, 40);
    let expected = oracle(90, &sessions);

    scan_saved(90, &sessions, &cache_root, None);
    scan_saved(7, &sessions, &cache_root, None);
    let (totals, stats) = scan_saved(90, &sessions, &cache_root, None);

    assert_eq!(stats.files_parsed, 0, "unchanged files were parsed again");
    assert_eq!(totals, expected);
}

#[test]
fn small_candidate_limits_still_converge_every_window() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_spread(&sessions, 40);
    let windows = [7_u32, 30, 90];
    let expected: Vec<Totals> = windows
        .iter()
        .map(|&days| oracle(days, &sessions))
        .collect();
    let mut last: Vec<Option<Totals>> = vec![None; windows.len()];

    for round in 0..60 {
        let limit = [2, 4][round % 2];
        for (index, &days) in windows.iter().enumerate() {
            let (totals, _) = scan_saved(days, &sessions, &cache_root, Some(limit));
            if let Some(previous) = &last[index] {
                assert!(
                    totals.sessions >= previous.sessions && totals.input >= previous.input,
                    "round {round}, window {days}: totals went backwards"
                );
            }
            last[index] = Some(totals);
        }
        if last
            .iter()
            .zip(&expected)
            .all(|(seen, want)| seen.as_ref() == Some(want))
        {
            return;
        }
    }
    panic!("windows did not converge to a fresh scan within 60 rounds");
}

#[test]
fn appended_lines_reach_every_window_in_any_scan_order() {
    for order in [[7_u32, 30, 90], [90, 30, 7]] {
        let (_root, sessions, cache_root) = codex_scan_dirs();
        write_spread(&sessions, 20);
        let today = write_offset_file(
            &sessions,
            "today.jsonl",
            Utc::now() - Duration::minutes(1),
            100,
        );
        for days in order {
            assert_window_matches(days, &sessions, &cache_root, "before append");
        }

        append_line(
            &today,
            &token_line(Utc::now() - Duration::seconds(30), 250),
            Utc::now(),
        );
        for days in order {
            assert_window_matches(days, &sessions, &cache_root, "after append");
        }
    }
}

#[test]
fn old_lines_in_a_recent_file_stay_out_of_short_windows_after_an_append() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let path = partition_dir(&sessions, Local::now().date_naive()).join("mixed.jsonl");
    let body = format!(
        "{}\n{}\n",
        token_line(Utc::now() - Duration::days(60), 1_000),
        token_line(Utc::now() - Duration::minutes(5), 1_100)
    );
    write_file(&path, &body, Utc::now() - Duration::minutes(5));

    assert_window_matches(7, &sessions, &cache_root, "before append");
    append_line(
        &path,
        &token_line(Utc::now() - Duration::seconds(30), 1_300),
        Utc::now(),
    );
    assert_window_matches(7, &sessions, &cache_root, "after append");
    assert_window_matches(90, &sessions, &cache_root, "after append");
}

#[test]
fn rewritten_truncated_and_deleted_files_reach_every_window() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let files = write_spread(&sessions, 30);
    scan_saved(90, &sessions, &cache_root, None);
    let mut tick: i64 = 0;
    let mut next_mtime = || {
        tick += 1;
        Utc::now() - Duration::hours(2) + Duration::seconds(tick)
    };
    let windows = [7_u32, 30, 90];

    // Same size, new content and mtime.
    let at = Utc::now() - Duration::minutes(1);
    let old_len = fs::metadata(&files[0]).unwrap().len();
    let same_size = format!("{}\n", token_line(at, 555_555));
    assert_eq!(
        same_size.len() as u64,
        old_len,
        "fixture must keep its size"
    );
    write_file(&files[0], &same_size, next_mtime());
    for days in windows {
        assert_window_matches(days, &sessions, &cache_root, "same-size rewrite");
    }

    write_file(&files[1], "", next_mtime());
    for days in windows {
        assert_window_matches(days, &sessions, &cache_root, "truncated to empty");
    }

    fs::remove_file(&files[2]).unwrap();
    for days in windows {
        assert_window_matches(days, &sessions, &cache_root, "deleted");
    }

    let at3 = Utc::now() - Duration::days(3) - Duration::minutes(1);
    let longer = format!(
        "{}\n{}\n",
        token_line(at3, 300_000),
        token_line(at3 + Duration::seconds(5), 300_400)
    );
    write_file(&files[3], &longer, next_mtime());
    for days in windows {
        assert_window_matches(days, &sessions, &cache_root, "replaced with new content");
    }
}

#[test]
fn entries_without_window_stamps_fall_back_to_the_cache_range() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_spread(&sessions, 40);
    let expected = oracle(90, &sessions);
    scan_saved(90, &sessions, &cache_root, None);

    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    for entry in cache.files.values_mut() {
        entry.codex_parsed_since_key = None;
        entry.codex_parsed_until_key = None;
    }
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let (totals, stats) = scan_saved(90, &sessions, &cache_root, None);
    assert_eq!(stats.files_parsed, 0, "unstamped entries were parsed again");
    assert_eq!(totals, expected);

    scan_saved(7, &sessions, &cache_root, None);
    let (totals, _) = scan_saved(90, &sessions, &cache_root, None);
    assert_eq!(totals, expected);
}

#[test]
fn fork_lineage_stays_correct_across_window_changes() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = Utc::now() - Duration::hours(1);
    let fork = base + Duration::seconds(2);
    write_codex_fork_session_fixture(
        &sessions,
        "parent.jsonl",
        "parent-id",
        None,
        base,
        base,
        &[1_000_000],
    );
    write_codex_fork_session_fixture(
        &sessions,
        "child.jsonl",
        "child-id",
        Some("parent-id"),
        fork,
        base + Duration::seconds(3),
        &[1_000_000, 1_000_140],
    );
    write_spread(&sessions, 20);

    for days in [90_u32, 7, 90] {
        assert_window_matches(days, &sessions, &cache_root, "fork fixtures");
    }
}

#[test]
fn archived_rollouts_reach_every_window() {
    let (root, sessions, cache_root) = codex_scan_dirs();
    write_spread(&sessions, 20);

    let archived = root.path().join("archived_sessions");
    fs::create_dir_all(&archived).unwrap();
    let plain = archived.join("rollout-archived-old.jsonl");
    let at = Utc::now() - Duration::days(30);
    let body = format!(
        "{}\n{}\n",
        token_line(at, 300_000),
        token_line(at + Duration::seconds(5), 300_100)
    );
    let zst = ruzstd::encoding::compress_to_vec(
        body.as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let zst_path = PathBuf::from(format!("{}.zst", plain.display()));
    fs::write(&zst_path, zst).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&zst_path)
        .unwrap()
        .set_modified(SystemTime::from(at))
        .unwrap();

    for days in [90_u32, 7, 90] {
        assert_window_matches(days, &sessions, &cache_root, "archived rollout");
    }
}

/// The scans leave the cache as it was on an earlier day: every read range ends
/// `days` before today.
fn age_read_ranges(cache_root: &Path, days: i64) {
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    let until = CostUsageDayRange::day_key(Local::now().date_naive() - Duration::days(days));
    cache.scan_until_key = Some(until.clone());
    for entry in cache.files.values_mut() {
        entry.codex_parsed_until_key = Some(until.clone());
    }
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
}

#[test]
fn a_rollout_that_grew_before_it_was_archived_is_decoded_again() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let at = Utc::now() - Duration::days(6);
    let plain = write_offset_file(&sessions, "rollout-grown.jsonl", at, 1_000);
    scan_saved(30, &sessions, &cache_root, None);
    age_read_ranges(&cache_root, 5);

    let grown = Utc::now() - Duration::days(2);
    let body = format!("{}\n{}\n", token_line(at, 1_000), token_line(grown, 1_700));
    archive_with_body(&plain, &body, grown);

    assert_window_matches(30, &sessions, &cache_root, "grown, then archived");
    assert_eq!(oracle(30, &sessions).input, 1_700);
}

#[test]
fn rows_dated_after_the_files_mtime_are_read_by_a_later_scan() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let at = Utc::now() - Duration::days(6);
    let ahead = Utc::now() - Duration::days(2);
    let path = partition_dir(&sessions, at.with_timezone(&Local).date_naive()).join("ahead.jsonl");
    write_file(&path, &format!("{}\n", token_line(at, 1_000)), at);
    let first_len = i64::try_from(fs::metadata(&path).unwrap().len()).unwrap();
    append_line(&path, &token_line(ahead, 1_700), at);
    scan_saved(30, &sessions, &cache_root, None);
    age_read_ranges(&cache_root, 5);

    // As the earlier scan left it: every byte read, the later row not counted.
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    let ahead_day = CostUsageDayRange::day_key(ahead.with_timezone(&Local).date_naive());
    let entry = cache.files.values_mut().next().unwrap();
    assert!(entry.size > first_len);
    assert!(entry.days.remove(&ahead_day).is_some());
    cache.days.remove(&ahead_day);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    assert_window_matches(30, &sessions, &cache_root, "row ahead of the mtime");
    assert_eq!(oracle(30, &sessions).input, 1_700);
}

/// Compress `body` to the rollout's `.zst` twin, dated `at`, and drop the plain file.
fn archive_with_body(plain: &Path, body: &str, at: DateTime<Utc>) {
    let zst_path = PathBuf::from(format!("{}.zst", plain.display()));
    let zst = ruzstd::encoding::compress_to_vec(
        body.as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    fs::write(&zst_path, zst).unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&zst_path)
        .unwrap()
        .set_modified(SystemTime::from(at))
        .unwrap();
    fs::remove_file(plain).unwrap();
}

#[test]
fn a_rollout_that_grew_before_it_was_archived_is_decoded_again_inside_the_cached_range() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let at = Utc::now() - Duration::days(6);
    let plain = write_offset_file(&sessions, "rollout-grown.jsonl", at, 1_000);
    scan_saved(30, &sessions, &cache_root, None);

    let grown = Utc::now() - Duration::days(2);
    let body = format!("{}\n{}\n", token_line(at, 1_000), token_line(grown, 1_700));
    archive_with_body(&plain, &body, grown);

    assert_window_matches(30, &sessions, &cache_root, "grown, then archived");
    assert_eq!(oracle(30, &sessions).input, 1_700);
    // One decode is enough: the entry now describes the archive.
    let decodes = || crate::cost_scanner::codex::ARCHIVE_DECODES.with(std::cell::Cell::get);
    let before = decodes();
    scan_saved(30, &sessions, &cache_root, None);
    assert_eq!(decodes(), before);
}

#[test]
fn an_archived_rollout_read_past_the_decode_cap_keeps_its_rows() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let at = Utc::now() - Duration::days(6);
    let later = Utc::now() - Duration::days(2);
    let first = format!("{}\n", token_line(at, 1_000));
    let body = format!("{first}{}\n", token_line(later, 1_700));
    let plain =
        partition_dir(&sessions, at.with_timezone(&Local).date_naive()).join("rollout-big.jsonl");
    write_file(&plain, &body, later);
    let scan = || {
        CostScanner::new(30)
            .with_cache_root(&cache_root)
            .with_sessions_dirs(vec![sessions.clone()])
            .with_options(CostScanOptions {
                codex_zst_max_decompressed_bytes: Some(first.len() as u64 + 10),
                ..CostScanOptions::default()
            })
            .scan_codex_detailed_with_cache(None)
            .0
    };
    assert_eq!(scan().input_tokens, 1_700);
    archive_with_body(&plain, &body, later);
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));
    assert_eq!(scan().input_tokens, 1_700);
}

fn typed_line(id: &str, at: DateTime<Utc>, input: u64, total: u64) -> String {
    let tokens = |input: u64| {
        serde_json::json!({"input_tokens": input, "cached_input_tokens": 0,
            "output_tokens": 0, "reasoning_output_tokens": 0})
    };
    serde_json::json!({
        "type": "token_usage_record",
        "timestamp": at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string(),
        "payload": {
            "thread_id": "synthetic-thread",
            "session_id": "synthetic-thread",
            "turn_id": "synthetic-turn",
            "response_id": id,
            "usage": tokens(input),
            "thread_token_usage": tokens(total),
            "turn_token_usage": tokens(total),
        }
    })
    .to_string()
}

#[test]
fn typed_rows_dated_after_the_files_mtime_are_read_by_a_later_scan() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let at = Utc::now() - Duration::days(6);
    let ahead = Utc::now() - Duration::days(2);
    let path = partition_dir(&sessions, at.with_timezone(&Local).date_naive()).join("typed.jsonl");
    let ts = at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let head = [
        serde_json::json!({"type": "session_meta", "timestamp": ts,
            "payload": {"id": "synthetic-thread"}})
        .to_string(),
        serde_json::json!({"type": "turn_context", "timestamp": ts,
            "payload": {"turn_id": "synthetic-turn", "model": "gpt-5"}})
        .to_string(),
        typed_line("r1", at, 1_000, 1_000),
    ];
    write_file(&path, &format!("{}\n", head.join("\n")), at);
    append_line(&path, &typed_line("r2", ahead, 700, 1_700), at);
    scan_saved(30, &sessions, &cache_root, None);
    age_read_ranges(&cache_root, 5);

    // As the earlier scan left it: every byte read, the later row not counted.
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    let ahead_day = CostUsageDayRange::day_key(ahead.with_timezone(&Local).date_naive());
    let entry = cache.files.values_mut().next().unwrap();
    assert!(entry.days.remove(&ahead_day).is_some());
    cache.days.remove(&ahead_day);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    assert_window_matches(30, &sessions, &cache_root, "typed row ahead of the mtime");
    assert_eq!(oracle(30, &sessions).input, 1_700);
}

struct Rng(u64);

impl Rng {
    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    fn index(&mut self, len: usize) -> usize {
        usize::try_from(self.below(len as u64)).expect("below(len) is less than len")
    }
}

struct Tracked {
    path: PathBuf,
    at: DateTime<Utc>,
}

fn add_file(sessions: &Path, rng: &mut Rng, counter: u64, files: &mut Vec<Tracked>) {
    let at = Utc::now() - Duration::days(rng.below(60).cast_signed()) - Duration::minutes(1);
    let path = write_offset_file(
        sessions,
        &format!("r-{counter}.jsonl"),
        at,
        100_000 + counter,
    );
    files.push(Tracked { path, at });
}

fn random_histories_match(cases: std::ops::Range<u64>) {
    for case in cases {
        let seed = (case + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
        let mut rng = Rng(seed);
        let (_root, sessions, cache_root) = codex_scan_dirs();
        let mut files: Vec<Tracked> = Vec::new();
        let mut counter: u64 = 0;
        let mut limit: Option<usize> = None;
        for _ in 0..6 {
            counter += 1;
            add_file(&sessions, &mut rng, counter, &mut files);
        }

        let steps = 5 + rng.below(8);
        for _ in 0..steps {
            counter += 1;
            let mtime = Utc::now() - Duration::hours(2) + Duration::seconds(counter.cast_signed());
            match rng.below(100) {
                0..=34 => {
                    let days = [1_u32, 7, 30, 90][rng.index(4)];
                    scan_saved(days, &sessions, &cache_root, limit);
                }
                35..=49 if !files.is_empty() => {
                    let index = rng.index(files.len());
                    let at = files[index].at;
                    let line = token_line(at, (counter + 1) * 1_000_000);
                    append_line(&files[index].path, &line, mtime);
                }
                50..=64 => add_file(&sessions, &mut rng, counter, &mut files),
                65..=74 if !files.is_empty() => {
                    let index = rng.index(files.len());
                    fs::remove_file(&files[index].path).unwrap();
                    files.swap_remove(index);
                }
                75..=84 if !files.is_empty() => {
                    let index = rng.index(files.len());
                    let body = format!("{}\n", token_line(files[index].at, 100_000 + counter));
                    write_file(&files[index].path, &body, mtime);
                }
                85..=89 if !files.is_empty() => {
                    let index = rng.index(files.len());
                    write_file(&files[index].path, "", mtime);
                }
                90..=99 => limit = Some([0_usize, 1, 3][rng.index(3)]),
                _ => {}
            }
        }

        for days in [1_u32, 7, 30, 90] {
            scan_saved(days, &sessions, &cache_root, None);
            let (totals, _) = scan_saved(days, &sessions, &cache_root, None);
            assert_eq!(
                totals,
                oracle(days, &sessions),
                "case {case}, seed {seed:#x}, window {days} days"
            );
        }
    }
}

#[test]
fn random_histories_0_to_11_match_a_fresh_scan() {
    random_histories_match(0..12);
}

#[test]
fn random_histories_12_to_23_match_a_fresh_scan() {
    random_histories_match(12..24);
}

#[test]
fn random_histories_24_to_35_match_a_fresh_scan() {
    random_histories_match(24..36);
}

#[test]
fn random_histories_36_to_47_match_a_fresh_scan() {
    random_histories_match(36..48);
}

#[test]
fn random_histories_48_to_59_match_a_fresh_scan() {
    random_histories_match(48..60);
}

#[test]
fn random_histories_60_to_71_match_a_fresh_scan() {
    random_histories_match(60..72);
}

#[test]
fn random_histories_72_to_83_match_a_fresh_scan() {
    random_histories_match(72..84);
}

#[test]
fn random_histories_84_to_95_match_a_fresh_scan() {
    random_histories_match(84..96);
}

#[test]
fn a_resume_for_a_short_window_keeps_appended_rows_older_than_it_for_longer_windows() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let path = partition_dir(&sessions, Local::now().date_naive()).join("grow.jsonl");
    write_file(
        &path,
        &format!("{}\n", token_line(Utc::now() - Duration::days(1), 1_000)),
        Utc::now() - Duration::minutes(5),
    );

    let steady = partition_dir(&sessions, Local::now().date_naive()).join("steady.jsonl");
    write_file(
        &steady,
        &format!("{}\n", token_line(Utc::now() - Duration::days(2), 500)),
        Utc::now() - Duration::minutes(5),
    );
    assert_window_matches(30, &sessions, &cache_root, "before append");
    append_line(
        &path,
        &token_line(Utc::now() - Duration::days(10), 2_000),
        Utc::now(),
    );
    assert_window_matches(7, &sessions, &cache_root, "short window after append");

    let expected = oracle(30, &sessions);
    let (totals, stats) = scan_saved(30, &sessions, &cache_root, None);
    assert_eq!(totals, expected, "30-day window after a 7-day resume");
    assert_eq!(
        stats.files_parsed, 1,
        "30-day window should parse only the appended file, not the unchanged one"
    );
    let (again, again_stats) = scan_saved(30, &sessions, &cache_root, None);
    assert_eq!(again, expected, "second 30-day scan");
    assert_eq!(
        again_stats.files_parsed, 0,
        "second 30-day scan should parse nothing"
    );
}

/// A scan window: `Some(days)` is a bounded window, `None` the all-available scan.
type Window = Option<u32>;

const WINDOWS: [Window; 5] = [Some(1), Some(7), Some(30), Some(90), None];

fn window_scanner(
    window: Window,
    sessions: &Path,
    cache_root: &Path,
    limit: Option<usize>,
) -> CostScanner {
    let mut options = CostScanOptions::app_driven();
    if let Some(limit) = limit {
        options.codex_candidate_limit = limit;
    }
    let scanner = match window {
        Some(days) => CostScanner::new(days),
        None => {
            CostScanner::for_period(crate::cost_reporting_period::CostReportingPeriod::AllAvailable)
        }
    };
    scanner
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .with_options(options)
}

/// The fresh-cache result for one window: what the saved cache must equal.
fn window_oracle(window: Window, sessions: &Path) -> Totals {
    let root = tempfile::tempdir().unwrap();
    let (summary, _) =
        window_scanner(window, sessions, root.path(), None).scan_codex_detailed(None);
    Totals::of(&summary)
}

fn window_scan_saved(
    window: Window,
    sessions: &Path,
    cache_root: &Path,
    limit: Option<usize>,
) -> (Totals, CostScanStats) {
    let (summary, stats, mut cache) =
        window_scanner(window, sessions, cache_root, limit).scan_codex_detailed_with_cache(None);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
    (Totals::of(&summary), stats)
}

/// The time for a row appended to a file. A file whose age is in the 94-, 34-,
/// 11- or 4-day band gets a row no newer than that limit, so the row stays out of
/// the windows the file's folder day is out of. Younger files keep their own time.
fn appended_row_time(file_at: DateTime<Utc>, rng: &mut Rng) -> DateTime<Utc> {
    let age_days = (Utc::now() - file_at).num_days();
    let lower_days: i64 = match age_days {
        90.. => 90,
        30.. => 30,
        7.. => 7,
        1.. => 1,
        _ => return file_at,
    };
    let span = (Utc::now() - Duration::days(lower_days) - file_at).num_seconds();
    file_at + Duration::seconds(rng.below(span.max(1) as u64).cast_signed())
}

/// Runs `steps` random steps from one seed and checks every comparable window
/// against a fresh scan. Returns how many windows were compared.
fn random_steps_match_a_fresh_scan(seed: u64, steps: u32) -> u32 {
    let mut rng = Rng(seed);
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let mut files: Vec<Tracked> = Vec::new();
    let mut counter: u64 = 0;
    let mut limit: Option<usize> = None;
    for _ in 0..8 {
        counter += 1;
        add_file(&sessions, &mut rng, counter, &mut files);
    }

    let mut compared = 0_u32;
    for _ in 0..steps {
        counter += 1;
        let mtime = Utc::now() - Duration::hours(2) + Duration::seconds(counter.cast_signed());
        match rng.below(100) {
            0..=34 => {
                let window = WINDOWS[rng.index(WINDOWS.len())];
                let (totals, stats) = window_scan_saved(window, &sessions, &cache_root, limit);
                if stats.files_deferred == 0 {
                    let expected = window_oracle(window, &sessions);
                    assert_eq!(
                        totals, expected,
                        "seed {seed:#x}, step {counter}: window {window:?}, limit {limit:?}"
                    );
                    compared += 1;
                }
            }
            35..=49 if !files.is_empty() => {
                let index = rng.index(files.len());
                let at = appended_row_time(files[index].at, &mut rng);
                let line = token_line(at, (counter + 1) * 1_000_000);
                append_line(&files[index].path, &line, mtime);
            }
            50..=59 if files.len() < 30 => add_file(&sessions, &mut rng, counter, &mut files),
            60..=67 if !files.is_empty() => {
                let index = rng.index(files.len());
                fs::remove_file(&files[index].path).unwrap();
                files.swap_remove(index);
            }
            68..=75 if !files.is_empty() => {
                let index = rng.index(files.len());
                let body = format!("{}\n", token_line(files[index].at, 100_000 + counter));
                write_file(&files[index].path, &body, mtime);
            }
            76..=79 if !files.is_empty() => {
                let index = rng.index(files.len());
                write_file(&files[index].path, "", mtime);
            }
            80..=84 => limit = Some([0_usize, 1, 3][rng.index(3)]),
            85..=89 => limit = None,
            _ => {}
        }
    }

    limit = None;
    for window in WINDOWS {
        window_scan_saved(window, &sessions, &cache_root, limit);
        let (totals, stats) = window_scan_saved(window, &sessions, &cache_root, limit);
        assert_eq!(
            stats.files_deferred, 0,
            "seed {seed:#x}, final sweep: window {window:?}"
        );
        assert_eq!(
            totals,
            window_oracle(window, &sessions),
            "seed {seed:#x}, final sweep: window {window:?}"
        );
        compared += 1;
    }
    compared
}

/// 400 comparisons across 20 seeds, per seed.
const MIN_COMPARED_PER_SEED: u32 = 20;

fn one_hundred_random_steps_match(index: u64) {
    let seed =
        0x5EED_C0DE_2026_1226_u64.wrapping_add(index.wrapping_mul(0x9E37_79B9_7F4A_7C15)) | 1;
    let compared = random_steps_match_a_fresh_scan(seed, 100);
    assert!(
        compared >= MIN_COMPARED_PER_SEED,
        "seed {seed:#x}: only {compared} comparisons ran in 100 steps; the random steps are too sparse"
    );
}

#[test]
fn one_hundred_random_steps_from_seed_0_match_a_fresh_scan() {
    one_hundred_random_steps_match(0);
}

#[test]
fn one_hundred_random_steps_from_seed_1_match_a_fresh_scan() {
    one_hundred_random_steps_match(1);
}

#[test]
fn one_hundred_random_steps_from_seed_2_match_a_fresh_scan() {
    one_hundred_random_steps_match(2);
}

#[test]
fn one_hundred_random_steps_from_seed_3_match_a_fresh_scan() {
    one_hundred_random_steps_match(3);
}

#[test]
fn one_hundred_random_steps_from_seed_4_match_a_fresh_scan() {
    one_hundred_random_steps_match(4);
}

#[test]
fn one_hundred_random_steps_from_seed_5_match_a_fresh_scan() {
    one_hundred_random_steps_match(5);
}

#[test]
fn one_hundred_random_steps_from_seed_6_match_a_fresh_scan() {
    one_hundred_random_steps_match(6);
}

#[test]
fn one_hundred_random_steps_from_seed_7_match_a_fresh_scan() {
    one_hundred_random_steps_match(7);
}

/// A file last written two days ago is scanned with yesterday as its end, then again
/// today. The clock cannot move, so the first scan's end is set to yesterday's key by
/// hand, as a scan run before midnight would leave it. The file must not be parsed
/// again, and totals must match a fresh scan.
#[test]
fn a_log_scanned_before_midnight_is_not_parsed_again_after_it() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let two_days_ago = Utc::now() - Duration::days(2);
    write_offset_file(&sessions, "midnight.jsonl", two_days_ago, 4_242);
    let expected = window_oracle(Some(7), &sessions);

    window_scan_saved(Some(7), &sessions, &cache_root, None);
    let yesterday = Local::now().date_naive() - Duration::days(1);
    let yesterday_key = crate::core::CostUsageDayRange::day_key(yesterday);
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    for entry in cache.files.values_mut() {
        entry.codex_parsed_until_key = Some(yesterday_key.clone());
    }
    cache.scan_until_key = Some(yesterday_key);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let (totals, stats) = window_scan_saved(Some(7), &sessions, &cache_root, None);
    assert_eq!(
        stats.files_parsed, 0,
        "the log was parsed again after midnight"
    );
    assert_eq!(totals, expected);
}

/// Forks archived together with their parent can no longer be billed from a new decode.
/// The first scan of the next day must keep them, also when there are more of them than
/// one pass may read.
#[test]
fn archived_forks_are_kept_by_the_first_scan_of_the_next_day() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let fork = recent_codex_fixture_time() - Duration::days(3);
    let base = fork - Duration::minutes(5);
    let mut logs = vec![write_codex_fork_session_fixture(
        &sessions,
        "rollout-parent.jsonl",
        "parent-id",
        None,
        fork,
        base,
        &[100, 150],
    )];
    for n in 0..6 {
        logs.push(write_codex_fork_session_fixture(
            &sessions,
            &format!("rollout-child-{n}.jsonl"),
            &format!("child-{n}"),
            Some("parent-id"),
            fork,
            fork + Duration::seconds(1),
            &[150, 180],
        ));
    }
    let (expected, _) = scan_saved(7, &sessions, &cache_root, None);
    assert_eq!(expected.input, 150 + 6 * 30);
    for log in &logs {
        let body = fs::read_to_string(log).unwrap();
        archive_with_body(log, &body, fork);
    }
    assert_eq!(scan_saved(7, &sessions, &cache_root, None).0, expected);

    // As yesterday's last scan would have left it: rows read up to yesterday, and a
    // window that ends one padded day later, today.
    let today = Local::now().date_naive();
    let yesterday = CostUsageDayRange::day_key(today - Duration::days(1));
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert!(!cache.codex_scan_incomplete);
    cache.scan_until_key = Some(CostUsageDayRange::day_key(today));
    for entry in cache.files.values_mut() {
        entry.codex_parsed_until_key = Some(yesterday.clone());
    }
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let (totals, _) = scan_saved(7, &sessions, &cache_root, Some(4));
    assert_eq!(totals, expected);
    let cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert!(
        !cache.codex_scan_incomplete,
        "archived forks were queued again"
    );
}

/// Archived forks keep their baseline when the lookback window widens past the
/// range that cached them, and re-decoding them adds no work to a repeated scan.
#[test]
fn archived_forks_are_kept_when_the_lookback_window_widens() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let fork = recent_codex_fixture_time() - Duration::days(3);
    let base = fork - Duration::minutes(5);
    let mut logs = vec![write_codex_fork_session_fixture(
        &sessions,
        "rollout-parent.jsonl",
        "parent-id",
        None,
        fork,
        base,
        &[100, 150],
    )];
    for n in 0..6 {
        logs.push(write_codex_fork_session_fixture(
            &sessions,
            &format!("rollout-child-{n}.jsonl"),
            &format!("child-{n}"),
            Some("parent-id"),
            fork,
            fork + Duration::seconds(1),
            &[150, 180],
        ));
    }
    write_offset_file(
        &sessions,
        "rollout-standalone.jsonl",
        recent_codex_fixture_time() - Duration::days(7),
        200,
    );
    let (seven, _) = scan_saved(7, &sessions, &cache_root, None);
    assert_eq!(seven.input, 150 + 6 * 30);
    for log in &logs {
        let body = fs::read_to_string(log).unwrap();
        archive_with_body(log, &body, fork);
    }
    assert_eq!(scan_saved(7, &sessions, &cache_root, None).0.input, 330);

    let (eight, _) = scan_saved(8, &sessions, &cache_root, None);
    assert_eq!(eight.input, 530);
    let cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert!(!cache.codex_scan_incomplete);
    assert_eq!(scan_saved(9, &sessions, &cache_root, None).0.input, 530);
    assert_eq!(scan_saved(30, &sessions, &cache_root, None).0.input, 530);

    let decodes = || crate::cost_scanner::codex::ARCHIVE_DECODES.with(std::cell::Cell::get);
    let before = decodes();
    assert_eq!(scan_saved(8, &sessions, &cache_root, None).0.input, 530);
    assert_eq!(decodes(), before);
}

/// Widening with a candidate limit must converge across bounded passes without
/// re-queuing forks that were already decoded for the wider window.
#[test]
fn archived_forks_converge_when_widening_with_a_small_candidate_limit() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let fork = recent_codex_fixture_time() - Duration::days(3);
    let base = fork - Duration::minutes(5);
    let mut logs = vec![write_codex_fork_session_fixture(
        &sessions,
        "rollout-parent.jsonl",
        "parent-id",
        None,
        fork,
        base,
        &[100, 150],
    )];
    for n in 0..6 {
        logs.push(write_codex_fork_session_fixture(
            &sessions,
            &format!("rollout-child-{n}.jsonl"),
            &format!("child-{n}"),
            Some("parent-id"),
            fork,
            fork + Duration::seconds(1),
            &[150, 180],
        ));
    }
    let (expected, _) = scan_saved(7, &sessions, &cache_root, None);
    assert_eq!(expected.input, 330);
    for log in &logs {
        let body = fs::read_to_string(log).unwrap();
        archive_with_body(log, &body, fork);
    }

    let mut passes = 0;
    let totals = loop {
        passes += 1;
        let (totals, _) = scan_saved(8, &sessions, &cache_root, Some(4));
        let cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
        if !cache.codex_scan_incomplete {
            break totals;
        }
        assert!(passes < 5, "widening did not converge within 5 passes");
    };
    assert_eq!(totals, expected);
    assert!(passes <= 5);

    let decodes = || crate::cost_scanner::codex::ARCHIVE_DECODES.with(std::cell::Cell::get);
    let before = decodes();
    assert_eq!(scan_saved(8, &sessions, &cache_root, None).0.input, 330);
    assert_eq!(decodes(), before);
}
