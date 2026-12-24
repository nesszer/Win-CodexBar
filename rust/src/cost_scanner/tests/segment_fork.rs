//! Forks of a paginated thread that was continued in a second physical log.
//!
//! `rollout-<time>-<thread>_<segment>.jsonl` continues the thread's cumulative
//! counters, so a fork inherits the counters of every segment written before
//! it, not only those of the unsuffixed rollout (#1401).
use super::direct_fork::{billed_input, timestamp, token_count, write_rows};
use super::*;
use serde_json::{Value, json};

const ROOT: &str = "00000000-0000-4000-8000-00000000000a";
const THREAD: &str = "00000000-0000-4000-8000-000000000001";
const SEGMENT: &str = "00000000-0000-4000-8000-000000000002";
const SECOND_SEGMENT: &str = "00000000-0000-4000-8000-000000000003";
const FORK: &str = "00000000-0000-4000-8000-000000000004";
const NESTED_FORK: &str = "00000000-0000-4000-8000-000000000005";

struct Thread {
    _root: tempfile::TempDir,
    sessions: PathBuf,
    cache_root: PathBuf,
    day_dir: PathBuf,
    base: DateTime<Utc>,
}

impl Thread {
    fn new() -> Self {
        let (root, sessions, cache_root) = codex_scan_dirs();
        let base = recent_codex_fixture_time();
        let day_dir = partition_dir(&sessions, base.with_timezone(&Local).date_naive());
        Self {
            _root: root,
            sessions,
            cache_root,
            day_dir,
            base,
        }
    }

    /// Write one paginated log named `name_id`, created at `created`, with
    /// `(second, total, last)` token rows.
    fn write(
        &self,
        name_id: &str,
        thread: &str,
        forked_from: Option<&str>,
        history_base: Option<&str>,
        created: i64,
        rows: &[(i64, i64, i64)],
    ) -> PathBuf {
        let at = |second| self.base + Duration::seconds(second);
        let mut payload = json!({
            "id": thread, "session_id": thread, "thread_source": "user",
            "history_mode": "paginated",
        });
        if let Some(parent) = forked_from {
            payload["forked_from_id"] = json!(parent);
        }
        if let Some(base) = history_base {
            payload["history_base"] = json!({"thread_id": base});
        }
        let mut lines: Vec<Value> = vec![json!({
            "type": "session_meta", "timestamp": timestamp(at(created)), "payload": payload,
        })];
        lines.extend(
            rows.iter()
                .map(|(second, total, last)| token_count(at(*second), *total, *last)),
        );
        write_rows(
            &self.day_dir,
            &format!("rollout-2026-10-10T10-00-00-{name_id}.jsonl"),
            &lines,
        )
    }

    fn thread(&self) -> PathBuf {
        self.write(THREAD, THREAD, None, None, 0, &[(1, 100, 100)])
    }

    fn segment(&self, id: &str, created: i64, rows: &[(i64, i64, i64)]) -> PathBuf {
        let name = format!("{THREAD}_{id}");
        self.write(&name, THREAD, None, Some(THREAD), created, rows)
    }

    fn fork(&self, created: i64, rows: &[(i64, i64, i64)]) -> PathBuf {
        self.write(FORK, FORK, Some(THREAD), Some(THREAD), created, rows)
    }

    /// A fork whose log opens with copies of its parent's rows, `(second, usage)`
    /// without cumulative counters, before its own rows.
    fn fork_with_copied_usage(
        &self,
        created: i64,
        copied: &[(i64, i64)],
        rows: &[(i64, i64, i64)],
    ) -> PathBuf {
        let path = self.fork(created, rows);
        let body = std::fs::read_to_string(&path).unwrap();
        let (meta, own) = body.split_once('\n').unwrap();
        let copied = copied
            .iter()
            .map(|(second, input)| {
                let row = json!({
                    "type": "event_msg",
                    "timestamp": timestamp(self.base + Duration::seconds(*second)),
                    "payload": {
                        "type": "token_count", "input_tokens": input, "output_tokens": 0,
                    },
                });
                format!("{row}\n")
            })
            .collect::<String>();
        std::fs::write(&path, format!("{meta}\n{copied}{own}")).unwrap();
        path
    }

    /// A thread at 100, its segment at 130 and a fork that adds 5, all scanned.
    fn continued_and_forked(&self) -> (PathBuf, PathBuf) {
        self.thread();
        let segment = self.segment(SEGMENT, 2, &[(3, 130, 30)]);
        let fork = self.fork(4, &[(5, 130, 30), (6, 135, 5)]);
        let (_, cache) = self.scan();
        assert_eq!(billed_input(&cache, &fork), 5);
        (segment, fork)
    }

    /// Compress a log to its `.zst` twin, as Codex does with a finished one.
    fn archive(&self, path: &Path) {
        let body = std::fs::read(path).unwrap();
        let level = ruzstd::encoding::CompressionLevel::Fastest;
        self.archive_as(path, &ruzstd::encoding::compress_to_vec(&body[..], level));
    }

    fn archive_as(&self, path: &Path, zst: &[u8]) {
        std::fs::write(path.with_extension("jsonl.zst"), zst).unwrap();
        let moved = self.cache_root.with_file_name(path.file_name().unwrap());
        std::fs::rename(path, moved).unwrap();
    }

    fn edit_cached(&self, path: &Path, edit: impl FnOnce(&mut CostUsageFileUsage)) {
        let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&self.cache_root));
        edit(
            cache
                .files
                .get_mut(&path.to_string_lossy().to_string())
                .unwrap(),
        );
        JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&self.cache_root));
    }

    /// Give a cached fork the entry of a build that ignored segments: billed as
    /// 35 against the first log's 100.
    fn forget_segments(&self, fork: &Path) {
        self.edit_cached(fork, |usage| {
            let state = usage.codex_fork_accounting_state.as_mut().unwrap();
            state.inherited_totals.as_mut().unwrap().input = 100;
            state.parent_segments.clear();
            for tokens in usage.days.values_mut().flat_map(HashMap::values_mut) {
                tokens[0] = 35;
            }
        });
    }

    fn scan(&self) -> (CostSummary, CostUsageCache) {
        let scanner = app_scanner(7, &self.cache_root, &self.sessions);
        let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
        (summary, cache)
    }
}

fn assert_unresolved(cache: &CostUsageCache, path: &Path) {
    let usage = &cache.files[&path.to_string_lossy().to_string()];
    assert!(usage.codex_unresolved_fork_parent);
    assert!(usage.days.is_empty());
}

#[test]
fn fork_after_a_continuation_subtracts_every_earlier_segment() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);

    // Cold scan, then an unchanged scan from the cache.
    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 135);
        assert!(!cache.codex_scan_incomplete);
    }
}

#[test]
fn fork_uses_the_latest_of_several_segments() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    thread.segment(SECOND_SEGMENT, 4, &[(5, 170, 40)]);
    let fork = thread.fork(6, &[(7, 170, 40), (8, 175, 5)]);

    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 175);
}

#[test]
fn fork_before_a_continuation_ignores_the_later_segment() {
    let thread = Thread::new();
    thread.thread();
    let fork = thread.fork(2, &[(3, 100, 100), (4, 105, 5)]);
    thread.segment(SEGMENT, 5, &[(6, 130, 30)]);

    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 135);
    }
}

#[test]
fn a_segment_without_tokens_keeps_the_earlier_counters() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[]);
    let fork = thread.fork(4, &[(5, 100, 100), (6, 105, 5)]);

    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 105);
}

/// Only a log's last counters are cached, so a segment that went on past the
/// fork cannot prove the counters at the fork. The first segment's stale 100
/// must not stand in for them.
#[test]
fn a_segment_that_continues_past_the_fork_leaves_it_unresolved() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30), (7, 150, 20)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);

    let (summary, cache) = thread.scan();
    assert_unresolved(&cache, &fork);
    assert_eq!(summary.input_tokens, 150);
}

/// A fork counted before its parent's segment was known is counted again in the
/// refresh that finds the segment, so no refresh reports the old total as
/// complete.
#[test]
fn a_segment_found_later_corrects_a_counted_fork() {
    let thread = Thread::new();
    thread.thread();
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    let (_, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 35);

    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
    assert!(summary.history_coverage_established);
}

/// With no room to check the fork again, the refresh is not reported complete.
#[test]
fn a_fork_that_waits_for_its_recheck_leaves_the_scan_incomplete() {
    let thread = Thread::new();
    thread.thread();
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    thread.scan();

    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let mut options = CostScanOptions::app_driven();
    options.codex_candidate_limit = 1;
    let scanner = app_scanner(7, &thread.cache_root, &thread.sessions).with_options(options);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert!(cache.codex_scan_incomplete);
    assert!(!summary.history_coverage_established);

    let (summary, cache, _) = super::direct_fork::scan_to_completion_with_passes(&scanner);
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}

/// A fork without token rows hands its origin to its own fork, so both change.
#[test]
fn a_segment_found_later_corrects_a_fork_of_an_empty_fork() {
    let thread = Thread::new();
    thread.thread();
    thread.fork(4, &[]);
    let rows = [(6, 130, 30), (7, 135, 5)];
    let nested = thread.write(NESTED_FORK, NESTED_FORK, Some(FORK), Some(FORK), 5, &rows);
    let (_, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &nested), 35);

    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &nested), 5);
    assert_eq!(summary.input_tokens, 135);
    assert!(!cache.codex_scan_incomplete);
}

#[test]
fn a_segment_found_later_corrects_an_archived_fork() {
    let thread = Thread::new();
    thread.thread();
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    thread.scan();
    thread.archive(&fork);
    let (_, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 35);

    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
    assert!(!cache.codex_scan_incomplete);
}

/// The segment is already cached, and the fork was archived with a baseline from
/// a build that ignored segments.
#[test]
fn an_archived_fork_with_a_baseline_that_missed_a_segment_is_counted_again() {
    let thread = Thread::new();
    let (_, fork) = thread.continued_and_forked();
    thread.archive(&fork);
    thread.forget_segments(&fork);
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}

/// A baseline that did account for the segment is kept without another decode,
/// whether the segment is live or archived with the fork.
#[test]
fn an_archived_fork_with_a_checked_baseline_is_not_decoded_again() {
    for archive_segment in [false, true] {
        let thread = Thread::new();
        let (segment, fork) = thread.continued_and_forked();
        thread.archive(&fork);
        if archive_segment {
            thread.archive(&segment);
        }
        let scanner = app_scanner(7, &thread.cache_root, &thread.sessions);
        let (summary, stats, cache) = scanner.scan_codex_detailed_with_cache(None);
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 135);
        let fork = fork.to_string_lossy().to_string();
        assert!(!stats.codex_history_read_paths.contains(&fork));
    }
}

/// The old baseline is not reused once the segment it missed is archived.
#[test]
fn an_archived_segment_corrects_a_baseline_that_missed_it() {
    for archive_fork in [false, true] {
        let thread = Thread::new();
        let (segment, fork) = thread.continued_and_forked();
        thread.archive(&segment);
        if archive_fork {
            thread.archive(&fork);
        }
        thread.forget_segments(&fork);
        for _ in 0..2 {
            let (summary, cache) = thread.scan();
            assert_eq!(billed_input(&cache, &fork), 5);
            assert_eq!(summary.input_tokens, 135);
            assert!(!cache.codex_scan_incomplete);
        }
    }
}

/// The archive cannot be read and the fork replays nothing, so nothing gives the
/// right baseline and the old one is known to be wrong.
#[test]
fn a_baseline_that_missed_an_unreadable_archived_segment_is_dropped() {
    let thread = Thread::new();
    let (segment, fork) = thread.continued_and_forked();
    thread.archive_as(&segment, b"synthetic frame");
    thread.forget_segments(&fork);
    let (summary, cache) = thread.scan();
    assert_unresolved(&cache, &fork);
    assert_eq!(summary.input_tokens, 130);
}

/// Once an archived segment is decoded with rows past the fork, its counters at
/// the fork cannot be told. Only a baseline checked against it before is kept.
#[test]
fn a_checked_baseline_outlives_an_archived_segment_that_went_on() {
    for checked in [true, false] {
        let thread = Thread::new();
        let (segment, fork) = thread.continued_and_forked();
        thread.archive_as(&segment, b"synthetic frame");
        if !checked {
            thread.forget_segments(&fork);
        }
        thread.edit_cached(&segment, |usage| {
            usage.last_totals.as_mut().unwrap().input = 150;
            usage.codex_last_token_timestamp = Some(timestamp(thread.base + Duration::seconds(7)));
        });
        let (_, cache) = thread.scan();
        if checked {
            assert_eq!(billed_input(&cache, &fork), 5);
        } else {
            assert_unresolved(&cache, &fork);
        }
    }
}

/// A new fork's own rows all follow the fork, so it replays nothing. The archive
/// itself shows that the segment's cached counters are complete.
#[test]
fn a_new_fork_of_an_archived_segment_is_counted() {
    let thread = Thread::new();
    thread.thread();
    let segment = thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    thread.scan();
    thread.archive(&segment);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 135);
        assert!(summary.history_coverage_established);
    }

    // The same logs give the same total without the old cache.
    std::fs::rename(&thread.cache_root, thread.cache_root.with_extension("old")).unwrap();
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
    assert!(summary.history_coverage_established);
}

/// The segment grew after its last scan and was then archived, so its cached
/// counters are not the ones the fork inherited.
#[test]
fn a_new_fork_of_an_archived_segment_that_grew_unscanned_stays_unresolved() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    thread.scan();
    let segment = thread.segment(SEGMENT, 2, &[(3, 130, 30), (4, 160, 30)]);
    thread.archive(&segment);
    let fork = thread.fork(5, &[(6, 160, 30), (7, 165, 5)]);
    let (summary, cache) = thread.scan();
    assert_unresolved(&cache, &fork);
    assert_eq!(summary.input_tokens, 130);
    assert!(!summary.history_coverage_established);
}

/// The parser bills a copied row that has only its own usage in full, so the
/// archive's counters cannot make up for it: this fork would add 135, not 5.
#[test]
fn a_new_fork_that_copied_usage_without_totals_stays_unresolved() {
    let thread = Thread::new();
    thread.thread();
    let segment = thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    thread.scan();
    thread.archive(&segment);
    let fork = thread.fork_with_copied_usage(4, &[(1, 100), (3, 30)], &[(6, 135, 5)]);
    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_unresolved(&cache, &fork);
        assert_eq!(summary.input_tokens, 130);
        assert!(!summary.history_coverage_established);
    }
}

/// Only a fork that was read up to its first own row is known to have copied no
/// usage. One such row without totals is enough to rule the archive out.
#[test]
fn a_fork_replay_tells_no_copied_rows_from_unusable_ones() {
    let thread = Thread::new();
    let fork_at = timestamp(thread.base + Duration::seconds(4));
    let read = |path: &Path, limit| {
        let replay = crate::core::codex_fork_inherited_totals(path, &fork_at, limit);
        assert_eq!(replay.inherited, None);
        replay.prefix_is_cumulative
    };

    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    assert!(read(&fork, None));
    let body = std::fs::read_to_string(&fork).unwrap();
    let meta = i64::try_from(body.find('\n').unwrap() + 1).unwrap();
    assert!(!read(&fork, Some(meta)));

    let fork = thread.fork(4, &[]);
    assert!(read(&fork, None));

    let fork = thread.fork_with_copied_usage(4, &[(3, 30)], &[(5, 135, 5)]);
    assert!(!read(&fork, None));
    let fork = thread.fork_with_copied_usage(4, &[(3, 30)], &[(2, 100, 100), (5, 135, 5)]);
    assert!(!read(&fork, None));
}

/// Every thread in the chain is a continued fork of the one before it. Both of
/// its logs name the same parent, which must not double the work per level.
#[test]
fn a_chain_of_continued_forks_validates_each_log_once() {
    const LEVELS: i64 = 12;
    let id = |kind: i64, level: i64| format!("00000000-0000-4000-8000-{kind:04}{level:08}");
    let thread = Thread::new();
    let mut last = PathBuf::new();
    for level in 0..LEVELS {
        let own = id(1, level);
        let parent = (level > 0).then(|| id(1, level - 1));
        let (parent, at, total) = (parent.as_deref(), level * 10, level * 20);
        last = thread.write(&own, &own, parent, parent, at, &[(at + 1, total + 10, 10)]);
        if level + 1 < LEVELS {
            let name = format!("{own}_{}", id(2, level));
            let rows = [(at + 3, total + 20, 10)];
            thread.write(&name, &own, parent, Some(&own), at + 2, &rows);
        }
    }
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &last), 10);
    assert_eq!(
        summary.input_tokens,
        u64::try_from(LEVELS * 20 - 10).unwrap()
    );

    let planner = CodexLineagePlanner::new(&cache);
    let validations = CodexLineagePlanner::log_validations(|| {
        let usage = &cache.files[&last.to_string_lossy().to_string()];
        assert!(planner.cached_usage_is_safe(&cache, usage));
    });
    assert_eq!(validations, usize::try_from((LEVELS - 1) * 2).unwrap());
}

/// The continued thread is itself a fork, so its segment also names the root.
#[test]
fn fork_of_a_continued_fork_subtracts_the_segment() {
    let thread = Thread::new();
    thread.write(ROOT, ROOT, None, None, 0, &[(1, 100, 100)]);
    let rows = [(3, 100, 100), (4, 110, 10)];
    thread.write(THREAD, THREAD, Some(ROOT), Some(ROOT), 2, &rows);
    let segment = thread.write(
        &format!("{THREAD}_{SEGMENT}"),
        THREAD,
        Some(ROOT),
        Some(THREAD),
        5,
        &[(6, 140, 30)],
    );
    let fork = thread.fork(7, &[(8, 140, 30), (9, 145, 5)]);

    for _ in 0..2 {
        let (summary, cache) = thread.scan();
        assert_eq!(billed_input(&cache, &segment), 30);
        assert_eq!(billed_input(&cache, &fork), 5);
        assert_eq!(summary.input_tokens, 145);
    }
}

#[test]
fn an_archived_segment_keeps_a_counted_forks_baseline() {
    let thread = Thread::new();
    thread.thread();
    let segment = thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    let (_, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);

    std::fs::write(segment.with_extension("jsonl.zst"), b"synthetic frame").unwrap();
    std::fs::rename(&segment, thread.cache_root.with_file_name("moved.jsonl")).unwrap();
    let (summary, cache) = thread.scan();
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}

#[test]
fn a_bounded_scan_reaches_the_same_total() {
    let thread = Thread::new();
    thread.thread();
    thread.segment(SEGMENT, 2, &[(3, 130, 30)]);
    let fork = thread.fork(4, &[(5, 130, 30), (6, 135, 5)]);
    let mut options = CostScanOptions::app_driven();
    options.codex_max_scan_bytes_per_refresh = 512;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&thread.cache_root)
        .with_sessions_dirs(vec![thread.sessions.clone()]);

    let (summary, cache, _) = super::direct_fork::scan_to_completion_with_passes(&scanner);
    assert_eq!(billed_input(&cache, &fork), 5);
    assert_eq!(summary.input_tokens, 135);
}
