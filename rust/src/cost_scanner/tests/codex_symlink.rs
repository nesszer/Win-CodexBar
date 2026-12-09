//! Codex cost history through symlinked session directories (U85-014).
//!
//! Upstream #4988 keeps flat and legacy rollouts, archived dated partitions and
//! same-file aliases counted once when `sessions` or `archived_sessions` is a
//! link to another disk. Directory links are junctions on Windows, which need
//! no symlink privilege. A test whose link cannot be made fails; it is never
//! passed without its links. One exception: a Windows file-link test skips
//! with a message when it cannot make a file symlink and `CI` is not set (file
//! symlinks need Developer Mode or admin there). Under `CI` it fails.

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
    let day = recent_codex_fixture_time()
        .with_timezone(&Local)
        .date_naive();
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
    explicit_scan_dirs(&[sessions.to_path_buf()], cache_root)
}

/// A fresh explicit scan of several sessions roots.
fn explicit_scan_dirs(
    sessions: &[PathBuf],
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    CostScanner::new(7)
        .with_cache_root(cache_root)
        .with_sessions_dirs(sessions.to_vec())
        .with_options(CostScanOptions::app_driven())
        .scan_codex_detailed_with_cache(None)
}

/// A later background refresh of the same cache, outside the debounce.
fn background_scan(
    sessions: &Path,
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    background_scan_dirs(&[sessions.to_path_buf()], cache_root)
}

/// A background refresh of several sessions roots.
fn background_scan_dirs(
    sessions: &[PathBuf],
    cache_root: &Path,
) -> (CostSummary, CostScanStats, CostUsageCache) {
    let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    cache.last_scan_unix_ms = 1;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
    CostScanner::new(7)
        .with_cache_root(cache_root)
        .with_sessions_dirs(sessions.to_vec())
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
/// made; tests use `require_dir_link`, which fails instead of passing without it.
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

/// Like `make_dir_link`, but a link that cannot be made fails the test: a
/// test that needs the link must not pass without it.
fn require_dir_link(link: &Path, target: &Path) {
    assert!(
        make_dir_link(link, target),
        "cannot create a directory link at {}",
        link.display()
    );
}

/// Makes `link` a file symlink to `target`. Returns false when the link cannot
/// be made: Windows needs Developer Mode or admin for file symlinks, unlike the
/// junctions above.
fn make_file_link(link: &Path, target: &Path) -> bool {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(target, link).is_ok()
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

    assert_eq!(
        unchanged_stats.files_parsed, 0,
        "unchanged rollouts are not reread"
    );
    assert_eq!(fingerprint(&unchanged), fingerprint(&cold));
    assert_eq!(fingerprint(&forced), fingerprint(&cold));
    assert_eq!(cold.input_tokens, 606);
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
    require_dir_link(&sessions, &disk_a);
    require_dir_link(&archived, &disk_b);
    require_dir_link(&disk_a.join("nested-link"), &outside);
    require_dir_link(&disk_b.join("nested-link"), &outside);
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
    require_dir_link(&sessions, &live);
    require_dir_link(&archived, &live);
    let cache_root = base.path().join("cache");

    let (summary, _, cache) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    let physical_files: HashSet<PathBuf> = cache
        .files
        .keys()
        .map(|key| physical(Path::new(key)))
        .collect();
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
    require_dir_link(&archived, &sessions);

    let (summary, _, cache) = background_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    assert_eq!(cache.files.len(), 3);
}

/// The archive's flat rollout and the sessions root's direct children are each
/// listed once per pass, so a background pass rereads neither.
#[test]
fn flat_rollouts_are_not_reread_on_background_scans() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&sessions);
    populate_home(&archived);
    let cache_root = home.path().join("cache");

    let (summary, _, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);

    for _ in 0..2 {
        let (summary, stats, cache) = background_scan(&sessions, &cache_root);
        assert_eq!(stats.files_parsed, 0, "a settled history is not reread");
        assert_eq!(summary.input_tokens, 606);
        assert_eq!(cache.files.len(), 6);
        let archived_flat = archived.join("flat.jsonl").to_string_lossy().to_string();
        assert!(cache.files.contains_key(&archived_flat));
    }
}

/// A nested legacy rollout and an archived dated rollout that are gone leave
/// the cache on a later pass. Parked, not deleted, so the cache must not
/// keep counting them.
#[test]
fn missing_nested_and_archived_rollouts_leave_the_cache() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&sessions);
    populate_home(&archived);
    let cache_root = home.path().join("cache");
    let (summary, _, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);

    let parked = home.path().join("parked");
    std::fs::create_dir_all(&parked).unwrap();
    let day = recent_codex_fixture_time()
        .with_timezone(&Local)
        .date_naive();
    let nested = sessions.join("legacy").join("nested.jsonl");
    let archived_dated = partition_dir(&archived, day).join("dated.jsonl");
    move_dir(&nested, &parked.join("nested.jsonl"));
    move_dir(&archived_dated, &parked.join("archived-dated.jsonl"));

    // Only an app-driven (explicit) scan removes missing files from the cache.
    let (summary, _, cache) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 404);
    assert_eq!(summary.output_tokens, 40);
    assert!(!cache.files.contains_key(nested.to_string_lossy().as_ref()));
    assert!(
        !cache
            .files
            .contains_key(archived_dated.to_string_lossy().as_ref())
    );
    assert_eq!(cache.files.len(), 4);
}

/// An archive that is a link into another Codex home's sessions tree: its
/// dated partition is the same physical file as the other home's partition.
#[test]
fn archive_alias_into_another_home_counts_each_physical_file_once() {
    let base = tempfile::tempdir().unwrap();
    let home_a = base.path().join("home-a");
    let home_b = base.path().join("home-b");
    let (a_sessions, _) = roots(&home_a);
    populate_home(&a_sessions);
    let b_sessions = home_b.join("sessions");
    std::fs::create_dir_all(&b_sessions).unwrap();
    require_dir_link(&home_b.join("archived_sessions"), &a_sessions);
    let cache_root = base.path().join("cache");

    let (summary, _, cache) = CostScanner::new(7)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![a_sessions.clone(), b_sessions])
        .with_options(CostScanOptions::app_driven())
        .scan_codex_detailed_with_cache(None);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    assert_eq!(cache.files.len(), 3, "no alias entry is kept");
}

/// Two sessions roots that hold the same files. The second is then replaced by
/// a link to the first. Its cached entries are aliases of the live files, so a
/// background pass drops them and counts each physical file once.
#[test]
fn copied_root_later_linked_to_the_first_drops_its_alias_entries() {
    let base = tempfile::tempdir().unwrap();
    let live = base.path().join("home-a").join("sessions");
    let copy = base.path().join("home-b").join("sessions");
    populate_home(&live);
    populate_home(&copy);
    let cache_root = base.path().join("cache");
    let dirs = vec![live.clone(), copy.clone()];

    let (summary, _, cache) = explicit_scan_dirs(&dirs, &cache_root);
    assert_eq!(summary.input_tokens, 606);
    assert_eq!(cache.files.len(), 6);

    // The copy is moved aside, not deleted, and the link takes its place.
    let aside = base.path().join("copy-aside");
    move_dir(&copy, &aside);
    require_dir_link(&copy, &live);

    let (summary, _, cache) = background_scan_dirs(&dirs, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    assert_eq!(cache.files.len(), 3, "no alias entry is kept");
    assert!(
        !cache
            .files
            .keys()
            .any(|key| Path::new(key).starts_with(&copy)),
        "no entry under the aliased root remains"
    );
}

/// An archive link whose target went offline (here, moved aside, so the link
/// dangles) is a source failure, not a missing archive. Its cached history is
/// kept and the scan stays incomplete rather than pruning it.
#[test]
fn dangling_archive_link_keeps_its_cached_history() {
    let base = tempfile::tempdir().unwrap();
    let disk = base.path().join("disk-b").join("archive-history");
    populate_home(&disk);
    let home = base.path().join("home");
    let (sessions, archived) = roots(&home);
    populate_home(&sessions);
    require_dir_link(&archived, &disk);
    let cache_root = base.path().join("cache");

    let (summary, _, cache) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);
    assert_eq!(cache.files.len(), 6);

    let offline = base.path().join("offline");
    move_dir(&disk, &offline);
    assert!(!archived.exists(), "the link now dangles");

    let (_, _, cache) = explicit_scan(&sessions, &cache_root);
    assert!(
        cache.codex_scan_incomplete,
        "an unreachable archive is an incomplete source"
    );
    assert_eq!(
        cache
            .files
            .keys()
            .filter(|key| Path::new(key).starts_with(&archived))
            .count(),
        3,
        "the archive's cached rollouts are kept"
    );
    assert_eq!(cache.files.len(), 6);
}

/// Archiving a dated rollout moves it from its sessions partition into the
/// archive's partition for the same day. The cached usage follows the file, so
/// a background pass neither rereads it nor keeps the departed entry.
#[test]
fn dated_rollout_archived_into_archive_partition_follows_the_file() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    let day = recent_codex_fixture_time()
        .with_timezone(&Local)
        .date_naive();
    let name = format!("rollout-{}T10-00-00-abc.jsonl", day.format("%Y-%m-%d"));
    let from = partition_dir(&sessions, day).join(&name);
    let to = partition_dir(&archived, day).join(&name);
    write_rollout(&from, 101);
    let cache_root = home.path().join("cache");

    let (summary, _, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 101);

    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    move_dir(&from, &to);
    let (summary, stats, cache) = background_scan(&sessions, &cache_root);
    assert_eq!(stats.files_parsed, 0, "the moved rollout keeps its usage");
    assert_eq!(summary.input_tokens, 101);
    assert!(cache.files.contains_key(to.to_string_lossy().as_ref()));
    assert!(!cache.files.contains_key(from.to_string_lossy().as_ref()));
    assert_eq!(cache.files.len(), 1);
}

/// Unarchiving moves a dated rollout from its archive partition back into the
/// sessions partition for its day. The cached usage follows the file, so a
/// background pass neither rereads it nor keeps the departed entry.
#[test]
fn dated_rollout_unarchived_from_archive_partition_follows_the_file() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    let day = recent_codex_fixture_time()
        .with_timezone(&Local)
        .date_naive();
    let name = format!("rollout-{}T10-00-00-abc.jsonl", day.format("%Y-%m-%d"));
    let from = partition_dir(&archived, day).join(&name);
    let to = partition_dir(&sessions, day).join(&name);
    write_rollout(&from, 101);
    // An empty sessions root must exist first, as it does for a real home.
    std::fs::create_dir_all(&sessions).unwrap();
    let cache_root = home.path().join("cache");

    let (summary, _, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 101);

    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    move_dir(&from, &to);
    let (summary, stats, cache) = background_scan(&sessions, &cache_root);
    assert_eq!(stats.files_parsed, 0, "the moved rollout keeps its usage");
    assert_eq!(summary.input_tokens, 101);
    assert!(cache.files.contains_key(to.to_string_lossy().as_ref()));
    assert!(!cache.files.contains_key(from.to_string_lossy().as_ref()));
    assert_eq!(cache.files.len(), 1);
}

/// A dated partition directory under the sessions root that is a junction into
/// the archive's partition for the same day. Each rollout in it is one physical
/// file reached through two paths, so it counts once.
#[test]
fn junctioned_partition_dir_counts_its_file_once() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&archived);
    let day = recent_codex_fixture_time()
        .with_timezone(&Local)
        .date_naive();
    require_dir_link(
        &partition_dir(&sessions, day),
        &partition_dir(&archived, day),
    );
    let cache_root = home.path().join("cache");

    let (summary, stats, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    assert_eq!(stats.files_parsed, 3);
}

/// A rollout in the sessions partition that is itself a file link to the same
/// rollout in the archive's partition is one physical file, so it counts once.
/// Fails when the link cannot be made, except on Windows without `CI`, where it
/// skips with a message.
#[test]
fn rollout_file_link_into_archive_partition_counts_once() {
    let home = tempfile::tempdir().unwrap();
    let (sessions, archived) = roots(home.path());
    populate_home(&archived);
    let day = recent_codex_fixture_time()
        .with_timezone(&Local)
        .date_naive();
    let target = partition_dir(&archived, day).join("dated.jsonl");
    let link = partition_dir(&sessions, day).join("alias.jsonl");
    std::fs::create_dir_all(link.parent().unwrap()).unwrap();
    let linked = make_file_link(&link, &target);
    if cfg!(unix) || std::env::var_os("CI").is_some() {
        assert!(linked, "cannot create a file symlink at {}", link.display());
    } else if !linked {
        eprintln!(
            "SKIPPED rollout_file_link_into_archive_partition_counts_once: cannot create a file symlink at {} (needs Developer Mode or admin)",
            link.display()
        );
        return;
    }
    let cache_root = home.path().join("cache");

    let (summary, stats, _) = explicit_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 303);
    assert_eq!(summary.output_tokens, 30);
    assert_eq!(stats.files_parsed, 3);
}

/// Both roots are junctions into other disks: a cache built with the history
/// parked must find that history again on a background pass, and match a cold
/// scan of the same tree.
#[test]
fn junctioned_home_rediscovers_parked_flat_legacy_and_archived_files() {
    let base = tempfile::tempdir().unwrap();
    let disk_a = base.path().join("disk-a").join("live-history");
    let disk_b = base.path().join("disk-b").join("archive-history");
    populate_home(&disk_a);
    populate_home(&disk_b);
    let home = base.path().join("home");
    let (sessions, archived) = roots(&home);
    require_dir_link(&sessions, &disk_a);
    require_dir_link(&archived, &disk_b);
    let cache_root = base.path().join("cache");
    let parked = base.path().join("parked");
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

    let oracle_root = base.path().join("oracle-cache");
    let (oracle, _, _) = explicit_scan(&sessions, &oracle_root);
    let (summary, _, _) = background_scan(&sessions, &cache_root);
    assert_eq!(summary.input_tokens, 606);
    assert_eq!(fingerprint(&summary), fingerprint(&oracle));
}
