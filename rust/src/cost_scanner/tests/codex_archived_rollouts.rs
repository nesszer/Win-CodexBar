//! Archived `.jsonl.zst` Codex rollouts keep their cost history (upstream d7a613291).
//!
//! Codex compresses a finished rollout `X.jsonl` into `X.jsonl.zst` and removes the
//! plain file. The scanner never decodes the compressed twin. Rows parsed from the plain
//! file stay counted, a restored plain file replaces them, and a `.zst` that was never
//! seen as a plain file is not counted. The `.zst` bytes here are synthetic.

use super::*;
use crate::core::prune_out_of_window_for_budget;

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

fn explicit_scan(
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
fn background_scan(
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

struct CodexHome {
    _root: tempfile::TempDir,
    base: PathBuf,
    sessions: PathBuf,
    archived: PathBuf,
    graveyard: PathBuf,
    cache_root: PathBuf,
}

impl CodexHome {
    fn new() -> Self {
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

    fn dirs(&self) -> Vec<PathBuf> {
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

    archive_in_place(&child, &codex.graveyard);
    // The parent's plain file goes away with no twin, so the child's parent owner is missing.
    std::fs::rename(&parent, codex.graveyard.join(parent.file_name().unwrap())).unwrap();
    write_rollout(&partition_dir(&codex.sessions, today()), today(), 9, 5);
    let (_, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    assert!(cache.files.contains_key(&key(&child)));
    assert_eq!(cached_input_total(cached_file(&cache, &child)), child_days);
}

/// A parent and a fork child: the child inherits the parent's totals up to the fork.
fn write_fork_pair(sessions: &Path, fork_at: DateTime<Utc>) -> (PathBuf, PathBuf) {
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
fn a_fork_of_an_archived_parent_is_unresolved() {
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

    // The archived parent keeps its 150. Its counters are not a validated baseline,
    // so the rewritten child adds nothing (as on main when the parent file is gone).
    assert!(total > 150);
    assert_eq!(after.input_tokens, 150);
    assert!(cache.files.contains_key(&key(&parent)));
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
    write_codex_fork_session_fixture(
        &codex.sessions,
        "rollout-child.jsonl",
        "child-session",
        Some("inter-session"),
        fork_at,
        fork_at + Duration::seconds(1),
        &[180, 200],
    );
    let (after, _, cache) = background_scan(7, &codex.dirs(), &codex.cache_root);

    // The ancestors keep their 150 and 30. The new child's baseline comes from
    // archived rows, which are not validated, so it adds nothing.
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

    // With the stale baseline the child would add 100 more. Unresolved, it adds nothing.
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
