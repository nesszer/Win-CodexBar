//! Per-home Codex cost cache (upstream #4773). Switching homes keeps each home's
//! coverage apart, and the legacy unscoped artifact moves only to the home that recorded it.

use super::codex::home_scope::legacy_recorded_roots;
use super::*;
use crate::cost_scanner::{CostScanner, CostSummary};
use chrono::{Duration, Local, Utc};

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

#[test]
fn legacy_artifact_without_a_recorded_root_belongs_to_the_default_home_only() {
    let dir = Path::new("codex-home-scope-test").join("sessions");
    let default_key = CodexHomeScope::new(&dir, "").key().to_string();
    let default_home = CodexHomeScope::new(&dir, &default_key);
    let other_home = CodexHomeScope::new(&dir, "some-other-default");
    assert!(default_home.owns_legacy(&[]));
    assert!(!other_home.owns_legacy(&[]));
    assert!(other_home.owns_legacy(std::slice::from_ref(&default_key)));
}

#[test]
fn legacy_roots_come_from_pending_roots_or_the_sessions_dir_above_each_file() {
    let from_files = legacy_recorded_roots(
        &[],
        ["/work/home-b/sessions/2026/12/07/rollout.jsonl"].into_iter(),
    );
    assert_eq!(from_files.len(), 1);
    assert!(from_files[0].ends_with("home-b/sessions"));

    let pending = legacy_recorded_roots(
        &["/work/home-c/sessions".to_string()],
        ["/work/home-b/sessions/rollout.jsonl"].into_iter(),
    );
    assert_eq!(pending, vec!["/work/home-c/sessions".to_string()]);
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
