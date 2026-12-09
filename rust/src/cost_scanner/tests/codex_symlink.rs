//! Codex cost history through symlinked session directories (U85-014).
//!
//! Upstream #4988 keeps flat and legacy rollouts, archived dated partitions and
//! same-file aliases counted once when `sessions` or `archived_sessions` is a
//! link to another disk. Directory links are junctions on Windows, which need
//! no symlink privilege. A test whose link cannot be made is skipped, never
//! passed without its links.

use super::*;

/// One Codex token count at the recent fixture time, in a rollout file at `path`.
fn write_rollout(path: &Path, input: u64) {
    let event_time = recent_codex_fixture_time();
    let ts = event_time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let body = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{input},"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}

/// The three rollouts one Codex home holds: a dated partition file, a flat
/// file and a legacy nested file. Each carries 101 input and 10 output tokens.
fn populate_home(root: &Path) {
    let day = recent_codex_fixture_time().with_timezone(&Local).date_naive();
    write_rollout(&partition_dir(root, day).join("dated.jsonl"), 101);
    write_rollout(&root.join("flat.jsonl"), 101);
    write_rollout(&root.join("legacy").join("nested.jsonl"), 101);
}

/// The two Codex homes' roots: `<home>/sessions` and `<home>/archived_sessions`.
fn roots(home: &Path) -> (PathBuf, PathBuf) {
    (home.join("sessions"), home.join("archived_sessions"))
}

/// A fresh scan with no cache from an earlier pass.
fn explicit_scan(
    sessions: &Path,
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    CostScanner::new(7)
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .with_options(CostScanOptions::app_driven())
        .scan_codex_detailed_with_cache(None)
}

/// A later background refresh of the same cache, outside the debounce.
fn background_scan(
    sessions: &Path,
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
    CostScanner::new(7)
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .scan_codex_detailed_with_cache(None)
}

/// The totals two scans must agree on, with model rows sorted so map order
/// cannot change the comparison.
fn fingerprint(summary: &CostSummary) -> String {
    let mut models: Vec<String> = summary
        .by_model_tokens
        .iter()
        .map(|(model, tokens)| format!("{model}={tokens:?}"))
        .collect();
    models.sort();
    format!(
        "{}|{}|{}|{}|{}|{}",
        summary.input_tokens,
        summary.output_tokens,
        summary.cached_tokens,
        summary.sessions_count,
        summary.total_cost_usd.to_bits(),
        models.join(";")
    )
}

fn physical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Makes `link` an alias of the directory `target`. Windows uses a junction,
/// which needs no symlink privilege. Returns false when the link cannot be
/// made, and the caller skips the test.
fn make_dir_link(link: &Path, target: &Path) -> bool {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new(crate::updater::windows_powershell_path())
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "New-Item -ItemType Junction -Path $env:CODEXBAR_TEST_LINK -Target $env:CODEXBAR_TEST_TARGET | Out-Null",
            ])
            .env("CODEXBAR_TEST_LINK", link)
            .env("CODEXBAR_TEST_TARGET", target)
            .creation_flags(0x0800_0000)
            .output();
        matches!(output, Ok(output) if output.status.success())
    }
}

/// Moves `from` to `to` without deleting anything.
fn move_dir(from: &Path, to: &Path) {
    std::fs::rename(from, to).unwrap();
}

#[test]
fn physical_tree_counts_every_codex_rollout_once() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&sessions);
    populate_home(&archived);
    let cache_root = home.path().join("cache");

    let (summary, stats, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);
    assert_eq!(summary.output_tokens, 60);
    assert_eq!(stats.files_parsed, 6);
}

#[test]
fn cold_unchanged_and_forced_scans_agree() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&sessions);
    populate_home(&archived);
    let cache_root = home.path().join("cache");

    let (cold, _, _) = explicit_scan(&sessions, &cache_root);
    let (unchanged, unchanged_stats, _) = background_scan(&sessions, &cache_root);
    let forced_root = home.path().join("forced-cache");
    let (forced, _, _) = explicit_scan(&sessions, &forced_root);

    assert_eq!(fingerprint(&unchanged), fingerprint(&cold));
    assert_eq!(fingerprint(&forced), fingerprint(&cold));
    assert_eq!(cold.input_tokens, 606);
    assert_eq!(unchanged_stats.files_parsed, 0);
}

#[test]
fn upgrade_rediscovers_parked_flat_legacy_and_archived_history() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&sessions);
    populate_home(&archived);
    let cache_root = home.path().join("cache");
    let parked = home.path().join("parked");

    // Park the flat and legacy files of both roots, as an older scan saw them.
    let moves = [
        (sessions.join("flat.jsonl"), parked.join("s-flat.jsonl")),
        (archived.join("flat.jsonl"), parked.join("a-flat.jsonl")),
        (sessions.join("legacy"), parked.join("s-legacy")),
        (archived.join("legacy"), parked.join("a-legacy")),
    ];
    std::fs::create_dir_all(&parked).unwrap();
    for (from, to) in &moves {
        move_dir(from, to);
    }
    let (summary, _, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 202, "both dated partitions only");

    for (from, to) in &moves {
        move_dir(to, from);
    }
    let (summary, _, _) = background_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);
    assert_eq!(summary.output_tokens, 60);
}

#[test]
fn symlinked_roots_count_history_once_and_skip_nested_links() {
    let base = tempfile::tempdir().unwrap();
    let disk_a = base.path().join("disk-a").join("live-history");
    let disk_b = base.path().join("disk-b").join("archive-history");
    let outside = base.path().join("outside");
    populate_home(&disk_a);
    populate_home(&disk_b);
    write_rollout(&outside.join("sentinel.jsonl"), 999);

    let home = base.path().join("home");
    let (sessions, archived) = roots(&home);
    if !make_dir_link(&sessions, &disk_a)
        || !make_dir_link(&archived, &disk_b)
        || !make_dir_link(&disk_a.join("nested-link"), &outside)
        || !make_dir_link(&disk_b.join("nested-link"), &outside)
    {
        eprintln!("skipped: cannot create a directory link");
        return;
    }
    let cache_root = base.path().join("cache");

    let (summary, stats, cache) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);
    assert_eq!(summary.output_tokens, 60);
    assert_eq!(stats.files_parsed, 6);
    assert_eq!(cache.files.len(), 6);
    assert!(
        cache
            .files
            .keys()
            .all(|key| !key.contains("nested-link") && !key.contains("sentinel")),
        "nothing under the outside directory is read"
    );
}

#[test]
fn same_target_archive_counts_each_physical_file_once() {
    let base = tempfile::tempdir().unwrap();
    let live = base.path().join("disk-a").join("live-history");
    populate_home(&live);

    let home = base.path().join("home");
    let (sessions, archived) = roots(&home);
    if !make_dir_link(&sessions, &live) || !make_dir_link(&archived, &live) {
        eprintln!("skipped: cannot create a directory link");
        return;
    }
    let cache_root = base.path().join("cache");

    let (summary, _, cache) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    let physical_files: HashSet<PathBuf> = cache.files.keys().map(|key| physical(Path::new(key))).collect();
    assert_eq!(physical_files.len(), 3);
    assert_eq!(cache.files.len(), 3, "no alias entry is kept");
}

#[test]
fn stale_alias_entries_are_dropped_on_unforced_rescan() {
    let base = tempfile::tempdir().unwrap();
    let home = base.path().join("home");
    let (sessions, archived) = roots(&home);
    populate_home(&sessions);
    populate_home(&archived);
    let cache_root = base.path().join("cache");

    // Cache the separate copies first, as a scan before the archive became an alias.
    let (summary, _, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);

    // The archive becomes a link to the live sessions tree; the old copy is
    // moved aside, not deleted.
    let aside = base.path().join("archive-aside");
    move_dir(&archived, &aside);
    if !make_dir_link(&archived, &sessions) {
        eprintln!("skipped: cannot create a directory link");
        return;
    }

    let (summary, _, cache) = background_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    assert_eq!(cache.files.len(), 3);
}
