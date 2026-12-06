//! Per-home Codex cost cache (upstream #4773). Switching homes keeps each home's
//! coverage apart, and the legacy unscoped artifact moves only to the home that recorded it.

use super::codex::home_scope::{LegacyOwners, comparable_path, read_sidecar};
use super::*;
use crate::cost_scanner::{CostScanner, CostSummary};
use chrono::{Duration, Local, Utc};
use std::path::PathBuf;

/// One recent Codex token_count row in today's partition (synthetic).
fn write_session(sessions: &Path, name: &str, input_tokens: u64) {
    let at = Local::now() - Duration::minutes(5);
    let day = at.date_naive();
    let day_dir = sessions
        .join(day.format("%Y").to_string())
        .join(day.format("%m").to_string())
        .join(day.format("%d").to_string());
    std::fs::create_dir_all(&day_dir).unwrap();
    let ts = at.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%S%.3fZ");
    let body = format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{input_tokens},"cached_input_tokens":0,"output_tokens":5}}}}}}}}
"#
    );
    std::fs::write(day_dir.join(name), body).unwrap();
}

/// Scan one sessions root; `scoped` selects the per-home artifact.
fn scan(cache_root: &Path, sessions: &Path, scoped: bool) -> CostSummary {
    let mut scanner = CostScanner::new(7)
        .with_options(CostScanOptions::app_driven())
        .with_cache_root(cache_root)
        .with_sessions_dirs(vec![sessions.to_path_buf()]);
    if scoped {
        scanner = scanner.with_codex_home_scope();
    }
    scanner.scan_codex_detailed(None).0
}

fn cached_files(cache_root: &Path, scope: &CodexHomeScope) -> Vec<String> {
    let cache = JsonlScanner::load_cache_for_home(ProviderId::Codex, Some(cache_root), Some(scope));
    let mut keys: Vec<String> = cache.files.keys().cloned().collect();
    keys.sort();
    keys
}

#[test]
fn switching_codex_homes_keeps_each_home_coverage_and_entries_apart() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);

    let first_a = scan(&cache, &sessions_a, true);
    assert_eq!(first_a.input_tokens, 100);
    assert!(first_a.history_coverage_established);

    let first_b = scan(&cache, &sessions_b, true);
    assert_eq!(
        first_b.input_tokens, 10,
        "home B must not see home A's entries"
    );

    let again_a = scan(&cache, &sessions_a, true);
    assert_eq!(again_a.input_tokens, 100);
    assert!(again_a.history_coverage_established);

    let scope_a = CodexHomeScope::new(&sessions_a, "");
    let scope_b = CodexHomeScope::new(&sessions_b, "");
    let keys_a = cached_files(&cache, &scope_a);
    let keys_b = cached_files(&cache, &scope_b);
    assert_eq!(keys_a.len(), 1, "home A keeps only its own file");
    assert!(keys_a[0].ends_with("a.jsonl"));
    assert_eq!(keys_b.len(), 1, "home B keeps only its own file");
    assert!(keys_b[0].ends_with("b.jsonl"));
}

#[test]
fn legacy_cache_recorded_for_another_home_is_invisible_here_and_moves_there() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);

    // An unscoped scan writes the pre-scoping artifact, which records home B only.
    let legacy = scan(&cache, &sessions_b, false);
    assert_eq!(legacy.input_tokens, 10);
    assert!(JsonlScanner::cache_path(ProviderId::Codex, Some(&cache)).exists());

    let a = scan(&cache, &sessions_a, true);
    assert_eq!(
        a.input_tokens, 100,
        "home A must not adopt home B's legacy entries"
    );

    let b = scan(&cache, &sessions_b, true);
    assert_eq!(b.input_tokens, 10, "home B adopts its legacy artifact");
    assert!(b.history_coverage_established);
    assert!(
        JsonlScanner::cache_path(ProviderId::Codex, Some(&cache)).exists(),
        "the legacy artifact is copied, never removed"
    );
}

#[test]
fn legacy_cache_recorded_for_the_scanned_home_is_adopted_in_place() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);

    let legacy = scan(&cache, &sessions_a, false);
    assert_eq!(legacy.input_tokens, 100);

    let adopted = scan(&cache, &sessions_a, true);
    assert_eq!(adopted.input_tokens, 100);
    assert!(adopted.history_coverage_established);
    let scope_a = CodexHomeScope::new(&sessions_a, "");
    assert_eq!(cached_files(&cache, &scope_a).len(), 1);
}

/// Unscoped scan over one or more sessions roots; writes the legacy artifact.
fn scan_unscoped(cache_root: &Path, sessions_dirs: Vec<PathBuf>) -> CostSummary {
    CostScanner::new(7)
        .with_options(CostScanOptions::app_driven())
        .with_cache_root(cache_root)
        .with_sessions_dirs(sessions_dirs)
        .scan_codex_detailed(None)
        .0
}

fn legacy_artifact(cache_root: &Path) -> PathBuf {
    JsonlScanner::cache_path(ProviderId::Codex, Some(cache_root))
}

fn cost_usage_dir(cache_root: &Path) -> PathBuf {
    cache_root.join("cost-usage")
}

fn home_artifact(cache_root: &Path, scope: &CodexHomeScope) -> PathBuf {
    JsonlScanner::cache_path_for_home(ProviderId::Codex, Some(cache_root), Some(scope))
}

/// Copy of one existing legacy entry planted under a key whose file is not on disk.
fn plant_sentinel(cache_root: &Path, sentinel_key: &str) {
    let path = legacy_artifact(cache_root);
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let files = value["files"].as_object_mut().unwrap();
    let template = files.values().next().unwrap().clone();
    files.insert(sentinel_key.to_string(), template);
    fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
}

/// Temp siblings of a per-home artifact (the legacy scan's own temp files are not ours).
fn leftover_temp_files(cache_root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(cost_usage_dir(cache_root)) else {
        return Vec::new();
    };
    entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with(".codex-h"))
        .collect()
}

#[test]
fn adopted_legacy_entries_survive_the_load_even_without_a_file_on_disk() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    scan_unscoped(&cache, vec![sessions_a.clone()]);

    let sentinel = sessions_a
        .join("2026")
        .join("01")
        .join("01")
        .join("sentinel.jsonl")
        .to_string_lossy()
        .to_string();
    plant_sentinel(&cache, &sentinel);

    let scope_a = CodexHomeScope::new(&sessions_a, "");
    assert!(
        cached_files(&cache, &scope_a).contains(&sentinel),
        "adoption must copy the legacy entry, sentinel included"
    );
}

#[test]
fn mixed_legacy_artifact_gives_each_home_only_its_own_keys() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);

    let both = scan_unscoped(&cache, vec![sessions_a.clone(), sessions_b.clone()]);
    assert_eq!(both.input_tokens, 110);

    let scope_a = CodexHomeScope::new(&sessions_a, "");
    let scope_b = CodexHomeScope::new(&sessions_b, "");
    let keys_a = cached_files(&cache, &scope_a);
    let keys_b = cached_files(&cache, &scope_b);
    assert_eq!(keys_a.len(), 1, "home A keeps only its own entry");
    assert!(keys_a[0].ends_with("a.jsonl"));
    assert_eq!(keys_b.len(), 1, "home B keeps only its own entry");
    assert!(keys_b[0].ends_with("b.jsonl"));

    assert_eq!(scan(&cache, &sessions_a, true).input_tokens, 100);
    assert_eq!(scan(&cache, &sessions_b, true).input_tokens, 10);
}

#[test]
fn a_to_b_to_a_keeps_home_a_key_set_and_totals() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);
    let scope_a = CodexHomeScope::new(&sessions_a, "");

    let first = scan(&cache, &sessions_a, true);
    let keys_before = cached_files(&cache, &scope_a);
    scan(&cache, &sessions_b, true);
    let again = scan(&cache, &sessions_a, true);

    assert_eq!(again.input_tokens, first.input_tokens);
    assert_eq!(again.input_tokens, 100);
    assert_eq!(cached_files(&cache, &scope_a), keys_before);
}

#[test]
fn failed_adoption_leaves_no_target_and_the_next_load_adopts() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    scan_unscoped(&cache, vec![sessions_a.clone()]);

    let legacy = legacy_artifact(&cache);
    let valid = fs::read(&legacy).unwrap();
    fs::write(&legacy, &valid[..valid.len() / 2]).unwrap();

    let scope_a = CodexHomeScope::new(&sessions_a, "");
    let loaded = JsonlScanner::load_cache_for_home(ProviderId::Codex, Some(&cache), Some(&scope_a));
    assert!(
        loaded.files.is_empty(),
        "an unreadable legacy starts the home empty"
    );
    assert!(!home_artifact(&cache, &scope_a).exists());
    assert!(
        leftover_temp_files(&cache).is_empty(),
        "no temp file may remain"
    );

    fs::write(&legacy, &valid).unwrap();
    assert_eq!(cached_files(&cache, &scope_a).len(), 1);
    assert!(home_artifact(&cache, &scope_a).exists());
}

#[test]
fn a_home_that_owns_no_legacy_entries_records_that_once() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_b, "b.jsonl", 10);
    scan_unscoped(&cache, vec![sessions_b.clone()]);

    let scope_a = CodexHomeScope::new(&sessions_a, "");
    assert!(cached_files(&cache, &scope_a).is_empty());
    assert!(!home_artifact(&cache, &scope_a).exists());
    let sidecar = read_sidecar(&cost_usage_dir(&cache).join(scope_a.sidecar_file_name()))
        .expect("the not-owner decision is recorded");
    assert!(sidecar.legacy_not_owner.is_some());

    assert!(cached_files(&cache, &scope_a).is_empty());
    assert!(!home_artifact(&cache, &scope_a).exists());
}

#[test]
fn rootless_legacy_entries_belong_to_the_default_home_only() {
    let dir = Path::new("codex-home-scope-test").join("sessions");
    let default_key = CodexHomeScope::new(&dir, "").key().to_string();
    let default_home = CodexHomeScope::new(&dir, &default_key);
    let other_home = CodexHomeScope::new(&dir, "some-other-default");
    assert!(default_home.owns_entry(None));
    assert!(!other_home.owns_entry(None));
    assert!(other_home.owns_entry(Some(other_home.key())));
    assert!(!default_home.owns_entry(Some("/elsewhere/sessions")));
}

#[test]
fn legacy_entries_resolve_to_the_sessions_root_above_them() {
    let mut owners = LegacyOwners::default();
    let root = owners
        .owner_of("/work/home-b/sessions/2026/12/07/rollout.jsonl")
        .expect("entry under a sessions root");
    assert!(root.ends_with("home-b/sessions"));
    assert_eq!(
        owners.owner_of("/work/home-b/sessions/rollout.jsonl"),
        Some(root.clone())
    );
    assert_eq!(owners.owner_of("/work/rollout.jsonl"), None);

    let scope_a = CodexHomeScope::new(Path::new("/work/home-a/sessions"), "");
    let other = owners.owner_of("/work/home-ab/sessions/x.jsonl");
    assert!(
        !scope_a.owns_entry(other.as_deref()),
        "a sibling prefix is not a match"
    );
}

#[test]
fn comparable_paths_fold_case_and_separators_only_on_windows() {
    assert_eq!(
        comparable_path(r"C:\Users\X\.codex\sessions\", true),
        comparable_path("c:/users/x/.codex/sessions", true)
    );
    assert_eq!(comparable_path(r"\\?\C:\Users\X", true), "c:/users/x");
    assert_ne!(
        comparable_path("/Work/Home", false),
        comparable_path("/work/home", false)
    );
}

#[test]
fn verbatim_unc_paths_keep_server_and_share_as_the_root() {
    assert_eq!(
        comparable_path(r"\\?\UNC\Server\Share\Home\sessions", true),
        "//server/share/home/sessions"
    );
    assert_eq!(
        comparable_path(r"\\?\UNC\server\share\home\sessions\", false),
        "//server/share/home/sessions"
    );
    assert_eq!(
        comparable_path(r"\\?\UNC\server\share\home", true),
        comparable_path(r"\\server\share\home", true),
        "a verbatim UNC path compares like its plain form"
    );
    assert_eq!(
        comparable_path(r"\\?\C:\Users\X\.codex\sessions", true),
        "c:/users/x/.codex/sessions"
    );
}

#[test]
fn archived_rollouts_belong_to_the_home_that_holds_their_archive() {
    let scope_a = CodexHomeScope::new(Path::new("/work/home-a/sessions"), "");
    let scope_b = CodexHomeScope::new(Path::new("/work/home-b/sessions"), "");
    let entries = [
        "/work/home-a/sessions/2026/12/07/a.jsonl",
        "/work/home-a/archived_sessions/a-archived.jsonl",
        "/work/home-b/sessions/2026/12/07/b.jsonl",
        "/work/home-b/archived_sessions/b-archived.jsonl",
    ];
    let mut owners = LegacyOwners::default();
    let (mut to_a, mut to_b) = (Vec::new(), Vec::new());
    for entry in entries {
        let root = owners.owner_of(entry);
        if scope_a.owns_entry(root.as_deref()) {
            to_a.push(entry);
        }
        if scope_b.owns_entry(root.as_deref()) {
            to_b.push(entry);
        }
    }
    assert_eq!(to_a, entries[..2]);
    assert_eq!(to_b, entries[2..]);
}

#[test]
fn adoption_publish_keeps_a_target_that_appears_before_publish() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("codex-h0000000000000000-v1.json");
    let competing = b"competing save".to_vec();
    let cache = CostUsageCache::default();
    crate::core::jsonl_scanner::persistence::write_cache_atomically(&target, &cache, || {
        fs::write(&target, &competing).unwrap();
    })
    .unwrap();
    assert_eq!(
        fs::read(&target).unwrap(),
        competing,
        "the existing target is kept"
    );
    let temps: Vec<String> = fs::read_dir(root.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    assert!(temps.is_empty(), "the temp file is discarded");
}

#[test]
fn adoption_publish_creates_a_missing_target() {
    let root = tempfile::tempdir().unwrap();
    let target = root.path().join("codex-h0000000000000000-v1.json");
    let cache = CostUsageCache::default();
    crate::core::jsonl_scanner::persistence::write_cache_atomically(&target, &cache, || {})
        .unwrap();
    assert!(target.exists());
    assert_eq!(
        fs::read_dir(root.path()).unwrap().count(),
        1,
        "no temp file remains"
    );
}

#[test]
fn legacy_artifact_survives_load_and_status_reads() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    scan_unscoped(&cache, vec![sessions_a.clone()]);
    let before = fs::read(legacy_artifact(&cache)).unwrap();
    let scope_a = CodexHomeScope::new(&sessions_a, "");
    JsonlScanner::load_cache_status_for_home(ProviderId::Codex, Some(&cache), Some(&scope_a));
    assert_eq!(cached_files(&cache, &scope_a).len(), 1);
    assert_eq!(fs::read(legacy_artifact(&cache)).unwrap(), before);
    assert!(home_artifact(&cache, &scope_a).exists());
}

#[test]
fn only_codex_paths_depend_on_the_home_scope() {
    let root = Path::new("cache-root");
    let scope = CodexHomeScope::new(Path::new("/x/sessions"), "");
    assert_eq!(
        JsonlScanner::cache_path(ProviderId::Claude, Some(root)),
        root.join("cost-usage").join("claude-v1.json")
    );
    assert_eq!(
        JsonlScanner::cache_path_for_home(ProviderId::Claude, Some(root), Some(&scope)),
        JsonlScanner::cache_path(ProviderId::Claude, Some(root))
    );
    assert_eq!(
        JsonlScanner::cache_path_for_home(ProviderId::Codex, Some(root), None),
        root.join("cost-usage").join("codex-v1.json")
    );
    assert_ne!(
        JsonlScanner::cache_path_for_home(ProviderId::Codex, Some(root), Some(&scope)),
        JsonlScanner::cache_path(ProviderId::Codex, Some(root))
    );
}
