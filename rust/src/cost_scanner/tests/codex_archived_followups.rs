//! Follow-ups to archived `.jsonl.zst` rollouts (#1185): growth never scanned
//! before the archive, unchanged forks of an archived parent, failed fork
//! replays that use up a refresh, and cross-folder twins.

use super::*;

/// `body` compressed into a zstd frame whose header records the content size, as
/// Codex writes it (`set_pledged_src_size`). The `ruzstd` encoder leaves that
/// field out, so it is added here as a four-byte field after the window byte.
fn sized_zst(body: &str) -> Vec<u8> {
    let mut frame = ruzstd::encoding::compress_to_vec(
        body.as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    // No size, no single segment and no dictionary id: the window byte is next.
    assert_eq!(frame[4] & 0b1110_0011, 0, "unexpected frame descriptor");
    frame[4] |= 0b1000_0000;
    let size = u32::try_from(body.len()).unwrap().to_le_bytes();
    frame.splice(6..6, size);
    assert!(frame.len() < body.len(), "the fixture must compress");
    frame
}

/// Archive the current content of `plain` as Codex does, content size included.
fn archive_sized(codex: &CodexHome, plain: &Path) {
    let body = std::fs::read_to_string(plain).unwrap();
    archive_with_zst(plain, &sized_zst(&body), &codex.graveyard);
}

/// A root rollout of `session` with these cumulative counters.
fn write_root(codex: &CodexHome, name: &str, session: &str, totals: &[i64]) -> PathBuf {
    let at = recent_codex_fixture_time();
    write_codex_fork_session_fixture(&codex.sessions, name, session, None, at, at, totals)
}

fn write_parent(codex: &CodexHome, totals: &[i64]) -> PathBuf {
    write_root(codex, "rollout-parent.jsonl", "parent-session", totals)
}

fn reads(stats: &CostScanStats, path: &Path) -> bool {
    stats.codex_history_read_paths.contains(&key(path))
}

#[test]
fn growth_an_archived_rollout_gained_after_its_last_scan_is_counted_once() {
    let codex = CodexHome::new();
    write_parent(&codex, &[100]);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 100);

    let plain = write_parent(&codex, &[100, 180]);
    archive_sized(&codex, &plain);

    let (after, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, 180);
    assert_eq!(after.sessions_count, 1);
    assert!(reads(&stats, &plain));
    assert_eq!(archived_marker(&cache, &plain), Some(true));
    assert!(cache.codex_pending_paths.is_empty());

    let (again, stats, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(again.input_tokens, 180);
    assert!(!reads(&stats, &plain), "a decoded archive is read once");
}

#[test]
fn an_archive_that_holds_nothing_new_is_not_decoded() {
    let codex = CodexHome::new();
    let plain = write_parent(&codex, &[100, 180]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_sized(&codex, &plain);

    let (after, stats, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, 180);
    assert!(!reads(&stats, &plain));
}

#[test]
fn a_rollout_archived_half_parsed_is_completed_from_its_archive() {
    let codex = CodexHome::new();
    let plain = write_parent(&codex, &[100, 180]);
    let (_, _, cache) = budget_scan(&codex, prefix_len(&plain, 2), true);
    assert_eq!(cached_input_total(cached_file(&cache, &plain)), 100);
    assert_eq!(cache.codex_pending_paths, vec![key(&plain)]);

    archive_sized(&codex, &plain);
    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, 180);
    assert!(cache.codex_pending_paths.is_empty());
    assert!(!cache.codex_scan_incomplete);
    assert!(cache.codex_scan_pause_reason.is_none());
}

#[test]
fn a_new_child_forked_after_unscanned_growth_bills_its_own_tokens() {
    // True total 200: the parent's 180 and the child's own 20.
    let codex = CodexHome::new();
    write_parent(&codex, &[100]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let parent = write_parent(&codex, &[100, 180]);
    archive_sized(&codex, &parent);
    write_replaying_child(
        &codex.sessions,
        "parent-session",
        0,
        recent_codex_fixture_time() + Duration::seconds(5),
        &[180],
        20,
    );

    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, 200);
    assert!(cache.codex_pending_paths.is_empty());
}

/// The totals and the archive reads of a scan with this decompressed cap, after
/// a rollout cached whole gained one more row and was archived.
fn grown_archive_under_cap(cap: impl Fn(&Path) -> i64) -> (u64, bool) {
    let codex = CodexHome::new();
    write_parent(&codex, &[100, 180]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let plain = write_parent(&codex, &[100, 180, 250]);
    let cap = u64::try_from(cap(&plain)).unwrap();
    archive_sized(&codex, &plain);
    let options = CostScanOptions {
        codex_zst_max_decompressed_bytes: Some(cap),
        ..CostScanOptions::app_driven()
    };
    let (summary, stats, _) = CostScanner::new(7)
        .with_cache_root(&codex.cache_root)
        .with_sessions_dirs(codex.dirs())
        .with_options(options)
        .scan_codex_detailed_with_cache(None);
    (summary.input_tokens, reads(&stats, &plain))
}

#[test]
fn a_capped_decode_never_replaces_a_longer_cached_prefix() {
    // The cap ends inside the rows already counted, so decoding would lose 80.
    assert_eq!(
        grown_archive_under_cap(|plain| prefix_len(plain, 2)),
        (180, false)
    );
    // A cap past the counted rows can only add to them.
    assert_eq!(
        grown_archive_under_cap(|plain| prefix_len(plain, 4)),
        (250, true)
    );
}

#[test]
fn growth_of_an_archive_with_an_ambiguous_session_keeps_the_counted_rows() {
    // Two rollouts share one session id, so the lineage gate would refuse a new
    // parse and store nothing. The archived entry keeps what it has counted.
    let codex = CodexHome::new();
    write_parent(&codex, &[100]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let plain = write_parent(&codex, &[100, 180]);
    archive_sized(&codex, &plain);
    write_root(&codex, "rollout-same-id.jsonl", "parent-session", &[7]);
    // A fork makes the scanner build its lineage graph.
    write_replaying_child(
        &codex.sessions,
        "parent-session",
        0,
        recent_codex_fixture_time() + Duration::seconds(5),
        &[180],
        20,
    );

    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    let entry = cached_file(&cache, &plain);
    assert_eq!(cached_input_total(entry), 100);
    assert!(!entry.codex_unresolved_fork_parent);
}

#[test]
fn a_grown_archived_fork_keeps_its_counted_rows() {
    // The fork's parent is archived too, and the fork has no row at or before its
    // fork time, so a new decode could not prove its baseline and would empty the
    // entry. Its counted rows stay; the growth is not seen.
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 180);

    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[150, 180, 210],
    );
    archive_sized(&codex, &child);
    archive_sized(&codex, &parent);

    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, 180);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn an_unchanged_counted_child_of_an_archived_parent_is_not_read_again() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);

    for _ in 0..2 {
        let (summary, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
        assert_eq!(summary.input_tokens, 180);
        assert!(!reads(&stats, &child));
        assert_eq!(stats.codex_bytes_read, 0);
        assert!(cache.codex_pending_paths.is_empty());
    }

    // A changed child is still read against its cached baseline.
    let mut body = std::fs::read_to_string(&child).unwrap();
    let last = body.lines().last().unwrap().to_string();
    body.push_str(&(last + "\n"));
    std::fs::write(&child, body).unwrap();
    let (summary, stats, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 180);
    assert!(reads(&stats, &child));
}

/// An archived parent cached at 100 and a live one at 100, each with new forks.
/// `failing` children replay 180, which the archived parent cannot confirm.
/// Returns the failing forks and one runnable fork of the live parent.
fn failing_and_runnable_forks(codex: &CodexHome, failing: usize) -> (Vec<PathBuf>, PathBuf) {
    let parent = write_parent(codex, &[100]);
    // Sorts after the archived parent, so its fork is ordered after the others.
    write_root(codex, "rollout-z-live.jsonl", "live-session", &[100]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);
    let fork_at = recent_codex_fixture_time() + Duration::seconds(5);
    let forks = (0..failing)
        .map(|n| write_replaying_child(&codex.sessions, "parent-session", n, fork_at, &[180], 20))
        .collect();
    let runnable = write_replaying_child(
        &codex.sessions,
        "live-session",
        failing,
        fork_at,
        &[100],
        20,
    );
    (forks, runnable)
}

#[test]
fn a_failed_replay_that_uses_the_allowance_does_not_strand_a_runnable_fork() {
    let codex = CodexHome::new();
    let (failing, runnable) = failing_and_runnable_forks(&codex, 1);
    let limit = prefix_len(&failing[0], 3);

    let (_, _, cache) = budget_scan(&codex, limit, false);
    assert!(cached_file(&cache, &failing[0]).codex_unresolved_fork_parent);
    assert!(!cache.files.contains_key(&key(&runnable)));
    assert!(cache.codex_scan_pause_reason.is_none());

    // The next background pass gives the runnable fork its turn first.
    let (summary, _, cache) = budget_scan(&codex, limit, false);
    assert_eq!(cached_input_total(cached_file(&cache, &runnable)), 20);
    assert_eq!(summary.input_tokens, 220);
    assert!(cache.codex_scan_pause_reason.is_none());
}

#[test]
fn failed_replays_each_get_one_turn_before_a_stalled_queue_pauses() {
    // A shrunk rollout waits for an explicit refresh, so the queue can never
    // finish in the background. Each failing fork buys one more pass, then the
    // scan pauses instead of repeating the replays forever.
    let codex = CodexHome::new();
    write_codex_session_fixture(&codex.sessions, "pruned.jsonl", 100);
    let (failing, runnable) = failing_and_runnable_forks(&codex, 2);
    write_codex_session_fixture(&codex.sessions, "pruned.jsonl", 1);
    let limit = prefix_len(&failing[0], 3);

    let mut passes = 0;
    let cache = loop {
        let (_, _, cache) = budget_scan(&codex, limit, false);
        passes += 1;
        if cache.codex_scan_pause_reason.is_some() {
            break cache;
        }
        assert!(passes < 8, "the stalled queue never pauses");
    };
    assert_eq!(
        cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::NoProgress)
    );
    assert_eq!(cached_input_total(cached_file(&cache, &runnable)), 20);
    for fork in &failing {
        assert!(cached_file(&cache, fork).codex_unresolved_fork_parent);
    }
}

#[test]
fn a_leftover_twin_in_the_other_folder_does_not_count_the_session_twice() {
    // Already counted in one folder and archived there; a plain copy with another
    // identity then appears in the other folder. A fork is present, so a second
    // owner of the session id would also leave lineage ambiguous.
    for dated_is_archived in [true, false] {
        let codex = CodexHome::new();
        let day = today() - Duration::days(2);
        let dated = partition_dir(&codex.sessions, day);
        let (first, second) = if dated_is_archived {
            (&dated, &codex.archived)
        } else {
            (&codex.archived, &dated)
        };
        let counted = write_rollout(first, day, 1, 100);
        write_fork_pair(&codex.sessions, recent_codex_fixture_time());
        let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
        assert_eq!(before.input_tokens, 280);

        archive_sized(&codex, &counted);
        write_rollout(second, day, 1, 100);
        for _ in 0..2 {
            let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
            assert_eq!(
                after.input_tokens, 280,
                "dated archived: {dated_is_archived}"
            );
            assert_eq!(after.sessions_count, 3);
            assert!(cache.codex_pending_paths.is_empty());
        }
    }
}
