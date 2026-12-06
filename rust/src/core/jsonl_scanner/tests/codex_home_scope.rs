//! Per-home Codex cost cache (upstream #4773). The legacy `codex-v1.json` belongs whole to
//! its owner home; every other home gets its own hashed artifact that starts empty.

use super::codex::home_scope::{
    OWNER_MARKER_FILE, comparable_path, comparable_root, owner_from_legacy_roots, resolve_owner,
};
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

/// Scan one sessions root through the production scope path when `scoped`.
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

/// Sorted entry keys of the artifact a home reads (`None` reads the legacy file).
fn keys(cache_root: &Path, scope: Option<&CodexHomeScope>) -> Vec<String> {
    let cache = JsonlScanner::load_cache_for_home(ProviderId::Codex, Some(cache_root), scope);
    let mut keys: Vec<String> = cache.files.keys().cloned().collect();
    keys.sort();
    keys
}

/// Per-home artifacts (`codex-h…`) present in the cache folder.
fn hashed_artifacts(cache_root: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(cost_usage_dir(cache_root)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .map(|entry| entry.unwrap().file_name().to_string_lossy().to_string())
        .filter(|name| name.starts_with("codex-h") && name.ends_with("-v1.json"))
        .collect();
    names.sort();
    names
}

/// Plants a copy of one existing legacy entry under a key whose file is not on disk.
fn plant_sentinel(legacy: &Path, sentinel_key: &str) {
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(legacy).unwrap()).unwrap();
    let files = value["files"].as_object_mut().unwrap();
    let template = files.values().next().unwrap().clone();
    files.insert(sentinel_key.to_string(), template);
    fs::write(legacy, serde_json::to_vec(&value).unwrap()).unwrap();
}

/// Writes a legacy-shaped file that records `roots` as its pending scan roots.
fn write_legacy_with_roots(legacy: &Path, roots: &[String]) {
    fs::create_dir_all(legacy.parent().unwrap()).unwrap();
    let value = serde_json::json!({
        "last_scan_unix_ms": 0,
        "files": {},
        "days": {},
        "codex_pending_scan_root_paths": roots,
    });
    fs::write(legacy, serde_json::to_vec(&value).unwrap()).unwrap();
}

fn has_suffix(keys: &[String], suffix: &str) -> bool {
    keys.iter().any(|key| key.ends_with(suffix))
}

#[test]
fn single_home_upgrade_keeps_every_legacy_entry_in_place() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let wsl = root
        .path()
        .join("wsl.localhost")
        .join("Ubuntu")
        .join("home")
        .join("user")
        .join(".codex")
        .join("sessions");
    let custom = root.path().join("custom").join("my-sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&wsl, "w.jsonl", 7);
    write_session(&custom, "c.jsonl", 5);
    scan_unscoped(
        &cache,
        vec![sessions_a.clone(), wsl.clone(), custom.clone()],
    );

    let legacy = legacy_artifact(&cache);
    let sentinel = sessions_a
        .join("2026")
        .join("01")
        .join("01")
        .join("sentinel.jsonl")
        .to_string_lossy()
        .to_string();
    plant_sentinel(&legacy, &sentinel);
    let scope_a = CodexHomeScope::new(&sessions_a);

    // Load: the owner reads the legacy file as it is.
    let loaded = keys(&cache, Some(&scope_a));
    assert!(loaded.contains(&sentinel), "sentinel survives the load");
    assert!(has_suffix(&loaded, "w.jsonl"), "WSL-style entry survives");
    assert!(has_suffix(&loaded, "c.jsonl"), "custom-dir entry survives");

    // Full scan through the production scope path, then an explicit save.
    scan(&cache, &sessions_a, true);
    let mut cache_value =
        JsonlScanner::load_cache_for_home(ProviderId::Codex, Some(&cache), Some(&scope_a));
    JsonlScanner::save_cache_for_home(
        ProviderId::Codex,
        &mut cache_value,
        Some(&cache),
        Some(&scope_a),
    );

    let after = keys(&cache, None);
    assert!(after.contains(&sentinel), "sentinel survives scan and save");
    assert!(
        has_suffix(&after, "w.jsonl"),
        "WSL-style entry survives scan and save"
    );
    assert!(
        has_suffix(&after, "c.jsonl"),
        "custom-dir entry survives scan and save"
    );
    assert!(
        hashed_artifacts(&cache).is_empty(),
        "the owner creates no hashed artifact"
    );
}

#[test]
fn non_owning_home_leaves_legacy_byte_identical_and_writes_only_its_hashed_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);
    scan_unscoped(&cache, vec![sessions_a.clone()]);

    // Home A is the first home to ask, so it owns the legacy artifact.
    let scope_a = CodexHomeScope::new(&sessions_a);
    JsonlScanner::load_cache_status_for_home(ProviderId::Codex, Some(&cache), Some(&scope_a));
    let legacy = legacy_artifact(&cache);
    let before = fs::read(&legacy).unwrap();

    let scope_b = CodexHomeScope::new(&sessions_b);
    JsonlScanner::load_cache_status_for_home(ProviderId::Codex, Some(&cache), Some(&scope_b));
    assert_eq!(scan(&cache, &sessions_b, true).input_tokens, 10);
    let mut cache_b =
        JsonlScanner::load_cache_for_home(ProviderId::Codex, Some(&cache), Some(&scope_b));
    JsonlScanner::save_cache_for_home(
        ProviderId::Codex,
        &mut cache_b,
        Some(&cache),
        Some(&scope_b),
    );

    assert_eq!(
        fs::read(&legacy).unwrap(),
        before,
        "legacy file is byte-identical"
    );
    assert_eq!(hashed_artifacts(&cache), vec![scope_b.cache_file_name()]);
    assert_eq!(
        home_artifact(&cache, &scope_b),
        cost_usage_dir(&cache).join(scope_b.cache_file_name())
    );
    let b_keys = keys(&cache, Some(&scope_b));
    assert_eq!(b_keys.len(), 1);
    assert!(b_keys[0].ends_with("b.jsonl"));
}

#[test]
fn owner_then_other_then_owner_keeps_each_home_to_its_own_keys() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);
    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);

    assert_eq!(scan(&cache, &sessions_a, true).input_tokens, 100);
    assert_eq!(scan(&cache, &sessions_b, true).input_tokens, 10);
    assert_eq!(scan(&cache, &sessions_a, true).input_tokens, 100);

    let a_keys = keys(&cache, None);
    assert_eq!(a_keys.len(), 1, "the owner keeps only its own entry");
    assert!(a_keys[0].ends_with("a.jsonl"));
    let b_keys = keys(&cache, Some(&scope_b));
    assert_eq!(b_keys.len(), 1, "the other home holds only its own entry");
    assert!(b_keys[0].ends_with("b.jsonl"));
    assert_eq!(hashed_artifacts(&cache), vec![scope_b.cache_file_name()]);
    assert_eq!(
        keys(&cache, Some(&scope_a)),
        a_keys,
        "owner reads its legacy file"
    );
}

#[test]
fn owner_follows_the_sessions_root_recorded_first_in_sorted_order() {
    let root = tempfile::tempdir().unwrap();
    let a_custom = root
        .path()
        .join("a")
        .join("custom")
        .to_string_lossy()
        .to_string();
    let b_sessions = root
        .path()
        .join("b")
        .join("sessions")
        .to_string_lossy()
        .to_string();
    let owner = owner_from_legacy_roots(&[b_sessions.clone(), a_custom.clone()]).unwrap();
    assert_eq!(
        owner,
        comparable_root(&b_sessions),
        "b's sessions root owns, not a's custom dir"
    );

    let only_custom = owner_from_legacy_roots(std::slice::from_ref(&a_custom)).unwrap();
    assert_eq!(
        only_custom,
        comparable_root(&a_custom),
        "no sessions root falls back to the first root"
    );
    assert_eq!(owner_from_legacy_roots(&[]), None);
}

#[test]
fn no_recorded_roots_makes_the_home_in_effect_the_owner() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[]);
    let scope_b = CodexHomeScope::new(&sessions_b);

    assert_eq!(
        home_artifact(&cache, &scope_b),
        legacy,
        "the first asker owns the legacy file"
    );
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    let recorded: serde_json::Value = serde_json::from_slice(&fs::read(&marker).unwrap()).unwrap();
    assert_eq!(recorded["owner"], scope_b.key());

    let scope_a = CodexHomeScope::new(&sessions_a);
    assert_eq!(
        home_artifact(&cache, &scope_a)
            .file_name()
            .unwrap()
            .to_string_lossy(),
        scope_a.cache_file_name()
    );
}

#[test]
fn recorded_roots_decide_the_owner_through_the_legacy_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    let b_root = sessions_b.to_string_lossy().to_string();
    let a_custom = root
        .path()
        .join("home-a")
        .join("custom")
        .to_string_lossy()
        .to_string();
    write_legacy_with_roots(&legacy, &[b_root.clone(), a_custom]);

    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);
    assert_eq!(
        home_artifact(&cache, &scope_b),
        legacy,
        "home B owns the recorded sessions root"
    );
    assert_eq!(
        home_artifact(&cache, &scope_a),
        cost_usage_dir(&cache).join(scope_a.cache_file_name())
    );
}

#[test]
fn owner_marker_is_reused_so_the_legacy_file_is_not_decoded_again() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[sessions_b.to_string_lossy().to_string()]);
    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);
    let owner = resolve_owner(&legacy, &scope_a);
    assert_eq!(owner, comparable_root(&sessions_b.to_string_lossy()));

    // The first decision is recorded. An unreadable legacy file must not change it.
    fs::write(&legacy, b"not json at all").unwrap();
    assert_eq!(resolve_owner(&legacy, &scope_a), owner);
    assert_eq!(home_artifact(&cache, &scope_b), legacy);
}

#[test]
fn unreadable_marker_is_decided_again_from_the_legacy_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[sessions_b.to_string_lossy().to_string()]);
    let scope_a = CodexHomeScope::new(&sessions_a);
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::write(&marker, b"{ broken").unwrap();
    assert_eq!(
        resolve_owner(&legacy, &scope_a),
        comparable_root(&sessions_b.to_string_lossy())
    );
}

#[test]
fn production_scope_is_set_only_for_scoped_or_ambient_homes() {
    let root = tempfile::tempdir().unwrap();
    let sessions_a = root.path().join("home-a").join("sessions");
    let injected = CostScanner::new(7).with_sessions_dirs(vec![sessions_a.clone()]);
    assert!(
        injected
            .codex_home_scope(std::slice::from_ref(&sessions_a))
            .is_none(),
        "injected roots stay on the unscoped artifact"
    );
    let scoped = injected.with_codex_home_scope();
    assert_eq!(
        scoped.codex_home_scope(std::slice::from_ref(&sessions_a)),
        Some(CodexHomeScope::new(&sessions_a))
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
