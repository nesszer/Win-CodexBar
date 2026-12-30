//! Archived `.jsonl.zst` Codex rollouts keep their cost history (upstream d7a613291).
//!
//! Codex compresses a finished rollout `X.jsonl` into `X.jsonl.zst` and removes the
//! plain file. Rows parsed from the plain file stay counted, a restored plain file
//! replaces them, and a `.zst` that was never seen as a plain file is decoded only
//! when the cache has no usable entry for it. Most `.zst` bytes here are synthetic;
//! the decode tests use a real zstd fixture.

use super::*;
use crate::core::prune_out_of_window_for_budget;
use chrono::Datelike;

fn today() -> NaiveDate {
    Local::now().date_naive()
}

fn session_id(id: u64) -> String {
    format!("0199a213-81c0-7800-8aa1-{id:012}")
}

fn rollout_name(day: NaiveDate, id: u64) -> String {
    format!(
        "rollout-{}T10-00-00-{}.jsonl",
        day.format("%Y-%m-%d"),
        session_id(id)
    )
}

/// A session with one token count at local noon, which keeps it on `day`.
fn rollout_body(day: NaiveDate, session: &str, input: u64) -> String {
    let noon = Local
        .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
        .earliest()
        .unwrap()
        .with_timezone(&Utc)
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    format!(
        r#"{{"timestamp":"{noon}","type":"session_meta","payload":{{"id":"{session}","timestamp":"{noon}","cwd":"/work"}}}}
{{"timestamp":"{noon}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":5}}}}}}}}
"#
    )
}

fn write_file(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(name);
    std::fs::write(&path, body).unwrap();
    path
}

fn write_rollout(dir: &Path, day: NaiveDate, id: u64, input: u64) -> PathBuf {
    write_file(
        dir,
        &rollout_name(day, id),
        &rollout_body(day, &session_id(id), input),
    )
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn zst_twin(path: &Path) -> PathBuf {
    PathBuf::from(format!("{}.zst", path.display()))
}

/// Archive `plain` the way Codex does: write the `.zst` twin, then move the plain
/// file out of the sessions tree. Nothing is decoded and nothing is deleted.
fn archive_in_place(plain: &Path, graveyard: &Path) -> PathBuf {
    std::fs::create_dir_all(graveyard).unwrap();
    let twin = zst_twin(plain);
    std::fs::write(&twin, b"synthetic zstd frame bytes").unwrap();
    std::fs::rename(plain, graveyard.join(plain.file_name().unwrap())).unwrap();
    twin
}

/// `archive_in_place` with real compressed bytes, for archives that must decode.
fn archive_with_zst(plain: &Path, zst: &[u8], graveyard: &Path) {
    std::fs::create_dir_all(graveyard).unwrap();
    std::fs::write(zst_twin(plain), zst).unwrap();
    std::fs::rename(plain, graveyard.join(plain.file_name().unwrap())).unwrap();
}

pub(super) fn explicit_scan(
    days: u32,
    sessions_dirs: &[PathBuf],
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    CostScanner::new(days)
        .with_cache_root(cache_root)
        .with_sessions_dirs(sessions_dirs.to_vec())
        .with_options(CostScanOptions::app_driven())
        .scan_codex_detailed_with_cache(None)
}

/// A later background refresh: default options, outside the debounce.
pub(super) fn background_scan(
    days: u32,
    sessions_dirs: &[PathBuf],
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
    CostScanner::new(days)
        .with_cache_root(cache_root)
        .with_sessions_dirs(sessions_dirs.to_vec())
        .scan_codex_detailed_with_cache(None)
}

pub(super) struct CodexHome {
    _root: tempfile::TempDir,
    base: PathBuf,
    pub(super) sessions: PathBuf,
    archived: PathBuf,
    graveyard: PathBuf,
    pub(super) cache_root: PathBuf,
}

impl CodexHome {
    pub(super) fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let base = root.path().to_path_buf();
        let home = base.join("codex-home");
        let sessions = home.join("sessions");
        std::fs::create_dir_all(&sessions).unwrap();
        Self {
            archived: home.join("archived_sessions"),
            graveyard: base.join("graveyard"),
            cache_root: base.join("cache"),
            _root: root,
            base,
            sessions,
        }
    }

    pub(super) fn dirs(&self) -> Vec<PathBuf> {
        vec![self.sessions.clone()]
    }
}

#[test]
fn archiving_a_rollout_keeps_its_cost_in_both_roots() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dated = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    let flat = write_rollout(&codex.archived, day, 2, 20);
    let (summary, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 120);
    assert_eq!(summary.sessions_count, 2);

    let twin = archive_in_place(&dated, &codex.graveyard);
    let flat_twin = archive_in_place(&flat, &codex.graveyard);
    let (summary, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    assert_eq!(summary.input_tokens, 120);
    assert_eq!(summary.sessions_count, 2);
    assert!(cache.files.contains_key(&key(&dated)));
    assert!(cache.files.contains_key(&key(&flat)));
    assert!(!stats.codex_metadata_read_paths.contains(&key(&twin)));
    assert!(!stats.codex_metadata_read_paths.contains(&key(&flat_twin)));
    assert!(cache.codex_scan_pause_reason.is_none());
    assert!(!cache.codex_scan_incomplete);
}

#[test]
fn archived_rollouts_survive_a_scan_of_another_home() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dated = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&dated, &codex.graveyard);
    let (before, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);

    // Both homes share this cache root. The archived 100 stays counted beside the
    // other home's 7, and the other home's scan must not drop it.
    let other_sessions = codex.base.join("other-home").join("sessions");
    write_rollout(&partition_dir(&other_sessions, day), day, 3, 7);
    explicit_scan(7, &[other_sessions], &codex.cache_root);

    let (after, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, before.input_tokens + 7);
    assert!(cache.files.contains_key(&key(&dated)));
}

#[test]
fn a_plain_rollout_and_its_archive_twin_count_once() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let plain = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    std::fs::write(zst_twin(&plain), b"synthetic zstd frame bytes").unwrap();

    let (summary, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 100);
    assert_eq!(summary.sessions_count, 1);
    assert!(cache.files.contains_key(&key(&plain)));
    assert!(!cache.files.contains_key(&key(&zst_twin(&plain))));

    let (summary, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 100);
    assert_eq!(summary.sessions_count, 1);
    assert!(!cache.files.contains_key(&key(&zst_twin(&plain))));
}

#[test]
fn a_restored_plain_rollout_replaces_its_archived_usage() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dated = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    write_rollout(&codex.archived, day, 2, 20);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&dated, &codex.graveyard);
    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 120);

    // Codex restores the plain file with new content while the twin is still there.
    write_file(
        &partition_dir(&codex.sessions, day),
        &rollout_name(day, 1),
        &rollout_body(day, &session_id(1), 150),
    );
    let (summary, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    assert_eq!(summary.input_tokens, 170);
    assert_eq!(summary.sessions_count, 2);
    assert_eq!(cached_input_total(cached_file(&cache, &dated)), 150);
}

#[test]
fn archived_rollouts_keep_their_usage_across_lookback_changes() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(5);
    let dated = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 40);
    let (summary, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 40);
    archive_in_place(&dated, &codex.graveyard);

    // A shorter lookback leaves the day outside the window, but the row stays cached.
    let (summary, _, cache) = explicit_scan(2, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 0);
    assert!(cache.files.contains_key(&key(&dated)));

    // Widening the lookback counts it again without reading the archive.
    let (summary, stats, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 40);
    assert_eq!(stats.files_parsed, 0);

    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 40);
}

#[test]
fn storage_budget_keeps_archived_rollouts_outside_the_window() {
    let codex = CodexHome::new();
    let old = today() - Duration::days(40);
    let dir = partition_dir(&codex.sessions, old);
    let archived_old = write_rollout(&dir, old, 1, 500);
    let plain_old = write_rollout(&dir, old, 2, 300);
    let (summary, _, _) = explicit_scan(60, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 800);
    archive_in_place(&archived_old, &codex.graveyard);

    // The 7-day window now excludes both rows; the budget pass may only drop the plain one.
    background_scan(7, &codex.dirs(), &codex.cache_root);
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    assert!(cache.files.contains_key(&key(&archived_old)));
    assert!(cache.files.contains_key(&key(&plain_old)));
    let removed = prune_out_of_window_for_budget(
        &mut cache.files,
        &mut cache.days,
        cache.scan_since_key.as_deref(),
        cache.scan_until_key.as_deref(),
        true,
    );
    assert_eq!(removed, vec![key(&plain_old)]);
    assert!(cache.files.contains_key(&key(&archived_old)));
}

#[test]
fn an_archive_never_seen_as_a_plain_file_is_not_counted() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    write_rollout(&partition_dir(&codex.sessions, day), day, 1, 50);
    write_file(
        &partition_dir(&codex.sessions, day),
        &format!("{}.zst", rollout_name(day, 2)),
        "synthetic zstd frame bytes",
    );
    write_file(
        &codex.archived,
        &format!("{}.zst", rollout_name(day, 3)),
        "synthetic zstd frame bytes",
    );

    let (summary, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 50);
    assert_eq!(summary.sessions_count, 1);
    assert!(cache.files.keys().all(|path| !path.ends_with(".zst")));

    let (summary, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 50);
    assert!(cache.files.keys().all(|path| !path.ends_with(".zst")));
}

/// The persisted archived marker, read through serde so it does not depend on the field.
fn archived_marker(cache: &CostUsageCache, path: &Path) -> Option<bool> {
    serde_json::to_value(cached_file(cache, path))
        .ok()?
        .get("codex_archived")?
        .as_bool()
}

#[test]
fn an_app_driven_refresh_keeps_an_archived_rollouts_cost() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dated = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    let flat = write_rollout(&codex.archived, day, 2, 20);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 120);
    assert_eq!(before.sessions_count, 2);

    archive_in_place(&dated, &codex.graveyard);
    archive_in_place(&flat, &codex.graveyard);
    let (after, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);

    assert_eq!(after.input_tokens, 120);
    assert_eq!(after.sessions_count, 2);
    assert_eq!(after.total_cost_usd, before.total_cost_usd);
    assert_eq!(archived_marker(&cache, &dated), Some(true));
    assert_eq!(archived_marker(&cache, &flat), Some(true));
}

#[test]
fn an_archived_child_keeps_its_days_when_its_parent_is_gone() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert!(before.input_tokens > 0);
    let child_days = cached_input_total(cached_file(&cache, &child));
    assert!(child_days > 0);

    // A real archive: decoding it again would find no parent to bill from.
    let zst = ruzstd::encoding::compress_to_vec(
        std::fs::read(&child).unwrap().as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    archive_with_zst(&child, &zst, &codex.graveyard);
    // The parent's plain file goes away with no twin, so the child's parent owner is missing.
    std::fs::rename(&parent, codex.graveyard.join(parent.file_name().unwrap())).unwrap();
    write_rollout(&partition_dir(&codex.sessions, today()), today(), 9, 5);
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    assert!(cache.files.contains_key(&key(&child)));
    assert_eq!(cached_input_total(cached_file(&cache, &child)), child_days);
}

/// A parent and a fork child: the child inherits the parent's totals up to the fork.
pub(super) fn write_fork_pair(sessions: &Path, fork_at: DateTime<Utc>) -> (PathBuf, PathBuf) {
    let parent = write_codex_fork_session_fixture(
        sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[100, 150],
    );
    let child = write_fork_child(sessions, fork_at);
    (parent, child)
}

fn write_fork_child(sessions: &Path, fork_at: DateTime<Utc>) -> PathBuf {
    write_codex_fork_session_fixture(
        sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[150, 180],
    )
}

#[test]
fn a_second_parent_after_a_shorter_scan_makes_an_archived_fork_unresolved() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (_parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let zst = ruzstd::encoding::compress_to_vec(
        std::fs::read(&child).unwrap().as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    archive_with_zst(&child, &zst, &codex.graveyard);
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);

    // Two rollouts now claim the parent's session, so neither is its owner.
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent-copy.jsonl",
        "parent-session",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[90, 140],
    );
    let (cached, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    let fresh_root = codex.cache_root.join("fresh");
    std::fs::create_dir_all(&fresh_root).unwrap();
    let (fresh, _, _) = explicit_scan(90, &codex.dirs(), &fresh_root);
    assert_eq!(cached.input_tokens, fresh.input_tokens);
}

#[test]
fn a_fork_of_an_archived_parent_keeps_its_own_tokens() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, _child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.sessions_count, 2);
    let total = before.input_tokens;
    assert!(total > 0);

    archive_in_place(&parent, &codex.graveyard);
    // Rewriting the child with the same bytes gives it a new mtime, so it is
    // reparsed and must take its baseline from the archived parent's cached usage.
    std::thread::sleep(std::time::Duration::from_millis(50));
    write_fork_child(&codex.sessions, fork_at);
    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    // The child keeps its own post-fork tokens through its cached validated
    // baseline, as on main when the parent row is gone. It is not left pending.
    assert_eq!(after.input_tokens, total);
    assert!(cache.files.contains_key(&key(&parent)));
    assert!(cache.codex_pending_paths.is_empty());
    assert!(!cache.codex_scan_incomplete);
    let (again, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(again.input_tokens, total);
    assert!(cache.codex_pending_paths.is_empty());
    assert!(!cache.codex_scan_incomplete);
}

#[test]
fn archived_fork_ancestors_keep_their_usage_and_a_new_child_is_unresolved() {
    // Grandparent, then an intermediate fork of it. Both are archived, and a new
    // child forked from the intermediate is scanned for the first time.
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let grand = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-grand.jsonl",
        "grand-session",
        None,
        fork_at,
        fork_at - Duration::minutes(10),
        &[100, 150],
    );
    let inter = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-inter.jsonl",
        "inter-session",
        Some("grand-session"),
        fork_at - Duration::minutes(5),
        fork_at - Duration::minutes(4),
        &[150, 180],
    );
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 180);

    archive_in_place(&grand, &codex.graveyard);
    archive_in_place(&inter, &codex.graveyard);
    // The child replays the intermediate's cached 180 at its fork, then adds 20.
    write_replaying_child(&codex.sessions, "inter-session", 0, fork_at, &[180], 20);
    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    // The ancestors keep their 150 and 30. The child's replay matches the
    // intermediate's cached 180, but the intermediate is an archived fork whose
    // own baseline comes from an archived grandparent, which is not validated,
    // so the child adds nothing. Skipping that ancestor check would give 200.
    assert_eq!(after.input_tokens, 180);
    assert!(cache.files.contains_key(&key(&grand)));
    assert!(cache.files.contains_key(&key(&inter)));
}

#[test]
fn an_archived_parent_that_grew_unscanned_is_not_a_baseline() {
    // The parent is cached at 100, grows to 180 with no scan, and is then archived.
    // A child forked after the growth must not validate the stale 100 as its baseline.
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let token_start = fork_at - Duration::minutes(10);
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        fork_at,
        token_start,
        &[100],
    );
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 100);

    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        fork_at,
        token_start,
        &[100, 180],
    );
    archive_in_place(&parent, &codex.graveyard);
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[180, 200],
    );
    let (after, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);

    // With the stale baseline the child would add 100 more. It replays 180, not
    // the cached 100, so it stays unresolved and adds nothing.
    assert_eq!(after.input_tokens, 100);
}

#[test]
fn a_restored_replacement_resumes_from_byte_zero() {
    // The replacement at the same path has a changed early token row and only
    // non-token rows appended, so it is larger than the cached entry.
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dated = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&dated, &codex.graveyard);
    background_scan(7, &codex.dirs(), &codex.cache_root);

    let mut body = rollout_body(day, &session_id(1), 50);
    for _ in 0..5 {
        let line = serde_json::json!({
            "timestamp": "2000-01-01T00:00:00.000Z",
            "type": "event_msg",
            "payload": {"type": "agent_message", "message": "x".repeat(200)}
        });
        body.push_str(&line.to_string());
        body.push('\n');
    }
    write_file(
        &partition_dir(&codex.sessions, day),
        &rollout_name(day, 1),
        &body,
    );

    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 50);
    assert_eq!(summary.sessions_count, 1);
}

#[test]
fn an_unchanged_counted_child_of_an_archived_parent_keeps_its_tokens() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, _child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let total = before.input_tokens;
    assert_eq!(total, 180);

    archive_in_place(&parent, &codex.graveyard);
    let (first, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, total);
    assert!(cache.codex_pending_paths.is_empty());
    assert!(!cache.codex_scan_incomplete);
    let (second, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, total);
    assert!(cache.codex_pending_paths.is_empty());
    assert!(!cache.codex_scan_incomplete);
}

#[test]
fn an_unchanged_child_of_an_archived_parent_is_not_read_again() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let total = before.input_tokens;
    assert_eq!(total, 180);

    archive_in_place(&parent, &codex.graveyard);
    let (first, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, total);

    let (second, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, total);
    assert!(
        !stats.codex_history_read_paths.contains(&key(&child)),
        "the cached child of an archived parent must not be read again"
    );
    assert!(stats.files_skipped >= 1);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn an_unchanged_child_of_a_deleted_parent_is_not_read_again() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let total = before.input_tokens;
    assert_eq!(total, 180);

    std::fs::remove_file(&parent).unwrap();
    // The scanner prunes the deleted parent's cache row; the child keeps its
    // validated fork state while its parent is absent.
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    cache.files.remove(&key(&parent));
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));
    let child_total = cached_input_total(cached_file(&cache, &child));
    assert_eq!(child_total, 30);

    let (first, first_stats, first_cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, 30);
    assert!(
        !first_stats.codex_history_read_paths.contains(&key(&child)),
        "first scan read child: {:?}",
        first_stats.codex_history_read_paths
    );
    assert_eq!(cached_input_total(cached_file(&first_cache, &child)), 30);
    assert!(!cached_file(&first_cache, &child).codex_unresolved_fork_parent);
    assert!(first_stats.files_skipped >= 1);

    let (second, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, 30);
    assert!(
        !stats.codex_history_read_paths.contains(&key(&child)),
        "the cached child of a deleted parent must not be read again"
    );
    assert!(stats.files_skipped >= 1);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 30);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn an_unchanged_child_of_a_deleted_parent_keeps_its_tokens_before_the_parent_row_is_pruned() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let total = before.input_tokens;
    assert_eq!(total, 180);

    std::fs::remove_file(&parent).unwrap();
    let (first, first_stats, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, total);
    assert!(
        !first_stats.codex_history_read_paths.contains(&key(&child)),
        "the cached child of a deleted parent must not be read again"
    );
    assert!(first_stats.files_skipped >= 1);

    let (second, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, total);
    assert!(
        !stats.codex_history_read_paths.contains(&key(&child)),
        "the cached child of a deleted parent must not be read again"
    );
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 30);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn a_legacy_entry_without_identity_resumes_on_append() {
    // Caches written before file identities existed have no identity. An append
    // must still resume from the cached offset rather than reparse the file.
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let path = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);

    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    cache
        .files
        .get_mut(&key(&path))
        .expect("cached")
        .codex_file_identity = None;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));

    let appended = format!(
        "{}{}",
        std::fs::read_to_string(&path).unwrap(),
        rollout_body(day, &session_id(1), 150)
            .lines()
            .nth(1)
            .map(|line| format!("{line}\n"))
            .unwrap()
    );
    std::fs::write(&path, &appended).unwrap();
    let (summary, stats, _) = background_scan(7, &codex.dirs(), &codex.cache_root);

    assert_eq!(summary.input_tokens, 150);
    assert!(stats.codex_bytes_read < std::fs::metadata(&path).unwrap().len());
}

/// Five non-token rows that make a restored file larger than the original.
fn padding_rows() -> String {
    (0..5)
        .map(|_| {
            let line = serde_json::json!({
                "timestamp": "2000-01-01T00:00:00.000Z",
                "type": "event_msg",
                "payload": {"type": "agent_message", "message": "x".repeat(200)}
            });
            format!("{line}\n")
        })
        .collect()
}

#[test]
fn a_same_identity_move_back_after_an_edit_reparses_from_zero() {
    // Moved out, edited, and moved back to the same path: the same physical file
    // grows, so an offset resume would keep the stale early total of 100.
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let path = write_rollout(&partition_dir(&codex.sessions, day), day, 1, 100);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 100);
    archive_in_place(&path, &codex.graveyard);
    background_scan(7, &codex.dirs(), &codex.cache_root);

    let moved = codex.graveyard.join(path.file_name().unwrap());
    let body = format!(
        "{}{}",
        rollout_body(day, &session_id(1), 50),
        padding_rows()
    );
    std::fs::write(&moved, body).unwrap();
    std::fs::rename(&moved, &path).unwrap();

    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 50);
}

#[test]
fn a_shorter_restored_file_is_reparsed_in_a_background_scan() {
    // A shorter replacement at the same path must not be deferred as a shrink.
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dir = partition_dir(&codex.sessions, day);
    let original = format!(
        "{}{}",
        rollout_body(day, &session_id(1), 100),
        padding_rows()
    );
    write_file(&dir, &rollout_name(day, 1), &original);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 100);
    archive_in_place(&dir.join(rollout_name(day, 1)), &codex.graveyard);
    background_scan(7, &codex.dirs(), &codex.cache_root);

    write_file(
        &dir,
        &rollout_name(day, 1),
        &rollout_body(day, &session_id(1), 30),
    );
    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 30);
}

#[test]
fn only_archived_flat_rollouts_widen_the_all_available_window() {
    let codex = CodexHome::new();
    let old = NaiveDate::from_ymd_opt(today().year() - 2, 6, 1).unwrap();
    let flat = write_rollout(&codex.archived, old, 17, 20);
    let cache_root = codex.base.join("cache-all");
    let all = |app: bool| {
        let scanner = CostScanner::for_period(CostReportingPeriod::AllAvailable)
            .with_cache_root(cache_root.clone())
            .with_sessions_dirs(codex.dirs());
        if app {
            scanner.with_options(CostScanOptions::app_driven())
        } else {
            scanner
        }
    };
    let (summary, _) = all(true).scan_codex_detailed(None);
    assert_eq!(summary.input_tokens, 20);

    archive_in_place(&flat, &codex.graveyard);
    // Clear the debounce. The first refresh after the archive chooses its window
    // before it sets the marker, and must still reach the archived day.
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));
    let (summary, _) = all(false).scan_codex_detailed(None);
    assert_eq!(summary.input_tokens, 20);
    assert_eq!(summary.period_start, Some(old));

    // Only archived rollouts remain, so the window must still reach their day.
    let (summary, _) = all(true).scan_codex_detailed(None);
    assert_eq!(summary.input_tokens, 20);
    assert_eq!(summary.period_start, Some(old));
}

#[test]
fn a_restored_parent_resolves_the_child_without_double_counting() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, _child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let total = before.input_tokens;
    assert_eq!(total, 180);

    archive_in_place(&parent, &codex.graveyard);
    // A new child forks the archived parent. Its rows are all after the fork, so
    // no replay proves the archived baseline and it stays unresolved.
    let new_child = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-new-child.jsonl",
        "new-child-session",
        Some("parent-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[150, 170],
    );
    let (archived, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(archived.input_tokens, total);
    assert!(cached_file(&cache, &new_child).codex_unresolved_fork_parent);

    // The parent comes back at its path, unchanged, and the children are rescanned.
    std::fs::rename(codex.graveyard.join(parent.file_name().unwrap()), &parent).unwrap();
    write_fork_child(&codex.sessions, fork_at);
    let (restored, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    // The new child resolves against the live parent and adds only its own 20.
    assert_eq!(restored.input_tokens, total + 20);
    assert!(!cached_file(&cache, &new_child).codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(cached_file(&cache, &new_child)), 20);
    assert!(cache.codex_pending_paths.is_empty());
    assert!(!cache.codex_scan_incomplete);
}

/// A fork child that replays `inherited` (cumulative rows ending exactly at
/// `fork_at`, as copied parent history keeps its timestamps) and then adds
/// `own` tokens in one row one second after the fork.
fn write_replaying_child(
    sessions: &Path,
    parent: &str,
    n: usize,
    fork_at: DateTime<Utc>,
    inherited: &[i64],
    own: i64,
) -> PathBuf {
    let dir = partition_dir(sessions, Local::now().date_naive());
    let row = |at: DateTime<Utc>, total: i64| {
        serde_json::json!({
            "timestamp": at.to_rfc3339(),
            "type": "event_msg",
            "payload": {"type": "token_count", "info": {
                "model": "gpt-5",
                "total_token_usage": {"input_tokens": total, "cached_input_tokens": 0, "output_tokens": 5}
            }}
        })
        .to_string()
    };
    let mut lines = vec![
        serde_json::json!({
            "type": "session_meta",
            "timestamp": fork_at.to_rfc3339(),
            "payload": {"session_id": format!("child-session-{n}"), "forked_from_id": parent}
        })
        .to_string(),
    ];
    let count = i64::try_from(inherited.len()).unwrap();
    for (index, total) in (0..).zip(inherited) {
        lines.push(row(
            fork_at - Duration::milliseconds(100 * (count - 1 - index)),
            *total,
        ));
    }
    let last = inherited.last().copied().unwrap_or(0);
    lines.push(row(fork_at + Duration::seconds(1), last + own));
    write_file(
        &dir,
        &format!("rollout-child{n}.jsonl"),
        &(lines.join("\n") + "\n"),
    )
}

/// The window's input total when `parent` is scanned, optionally rewritten as
/// `grown` with no scan, then archived, and `children` fork it, each replaying
/// `inherited` and adding 20 tokens. `cached`: the children were scanned before
/// the archive; they are rewritten afterwards so they are reparsed against the
/// archived parent. New children fork after the growth.
fn archived_parent_total_with(
    parent: &[i64],
    grown: Option<&[i64]>,
    children: usize,
    cached: bool,
    inherited: &[i64],
) -> u64 {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let write_parent = |totals: &[i64]| {
        write_codex_fork_session_fixture(
            &codex.sessions,
            "rollout-parent.jsonl",
            "parent-session",
            None,
            base,
            base,
            totals,
        )
    };
    let cached_fork = base + Duration::milliseconds(1_500);
    let parent_path = write_parent(parent);
    if cached {
        for n in 0..children {
            write_replaying_child(
                &codex.sessions,
                "parent-session",
                n,
                cached_fork,
                inherited,
                20,
            );
        }
    }
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    if let Some(grown) = grown {
        write_parent(grown);
    }
    archive_in_place(&parent_path, &codex.graveyard);
    if !cached {
        for n in 0..children {
            write_replaying_child(
                &codex.sessions,
                "parent-session",
                n,
                base + Duration::seconds(5),
                inherited,
                20,
            );
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(50));
    if cached {
        for n in 0..children {
            write_replaying_child(
                &codex.sessions,
                "parent-session",
                n,
                cached_fork,
                inherited,
                20,
            );
        }
    }
    let (first, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    let (second, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, second.input_tokens);
    second.input_tokens
}

/// One-snapshot replays: the parent has one 100-token row, `grow` takes it to 180
/// after its last scan, and children replay the parent's counters at their fork.
fn archived_parent_day_total(grow: bool, children: usize, cached: bool) -> u64 {
    let grown: &[i64] = &[100, 180];
    let inherited: &[i64] = if grow && !cached { &[180] } else { &[100] };
    archived_parent_total_with(&[100], grow.then_some(grown), children, cached, inherited)
}

/// Day totals with an archived fork parent. A new child uses the parent's cached
/// counters only when its last token row at or before the fork replays exactly
/// those counters, so a complete parent gives the true total and a parent that
/// grew unscanned leaves the child unresolved instead of inflating it. Each row is
/// at least main's total with the parent file deleted (measured: 100, 100, 120,
/// 100, 100, 120, 140). Gap: the growth an archived parent gained after its last
/// scan is never seen, because the `.zst` is not decoded, and a child forked after
/// that growth bills nothing (as on main) because no validated baseline exists.
#[test]
fn archived_parent_day_totals() {
    // Complete parent, new children: true 120 and 140.
    assert_eq!(archived_parent_day_total(false, 1, false), 120);
    assert_eq!(archived_parent_day_total(false, 2, false), 140);
    // Complete parent, child cached before the archive: true 120.
    assert_eq!(archived_parent_day_total(false, 1, true), 120);
    // Stale parent (cached 100, grew to 180), new children: true 200 and 220. The
    // children replay 180, not the cached 100, so they stay unresolved.
    assert_eq!(archived_parent_day_total(true, 1, false), 100);
    assert_eq!(archived_parent_day_total(true, 2, false), 100);
    // Stale parent, children cached before the growth: true 200 and 220. Only the
    // parent's unseen 80 is missing.
    assert_eq!(archived_parent_day_total(true, 1, true), 120);
    assert_eq!(archived_parent_day_total(true, 2, true), 140);
}

/// Children that replay the parent's whole token history before the fork.
#[test]
fn archived_parent_multi_row_replays() {
    // Stale parent (cached 100, grew to 180): the child replays [100, 180] and adds
    // 20 (true 200). Its first row matches the cache, but its fork-point row (180)
    // does not, so it stays unresolved, as on main.
    assert_eq!(
        archived_parent_total_with(&[100], Some(&[100, 180]), 1, false, &[100, 180]),
        100
    );
    // Complete parent [40, 100]: the child replays [40, 100] and adds 20 (true 120).
    // Its fork-point row matches the cached 100, so the baseline is accepted. The
    // replayed row below the baseline (40 < 100) is skipped as pre-fork history
    // instead of marking the fork ambiguous, so the child's own 20 is billed.
    assert_eq!(
        archived_parent_total_with(&[40, 100], None, 1, false, &[40, 100]),
        120
    );
    // A pre-fork replay that goes above the baseline (150 > 120) and then below it
    // (40 < 120) cannot be told apart from new work, so it stays unresolved.
    assert_eq!(
        archived_parent_total_with(&[120], None, 1, false, &[150, 40, 100, 120]),
        120
    );
}

/// A live parent's multi-row replay that starts below the baseline skips the
/// inherited rows and bills only the child's own row after the fork.
#[test]
fn live_parent_multi_row_replay_below_baseline_bills_own_row() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[40, 100],
    );
    let fork_at = base + Duration::seconds(5);
    let child = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at - Duration::seconds(1),
        &[40, 100, 120],
    );
    let (summary, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(cached_input_total(cached_file(&cache, &parent)), 100);
    assert_eq!(summary.input_tokens, 120);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 20);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
}

/// A complete parent is archived, then a new child forks it. A rate-limit token
/// row without counters sits between the fork-point row, which replays the
/// parent's 100, and the child's own row. It is skipped, as the parser skips it.
#[test]
fn a_new_child_of_an_archived_parent_skips_token_rows_without_counters() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);

    let fork_at = base + Duration::seconds(5);
    let child = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let body = std::fs::read_to_string(&child).unwrap();
    let (meta, rows) = body.split_once('\n').unwrap();
    let (replay, own) = rows.split_once('\n').unwrap();
    let rate_limits = serde_json::json!({
        "timestamp": fork_at.to_rfc3339(),
        "type": "event_msg",
        "payload": {"type": "token_count", "info": null, "rate_limits": {}}
    });
    std::fs::write(&child, format!("{meta}\n{replay}\n{rate_limits}\n{own}")).unwrap();

    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 120);
}

/// A new child of an archived parent whose own row, the first after the fork, is
/// still being written: complete JSON without its newline. The parser bills it,
/// so the replay check takes it as the end of the replay instead of leaving the
/// child unresolved. Once Codex adds the newline and another row, the next scan
/// resumes without counting the first row twice.
#[test]
fn a_new_child_whose_own_row_lacks_a_newline_bills_it_once() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);

    let fork_at = base + Duration::seconds(5);
    let child = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let body = std::fs::read_to_string(&child).unwrap();
    std::fs::write(&child, body.trim_end_matches('\n')).unwrap();
    let (first, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, 120);

    std::thread::sleep(std::time::Duration::from_millis(50));
    let next = serde_json::json!({
        "timestamp": (fork_at + Duration::seconds(2)).to_rfc3339(),
        "type": "event_msg",
        "payload": {"type": "token_count", "info": {
            "model": "gpt-5",
            "total_token_usage": {"input_tokens": 150, "cached_input_tokens": 0, "output_tokens": 5}
        }}
    });
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&child)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("\n{next}\n").as_bytes()).unwrap();
    drop(file);
    let (second, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, 150);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
}

/// A replay stamped after the fork has no inherited prefix to check, so the new
/// child of an archived parent stays unresolved, as on main.
#[test]
fn a_new_child_replaying_after_its_fork_time_stays_unresolved() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);
    let fork_at = base + Duration::seconds(5);
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[100, 120],
    );
    let (summary, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 100);
}

#[test]
fn a_smaller_replacement_of_a_never_archived_rollout_waits_for_an_explicit_scan() {
    // A different physical file, smaller than the cached one, replaces a rollout
    // that was never archived. A background scan keeps the validated total, as on
    // main, and an explicit scan reparses the replacement.
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    let dir = partition_dir(&codex.sessions, day);
    let original = format!(
        "{}{}",
        rollout_body(day, &session_id(1), 100),
        padding_rows()
    );
    let path = write_file(&dir, &rollout_name(day, 1), &original);
    let (before, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 100);

    let replacement = write_file(
        &codex.graveyard,
        &rollout_name(day, 1),
        &rollout_body(day, &session_id(1), 30),
    );
    std::fs::rename(&replacement, &path).unwrap();

    let (background, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(background.input_tokens, 100);
    assert_eq!(archived_marker(&cache, &path), None);
    let (explicit, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(explicit.input_tokens, 30);
}

#[test]
fn a_fork_replay_read_stays_within_its_byte_allowance() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let child = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let fork = fork_at.to_rfc3339();
    let lines: Vec<i64> = std::fs::read_to_string(&child)
        .unwrap()
        .split_inclusive('\n')
        .map(|line| i64::try_from(line.len()).unwrap())
        .collect();
    let (meta, replay) = (lines[0], lines[1]);

    // Enough to read the replay row and the first row after the fork.
    let (totals, bytes) = crate::core::codex_fork_inherited_totals(&child, &fork, None, None);
    assert_eq!(totals.map(|totals| totals.input), Some(100));
    assert_eq!(bytes, meta + replay + lines[2]);
    // The allowance ends inside the replay row: a cut row is not evidence, and
    // the read stops at the allowance.
    let (totals, bytes) =
        crate::core::codex_fork_inherited_totals(&child, &fork, Some(meta + replay - 1), None);
    assert_eq!(totals, None);
    assert_eq!(bytes, meta + replay - 1);
    // The allowance ends before the row that closes the prefix.
    let (totals, _) =
        crate::core::codex_fork_inherited_totals(&child, &fork, Some(meta + replay), None);
    assert_eq!(totals, None);
}

#[test]
fn a_fork_replay_read_stops_when_cancelled() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let child = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let cancel = AtomicBool::new(true);
    let (totals, bytes) = crate::core::codex_fork_inherited_totals(
        &child,
        &fork_at.to_rfc3339(),
        None,
        Some(&cancel),
    );
    assert_eq!(totals, None);
    assert_eq!(bytes, 0);
}

#[test]
fn an_append_resumes_only_on_a_matching_or_legacy_identity() {
    // A legacy entry with no cached identity may resume. A cached identity needs
    // a matching current one; an unreadable current identity forces a reparse.
    // The scanner cannot fail an identity read on demand, so the rule is pinned
    // on its predicate.
    assert!(codex_identity_allows_resume(None, None));
    assert!(codex_identity_allows_resume(None, Some("1:2")));
    assert!(codex_identity_allows_resume(Some("1:2"), Some("1:2")));
    assert!(!codex_identity_allows_resume(Some("1:2"), Some("1:3")));
    assert!(!codex_identity_allows_resume(Some("1:2"), None));
}

/// A child of "parent-session" forked at `fork_at` whose rows are 100 before the
/// fork, 120 after it, then 180 stamped before it again.
fn write_out_of_order_child(sessions: &Path, fork_at: DateTime<Utc>) -> PathBuf {
    let row = |at: DateTime<Utc>, total: i64| {
        serde_json::json!({
            "timestamp": at.to_rfc3339(),
            "type": "event_msg",
            "payload": {"type": "token_count", "info": {
                "model": "gpt-5",
                "total_token_usage": {"input_tokens": total, "cached_input_tokens": 0, "output_tokens": 5}
            }}
        })
        .to_string()
    };
    let meta = serde_json::json!({
        "type": "session_meta",
        "timestamp": fork_at.to_rfc3339(),
        "payload": {"session_id": "child-session", "forked_from_id": "parent-session"}
    });
    let body = [
        meta.to_string(),
        row(fork_at - Duration::seconds(2), 100),
        row(fork_at + Duration::seconds(1), 120),
        row(fork_at - Duration::seconds(1), 180),
    ]
    .join("\n");
    write_file(
        &partition_dir(sessions, Local::now().date_naive()),
        "rollout-child.jsonl",
        &(body + "\n"),
    )
}

/// A scanner with a per-refresh byte budget.
fn budget_scan(
    codex: &CodexHome,
    limit: i64,
    app: bool,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    let mut options = if app {
        CostScanOptions::app_driven()
    } else {
        let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
        cache.last_scan_unix_ms = 1;
        JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));
        CostScanOptions::default()
    };
    options.codex_max_scan_bytes_per_refresh = limit;
    CostScanner::new(7)
        .with_cache_root(&codex.cache_root)
        .with_sessions_dirs(codex.dirs())
        .with_options(options)
        .scan_codex_detailed_with_cache(None)
}

/// Bytes of the first `lines` lines of `path`.
fn prefix_len(path: &Path, lines: usize) -> i64 {
    std::fs::read_to_string(path)
        .unwrap()
        .split_inclusive('\n')
        .take(lines)
        .map(|line| i64::try_from(line.len()).unwrap())
        .sum()
}

#[test]
fn an_out_of_order_replay_does_not_validate_an_archived_baseline() {
    // The parent is cached complete at 100 and archived. The child's first row
    // after the fork (120) comes before a later row stamped before the fork (180),
    // so its fork point is unprovable. Accepting 100 would bill 80; it stays
    // unresolved instead, as on main when the parent file is deleted.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);

    let child = write_out_of_order_child(&codex.sessions, base + Duration::seconds(5));

    let (summary, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 100);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn a_failed_replay_is_not_progress_for_a_shrink_deferred_queue() {
    // A shrinking rollout is deferred to an explicit refresh, and a new child of a
    // stale archived parent fails its replay check. The replay read is charged to
    // the budget but is not progress, so the scan pauses as NoProgress, as it does
    // without the child.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    write_codex_session_fixture(&codex.sessions, "pruned.jsonl", 100);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);

    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100, 180],
    );
    archive_in_place(&parent, &codex.graveyard);
    let child = write_replaying_child(
        &codex.sessions,
        "parent-session",
        0,
        base + Duration::seconds(5),
        &[180],
        20,
    );
    write_codex_session_fixture(&codex.sessions, "pruned.jsonl", 1);

    let (summary, stats, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 200);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);
    assert!(stats.codex_bytes_read > 0);
    assert_eq!(
        cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::NoProgress)
    );
}

#[test]
fn a_runnable_fork_starved_by_a_failed_replay_is_not_no_progress() {
    // The archived parent's cached baseline is 100. Child A replays 180 at its
    // fork, so its replay fails and uses the whole refresh budget. Child B
    // replays the cached baseline and is only starved by A's read. The scan
    // must not pause as NoProgress: the next pass runs B first and counts its
    // 20 tokens, leaving A unresolved.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);

    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100, 180],
    );
    archive_in_place(&parent, &codex.graveyard);
    // B is written first and named lower so A, the failing replay, is newest
    // and first by path: the pass always processes A before B.
    let b = write_replaying_child(
        &codex.sessions,
        "parent-session",
        0,
        base + Duration::seconds(5),
        &[100],
        20,
    );
    let a = write_replaying_child(
        &codex.sessions,
        "parent-session",
        1,
        base + Duration::seconds(5),
        &[40, 60, 80, 120, 180],
        20,
    );
    let a_len = i64::try_from(std::fs::metadata(&a).unwrap().len()).unwrap();
    let b_len = i64::try_from(std::fs::metadata(&b).unwrap().len()).unwrap();
    assert!(a_len >= 2 * b_len, "A must leave room to parse B next pass");

    let (first, _, cache) = budget_scan(&codex, a_len, false);
    assert_eq!(first.input_tokens, 100);
    assert!(cache.codex_scan_pause_reason.is_none());
    assert!(cached_file(&cache, &a).codex_unresolved_fork_parent);

    let (second, _, cache) = budget_scan(&codex, a_len, false);
    assert_eq!(second.input_tokens, 120);
    let b_entry = cached_file(&cache, &b);
    assert!(!b_entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(b_entry), 20);
    assert!(cached_file(&cache, &a).codex_unresolved_fork_parent);
}

#[test]
fn a_fork_whose_parent_arrives_later_is_not_starved_by_a_failed_replay() {
    // A's replay of a stale archived parent fails and uses the whole budget on
    // every pass. B was cached unresolved because its own parent was missing.
    // Once that parent is scanned, B can finish, so A must not run ahead of it
    // and the scan must not pause before B is counted.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let write_parent = |name: &str, session: &str, totals: &[i64]| {
        write_codex_fork_session_fixture(&codex.sessions, name, session, None, base, base, totals)
    };
    let parent = write_parent("rollout-parent.jsonl", "parent-session", &[100]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    write_parent("rollout-parent.jsonl", "parent-session", &[100, 180]);
    archive_in_place(&parent, &codex.graveyard);

    let fork_at = base + Duration::seconds(5);
    let b = write_replaying_child(&codex.sessions, "late-parent", 0, fork_at, &[100], 20);
    let a = write_replaying_child(
        &codex.sessions,
        "parent-session",
        1,
        fork_at,
        &[40, 60, 80, 120, 180],
        20,
    );
    let a_len = i64::try_from(std::fs::metadata(&a).unwrap().len()).unwrap();
    let b_waits = (0..3).any(|_| {
        let cache = budget_scan(&codex, a_len, false).2;
        cache
            .files
            .get(&key(&b))
            .is_some_and(|usage| usage.codex_unresolved_fork_parent)
    });
    assert!(
        b_waits,
        "B must be cached unresolved before its parent arrives"
    );

    write_parent("rollout-z-late-parent.jsonl", "late-parent", &[100]);
    // The new rollout is taken by an explicit refresh; the rest runs in the
    // background, where a pause would leave B uncounted for good.
    budget_scan(&codex, a_len, true);
    for _ in 0..4 {
        budget_scan(&codex, a_len, false);
    }
    let (summary, _, cache) = budget_scan(&codex, a_len, false);
    let b_entry = cached_file(&cache, &b);
    assert!(!b_entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(b_entry), 20);
    assert_eq!(summary.input_tokens, 220);
    assert!(cached_file(&cache, &a).codex_unresolved_fork_parent);
}

#[test]
fn an_ambiguous_fork_of_a_live_parent_does_not_starve_its_sibling() {
    // A's own history goes backwards before the fork, so its live parent's
    // baseline cannot settle it, and each read uses the whole budget. B is a
    // healthy fork of the same parent and must still be counted.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    let fork_at = base + Duration::seconds(5);
    let b = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let a = write_replaying_child(
        &codex.sessions,
        "parent-session",
        1,
        fork_at,
        &[120, 80, 100],
        20,
    );
    let a_len = i64::try_from(std::fs::metadata(&a).unwrap().len()).unwrap();

    let cache = budget_scan(&codex, a_len, false).2;
    assert!(
        cached_file(&cache, &a)
            .codex_fork_rejected_baseline
            .is_some()
    );
    assert!(!cache.files.contains_key(&key(&b)), "A must run first");

    let (summary, _, cache) = budget_scan(&codex, a_len, false);
    assert_eq!(cached_input_total(cached_file(&cache, &b)), 20);
    assert_eq!(summary.input_tokens, 120);
    assert!(cached_file(&cache, &a).codex_unresolved_fork_parent);
}

/// B, a fork of a live parent cached at 100, is read and rejected because its
/// replay ends at 180. A, a fork of a stale archived parent, sorts first and uses
/// the whole budget on every pass it leads. `change` then makes B billable. Returns
/// B's cached input after a few budgeted scans, the first of them `first_app`.
fn rejected_fork_input_after(change: impl Fn(&Path, DateTime<Utc>), first_app: bool) -> i64 {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let write_parent = |name: &str, session: &str, totals: &[i64]| {
        write_codex_fork_session_fixture(&codex.sessions, name, session, None, base, base, totals)
    };
    let old = write_parent("rollout-old-parent.jsonl", "old-parent", &[100]);
    write_parent("rollout-parent.jsonl", "parent-session", &[100]);
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    write_parent("rollout-old-parent.jsonl", "old-parent", &[100, 180]);
    archive_in_place(&old, &codex.graveyard);

    let fork_at = base + Duration::seconds(5);
    let replay = [50, 100, 180];
    let b = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &replay, 20);
    let a = write_replaying_child(
        &codex.sessions,
        "old-parent",
        1,
        fork_at,
        &[40, 60, 80, 120, 180],
        20,
    );
    let a_len = i64::try_from(std::fs::metadata(&a).unwrap().len()).unwrap();
    let cache = explicit_scan(7, &codex.dirs(), &codex.cache_root).2;
    assert!(cached_file(&cache, &a).codex_unresolved_fork_parent);
    let rejected = cached_file(&cache, &b)
        .codex_fork_rejected_baseline
        .as_ref();
    assert_eq!(rejected.map(|totals| totals.input), Some(100));

    change(&codex.sessions, base);
    budget_scan(&codex, a_len, first_app);
    for _ in 0..4 {
        budget_scan(&codex, a_len, false);
    }
    let cache = budget_scan(&codex, a_len, false).2;
    cached_input_total(cached_file(&cache, &b))
}

fn grow_live_parent(sessions: &Path, base: DateTime<Utc>) {
    let (name, id) = ("rollout-parent.jsonl", "parent-session");
    write_codex_fork_session_fixture(sessions, name, id, None, base, base, &[100, 180]);
}

#[test]
fn a_rejected_fork_is_read_again_once_its_parent_catches_up() {
    assert_eq!(rejected_fork_input_after(grow_live_parent, true), 20);
}

#[test]
fn a_rejected_fork_is_read_again_in_the_background_once_its_parent_catches_up() {
    assert_eq!(rejected_fork_input_after(grow_live_parent, false), 20);
}

#[test]
fn a_rejected_fork_is_read_again_once_its_file_is_replaced() {
    let replace = |sessions: &Path, base: DateTime<Utc>| {
        let fork_at = base + Duration::seconds(5);
        let replay = [40, 60, 80, 100];
        write_replaying_child(sessions, "parent-session", 0, fork_at, &replay, 20);
    };
    assert_eq!(rejected_fork_input_after(replace, true), 20);
}

#[test]
fn an_ambiguous_fork_of_a_live_parent_does_not_starve_a_fork_whose_parent_arrives() {
    // Both forks are cached unresolved and both parents are live in the end. A
    // was already read against its parent and rejected; B never was, so B runs.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let write_parent = |name: &str, session: &str| {
        write_codex_fork_session_fixture(&codex.sessions, name, session, None, base, base, &[100])
    };
    write_parent("rollout-parent.jsonl", "parent-session");
    let fork_at = base + Duration::seconds(5);
    let b = write_replaying_child(&codex.sessions, "late-parent", 0, fork_at, &[100], 20);
    let a = write_replaying_child(
        &codex.sessions,
        "parent-session",
        1,
        fork_at,
        &[120, 80, 100],
        20,
    );
    let (_, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert!(
        cached_file(&cache, &a)
            .codex_fork_rejected_baseline
            .is_some()
    );
    assert!(cached_file(&cache, &b).codex_unresolved_fork_parent);
    assert!(
        cached_file(&cache, &b)
            .codex_fork_rejected_baseline
            .is_none()
    );

    write_parent("rollout-z-late-parent.jsonl", "late-parent");
    let a_len = i64::try_from(std::fs::metadata(&a).unwrap().len()).unwrap();
    for _ in 0..4 {
        budget_scan(&codex, a_len, true);
    }
    let (summary, _, cache) = budget_scan(&codex, a_len, true);
    let b_entry = cached_file(&cache, &b);
    assert!(!b_entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(b_entry), 20);
    assert_eq!(summary.input_tokens, 220);
}

#[test]
fn a_child_of_an_unresolved_fork_does_not_keep_the_scan_retrying() {
    // A's replay fails and uses the whole budget. B forks from A, so it cannot
    // finish before A does: skipping it for budget must not hide the pause, and
    // it must not run ahead of an unrelated rollout.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100, 180],
    );
    archive_in_place(&parent, &codex.graveyard);
    let a = write_replaying_child(
        &codex.sessions,
        "parent-session",
        1,
        base + Duration::seconds(5),
        &[40, 60, 80, 120, 180],
        20,
    );
    write_replaying_child(
        &codex.sessions,
        "child-session-1",
        0,
        base + Duration::seconds(10),
        &[200],
        20,
    );
    let a_len = i64::try_from(std::fs::metadata(&a).unwrap().len()).unwrap();

    let mut cache = budget_scan(&codex, a_len, false).2;
    for _ in 0..3 {
        if cache.codex_scan_pause_reason.is_some() {
            break;
        }
        cache = budget_scan(&codex, a_len, false).2;
    }
    assert!(cached_file(&cache, &a).codex_unresolved_fork_parent);
    assert_eq!(
        cache.codex_scan_pause_reason,
        Some(CodexScanPauseReason::NoProgress)
    );

    // An explicit refresh takes the unrelated rollout before the waiting forks.
    write_codex_session_fixture(&codex.sessions, "unrelated.jsonl", 7);
    let (summary, _, _) = budget_scan(&codex, a_len, true);
    assert_eq!(summary.input_tokens, 107);
}

#[test]
fn an_out_of_order_row_in_a_resumed_parse_drops_the_archived_baseline() {
    // As above, but the first pass runs out of budget right after the 120 row, so
    // the accepted baseline is saved. The resumed pass then meets the 180 row
    // stamped before the fork and must still drop the baseline (main parity).
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);
    let child = write_out_of_order_child(&codex.sessions, base + Duration::seconds(5));
    // The replay check reads the session row, 100 and 120; the parse gets as much.
    let through_120 = prefix_len(&child, 3);

    // The first pass is incomplete, so its report is not published yet; the
    // child's cached rows already hold its 20 tokens.
    let (_, _, cache) = budget_scan(&codex, 2 * through_120, true);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 20);
    let state = cached_file(&cache, &child)
        .codex_fork_accounting_state
        .as_ref()
        .unwrap();
    assert!(state.archived_replay);
    assert!(state.resume.is_some());

    let (second, _, cache) = budget_scan(&codex, 2 * through_120, true);
    assert_eq!(second.input_tokens, 100);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn a_replay_that_uses_the_whole_allowance_is_progress() {
    // The replay check reads the whole child, leaving no byte for its parse. The
    // saved baseline is progress, so the background scan does not pause and the
    // next one parses the child.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);
    let child = write_replaying_child(
        &codex.sessions,
        "parent-session",
        0,
        base + Duration::seconds(5),
        &[100],
        20,
    );
    let child_len = prefix_len(&child, 3);
    assert_eq!(
        child_len,
        i64::try_from(std::fs::metadata(&child).unwrap().len()).unwrap()
    );

    let (first, _, cache) = budget_scan(&codex, child_len, false);
    assert_eq!(first.input_tokens, 100);
    assert!(cache.codex_scan_pause_reason.is_none());
    assert!(
        cached_file(&cache, &child)
            .codex_fork_accounting_state
            .as_ref()
            .is_some_and(|state| state.archived_replay)
    );

    let (second, _, cache) = budget_scan(&codex, child_len, false);
    assert_eq!(second.input_tokens, 120);
    assert!(cache.codex_scan_pause_reason.is_none());
}

#[test]
fn a_replaced_child_of_an_archived_parent_revalidates_its_replay() {
    // A child validated against an archived parent's cached 100 is replaced at its
    // path by another physical file with the same session, parent and fork time.
    // The replacement replays 180 at the fork, so the cached baseline no longer
    // holds: the child stays unresolved instead of billing 200 - 100.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    explicit_scan(7, &codex.dirs(), &codex.cache_root);
    archive_in_place(&parent, &codex.graveyard);
    let fork_at = base + Duration::seconds(5);
    let child = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let (first, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, 120);
    assert!(
        cached_file(&cache, &child)
            .codex_fork_accounting_state
            .as_ref()
            .is_some_and(|state| state.archived_replay)
    );

    std::thread::sleep(std::time::Duration::from_millis(50));
    let staged = write_replaying_child(&codex.graveyard, "parent-session", 0, fork_at, &[180], 20);
    std::fs::rename(&staged, &child).unwrap();
    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    let entry = cached_file(&cache, &child);
    assert!(entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(entry), 0);
    assert_eq!(after.input_tokens, 100);
}

#[test]
fn a_shorter_file_restored_outside_the_lookback_is_reparsed_when_it_widens() {
    // A scan whose lookback does not reach a restored file must keep its
    // restoration marker, so a later wider scan reparses the shorter file
    // instead of deferring it as an ordinary shrink.
    let codex = CodexHome::new();
    let day = today() - Duration::days(20);
    let dir = partition_dir(&codex.sessions, day);
    let original = format!(
        "{}{}",
        rollout_body(day, &session_id(1), 100),
        padding_rows()
    );
    let path = write_file(&dir, &rollout_name(day, 1), &original);
    let (before, _, _) = explicit_scan(30, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 100);
    archive_in_place(&path, &codex.graveyard);
    background_scan(30, &codex.dirs(), &codex.cache_root);

    write_file(
        &dir,
        &rollout_name(day, 1),
        &rollout_body(day, &session_id(1), 30),
    );
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(archived_marker(&cache, &path), Some(true));

    let (summary, _, _) = background_scan(30, &codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 30);
}

#[test]
fn a_restored_child_of_a_grown_archived_parent_keeps_its_tokens() {
    // The child forks the parent at 100 and is validated while the parent is
    // live. The child is archived, the parent goes on to 300 and is scanned, then
    // it is archived too. (A live child is already unresolved once its parent's
    // rows past the fork are scanned.) Resuming the child restores it as a new
    // physical file. The archived parent's cache has rows past the fork, so it
    // gives no baseline, but the child's fork point still replays its cached 100:
    // it keeps its 20, and a turn appended after the restore counts.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let write_parent = |totals: &[i64]| {
        write_codex_fork_session_fixture(
            &codex.sessions,
            "rollout-parent.jsonl",
            "parent-session",
            None,
            base,
            base,
            totals,
        )
    };
    let parent = write_parent(&[100]);
    let fork_at = base + Duration::milliseconds(500);
    let child = write_replaying_child(&codex.sessions, "parent-session", 0, fork_at, &[100], 20);
    let (live, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(live.input_tokens, 120);
    let state = cached_file(&cache, &child)
        .codex_fork_accounting_state
        .as_ref()
        .unwrap();
    assert!(!state.archived_replay);

    archive_in_place(&child, &codex.graveyard);
    background_scan(7, &codex.dirs(), &codex.cache_root);
    std::thread::sleep(std::time::Duration::from_millis(50));
    write_parent(&[100, 300]);
    let (grown, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(grown.input_tokens, 320);
    archive_in_place(&parent, &codex.graveyard);
    let (archived, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(archived.input_tokens, 320);

    std::thread::sleep(std::time::Duration::from_millis(50));
    let staged = codex.base.join("staged-child.jsonl");
    std::fs::copy(codex.graveyard.join(child.file_name().unwrap()), &staged).unwrap();
    std::fs::rename(&staged, &child).unwrap();
    let (restored, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert!(!cached_file(&cache, &child).codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 20);
    assert_eq!(restored.input_tokens, 320);

    let turn = serde_json::json!({
        "timestamp": (fork_at + Duration::seconds(2)).to_rfc3339(),
        "type": "event_msg",
        "payload": {"type": "token_count", "info": {
            "model": "gpt-5",
            "total_token_usage": {"input_tokens": 150, "cached_input_tokens": 0, "output_tokens": 5}
        }}
    });
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&child)
        .unwrap();
    std::io::Write::write_all(&mut file, format!("{turn}\n").as_bytes()).unwrap();
    drop(file);
    let (appended, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 50);
    assert_eq!(appended.input_tokens, 350);
}

/// A paginated continuation of `parent-session` (its history base is itself)
/// whose token rows, one second apart after `fork_at`, carry these
/// `(total input, last input)` counters.
fn write_paginated_child(sessions: &Path, fork_at: DateTime<Utc>, rows: &[(i64, i64)]) -> PathBuf {
    let mut lines = vec![
        serde_json::json!({
            "type": "session_meta",
            "timestamp": fork_at.to_rfc3339(),
            "payload": {
                "id": "page-session",
                "session_id": "page-session",
                "forked_from_id": "parent-session",
                "history_mode": "paginated",
                "history_base": {"thread_id": "page-session"}
            }
        })
        .to_string(),
    ];
    for (index, (total, last)) in (1..).zip(rows) {
        lines.push(
            serde_json::json!({
                "timestamp": (fork_at + Duration::seconds(index)).to_rfc3339(),
                "type": "event_msg",
                "payload": {"type": "token_count", "info": {
                    "model": "gpt-5",
                    "total_token_usage": {"input_tokens": total, "cached_input_tokens": 0, "output_tokens": 25},
                    "last_token_usage": {"input_tokens": last, "cached_input_tokens": 0, "output_tokens": 5}
                }}
            })
            .to_string(),
        );
    }
    write_file(
        &partition_dir(sessions, Local::now().date_naive()),
        "rollout-page.jsonl",
        &(lines.join("\n") + "\n"),
    )
}

/// A paginated continuation validated against the live parent (100) raises its
/// baseline to its first row's implied 180 (200 minus 20) and bills 20. The parent
/// is then archived and `replacement` rows are put at the child's path as another
/// physical file, with their last usage under an unread key when `last_usage` is
/// false. Returns
/// the Codex home and the child's path, before any scan sees the replacement.
fn replace_paginated_child(
    replacement: Option<&[(i64, i64)]>,
    last_usage: bool,
) -> (CodexHome, PathBuf) {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    let fork_at = base + Duration::seconds(5);
    let original: &[(i64, i64)] = &[(200, 20)];
    let child = write_paginated_child(&codex.sessions, fork_at, original);
    let (live, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(live.input_tokens, 120);
    let state = cached_file(&cache, &child)
        .codex_fork_accounting_state
        .as_ref()
        .unwrap();
    assert_eq!(state.inherited_totals.as_ref().unwrap().input, 180);
    archive_in_place(&parent, &codex.graveyard);
    let (archived, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(archived.input_tokens, 120);

    std::thread::sleep(std::time::Duration::from_millis(50));
    let staged = write_paginated_child(&codex.graveyard, fork_at, replacement.unwrap_or(original));
    if !last_usage {
        let rows: String = std::fs::read_to_string(&staged)
            .unwrap()
            .lines()
            .map(|line| {
                let mut row: serde_json::Value = serde_json::from_str(line).unwrap();
                if let Some(info) = row
                    .pointer_mut("/payload/info")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    // Same length, so the file keeps its size: a smaller file
                    // is deferred by a background scan before any check.
                    if let Some(last) = info.remove("last_token_usage") {
                        info.insert("past_token_usage".to_owned(), last);
                    }
                }
                format!("{row}\n")
            })
            .collect();
        std::fs::write(&staged, rows).unwrap();
    }
    std::fs::rename(&staged, &child).unwrap();
    (codex, child)
}

/// The child's tokens after a background scan of its replacement.
fn paginated_child_tokens_after_replacement(replacement: Option<&[(i64, i64)]>) -> i64 {
    let (codex, child) = replace_paginated_child(replacement, true);
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    let entry = cached_file(&cache, &child);
    assert!(!entry.codex_unresolved_fork_parent);
    cached_input_total(entry)
}

#[test]
fn a_replaced_paginated_child_of_an_archived_parent_bills_from_its_own_rows() {
    // The replacement's first row is 190 with last usage 20: it implies 170, so
    // its own tokens are 20. Reusing the cached 180 would give 10.
    assert_eq!(
        paginated_child_tokens_after_replacement(Some(&[(190, 20)])),
        20
    );
    // A restored, unchanged copy keeps its 20.
    assert_eq!(paginated_child_tokens_after_replacement(None), 20);
}

#[test]
fn a_replaced_paginated_child_whose_check_uses_the_whole_allowance_is_progress() {
    // The implied-baseline check reads the whole replacement, leaving no byte for
    // its parse. The baseline saved with its new identity is progress, so the
    // background scan does not pause and the next one bills its own 20.
    let (codex, child) = replace_paginated_child(Some(&[(190, 20)]), true);
    let child_len = i64::try_from(std::fs::metadata(&child).unwrap().len()).unwrap();
    let (_, _, cache) = budget_scan(&codex, child_len, false);
    assert!(cache.codex_scan_pause_reason.is_none());
    let (_, _, cache) = budget_scan(&codex, child_len, false);
    assert!(cache.codex_scan_pause_reason.is_none());
    let entry = cached_file(&cache, &child);
    assert!(!entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(entry), 20);
}

#[test]
fn a_replaced_paginated_child_without_an_implied_baseline_stays_unresolved() {
    // The replacement's row has a total (190) but no last usage, so nothing in it
    // implies a baseline. The cached 180 is not reused to bill 10.
    let (codex, child) = replace_paginated_child(Some(&[(190, 20)]), false);
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);
}

#[test]
fn a_replaced_paginated_child_whose_only_row_lacks_a_newline_bills_it() {
    // The replacement's only row (2000, last usage 1820) is still being written:
    // complete JSON without its newline. It implies the cached 180, and the
    // parser bills it, so the check counts it too instead of dropping the
    // baseline. The file stays larger than the original, so no shrink defer.
    let (codex, child) = replace_paginated_child(Some(&[(2000, 1820)]), true);
    let text = std::fs::read_to_string(&child).unwrap();
    std::fs::write(&child, text.trim_end_matches('\n')).unwrap();
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    let entry = cached_file(&cache, &child);
    assert!(!entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(entry), 1820);
}

#[test]
fn a_replaced_child_with_out_of_order_rows_drops_its_kept_baseline() {
    // The child is validated against the live parent (100), so its state is not
    // an archived replay. After the parent is archived, a replacement replays 100
    // at the fork but has a row stamped before the fork after its own row. The
    // baseline it keeps through its replay is dropped, as an archived replay's is.
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent.jsonl",
        "parent-session",
        None,
        base,
        base,
        &[100],
    );
    let fork_at = base + Duration::seconds(5);
    let child = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at - Duration::seconds(2),
        &[100, 100, 100, 120],
    );
    let (live, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(live.input_tokens, 120);
    assert!(
        !cached_file(&cache, &child)
            .codex_fork_accounting_state
            .as_ref()
            .unwrap()
            .archived_replay
    );
    archive_in_place(&parent, &codex.graveyard);
    let (archived, _, _) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(archived.input_tokens, 120);

    std::thread::sleep(std::time::Duration::from_millis(50));
    let staged = write_out_of_order_child(&codex.graveyard, fork_at);
    std::fs::rename(&staged, &child).unwrap();
    // The replacement is shorter, so a background scan defers it as a shrink.
    let (replaced, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);
    assert_eq!(replaced.input_tokens, 100);
}

// ----- decoding archived .jsonl.zst rollouts -------------------------------

/// A real zstd frame (Python `zstandard`, level 19) over a four-line rollout:
/// session_meta, turn_context with `gpt-5`, and two token_count rows whose
/// `total_token_usage` deltas bill 4000 + 500 input tokens on 2025-06-15.
const ARCHIVED_FIXTURE_JSONL: &[u8] = include_bytes!("fixtures/codex_archived_rollout.jsonl");
const ARCHIVED_FIXTURE_ZST: &[u8] = include_bytes!("fixtures/codex_archived_rollout.jsonl.zst");
const ARCHIVED_FIXTURE_INPUT_TOKENS: u64 = 4_500;

fn archived_fixture_day() -> NaiveDate {
    NaiveDate::from_ymd_opt(2025, 6, 15).unwrap()
}

/// The fixture rollout's plain path in its date partition (never written).
fn archived_fixture_rollout(sessions: &Path) -> PathBuf {
    partition_dir(sessions, archived_fixture_day()).join(rollout_name(archived_fixture_day(), 0xaa))
}

fn write_archived_fixture_zst(sessions: &Path) -> PathBuf {
    let plain = archived_fixture_rollout(sessions);
    let twin = zst_twin(&plain);
    std::fs::create_dir_all(twin.parent().unwrap()).unwrap();
    std::fs::write(&twin, ARCHIVED_FIXTURE_ZST).unwrap();
    plain
}

/// All-available scan: the fixture's 2025 date is outside every rolling
/// window, so the period must reach back to the first partition.
fn all_available_scan(
    sessions_dirs: &[PathBuf],
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    CostScanner::for_period(crate::cost_reporting_period::CostReportingPeriod::AllAvailable)
        .with_cache_root(cache_root)
        .with_sessions_dirs(sessions_dirs.to_vec())
        .with_options(CostScanOptions::app_driven())
        .scan_codex_detailed_with_cache(None)
}

#[test]
fn an_archived_rollout_decodes_when_the_cache_has_no_entry() {
    let codex = CodexHome::new();
    let plain = write_archived_fixture_zst(&codex.sessions);

    let (summary, stats, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);

    assert_eq!(summary.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(summary.sessions_count, 1);
    assert!(stats.codex_history_read_paths.contains(&key(&plain)));
    let entry = cached_file(&cache, &plain);
    assert_eq!(entry.codex_archived, Some(true));
    assert!(!cache.files.keys().any(|path| path.ends_with(".zst")));
}

#[test]
fn an_archived_rollout_decodes_once_and_keeps_its_cached_entry() {
    let codex = CodexHome::new();
    let plain = write_archived_fixture_zst(&codex.sessions);

    let (first, first_stats, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert!(first_stats.codex_history_read_paths.contains(&key(&plain)));

    let (second, second_stats, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(second.sessions_count, 1);
    assert!(
        !second_stats.codex_history_read_paths.contains(&key(&plain)),
        "the cached archive entry must not be decoded again"
    );
    assert_eq!(cached_file(&cache, &plain).codex_archived, Some(true));
}

/// An oversized cache is saved with its archived rollouts only. The save keeps
/// the range they were read for, so a wider window decodes them again instead of
/// taking the part an earlier, shorter window counted.
#[test]
fn a_reduced_cache_decodes_its_archives_again_for_a_wider_window() {
    let codex = CodexHome::new();
    let plain = write_archived_fixture_zst(&codex.sessions);
    all_available_scan(&codex.dirs(), &codex.cache_root);

    for pending in [false, true] {
        let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
        let since = Some((today() - Duration::days(8)).format("%Y-%m-%d").to_string());
        let until = Some((today() + Duration::days(1)).format("%Y-%m-%d").to_string());
        // As a window that opened after the fixture's day would leave it: the
        // entry keeps only the window it was parsed for, which is the 8-day one.
        let entry = cache.files.get_mut(&key(&plain)).unwrap();
        entry.days.clear();
        entry.codex_parsed_since_key = since.clone();
        entry.codex_parsed_until_key = until.clone();
        if pending {
            (cache.scan_since_key, cache.scan_until_key) = (None, None);
            cache.codex_pending_scan_since_key = since;
            cache.codex_pending_scan_until_key = until;
            cache.codex_scan_incomplete = true;
        } else {
            (cache.scan_since_key, cache.scan_until_key) = (since, until);
        }
        let mut reduced = crate::cost_scanner::reduced_codex_cache(&cache).unwrap();
        assert!(reduced.codex_scan_incomplete);
        JsonlScanner::save_cache(ProviderId::Codex, &mut reduced, Some(&codex.cache_root));

        let (summary, stats, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
        assert!(stats.codex_history_read_paths.contains(&key(&plain)));
        assert_eq!(summary.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    }
}

/// A 7-day scan runs first and leaves the 2025 archive outside its window. The
/// all-available scan that follows must still count the archive, not stop at the
/// shorter window's coverage.
#[test]
fn an_archive_after_a_seven_day_scan_is_counted_by_the_all_available_scan() {
    let codex = CodexHome::new();
    let plain = write_archived_fixture_zst(&codex.sessions);
    let (short, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(short.input_tokens, 0);

    let (summary, stats, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);

    assert_eq!(summary.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(summary.sessions_count, 1);
    assert!(stats.codex_history_read_paths.contains(&key(&plain)));
    assert_eq!(cached_file(&cache, &plain).codex_archived, Some(true));
}

#[test]
fn a_plain_rollout_wins_over_its_zst_twin() {
    let codex = CodexHome::new();
    let plain = archived_fixture_rollout(&codex.sessions);
    write_file(
        plain.parent().unwrap(),
        plain.file_name().unwrap().to_str().unwrap(),
        std::str::from_utf8(ARCHIVED_FIXTURE_JSONL).unwrap(),
    );
    std::fs::write(zst_twin(&plain), ARCHIVED_FIXTURE_ZST).unwrap();

    let (summary, _, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);

    assert_eq!(summary.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(summary.sessions_count, 1);
    assert!(cache.files.contains_key(&key(&plain)));
    assert!(!cache.files.keys().any(|path| path.ends_with(".zst")));
}

#[test]
fn an_archive_larger_than_the_refresh_allowance_is_counted_whole_once() {
    let codex = CodexHome::new();
    let plain = write_archived_fixture_zst(&codex.sessions);
    let scan = || {
        let mut options = CostScanOptions::app_driven();
        options.codex_max_scan_bytes_per_refresh = 1;
        CostScanner::for_period(crate::cost_reporting_period::CostReportingPeriod::AllAvailable)
            .with_cache_root(&codex.cache_root)
            .with_sessions_dirs(codex.dirs())
            .with_options(options)
            .scan_codex_detailed_with_cache(None)
    };

    let (first, _, cache) = scan();
    assert_eq!(first.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(cached_file(&cache, &plain).codex_archived, Some(true));

    let (second, second_stats, _) = scan();
    assert_eq!(second.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(second.sessions_count, 1);
    assert!(!second_stats.codex_history_read_paths.contains(&key(&plain)));
}

#[test]
fn a_restored_plain_rollout_replaces_its_decoded_archive_entry() {
    let codex = CodexHome::new();
    let plain = write_archived_fixture_zst(&codex.sessions);
    let (first, _, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);

    write_file(
        plain.parent().unwrap(),
        plain.file_name().unwrap().to_str().unwrap(),
        std::str::from_utf8(ARCHIVED_FIXTURE_JSONL).unwrap(),
    );
    let (second, _, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(second.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(second.sessions_count, 1);
    assert_eq!(cached_file(&cache, &plain).codex_archived, None);
}

#[test]
fn the_decompressed_cap_stops_an_archive_read_without_panicking() {
    let codex = CodexHome::new();
    let zst_path = codex.base.join("capped-rollout.jsonl.zst");
    std::fs::write(&zst_path, ARCHIVED_FIXTURE_ZST).unwrap();
    let day = archived_fixture_day();
    let range = crate::core::CostUsageDayRange::new(day, day);

    let result = JsonlScanner::parse_codex_zst(
        &zst_path,
        &range,
        crate::core::CodexParseMode::Standard {
            start_offset: 0,
            initial_model: None,
            initial_totals: None,
            previous_token_timestamp: None,
            token_timestamps_monotonic: None,
            request_ledger: Some(crate::core::CodexRequestLedgerState::default()),
        },
        None,
        None,
        None,
        Some(16),
    )
    .expect("a capped decode is a truncated parse, not an error");

    assert!(!result.is_complete);
}

#[test]
fn a_wider_range_re_decodes_an_archived_rollout() {
    let codex = CodexHome::new();
    // The plain rollout sits in a recent partition but its rows are all on the
    // fixture's old day, outside the narrow first window. Its name still dates
    // that day, so All available reaches it once the archive is in place.
    let plain = write_file(
        &partition_dir(&codex.sessions, today() - Duration::days(2)),
        &rollout_name(archived_fixture_day(), 0xbb),
        std::str::from_utf8(ARCHIVED_FIXTURE_JSONL).unwrap(),
    );
    let (narrow, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(narrow.input_tokens, 0);
    assert!(cache.files.contains_key(&key(&plain)));

    archive_with_zst(&plain, ARCHIVED_FIXTURE_ZST, &codex.graveyard);

    // The cached entry only covers the narrow window, so the archive is a
    // candidate and is decoded from byte zero: the rows the first scan never
    // reached are counted, exactly once.
    let (wide, stats, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(wide.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(wide.sessions_count, 1);
    assert!(stats.codex_history_read_paths.contains(&key(&plain)));

    let (again, again_stats, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(again.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(again.sessions_count, 1);
    assert!(!again_stats.codex_history_read_paths.contains(&key(&plain)));
}

/// A real zstd frame over a fork child of "archived-parent-session": it
/// replays the parent's 100 inherited tokens before the fork, then adds 20.
const ARCHIVED_FORK_CHILD_JSONL: &[u8] = include_bytes!("fixtures/codex_archived_fork_child.jsonl");
const ARCHIVED_FORK_CHILD_ZST: &[u8] =
    include_bytes!("fixtures/codex_archived_fork_child.jsonl.zst");

/// The archived child's fork parent as a plain rollout: a root session whose
/// single token row bills 100 input one second after its start.
const ARCHIVED_FORK_PARENT_JSONL: &str = concat!(
    "{\"timestamp\":\"2025-06-15T10:00:00.000Z\",\"type\":\"session_meta\",\"payload\":{\"session_id\":\"archived-parent-session\"}}\n",
    "{\"timestamp\":\"2025-06-15T10:00:01.000Z\",\"type\":\"event_msg\",\"payload\":{\"type\":\"token_count\",\"info\":{\"model\":\"gpt-5\",\"total_token_usage\":{\"input_tokens\":100,\"cached_input_tokens\":0,\"output_tokens\":5}}}}\n",
);

#[test]
fn an_archived_fork_child_re_decodes_once_its_parent_is_cached() {
    let codex = CodexHome::new();
    let dir = partition_dir(&codex.sessions, archived_fixture_day());
    // The child is scanned while its parent is absent, so it stays unresolved.
    let child = write_file(
        &dir,
        "rollout-archived-child.jsonl",
        std::str::from_utf8(ARCHIVED_FORK_CHILD_JSONL).unwrap(),
    );
    let (_, _, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);

    // Codex archives the child, and the parent arrives as a plain rollout.
    archive_with_zst(&child, ARCHIVED_FORK_CHILD_ZST, &codex.graveyard);
    let parent = write_file(
        &dir,
        "rollout-archived-parent.jsonl",
        ARCHIVED_FORK_PARENT_JSONL,
    );

    // The unresolved entry is not reusable, so the archive is decoded again
    // and resolves against the now-cached parent.
    let (summary, _, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, 120);
    assert_eq!(summary.sessions_count, 2);
    let entry = cached_file(&cache, &child);
    assert!(!entry.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(entry), 20);
    assert_eq!(archived_marker(&cache, &child), Some(true));
    assert_eq!(cached_input_total(cached_file(&cache, &parent)), 100);
}

/// A subagent rollout body: inherited prefix rows below the fork boundary,
/// then owned rows — the shape the scanner resolves by local inference while
/// the parent is absent.
fn archived_subagent_body(base: DateTime<Utc>) -> String {
    let token_row = |ordinal: i64, total_input: i64, last_input: i64| {
        serde_json::json!({
            "type": "event_msg", "ordinal": ordinal,
            "timestamp": (base + Duration::seconds(ordinal)).to_rfc3339(),
            "payload": {"type": "token_count", "info": {
                "model": "gpt-5.6-sol",
                "total_token_usage": {
                    "input_tokens": total_input, "cached_input_tokens": 0, "output_tokens": 5
                },
                "last_token_usage": {
                    "input_tokens": last_input, "cached_input_tokens": 0, "output_tokens": 5
                }
            }}
        })
    };
    let rows = [
        serde_json::json!({
            "type": "session_meta", "ordinal": 0, "timestamp": base.to_rfc3339(),
            "payload": {
                "id": "archived-child-session",
                "forked_from_id": "parent-id",
                "subagent_history_start_ordinal": 10,
                "thread_source": "subagent",
                "source": {"subagent": {"thread_spawn": {"parent_thread_id": "parent-id"}}}
            }
        }),
        token_row(2, 1_000, 0),
        serde_json::json!({
            "type": "turn_context", "ordinal": 10, "timestamp": base.to_rfc3339(),
            "payload": {"model": "gpt-5.6-sol"}
        }),
        token_row(12, 1_000, 1_000),
        token_row(20, 1_050, 50),
    ];
    rows.into_iter()
        .map(|row| row.to_string())
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

/// Write `body` as an `X.jsonl.zst` archive whose plain `X.jsonl` is absent.
fn write_zst_only(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    let plain = dir.join(name);
    let zst = ruzstd::encoding::compress_to_vec(
        body.as_bytes(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    std::fs::write(zst_twin(&plain), zst).unwrap();
    plain
}

/// A subagent child whose fork baseline was inferred from its own rows while
/// its parent was absent is decoded again once the parent is ready — exactly
/// like a plain child — instead of keeping the local inference forever.
#[test]
fn an_archived_subagent_with_an_inferred_baseline_re_decodes_when_the_parent_appears() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    // The child exists only as its `.zst` twin. Scanned while the parent is
    // absent, its baseline is inferred locally and cached.
    let child = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &archived_subagent_body(base + Duration::seconds(10)),
    );

    let (_, _, inferred) = all_available_scan(&codex.dirs(), &codex.cache_root);
    let inferred_entry = cached_file(&inferred, &child);
    assert!(!inferred_entry.codex_unresolved_fork_parent);
    assert!(
        inferred_entry
            .codex_fork_accounting_state
            .as_ref()
            .is_some_and(|state| state.locally_resolved)
    );

    // The parent arrives as a plain rollout, backdated so the archive would
    // be visited first without lineage ordering.
    let parent = write_codex_fork_session_fixture(
        &codex.sessions,
        "parent.jsonl",
        "parent-id",
        None,
        base,
        base,
        &[1_000],
    );
    std::fs::OpenOptions::new()
        .write(true)
        .open(&parent)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(10))
        .unwrap();

    let (_, stats, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);
    let state = cached_file(&cache, &child)
        .codex_fork_accounting_state
        .as_ref()
        .unwrap();
    assert!(!state.locally_resolved);
    assert_eq!(state.inherited_totals.as_ref().unwrap().input, 1_000);
    assert!(
        stats.codex_history_read_paths.contains(&key(&child)),
        "the archived child must be decoded again once its parent is ready"
    );
    assert_eq!(archived_marker(&cache, &child), Some(true));
    assert_eq!(cached_input_total(cached_file(&cache, &parent)), 1_000);
}

#[test]
fn a_flat_copy_of_a_zst_only_dated_rollout_counts_once() {
    let codex = CodexHome::new();
    let day = archived_fixture_day();
    let name = rollout_name(day, 0xcc);
    // The dated rollout survives only as its `.zst` twin; the flat archive
    // still holds a plain copy of the same rollout.
    let dated_dir = partition_dir(&codex.sessions, day);
    std::fs::create_dir_all(&dated_dir).unwrap();
    std::fs::write(zst_twin(&dated_dir.join(&name)), ARCHIVED_FIXTURE_ZST).unwrap();
    write_file(
        &codex.archived,
        &name,
        std::str::from_utf8(ARCHIVED_FIXTURE_JSONL).unwrap(),
    );

    let (summary, _, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(summary.input_tokens, ARCHIVED_FIXTURE_INPUT_TOKENS);
    assert_eq!(summary.sessions_count, 1);
}

/// One padding line that costs a full `serde_json::Value` parse but produces
/// no usage record: `"usage"` keeps it off the cheap non-candidate path and
/// the top-level `"type"` returns before any record is built. It carries no
/// token/task markers, so the fast event path never sees it.
fn rollout_decode_padding_line() -> String {
    format!(
        r#"{{"timestamp":"2000-01-01T00:00:00.000Z","type":"event_msg","payload":{{"type":"agent_message","message":"{}","usage":{{"pad":"{}"}}}}}}"#,
        "x".repeat(500),
        "y".repeat(500)
    )
}

/// A `.zst` archive whose decode hits the decompressed cap keeps its partial
/// coverage, but the cap cannot be resumed past — retrying only re-truncates.
/// Queueing it as pending work lets a no-progress pass pause every later
/// background scan, hiding healthy rollouts that arrive afterwards.
#[test]
fn a_capped_archive_does_not_pause_background_scans() {
    let codex = CodexHome::new();
    let day = today() - Duration::days(2);
    // meta + one token row + padding; the cap lands after the token row so
    // the truncated decode still counts its partial coverage.
    let mut body = rollout_body(day, &session_id(0xe1), 100);
    let cutoff = u64::try_from(body.len()).unwrap() + 100;
    let pad = format!("{}\n", rollout_decode_padding_line());
    for _ in 0..400 {
        body.push_str(&pad);
    }
    let options = CostScanOptions {
        codex_zst_max_decompressed_bytes: Some(cutoff),
        ..CostScanOptions::default()
    };
    let scan = || {
        // Same debounce defeat as `background_scan`.
        let mut cache =
            JsonlScanner::load_cache(ProviderId::Codex, Some(codex.cache_root.as_path()));
        cache.last_scan_unix_ms = 1;
        JsonlScanner::save_cache(
            ProviderId::Codex,
            &mut cache,
            Some(codex.cache_root.as_path()),
        );
        CostScanner::new(7)
            .with_cache_root(&codex.cache_root)
            .with_sessions_dirs(codex.dirs())
            .with_options(options)
            .scan_codex_detailed_with_cache(None)
    };

    // A completed pass first, so the archive's cached entry is reusable and
    // later scans skip it instead of decoding it again.
    let (empty, _, cache) = scan();
    assert_eq!(empty.input_tokens, 0);
    assert!(cache.codex_pending_paths.is_empty());

    let plain = write_zst_only(
        &partition_dir(&codex.sessions, day),
        &rollout_name(day, 0xe1),
        &body,
    );

    let (_, _, cache) = scan();
    // The incomplete pass keeps the decoded prefix in the entry; the
    // published summary stays on the preserved report until coverage
    // completes, so the partial coverage is asserted on the cache entry.
    assert_eq!(
        cached_input_total(cached_file(&cache, &plain)),
        100,
        "partial coverage is kept"
    );
    assert!(
        !cache.codex_pending_paths.contains(&key(&plain)),
        "a terminally truncated archive is not resumable pending work"
    );
    assert!(cache.codex_scan_pause_reason.is_none());

    // Later background scans must keep running: the archive is skipped as a
    // reusable cached entry and nothing else is pending.
    let (_, _, cache) = scan();
    assert!(cache.codex_pending_paths.is_empty());
    assert!(cache.codex_scan_pause_reason.is_none());
    let (_, _, cache) = scan();
    assert!(cache.codex_scan_pause_reason.is_none());

    // A healthy rollout added after the capped archive is still discovered.
    let healthy = write_rollout(&partition_dir(&codex.sessions, day), day, 0xe2, 7);
    let (summary, stats, _) = scan();
    assert!(stats.codex_history_read_paths.contains(&key(&healthy)));
    assert_eq!(summary.input_tokens, 107);
}

#[test]
fn a_child_whose_deleted_parent_is_now_claimed_by_two_files_is_not_counted() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (_, child) = write_fork_pair(&codex.sessions, fork_at);
    let (before, _, cache) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(before.input_tokens, 180);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 30);

    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent-copy.jsonl",
        "parent-session",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[100, 170],
    );
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(
        cache.files.get(&key(&child)).map_or(0, cached_input_total),
        0
    );
    assert!(cache.codex_pending_paths.contains(&key(&child)));
}

/// An archived subagent child whose fork baseline was inferred is decoded on
/// the first pass; a later pass with nothing changed must not decode it again.
#[test]
fn an_unchanged_archived_subagent_with_an_inferred_baseline_is_not_decoded_again() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    // Only the inherited prefix and a row equal to its baseline: nothing in the
    // file confirms the fork baseline, so the inference stays unresolved.
    let body = archived_subagent_body(base + Duration::seconds(10))
        .lines()
        .filter(|line| !line.contains("turn_context") && !line.contains("\"ordinal\":20,"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let plain = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &body,
    );
    let decodes = || crate::cost_scanner::codex::ARCHIVE_DECODES.with(std::cell::Cell::get);
    crate::cost_scanner::codex::ARCHIVE_DECODES.with(|count| count.set(0));

    let (_, first_stats, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(decodes(), 1);
    assert!(first_stats.codex_history_read_paths.contains(&key(&plain)));
    let (_, stats, _) = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(decodes(), 1, "an unchanged archive was decoded again");
    assert!(
        stats.codex_history_read_paths.is_empty(),
        "a skipped archive was reported as read"
    );
    assert_eq!(stats.codex_read_receipt.history_reads, 0);
}

/// Rewriting an archived subagent whose fork baseline was inferred makes the
/// next pass decode it once more; the pass after that skips it again.
#[test]
fn a_rewritten_archived_subagent_with_an_inferred_baseline_is_decoded_once_more() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let body = archived_subagent_body(base + Duration::seconds(10))
        .lines()
        .filter(|line| !line.contains("turn_context") && !line.contains("\"ordinal\":20,"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let dir = partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive());
    write_zst_only(&dir, "rollout-archived-subagent.jsonl", &body);
    let decodes = || crate::cost_scanner::codex::ARCHIVE_DECODES.with(std::cell::Cell::get);
    crate::cost_scanner::codex::ARCHIVE_DECODES.with(|count| count.set(0));

    let _ = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(decodes(), 1);
    write_zst_only(
        &dir,
        "rollout-archived-subagent.jsonl",
        &(body.clone() + "\n"),
    );
    let _ = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(decodes(), 2, "a rewritten archive was not decoded again");
    let _ = all_available_scan(&codex.dirs(), &codex.cache_root);
    assert_eq!(
        decodes(),
        2,
        "an unchanged rewritten archive was decoded again"
    );
}

/// Rows of an archived subagent child whose fork baseline stays unresolved: the
/// inherited prefix and a row equal to its baseline, nothing confirming it.
fn unresolved_child_body(base: DateTime<Utc>) -> String {
    archived_subagent_body(base + Duration::seconds(10))
        .lines()
        .filter(|line| !line.contains("turn_context") && !line.contains("\"ordinal\":20,"))
        .collect::<Vec<_>>()
        .join("\n")
        + "\n"
}

fn decode_count() -> usize {
    crate::cost_scanner::codex::ARCHIVE_DECODES.with(std::cell::Cell::get)
}

fn reset_decode_count() {
    crate::cost_scanner::codex::ARCHIVE_DECODES.with(|count| count.set(0));
}

fn set_unresolved_skip_disabled(disabled: bool) {
    crate::cost_scanner::codex::UNRESOLVED_SKIP_DISABLED.with(|flag| flag.set(disabled));
}

/// Runs `passes` all-available scans and returns the summary and cache of the last.
fn scan_passes(codex: &CodexHome, passes: usize) -> (CostSummary, CostUsageCache) {
    let mut last = None;
    for _ in 0..passes {
        let (summary, _, cache) = all_available_scan(&codex.dirs(), &codex.cache_root);
        last = Some((summary, cache));
    }
    last.expect("at least one pass")
}

/// The cache as JSON with the wall-clock scan time and every entry's
/// unresolved-decode marker removed.
fn cache_json_without_marker(cache: &CostUsageCache) -> serde_json::Value {
    let mut value = serde_json::to_value(cache).unwrap();
    value.as_object_mut().unwrap().remove("last_scan_unix_ms");
    for entry in value["files"].as_object_mut().unwrap().values_mut() {
        entry
            .as_object_mut()
            .unwrap()
            .remove("codex_unresolved_decode");
    }
    value
}

/// Golden check: over six passes the skip leaves the same cache, summary and
/// pending state as a run that decodes on every pass, apart from the marker.
#[test]
fn skipping_an_unresolved_child_leaves_the_same_state_as_decoding_every_pass() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let plain = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let (summary, cache) = scan_passes(&codex, 6);
    assert_eq!(decode_count(), 1);
    assert!(
        cached_file(&cache, &plain)
            .codex_unresolved_decode
            .is_some()
    );
    let skipped = cache_json_without_marker(&cache);

    std::fs::remove_dir_all(&codex.cache_root).unwrap();
    set_unresolved_skip_disabled(true);
    reset_decode_count();
    let (full_summary, full_cache) = scan_passes(&codex, 6);
    set_unresolved_skip_disabled(false);
    assert_eq!(decode_count(), 6);

    assert_eq!(format!("{summary:?}"), format!("{full_summary:?}"));
    assert_eq!(full_cache.codex_pending_paths, cache.codex_pending_paths);
    assert_eq!(
        full_cache.codex_scan_incomplete,
        cache.codex_scan_incomplete
    );
    assert_eq!(skipped, cache_json_without_marker(&full_cache));
}

/// Five passes with nothing changed decode the child once, and the marker the
/// first decode wrote is still there after the last skip.
#[test]
fn an_unchanged_unresolved_child_is_decoded_once_over_five_passes() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let plain = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let (_, first) = scan_passes(&codex, 1);
    let first_marker =
        serde_json::to_value(&cached_file(&first, &plain).codex_unresolved_decode).unwrap();

    let (_, cache) = scan_passes(&codex, 4);
    assert_eq!(decode_count(), 1, "an unchanged archive was decoded again");
    let marker =
        serde_json::to_value(&cached_file(&cache, &plain).codex_unresolved_decode).unwrap();
    assert_eq!(first_marker, marker);
}

/// A child restored to a plain `.jsonl` is read as plain rows and loses its marker.
#[test]
fn a_restored_plain_child_drops_the_marker_and_is_read_as_plain() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let plain = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let (_, cache) = scan_passes(&codex, 1);
    assert!(
        cached_file(&cache, &plain)
            .codex_unresolved_decode
            .is_some()
    );

    std::fs::write(&plain, unresolved_child_body(base)).unwrap();
    std::fs::remove_file(zst_twin(&plain)).unwrap();
    let (_, cache) = scan_passes(&codex, 1);
    assert_eq!(decode_count(), 1, "a plain file is read, not decoded");
    assert!(
        cached_file(&cache, &plain)
            .codex_unresolved_decode
            .is_none()
    );
}

/// A replacement archive with the same bytes, size and modified time is a new
/// file, so the skip does not apply to it.
#[test]
fn a_replaced_child_with_the_same_size_and_time_is_decoded_again() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let dir = partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive());
    let plain = write_zst_only(
        &dir,
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    let zst = zst_twin(&plain);
    reset_decode_count();
    let _ = scan_passes(&codex, 1);
    assert_eq!(decode_count(), 1);

    let bytes = std::fs::read(&zst).unwrap();
    let modified = std::fs::metadata(&zst).unwrap().modified().unwrap();
    let replacement = dir.join("replacement.tmp");
    std::fs::write(&replacement, &bytes).unwrap();
    std::fs::rename(&replacement, &zst).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .open(&zst)
        .unwrap()
        .set_modified(modified)
        .unwrap();
    let _ = scan_passes(&codex, 1);
    assert_eq!(
        decode_count(),
        2,
        "a replaced archive was not decoded again"
    );
}

/// Writing an archive in place keeps its file identity, so the size and the
/// modified time each have to force a decode on their own.
#[test]
fn a_child_rewritten_in_place_is_decoded_again() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let dir = partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive());
    let name = "rollout-archived-subagent.jsonl";
    let body = unresolved_child_body(base);
    let zst = zst_twin(&write_zst_only(&dir, name, &body));
    let set_modified = |time| {
        let file = std::fs::OpenOptions::new().write(true).open(&zst).unwrap();
        file.set_modified(time).unwrap();
    };
    let before = std::fs::metadata(&zst).unwrap();
    reset_decode_count();
    let _ = scan_passes(&codex, 2);
    assert_eq!(decode_count(), 1);

    let later = before.modified().unwrap() + std::time::Duration::from_secs(5);
    write_zst_only(&dir, name, &body);
    set_modified(later);
    assert_eq!(std::fs::metadata(&zst).unwrap().len(), before.len());
    let _ = scan_passes(&codex, 2);
    assert_eq!(decode_count(), 2, "a new modified time was not noticed");

    write_zst_only(&dir, name, &(body + "{\"type\":\"compacted\"}\n"));
    set_modified(later);
    assert_ne!(std::fs::metadata(&zst).unwrap().len(), before.len());
    let _ = scan_passes(&codex, 2);
    assert_eq!(decode_count(), 3, "a new size was not noticed");
}

/// A skipped child is decoded, and resolved, by the first scan that finds its parent.
#[test]
fn a_skipped_child_resolves_on_the_scan_that_finds_its_parent() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let child = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let (_, cache) = scan_passes(&codex, 2);
    assert_eq!(decode_count(), 1);
    assert!(cached_file(&cache, &child).codex_unresolved_fork_parent);

    write_codex_fork_session_fixture(
        &codex.sessions,
        "parent.jsonl",
        "parent-id",
        None,
        base,
        base,
        &[1_000],
    );
    let (_, cache) = scan_passes(&codex, 1);
    let entry = cached_file(&cache, &child);
    assert_eq!(decode_count(), 2);
    assert!(!entry.codex_unresolved_fork_parent);
    assert!(entry.codex_unresolved_decode.is_none());
}

/// A marker whose start ordinal no longer matches the inferred one is not reused.
#[test]
fn a_changed_start_ordinal_in_the_marker_forces_a_decode() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let plain = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let (_, cache) = scan_passes(&codex, 1);
    let original =
        serde_json::to_value(&cached_file(&cache, &plain).codex_unresolved_decode).unwrap();

    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    cache
        .files
        .get_mut(&key(&plain))
        .unwrap()
        .codex_unresolved_decode
        .as_mut()
        .unwrap()
        .start_ordinal = Some(99);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));

    let (_, cache) = scan_passes(&codex, 1);
    assert_eq!(
        decode_count(),
        2,
        "a marker with another start ordinal was reused"
    );
    let rebuilt =
        serde_json::to_value(&cached_file(&cache, &plain).codex_unresolved_decode).unwrap();
    assert_eq!(original, rebuilt);
}

/// A scan over a different range re-decodes the child, because the range keys
/// are part of the marker.
#[test]
fn a_changed_scan_range_decodes_an_unresolved_child_again() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let _ = scan_passes(&codex, 1);
    assert_eq!(decode_count(), 1);

    let (_, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(
        decode_count(),
        2,
        "a changed scan range was not decoded again"
    );
    let (_, _, _) = explicit_scan(7, &codex.dirs(), &codex.cache_root);
    assert_eq!(decode_count(), 2);
}

/// A cache written before the marker existed has no marker: the child is decoded
/// once, writes the marker, and is skipped after that.
#[test]
fn a_cache_entry_without_the_marker_is_decoded_once_more() {
    let codex = CodexHome::new();
    let base = recent_codex_fixture_time();
    let plain = write_zst_only(
        &partition_dir(&codex.sessions, base.with_timezone(&Local).date_naive()),
        "rollout-archived-subagent.jsonl",
        &unresolved_child_body(base),
    );
    reset_decode_count();
    let _ = scan_passes(&codex, 1);

    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    cache
        .files
        .get_mut(&key(&plain))
        .unwrap()
        .codex_unresolved_decode = None;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));

    let (_, cache) = scan_passes(&codex, 1);
    assert_eq!(decode_count(), 2);
    assert!(
        cached_file(&cache, &plain)
            .codex_unresolved_decode
            .is_some()
    );
    let _ = scan_passes(&codex, 1);
    assert_eq!(decode_count(), 2);
}

pub(super) fn archive_as_zst(codex: &CodexHome, plain: &Path) {
    let zst = ruzstd::encoding::compress_to_vec(
        std::fs::read(plain).unwrap().as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    archive_with_zst(plain, &zst, &codex.graveyard);
}

/// A second rollout that claims `parent-session`.
pub(super) fn write_parent_copy(codex: &CodexHome, fork_at: DateTime<Utc>) -> PathBuf {
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent-copy.jsonl",
        "parent-session",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[90, 140],
    )
}

fn total_from_an_empty_cache(codex: &CodexHome, name: &str) -> u64 {
    let root = codex.cache_root.join(name);
    std::fs::create_dir_all(&root).unwrap();
    explicit_scan(90, &codex.dirs(), &root).0.input_tokens
}

/// #1509: the archived fork is cached for the same period, so only its parent's
/// second owner can tell that its baseline no longer holds.
#[test]
fn a_second_parent_drops_an_archived_fork_cached_for_the_same_period() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (_parent, child) = write_fork_pair(&codex.sessions, fork_at);
    archive_as_zst(&codex, &child);
    let (first, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, 180);

    let copy = write_parent_copy(&codex, fork_at);
    let fresh = total_from_an_empty_cache(&codex, "fresh-two-owners");
    for pass in 0..3 {
        let (cached, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
        assert_eq!(cached.input_tokens, fresh, "pass {pass}");
    }

    // With one owner again, the first refresh counts both files again.
    std::fs::remove_file(copy).unwrap();
    let (restored, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(restored.input_tokens, 180);
    assert_eq!(restored.sessions_count, 2);
}

/// The saved usage is the only copy once both parents are gone, so two claims on
/// the parent must not erase it.
#[test]
fn an_archived_fork_is_counted_again_after_both_of_its_parents_are_gone() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    archive_as_zst(&codex, &child);
    explicit_scan(90, &codex.dirs(), &codex.cache_root);

    let copy = write_parent_copy(&codex, fork_at);
    let (during, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(during.input_tokens, 0);
    assert_eq!(during.sessions_count, 0);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 30);

    std::fs::remove_file(parent).unwrap();
    std::fs::remove_file(copy).unwrap();
    let (after, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(after.input_tokens, 30);
    assert_eq!(after.sessions_count, 1);
}

#[test]
fn a_second_grandparent_drops_an_archived_fork_of_a_fork() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    write_fork_pair(&codex.sessions, fork_at);
    let grandchild = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-grandchild.jsonl",
        "grandchild-session",
        Some("child-session"),
        fork_at + Duration::seconds(10),
        fork_at + Duration::seconds(11),
        &[180, 220],
    );
    archive_as_zst(&codex, &grandchild);
    let (first, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(first.input_tokens, 220);

    write_parent_copy(&codex, fork_at);
    let fresh = total_from_an_empty_cache(&codex, "fresh-two-owners");
    for pass in 0..3 {
        let (cached, _, _) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
        assert_eq!(cached.input_tokens, fresh, "pass {pass}");
    }
}

/// An archived parent already counts as absent, so its own parent's second
/// owner does not reach the fork.
#[test]
fn a_second_grandparent_keeps_an_archived_fork_of_an_archived_fork() {
    let codex = CodexHome::new();
    let fork_at = recent_codex_fixture_time();
    let (_parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let grandchild = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-grandchild.jsonl",
        "grandchild-session",
        Some("child-session"),
        fork_at + Duration::seconds(10),
        fork_at + Duration::seconds(11),
        &[180, 220],
    );
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    archive_as_zst(&codex, &child);
    archive_as_zst(&codex, &grandchild);
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(cached_input_total(cached_file(&cache, &grandchild)), 40);

    write_parent_copy(&codex, fork_at);
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(cached_input_total(cached_file(&cache, &grandchild)), 40);
    assert!(is_counted(&cache, &grandchild));
}

fn is_counted(cache: &CostUsageCache, path: &Path) -> bool {
    cache.counted_files().any(|(file, _)| *file == key(path))
}

/// An archived fork withheld because two logs claim its parent.
fn withheld_fork(codex: &CodexHome) -> (PathBuf, PathBuf, PathBuf) {
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    archive_as_zst(codex, &child);
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    let copy = write_parent_copy(codex, fork_at);
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(!is_counted(&cache, &child));
    (parent, copy, child)
}

/// Saves the cache the way an oversized one is saved: without its live logs.
fn save_reduced_cache(codex: &CodexHome) {
    let full = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    let mut reduced = reduced_codex_cache(&full).unwrap();
    JsonlScanner::save_cache(ProviderId::Codex, &mut reduced, Some(&codex.cache_root));
    let saved = JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root));
    assert_eq!(saved.files.len(), 1);
}

#[test]
fn a_withheld_fork_stays_out_while_its_parents_are_not_read_again() {
    let codex = CodexHome::new();
    let (parent, copy, child) = withheld_fork(&codex);
    save_reduced_cache(&codex);

    // Cancelled at once, then with too few bytes to read either parent.
    for (cancel, limit) in [(true, 0), (false, 1)] {
        let mut options = CostScanOptions::app_driven();
        options.codex_max_scan_bytes_per_refresh = limit;
        let (_, _, cache) = CostScanner::new(90)
            .with_cache_root(&codex.cache_root)
            .with_sessions_dirs(codex.dirs())
            .with_options(options)
            .scan_codex_detailed_with_cache(Some(&AtomicBool::new(cancel)));
        assert!(!is_counted(&cache, &child), "cancelled: {cancel}");
        assert!(cache.codex_scan_incomplete);
    }

    std::fs::remove_file(parent).unwrap();
    std::fs::remove_file(copy).unwrap();
    let (after, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(is_counted(&cache, &child));
    assert_eq!(after.input_tokens, 30);
}

#[test]
fn a_withheld_fork_returns_once_one_unread_parent_is_gone() {
    let codex = CodexHome::new();
    let (_parent, copy, child) = withheld_fork(&codex);
    save_reduced_cache(&codex);

    std::fs::remove_file(copy).unwrap();
    let (after, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(is_counted(&cache, &child));
    assert_eq!(after.input_tokens, 180);
}

/// A link to itself makes every metadata call on the path fail with an error
/// other than `NotFound`.
#[cfg(unix)]
#[test]
fn a_withheld_fork_stays_out_while_its_archive_state_is_unknown() {
    let codex = CodexHome::new();
    let (_parent, _copy, child) = withheld_fork(&codex);

    std::os::unix::fs::symlink(&child, &child).unwrap();
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 30);
    assert!(!is_counted(&cache, &child));
}

/// A log that is read first and is long enough to use up every `starved_scan`.
fn write_busy_log(codex: &CodexHome) -> PathBuf {
    let start = recent_codex_fixture_time();
    let totals = [10; 12];
    let busy = "rollout-0-busy.jsonl";
    write_codex_fork_session_fixture(
        &codex.sessions,
        busy,
        "busy-session",
        None,
        start,
        start,
        &totals,
    )
}

/// One background scan that reads a single line of the busy log and no other log.
fn starved_scan(codex: &CodexHome) -> CostUsageCache {
    let mut cache = saved_cache(codex);
    let busy = key(&write_busy_log(codex));
    cache.codex_pending_paths.retain(|path| *path != busy);
    cache.codex_pending_paths.insert(0, busy);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));

    let mut options = CostScanOptions::app_driven();
    options.codex_max_scan_bytes_per_refresh = 1;
    let names = |cache: &CostUsageCache| -> HashSet<_> {
        let paths = cache.files.keys().map(Path::new);
        paths
            .map(|path| path.file_name().unwrap().to_owned())
            .collect()
    };
    let known = names(&cache);
    let cache = CostScanner::new(90)
        .with_cache_root(&codex.cache_root)
        .with_sessions_dirs(codex.dirs())
        .with_options(options)
        .scan_codex_detailed_with_cache(None)
        .2;
    assert!(cache.codex_scan_incomplete);
    let read = names(&cache);
    assert!(
        read.difference(&known).count() <= 1,
        "only the busy log may be new"
    );
    cache
}

fn saved_cache(codex: &CodexHome) -> CostUsageCache {
    JsonlScanner::load_cache(ProviderId::Codex, Some(&codex.cache_root))
}

/// Reads every log, then saves a cache that has read `unread` no more but still
/// has the withholding evidence saved before that read.
fn read_all_but(codex: &CodexHome, unread: &[&Path]) {
    let before = saved_cache(codex);
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    let mut cache = saved_cache(codex);
    for path in unread {
        cache.files.remove(&key(path)).unwrap();
        cache.codex_pending_paths.push(key(path));
    }
    cache.codex_scan_incomplete = true;
    cache.codex_withheld_lineage = before.codex_withheld_lineage;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));
}

/// An archived grandchild withheld because two logs claim its grandparent.
/// Returns the plain child, both grandparents and the grandchild.
fn withheld_grandchild(codex: &CodexHome) -> (PathBuf, [PathBuf; 2], PathBuf) {
    let fork_at = recent_codex_fixture_time();
    let (parent, child) = write_fork_pair(&codex.sessions, fork_at);
    let grandchild = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-grandchild.jsonl",
        "grandchild-session",
        Some("child-session"),
        fork_at + Duration::seconds(10),
        fork_at + Duration::seconds(11),
        &[180, 220],
    );
    archive_as_zst(codex, &grandchild);
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    let copy = write_parent_copy(codex, fork_at);
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(!is_counted(&cache, &grandchild));
    (child, [parent, copy], grandchild)
}

#[test]
fn a_third_parent_that_goes_away_leaves_the_first_two_claims_standing() {
    let codex = CodexHome::new();
    let (_parent, copy, child) = withheld_fork(&codex);
    save_reduced_cache(&codex);
    let fork_at = recent_codex_fixture_time();
    let third = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent-third.jsonl",
        "parent-session",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[80, 130],
    );
    read_all_but(&codex, &[&copy]);
    assert!(!is_counted(&starved_scan(&codex), &child));

    std::fs::remove_file(third).unwrap();
    assert!(!is_counted(&starved_scan(&codex), &child));
}

#[test]
fn a_nearer_dispute_that_ends_leaves_the_earlier_one_standing() {
    let codex = CodexHome::new();
    let (_child, [parent, copy], grandchild) = withheld_grandchild(&codex);
    save_reduced_cache(&codex);
    let fork_at = recent_codex_fixture_time();
    let child_copy = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child-copy.jsonl",
        "child-session",
        Some("parent-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[150, 170],
    );
    read_all_but(&codex, &[&parent, &copy]);
    assert!(!is_counted(&starved_scan(&codex), &grandchild));

    std::fs::remove_file(child_copy).unwrap();
    assert!(!is_counted(&starved_scan(&codex), &grandchild));
}

#[test]
fn a_parent_log_replaced_by_another_session_ends_the_claim_above_it() {
    let codex = CodexHome::new();
    let (child, _, grandchild) = withheld_grandchild(&codex);
    let fork_at = recent_codex_fixture_time();
    std::fs::remove_file(&child).unwrap();
    let replaced = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "unrelated-session",
        None,
        fork_at,
        fork_at + Duration::seconds(1),
        &[10, 20, 30],
    );
    assert_eq!(replaced, child);

    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert_eq!(
        cached_file(&cache, &child).codex_session_id.as_deref(),
        Some("unrelated-session")
    );
    assert!(is_counted(&cache, &grandchild));
}

/// A background scan keeps the entry of a deleted log until the next explicit one.
#[test]
fn a_deleted_parent_that_is_still_cached_no_longer_claims_the_session() {
    let codex = CodexHome::new();
    let (_parent, copy, child) = withheld_fork(&codex);

    std::fs::remove_file(&copy).unwrap();
    let (_, _, cache) = background_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(cache.files.contains_key(&key(&copy)));
    assert!(is_counted(&cache, &child));
}

#[test]
fn a_fork_that_is_let_back_in_drops_the_report_saved_without_it() {
    let codex = CodexHome::new();
    let (_parent, copy, child) = withheld_fork(&codex);
    save_reduced_cache(&codex);
    let mut cache = saved_cache(&codex);
    cache.previous_report = Some(crate::core::CachedCostReport {
        total_cost_usd: 0.0,
        input_tokens: 0,
        cached_tokens: 0,
        output_tokens: 0,
        reasoning_tokens: None,
        sessions_count: 0,
        updated_at: None,
        partial: false,
    });
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));

    std::fs::remove_file(copy).unwrap();
    let cache = starved_scan(&codex);
    assert!(is_counted(&cache, &child));
    assert!(cache.codex_scan_incomplete);
    assert!(cache.previous_report.is_none());
}

/// Moves `file` out of its dated partition into the flat archive directory.
fn move_to_flat_archive(codex: &CodexHome, file: &Path) -> PathBuf {
    std::fs::create_dir_all(&codex.archived).unwrap();
    let target = codex.archived.join(file.file_name().unwrap());
    std::fs::rename(file, &target).unwrap();
    target
}

/// `withheld_fork` with rollout names Codex uses, which moves are matched by.
fn withheld_dated_fork(codex: &CodexHome) -> [PathBuf; 3] {
    let fork_at = recent_codex_fixture_time();
    let day = today();
    let write = |id, session, parent, start, totals: &[i64]| {
        write_codex_fork_session_fixture(
            &codex.sessions,
            &rollout_name(day, id),
            session,
            parent,
            fork_at,
            start,
            totals,
        )
    };
    let before = fork_at - Duration::minutes(5);
    let parent = write(1, "parent-session", None, before, &[100, 150]);
    let after = fork_at + Duration::seconds(1);
    let child = write(
        2,
        "child-session",
        Some("parent-session"),
        after,
        &[150, 180],
    );
    archive_as_zst(codex, &child);
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    let copy = write(3, "parent-session", None, before, &[90, 140]);
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(!is_counted(&cache, &child));
    [parent, copy, child]
}

#[test]
fn a_withheld_fork_stays_out_after_its_archive_moves() {
    let codex = CodexHome::new();
    let [_, _, child] = withheld_dated_fork(&codex);
    save_reduced_cache(&codex);
    // Recorded before identities were kept, so the move is matched by name.
    let mut cache = saved_cache(&codex);
    let entry = cache.files.get_mut(&key(&child)).unwrap();
    entry.codex_file_identity = None;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));

    let zst = move_to_flat_archive(&codex, &zst_twin(&child));
    let moved = zst.with_extension("");
    let cache = starved_scan(&codex);
    assert_eq!(cached_input_total(cached_file(&cache, &moved)), 30);
    assert!(!is_counted(&cache, &moved));
}

#[test]
fn a_withheld_fork_stays_out_after_an_unread_parent_moves() {
    let codex = CodexHome::new();
    let [_, copy, child] = withheld_dated_fork(&codex);
    save_reduced_cache(&codex);

    let moved = move_to_flat_archive(&codex, &copy);
    assert!(!is_counted(&starved_scan(&codex), &child));

    std::fs::rename(moved, copy).unwrap();
    assert!(!is_counted(&starved_scan(&codex), &child));
}

/// The evidence for a withheld fork must not cost the archived usage itself.
#[test]
fn withholding_evidence_over_the_size_limit_keeps_the_archived_usage() {
    let codex = CodexHome::new();
    let (_parent, _copy, child) = withheld_fork(&codex);
    let fork_at = recent_codex_fixture_time();
    for index in 0..40 {
        write_codex_fork_session_fixture(
            &codex.sessions,
            &format!("rollout-parent-{index}.jsonl"),
            "parent-session",
            None,
            fork_at,
            fork_at - Duration::minutes(5),
            &[90, 140],
        );
    }
    explicit_scan(90, &codex.dirs(), &codex.cache_root);
    let mut cache = saved_cache(&codex);
    let reduced = serde_json::to_value(reduced_codex_cache(&cache).unwrap()).unwrap();
    let evidence = reduced["codex_withheld_lineage"].to_string().len();
    let limit = reduced.to_string().len() - evidence / 2;

    JsonlScanner::save_cache_at(
        ProviderId::Codex,
        &mut cache,
        &JsonlScanner::cache_path(ProviderId::Codex, Some(&codex.cache_root)),
        limit,
    );
    let saved = saved_cache(&codex);
    assert_eq!(cached_input_total(cached_file(&saved, &child)), 30);
    assert!(!is_counted(&saved, &child));

    // Until the parents are read again nothing shows that the claim ended.
    assert!(!is_counted(&starved_scan(&codex), &child));
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(!is_counted(&cache, &child));
}

/// Development builds saved only which forks are withheld.
#[test]
fn a_withheld_fork_saved_without_evidence_waits_until_its_parents_are_read() {
    let codex = CodexHome::new();
    let (parent, copy, child) = withheld_fork(&codex);
    save_reduced_cache(&codex);
    let mut cache = saved_cache(&codex);
    assert!(!cache.codex_withheld_lineage.is_empty());
    cache.codex_withheld_lineage.clear();
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));
    assert!(!is_counted(&starved_scan(&codex), &child));

    // One of the two parents is read: that alone does not settle the claim.
    let mut cache = saved_cache(&codex);
    let mut options = CostScanOptions::app_driven();
    options.codex_candidate_limit = 1;
    cache.codex_pending_paths = vec![key(&parent)];
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));
    let (_, _, cache) = CostScanner::new(90)
        .with_cache_root(&codex.cache_root)
        .with_sessions_dirs(codex.dirs())
        .with_options(options)
        .scan_codex_detailed_with_cache(None);
    assert!(cache.files.contains_key(&key(&parent)));
    assert!(!cache.files.contains_key(&key(&copy)));
    assert!(!is_counted(&cache, &child));

    std::fs::remove_file(copy).unwrap();
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(is_counted(&cache, &child));
}

#[test]
fn a_claim_read_only_in_part_does_not_end_when_one_of_its_logs_goes_away() {
    let codex = CodexHome::new();
    let (_parent, copy, child) = withheld_fork(&codex);
    save_reduced_cache(&codex);
    let fork_at = recent_codex_fixture_time();
    let third = write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-parent-third.jsonl",
        "parent-session",
        None,
        fork_at,
        fork_at - Duration::minutes(5),
        &[80, 130],
    );
    read_all_but(&codex, &[&copy]);
    let mut cache = saved_cache(&codex);
    cache.codex_withheld_lineage.clear();
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&codex.cache_root));
    assert!(!is_counted(&starved_scan(&codex), &child));

    // The first parent and the unread copy still claim the session.
    std::fs::remove_file(third).unwrap();
    let cache = starved_scan(&codex);
    assert!(!cache.files.contains_key(&key(&copy)));
    assert!(!is_counted(&cache, &child));

    std::fs::remove_file(copy).unwrap();
    let (_, _, cache) = explicit_scan(90, &codex.dirs(), &codex.cache_root);
    assert!(is_counted(&cache, &child));
}

#[test]
fn withholding_evidence_over_the_size_limit_keeps_the_live_logs() {
    let codex = CodexHome::new();
    let (parent, _copy, child) = withheld_fork(&codex);
    let mut cache = saved_cache(&codex);
    let lineage = cache.codex_withheld_lineage.clone();
    let pending = cache.codex_pending_paths.clone();
    assert!(!pending.is_empty());
    let limit = serde_json::to_value(&cache).unwrap().to_string().len() - 20;

    JsonlScanner::save_cache_at(
        ProviderId::Codex,
        &mut cache,
        &JsonlScanner::cache_path(ProviderId::Codex, Some(&codex.cache_root)),
        limit,
    );
    assert_eq!(cache.codex_withheld_lineage, lineage);
    let saved = saved_cache(&codex);
    assert!(saved.codex_withheld_lineage.is_empty());
    assert!(saved.files.contains_key(&key(&parent)));
    assert_eq!(saved.codex_pending_paths, pending);
    assert!(!is_counted(&saved, &child));
}
