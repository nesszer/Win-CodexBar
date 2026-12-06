//! Per-home Codex cost cache (upstream #4773). The legacy `codex-v1.json` belongs whole to
//! its owner home; every other home gets its own hashed artifact that starts empty.

use super::codex::home_scope::{
    LEGACY_READS, OWNER_MARKER_ASIDE, OWNER_MARKER_FILE, comparable_path, forget_legacy_claim,
    home_key_in, owns_legacy_artifact,
};
use super::*;
use crate::codex_sessions::codex_sessions_dir_candidates;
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
    scope.artifact_path(Some(cache_root))
}

/// Loads the artifact a home reads (`None` reads the unscoped legacy file).
fn load_for_home(cache_root: Option<&Path>, scope: Option<&CodexHomeScope>) -> CostUsageCache {
    JsonlScanner::load_cache_at(ProviderId::Codex, &artifact_for(cache_root, scope))
}

/// Saves the artifact a home writes, with the production byte budget.
fn save_for_home(
    cache: &mut CostUsageCache,
    cache_root: Option<&Path>,
    scope: Option<&CodexHomeScope>,
) {
    JsonlScanner::save_cache_at(
        ProviderId::Codex,
        cache,
        &artifact_for(cache_root, scope),
        crate::core::CostUsageCacheBudget::MAX_LOAD_BYTES,
    );
}

/// Status metadata of the artifact a home reads.
fn status_for_home(
    cache_root: Option<&Path>,
    scope: Option<&CodexHomeScope>,
) -> CachedCostReadStatus {
    JsonlScanner::load_cache_status_at(ProviderId::Codex, &artifact_for(cache_root, scope))
}

fn artifact_for(cache_root: Option<&Path>, scope: Option<&CodexHomeScope>) -> PathBuf {
    match scope {
        Some(scope) => scope.artifact_path(cache_root),
        None => JsonlScanner::cache_path(ProviderId::Codex, cache_root),
    }
}

/// Sorted entry keys of the artifact a home reads (`None` reads the legacy file).
fn keys(cache_root: &Path, scope: Option<&CodexHomeScope>) -> Vec<String> {
    let cache = load_for_home(Some(cache_root), scope);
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
    let mut cache_value = load_for_home(Some(&cache), Some(&scope_a));
    save_for_home(&mut cache_value, Some(&cache), Some(&scope_a));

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
    status_for_home(Some(&cache), Some(&scope_a));
    let legacy = legacy_artifact(&cache);
    let before = fs::read(&legacy).unwrap();

    let scope_b = CodexHomeScope::new(&sessions_b);
    status_for_home(Some(&cache), Some(&scope_b));
    assert_eq!(scan(&cache, &sessions_b, true).input_tokens, 10);
    let mut cache_b = load_for_home(Some(&cache), Some(&scope_b));
    save_for_home(&mut cache_b, Some(&cache), Some(&scope_b));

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
fn canonical_roots_keep_the_default_home_as_owner_beside_a_custom_dir_sorting_first() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let custom = root.path().join("a-custom").join("sessions");
    let default_home = root
        .path()
        .join("users")
        .join("user")
        .join(".codex")
        .join("sessions");
    write_legacy_with_roots(
        &legacy,
        &[
            custom.to_string_lossy().to_string(),
            default_home.to_string_lossy().to_string(),
        ],
    );
    let scope_default = CodexHomeScope::new(&default_home);
    assert!(
        owns_legacy_artifact(&legacy, &scope_default),
        "the default home owns the file when its root is recorded"
    );
    assert_eq!(home_artifact(&cache, &scope_default), legacy);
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
    write_legacy_with_roots(&legacy, &[b_root, a_custom]);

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
fn empty_legacy_file_lets_the_first_home_to_ask_own_it() {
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
        "the first asker owns an empty legacy file"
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
fn marker_beats_an_unreadable_legacy_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[sessions_b.to_string_lossy().to_string()]);
    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);
    assert!(owns_legacy_artifact(&legacy, &scope_b));

    // Unreadable legacy and no process claim: only the marker can answer. Without it,
    // an empty legacy file would let home A claim the file.
    fs::write(&legacy, b"not json at all").unwrap();
    forget_legacy_claim(&legacy);
    assert!(
        owns_legacy_artifact(&legacy, &scope_b),
        "the marker keeps B as owner"
    );
    assert!(
        !owns_legacy_artifact(&legacy, &scope_a),
        "A cannot claim a file with a marker"
    );
}

#[test]
fn unreadable_marker_is_decided_again_from_the_legacy_file() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[sessions_b.to_string_lossy().to_string()]);
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::create_dir_all(cost_usage_dir(&cache)).unwrap();
    fs::write(&marker, b"{ broken").unwrap();

    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);
    assert!(
        !owns_legacy_artifact(&legacy, &scope_a),
        "the recorded root names B, not A"
    );
    assert!(
        owns_legacy_artifact(&legacy, &scope_b),
        "B is named, so it decides again and owns"
    );
    assert!(
        cost_usage_dir(&cache).join(OWNER_MARKER_ASIDE).exists(),
        "the corrupt marker was moved aside"
    );
}

#[test]
fn owner_flip_between_load_and_save_is_refused_by_the_loaded_stamp_guard() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    scan_unscoped(&cache, vec![sessions_a.clone()]);
    let legacy = legacy_artifact(&cache);
    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);

    // Home A loads the legacy file it owns.
    let mut loaded = load_for_home(Some(&cache), Some(&scope_a));
    let before = fs::read(&legacy).unwrap();

    // Another process records home B as owner before A saves.
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({ "owner": scope_b.key() })).unwrap(),
    )
    .unwrap();
    forget_legacy_claim(&legacy);
    loaded.last_scan_unix_ms += 1;
    save_for_home(&mut loaded, Some(&cache), Some(&scope_a));

    assert_eq!(
        fs::read(&legacy).unwrap(),
        before,
        "the legacy file is untouched"
    );
    assert!(
        hashed_artifacts(&cache).is_empty(),
        "the save to A's new target is refused by the loaded-stamp guard"
    );
}

#[test]
fn current_scope_is_the_first_sessions_dir_the_scanner_walks() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().to_path_buf();
    let codex_home = Some(home.join("alt-codex").to_string_lossy().to_string());
    // The scanner passes custom dirs and WSL roots too; they must not move the first entry.
    let custom = vec![
        home.join("custom")
            .join("sessions")
            .to_string_lossy()
            .to_string(),
    ];
    let wsl = vec![home.join("wsl").join("sessions")];
    let walked = codex_sessions_dir_candidates(Some(home.clone()), codex_home, &custom, &wsl);
    assert!(walked.len() > 1, "the extra roots are discovered");

    let scope = CodexHomeScope::for_walk(&walked).unwrap();
    assert_eq!(scope.key(), CodexHomeScope::new(&walked[0]).key());
}

#[test]
fn codex_home_scope_is_set_only_when_injected_roots_opt_in() {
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
fn wsl_or_custom_only_history_is_owned_by_the_home_that_walks_it() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let default_home = root.path().join("home").join(".codex").join("sessions");
    let wsl = root
        .path()
        .join("wsl.localhost")
        .join("Ubuntu")
        .join("home")
        .join("user")
        .join(".codex")
        .join("sessions");
    let custom = root.path().join("d-drive").join("x").join("sessions");
    write_session(&wsl, "w.jsonl", 7);
    write_session(&custom, "c.jsonl", 5);
    // Completed legacy file whose entries sit only under WSL-shaped and custom roots.
    scan_unscoped(&cache, vec![wsl.clone(), custom.clone()]);
    let legacy = legacy_artifact(&cache);
    // The default home walks the WSL and custom roots too, so it owns the file.
    let walks_all =
        CodexHomeScope::for_walk(&[default_home.clone(), wsl.clone(), custom.clone()]).unwrap();
    assert_eq!(
        home_artifact(&cache, &walks_all),
        legacy,
        "the home whose walked roots hold all the history owns the legacy file"
    );
}

#[test]
fn a_home_that_misses_one_recorded_root_does_not_claim() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let default_home = root.path().join("home").join(".codex").join("sessions");
    let wsl = root
        .path()
        .join("wsl.localhost")
        .join("Ubuntu")
        .join("home")
        .join("user")
        .join(".codex")
        .join("sessions");
    let custom = root.path().join("d-drive").join("x").join("sessions");
    write_session(&wsl, "w.jsonl", 7);
    write_session(&custom, "c.jsonl", 5);
    scan_unscoped(&cache, vec![wsl.clone(), custom.clone()]);
    let legacy = legacy_artifact(&cache);

    let partial = CodexHomeScope::for_walk(&[default_home.clone(), wsl.clone()]).unwrap();
    assert_eq!(
        home_artifact(&cache, &partial),
        cost_usage_dir(&cache).join(partial.cache_file_name()),
        "a home that does not walk the custom root keeps a hashed file"
    );
    assert!(
        !cost_usage_dir(&cache).join(OWNER_MARKER_FILE).exists(),
        "no marker is written"
    );

    let walks_all = CodexHomeScope::for_walk(&[default_home, wsl, custom]).unwrap();
    assert_eq!(
        home_artifact(&cache, &walks_all),
        legacy,
        "the home that walks every root still claims"
    );
}

#[test]
fn marker_written_by_another_home_is_never_taken_over() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    let sessions_c = root.path().join("home-c").join("sessions");
    write_legacy_with_roots(
        &legacy,
        &[
            sessions_a.to_string_lossy().to_string(),
            sessions_b.to_string_lossy().to_string(),
        ],
    );
    let scope_a = CodexHomeScope::new(&sessions_a);
    let scope_b = CodexHomeScope::new(&sessions_b);
    let scope_c = CodexHomeScope::new(&sessions_c);

    // C is not named, so this call caches the roots and claims nothing.
    assert!(!owns_legacy_artifact(&legacy, &scope_c));
    // Another process records A as owner after this process cached the roots.
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({ "owner": scope_a.key() })).unwrap(),
    )
    .unwrap();
    assert!(
        !owns_legacy_artifact(&legacy, &scope_b),
        "B does not take over A's marker"
    );
    assert!(owns_legacy_artifact(&legacy, &scope_a), "A stays the owner");
}

#[test]
fn unreadable_legacy_file_stays_undecided_until_it_reads() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    fs::create_dir_all(cost_usage_dir(&cache)).unwrap();
    fs::write(&legacy, b"half-written").unwrap();
    let scope_a = CodexHomeScope::new(&sessions_a);

    assert!(
        !owns_legacy_artifact(&legacy, &scope_a),
        "an unreadable file is not claimed"
    );
    assert!(
        !cost_usage_dir(&cache).join(OWNER_MARKER_FILE).exists(),
        "no marker is written"
    );
    assert_eq!(
        fs::read(&legacy).unwrap(),
        b"half-written",
        "the file is untouched"
    );

    write_legacy_with_roots(&legacy, &[sessions_a.to_string_lossy().to_string()]);
    assert!(
        owns_legacy_artifact(&legacy, &scope_a),
        "once readable, the named home claims it"
    );
}

#[test]
fn a_reader_does_not_resolve_its_walk_once_a_marker_exists() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    let wsl = root.path().join("wsl").join("sessions");
    write_legacy_with_roots(
        &legacy,
        &[
            sessions_b.to_string_lossy().to_string(),
            wsl.to_string_lossy().to_string(),
        ],
    );
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({ "owner": CodexHomeScope::new(&sessions_b).key() }))
            .unwrap(),
    )
    .unwrap();

    let calls = Arc::new(AtomicUsize::new(0));
    let counted = |calls: &Arc<AtomicUsize>| {
        let calls = calls.clone();
        move || {
            calls.fetch_add(1, Ordering::SeqCst);
            Vec::<PathBuf>::new()
        }
    };
    let reader_a = {
        let calls = calls.clone();
        let wsl = wsl.clone();
        CodexHomeScope::with_walk_provider(&sessions_a, move || {
            calls.fetch_add(1, Ordering::SeqCst);
            vec![wsl.clone()]
        })
    };
    let reader_b = CodexHomeScope::with_walk_provider(&sessions_b, counted(&calls));
    assert!(!owns_legacy_artifact(&legacy, &reader_a));
    assert!(owns_legacy_artifact(&legacy, &reader_b));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        0,
        "a marker answers without the walk"
    );

    // Control: with no marker, the walk is needed and resolved once.
    let other_cache = root.path().join("other").join("cost-usage");
    fs::create_dir_all(&other_cache).unwrap();
    let other_legacy = other_cache.join("codex-v1.json");
    write_legacy_with_roots(&other_legacy, &[wsl.to_string_lossy().to_string()]);
    assert!(
        owns_legacy_artifact(&other_legacy, &reader_a),
        "A walks WSL and claims"
    );
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "the walk is resolved once when it is needed"
    );
}

#[test]
fn an_unchanged_unreadable_legacy_file_is_parsed_once() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    fs::create_dir_all(cost_usage_dir(&cache)).unwrap();
    fs::write(&legacy, b"half-written").unwrap();
    let scope_a = CodexHomeScope::new(&sessions_a);

    LEGACY_READS.with(|reads| reads.set(0));
    for _ in 0..3 {
        assert!(!owns_legacy_artifact(&legacy, &scope_a));
    }
    assert_eq!(
        LEGACY_READS.with(|reads| reads.get()),
        1,
        "an unchanged file is parsed once"
    );

    write_legacy_with_roots(&legacy, &[sessions_a.to_string_lossy().to_string()]);
    assert!(owns_legacy_artifact(&legacy, &scope_a));
    assert_eq!(
        LEGACY_READS.with(|reads| reads.get()),
        2,
        "a changed file is read again"
    );
}

#[test]
fn a_marker_written_while_the_legacy_file_is_pending_is_honoured() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    fs::create_dir_all(cost_usage_dir(&cache)).unwrap();
    fs::write(&legacy, b"half-written").unwrap();
    let scope_a = CodexHomeScope::new(&sessions_a);

    // The unreadable file is cached as pending.
    assert!(!owns_legacy_artifact(&legacy, &scope_a));
    // Another process records A as owner while the file is unchanged.
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({ "owner": scope_a.key() })).unwrap(),
    )
    .unwrap();
    assert!(
        owns_legacy_artifact(&legacy, &scope_a),
        "the marker decides a pending file without deadlocking on the claims lock"
    );
}

#[test]
fn a_marker_that_cannot_be_read_is_not_replaced() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[sessions_b.to_string_lossy().to_string()]);
    // A directory where the marker should be: it exists, but its bytes cannot be read.
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::create_dir_all(&marker).unwrap();
    let scope_b = CodexHomeScope::new(&sessions_b);

    assert!(
        !owns_legacy_artifact(&legacy, &scope_b),
        "an unreadable marker leaves the file undecided"
    );
    assert!(marker.is_dir(), "the unreadable marker is left in place");
    assert!(
        !cost_usage_dir(&cache).join(OWNER_MARKER_ASIDE).exists(),
        "nothing is moved aside"
    );
}

#[test]
fn a_cached_root_claim_yields_to_a_marker_published_later() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let legacy = legacy_artifact(&cache);
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_legacy_with_roots(&legacy, &[sessions_a.to_string_lossy().to_string()]);
    let scope_b = CodexHomeScope::new(&sessions_b);
    assert!(
        !owns_legacy_artifact(&legacy, &scope_b),
        "B is not named, so it is rejected"
    );

    // Another process records B as owner after this process cached the roots.
    let marker = cost_usage_dir(&cache).join(OWNER_MARKER_FILE);
    fs::write(
        &marker,
        serde_json::to_vec(&serde_json::json!({ "owner": scope_b.key() })).unwrap(),
    )
    .unwrap();
    assert!(
        owns_legacy_artifact(&legacy, &scope_b),
        "the marker published later decides"
    );
}

#[test]
fn a_relative_home_keys_the_same_before_and_after_its_directory_exists() {
    let root = tempfile::tempdir().unwrap();
    let relative = Path::new("newhome").join("sessions");
    let before = home_key_in(&relative, root.path());
    fs::create_dir_all(root.path().join(&relative)).unwrap();
    let after = home_key_in(&relative, root.path());
    assert_eq!(before, after);
    assert_eq!(
        before,
        home_key_in(&root.path().join(&relative), root.path()),
        "relative and absolute agree"
    );
}

#[test]
fn ambient_scopes_share_one_walk_snapshot_and_injected_scopes_do_not() {
    let root = tempfile::tempdir().unwrap();
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    let ambient_a = CodexHomeScope::ambient(&sessions_a);
    let ambient_b = CodexHomeScope::ambient(&sessions_b);
    assert!(
        ambient_a.shares_walk_with(&ambient_b),
        "ambient scans and readers use one snapshot"
    );
    assert!(
        !ambient_a.shares_walk_with(&CodexHomeScope::new(&sessions_a)),
        "injected roots do not"
    );
    assert_eq!(ambient_a.key(), CodexHomeScope::new(&sessions_a).key());
}

#[test]
fn completed_legacy_cache_belongs_to_the_home_its_entries_come_from() {
    let root = tempfile::tempdir().unwrap();
    let cache = root.path().join("cache");
    let sessions_a = root.path().join("home-a").join("sessions");
    let sessions_b = root.path().join("home-b").join("sessions");
    write_session(&sessions_a, "a.jsonl", 100);
    write_session(&sessions_b, "b.jsonl", 10);
    // A completed scan records no pending roots; the entries alone name home A.
    scan_unscoped(&cache, vec![sessions_a.clone()]);
    let legacy = legacy_artifact(&cache);
    let before = fs::read(&legacy).unwrap();

    // Home B asks first and must not take the legacy file.
    let scope_b = CodexHomeScope::new(&sessions_b);
    assert_eq!(scan(&cache, &sessions_b, true).input_tokens, 10);
    assert_eq!(
        fs::read(&legacy).unwrap(),
        before,
        "legacy file stays byte-identical"
    );
    assert_eq!(hashed_artifacts(&cache), vec![scope_b.cache_file_name()]);
    let b_keys = keys(&cache, Some(&scope_b));
    assert_eq!(b_keys.len(), 1);
    assert!(b_keys[0].ends_with("b.jsonl"));

    // Home A owns the legacy file afterwards.
    let scope_a = CodexHomeScope::new(&sessions_a);
    assert_eq!(
        home_artifact(&cache, &scope_a),
        legacy,
        "A owns the legacy file"
    );
    assert_eq!(scan(&cache, &sessions_a, true).input_tokens, 100);
    let a_keys = keys(&cache, None);
    assert_eq!(a_keys.len(), 1);
    assert!(a_keys[0].ends_with("a.jsonl"));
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
