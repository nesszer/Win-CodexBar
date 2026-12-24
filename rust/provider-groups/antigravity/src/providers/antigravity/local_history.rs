use super::local_sqlite::SessionIdentity;
use super::{local_sessions_reader as local_sessions, local_sqlite};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use chrono::{DateTime, Utc};

use crate::settings::Settings;
use crate::spend_contract::{CustomPricing, LocalHistoryCoverage, LocalTokenHistorySummary};

/// One opt-in entry from settings. Empty, NUL-containing, and relative entries
/// are ignored; `~` and `~/` expand against the refresh environment's home.
fn expand_additional_home(home: &Path, raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains('\0') {
        return None;
    }
    if trimmed == "~" {
        return Some(home.to_path_buf());
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        return Some(home.join(rest));
    }
    let path = PathBuf::from(trimmed);
    path.is_absolute().then_some(path)
}

/// Two homes are the same when they resolve to one directory. Windows paths
/// compare case-insensitively.
fn home_identity_key(path: &Path) -> String {
    let resolved = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let key = resolved.to_string_lossy().into_owned();
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key
    }
}

/// Gemini homes whose conversation roots are scanned: the primary home
/// (`GEMINI_CLI_HOME`, else `~/.gemini`) first, then each opt-in home in
/// settings order, with duplicates removed. Missing homes stay in the list;
/// the reader treats their roots as absent.
pub(super) fn gemini_home_directories(
    home: &Path,
    gemini_cli_home: Option<&str>,
    additional: &[String],
) -> Vec<PathBuf> {
    let primary =
        local_sessions::clean_env_path(gemini_cli_home).unwrap_or_else(|| home.join(".gemini"));
    let mut seen = HashSet::new();
    std::iter::once(primary)
        .chain(
            additional
                .iter()
                .filter_map(|raw| expand_additional_home(home, raw)),
        )
        .filter(|path| seen.insert(home_identity_key(path)))
        .collect()
}

/// Multi-home reads key a copied conversation by filename, so the same
/// conversation in two homes counts once. A single home keeps path identity,
/// so same-named databases in different roots stay separate sessions.
fn session_identity_for_homes(home_count: usize) -> SessionIdentity {
    if home_count > 1 {
        SessionIdentity::FileStem
    } else {
        SessionIdentity::Path
    }
}

/// An opt-in Orca selection: either the `agy-sessions` directory itself (whose
/// session folders discovery expands with the shared budget) or one session
/// folder inside it. `None` means the home is an ordinary Gemini home.
fn orca_roots_for_home(home: &Path) -> Option<Vec<PathBuf>> {
    let resolved = fs::canonicalize(home).ok();
    for candidate in std::iter::once(home.to_path_buf()).chain(resolved) {
        let name = candidate.file_name().and_then(|value| value.to_str());
        if name == Some("agy-sessions") {
            return Some(vec![candidate]);
        }
        let parent_name = candidate
            .parent()
            .and_then(Path::file_name)
            .and_then(|value| value.to_str());
        if parent_name == Some("agy-sessions") {
            let hidden = name.is_some_and(|name| name.starts_with('.'));
            let selected_is_symlink =
                fs::symlink_metadata(home).is_ok_and(|metadata| metadata.file_type().is_symlink());
            if hidden || selected_is_symlink {
                return Some(Vec::new());
            }
            return Some(vec![candidate.join("conversations")]);
        }
    }
    None
}

fn roots_for_homes(homes: &[PathBuf]) -> Vec<PathBuf> {
    homes
        .iter()
        .enumerate()
        .flat_map(|(index, gemini_base)| {
            if index > 0
                && let Some(roots) = orca_roots_for_home(gemini_base)
            {
                return roots;
            }
            local_sqlite::database_roots(gemini_base).to_vec()
        })
        .collect()
}

fn configured_database_roots(home: &Path, additional: &[String]) -> Vec<PathBuf> {
    let gemini_cli_home = std::env::var("GEMINI_CLI_HOME").ok();
    configured_database_roots_from_values(home, gemini_cli_home.as_deref(), additional)
}

pub(super) fn configured_database_roots_from_values(
    home: &Path,
    gemini_cli_home: Option<&str>,
    additional: &[String],
) -> Vec<PathBuf> {
    roots_for_homes(&gemini_home_directories(home, gemini_cli_home, additional))
}

fn summarize_local_usage_from(
    roots: &[PathBuf],
    identity: SessionIdentity,
    now: DateTime<Utc>,
    days: u32,
    custom: &CustomPricing,
    jsonl_fallback: impl FnOnce() -> LocalTokenHistorySummary,
) -> LocalTokenHistorySummary {
    match local_sqlite::summarize_with_identity(roots, now, days, identity, custom) {
        local_sqlite::SQLiteScan::Summary(summary) => summary,
        local_sqlite::SQLiteScan::NoDatabases | local_sqlite::SQLiteScan::Unsupported => {
            jsonl_fallback()
        }
    }
}

/// Last complete summary per scan scope (roots plus window). A later partial
/// or withheld read of the same scope must not replace previously complete
/// history; only a newer complete read does.
#[derive(Default)]
struct CompleteHistoryRetention {
    complete: Mutex<HashMap<String, LocalTokenHistorySummary>>,
}

impl CompleteHistoryRetention {
    fn resolve(&self, scope: &str, fresh: LocalTokenHistorySummary) -> LocalTokenHistorySummary {
        let mut complete = self
            .complete
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match fresh.coverage {
            LocalHistoryCoverage::Complete => {
                complete.insert(scope.to_string(), fresh.clone());
                fresh
            }
            LocalHistoryCoverage::Partial => complete.get(scope).cloned().unwrap_or(fresh),
            LocalHistoryCoverage::Unavailable => fresh,
        }
    }
}

static COMPLETE_HISTORY: LazyLock<CompleteHistoryRetention> = LazyLock::new(Default::default);

fn retention_scope(roots: &[PathBuf], tokscale_sessions: &Path, days: u32) -> String {
    let roots = roots
        .iter()
        .map(|root| root.to_string_lossy())
        .collect::<Vec<_>>()
        .join("|");
    format!("{days}|{roots}|{}", tokscale_sessions.to_string_lossy())
}

pub fn summarize_local_usage(days: u32) -> LocalTokenHistorySummary {
    let now = Utc::now();
    let Some(home) = dirs::home_dir() else {
        return LocalTokenHistorySummary::default();
    };
    // Opt-in homes come from settings; the retention scope below includes the
    // resolved roots, so changing the home set starts a fresh history scope.
    let additional = Settings::load().antigravity_additional_profile_homes;
    let gemini_cli_home = std::env::var("GEMINI_CLI_HOME").ok();
    let homes = gemini_home_directories(&home, gemini_cli_home.as_deref(), &additional);
    let roots = roots_for_homes(&homes);
    let tokscale_sessions = local_sessions::configured_tokscale_sessions(&home);
    // One overlay read per priced scan. Edits apply on the next complete read; a partial
    // read can still return the last complete total, priced under the overlay active then.
    let custom = CustomPricing::load();
    let fresh = summarize_local_usage_from(
        &roots,
        session_identity_for_homes(homes.len()),
        now,
        days,
        &custom,
        || local_sessions::summarize_jsonl_at(&tokscale_sessions, now, days, &custom),
    );
    COMPLETE_HISTORY.resolve(&retention_scope(&roots, &tokscale_sessions, days), fresh)
}

/// Pricing refresh for a routine read, which never waits on the network
/// (upstream 0.64 app and `serve`). When the scanned history records a model
/// with no known public price, returns one bounded models.dev refresh for the
/// caller to spawn; the next read picks up the new prices. Empty or fully
/// priced history returns None and never starts a download.
pub fn background_pricing_refresh(
    history: &LocalTokenHistorySummary,
) -> Option<impl Future<Output = bool> + Send + use<>> {
    super::cost::unpriced_model_pricing_refresh(&history.cost_estimate)
}

/// CLI `cost`: with `refresh`, a scan with unpriced models waits for one
/// bounded models.dev refresh and rescans (upstream `--refresh`). Without it
/// the CLI starts no download, because the process exits before a background
/// refresh could finish.
pub async fn summarize_local_usage_with_pricing_refresh(
    days: u32,
    refresh: bool,
) -> LocalTokenHistorySummary {
    let first = summarize_local_usage(days);
    if !refresh {
        return first;
    }
    let pricing_refresh = super::cost::unpriced_model_pricing_refresh(&first.cost_estimate);
    rescan_after_pricing_refresh(first, pricing_refresh, || summarize_local_usage(days)).await
}

async fn rescan_after_pricing_refresh(
    first: LocalTokenHistorySummary,
    pricing_refresh: Option<impl Future<Output = bool>>,
    rescan: impl FnOnce() -> LocalTokenHistorySummary,
) -> LocalTokenHistorySummary {
    let Some(pricing_refresh) = pricing_refresh else {
        return first;
    };
    // Offline or still unknown: keep the unpriced usage as scanned.
    if !pricing_refresh.await {
        return first;
    }
    let rescanned = rescan();
    // A pricing download must not replace a scan with vanished history, or a
    // complete scan with one that became partial in the meantime.
    if rescanned.coverage == LocalHistoryCoverage::Unavailable
        || (first.coverage == LocalHistoryCoverage::Complete
            && rescanned.coverage != LocalHistoryCoverage::Complete)
    {
        return first;
    }
    rescanned
}

/// Count local Antigravity conversation artifacts for the quota provider's
/// offline fallback. Mirrors upstream #3119 without opening SQLite files.
pub fn offline_conversation_count() -> usize {
    let Some(home) = dirs::home_dir() else {
        return 0;
    };
    // The quota offline fallback counts the primary home only: opt-in homes
    // change local history, not account or quota lookups.
    let roots = configured_database_roots(&home, &[]);
    let tokscale_sessions = local_sessions::configured_tokscale_sessions(&home);
    offline_conversation_count_with_roots(&roots, &tokscale_sessions)
}

#[cfg(test)]
fn offline_conversation_count_in(home: &Path) -> usize {
    let roots = local_sqlite::database_roots(&home.join(".gemini"));
    let tokscale_sessions = local_sessions::tokscale_sessions_from_values(home, None);
    offline_conversation_count_with_roots(&roots, &tokscale_sessions)
}

/// T3 Code's ACP root is read by the history scan only. Upstream
/// `AntigravityOfflineStore.countConversations` counts the CLI and app roots,
/// so an ACP-only home must not look like offline history.
fn is_acp_conversation_root(root: &Path) -> bool {
    root.ends_with(Path::new("antigravity-acp").join("conversations"))
}

fn offline_conversation_count_with_roots(
    database_roots: &[PathBuf],
    tokscale_sessions: &Path,
) -> usize {
    let db_count = database_roots
        .iter()
        .filter(|root| !is_acp_conversation_root(root))
        .map(|root| count_extension(root, "db"))
        .sum::<usize>();
    if db_count > 0 {
        return db_count;
    }
    local_sessions::count_jsonl_sessions_at(tokscale_sessions)
}

fn count_extension(root: &Path, extension: &str) -> usize {
    fs::read_dir(root)
        .ok()
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|value| value.to_str()) == Some(extension))
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;
    use rusqlite::Connection;

    #[test]
    fn foreign_database_preserves_valid_tokscale_history() {
        let dir = tempfile::tempdir().unwrap();
        let gemini_base = dir.path().join(".gemini");
        let database_root = gemini_base.join("antigravity-cli").join("conversations");
        fs::create_dir_all(&database_root).unwrap();
        let connection = Connection::open(database_root.join("foreign.db")).unwrap();
        connection
            .execute(
                "CREATE TABLE unrelated(id INTEGER PRIMARY KEY, value TEXT)",
                [],
            )
            .unwrap();

        let tokscale_sessions = dir
            .path()
            .join(".config/tokscale/antigravity-cache/sessions");
        fs::create_dir_all(&tokscale_sessions).unwrap();
        let session_path = tokscale_sessions.join("session-a.jsonl");
        fs::write(
            &session_path,
            b"{\"type\":\"usage\",\"responseId\":\"r1\",\"timestamp\":1787572800000,\"input\":100,\"output\":20}\n",
        )
        .unwrap();

        let roots = local_sqlite::database_roots(&gemini_base);
        let now = Utc.timestamp_millis_opt(1787576400000).single().unwrap();
        let summary = summarize_local_usage_from(
            &roots,
            SessionIdentity::Path,
            now,
            7,
            &CustomPricing::default(),
            || {
                local_sessions::summarize_jsonl_paths(
                    std::slice::from_ref(&session_path),
                    now,
                    7,
                    false,
                    &CustomPricing::default(),
                )
            },
        );

        assert_eq!(summary.total_tokens, 120);
        assert_eq!(summary.session_count, 1);
        assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    }

    #[test]
    fn foreign_only_input_does_not_fabricate_known_zero_native_usage() {
        let dir = tempfile::tempdir().unwrap();
        let gemini_base = dir.path().join(".gemini");
        let database_root = gemini_base.join("antigravity-cli").join("conversations");
        fs::create_dir_all(&database_root).unwrap();
        let connection = Connection::open(database_root.join("foreign.db")).unwrap();
        connection
            .execute("CREATE TABLE unrelated(id INTEGER PRIMARY KEY)", [])
            .unwrap();

        let roots = local_sqlite::database_roots(&gemini_base);
        let now = Utc.timestamp_millis_opt(1787576400000).single().unwrap();
        let summary = summarize_local_usage_from(
            &roots,
            SessionIdentity::Path,
            now,
            7,
            &CustomPricing::default(),
            LocalTokenHistorySummary::default,
        );

        assert_eq!(summary, LocalTokenHistorySummary::default());
        assert_eq!(summary.coverage, LocalHistoryCoverage::Unavailable);
    }

    #[test]
    fn scan_context_honors_non_empty_root_overrides() {
        let home = Path::new(r"C:\Users\test");
        let tokscale_sessions =
            local_sessions::tokscale_sessions_from_values(home, Some(r"E:\tokscale-root"));
        let roots = configured_database_roots_from_values(home, Some(r"D:\gemini-root"), &[]);
        assert_eq!(
            roots[0],
            PathBuf::from(r"D:\gemini-root")
                .join("antigravity-cli")
                .join("conversations")
        );
        assert_eq!(
            tokscale_sessions,
            PathBuf::from(r"E:\tokscale-root")
                .join("antigravity-cache")
                .join("sessions")
        );
        let defaults = local_sessions::tokscale_sessions_from_values(home, Some(""));
        let default_roots = configured_database_roots_from_values(home, Some("  "), &[]);
        assert_eq!(default_roots[1], home.join(".gemini").join("antigravity"));
        assert_eq!(
            defaults,
            home.join(".config")
                .join("tokscale")
                .join("antigravity-cache")
                .join("sessions")
        );
    }

    #[test]
    fn offline_count_prefers_cli_and_app_db_artifacts_then_tokscale() {
        let dir = tempfile::tempdir().unwrap();
        let app = dir
            .path()
            .join(".gemini")
            .join("antigravity")
            .join("conversations");
        fs::create_dir_all(&app).unwrap();
        fs::write(app.join("a.db"), b"").unwrap();
        fs::write(app.join("a.db-wal"), b"").unwrap();
        assert_eq!(offline_conversation_count_in(dir.path()), 1);

        fs::remove_file(app.join("a.db")).unwrap();
        let cache = dir
            .path()
            .join(".config")
            .join("tokscale")
            .join("antigravity-cache")
            .join("sessions");
        fs::create_dir_all(&cache).unwrap();
        fs::write(cache.join("one.jsonl"), b"{}\n").unwrap();
        assert_eq!(offline_conversation_count_in(dir.path()), 1);
    }

    #[test]
    fn offline_count_ignores_t3_code_acp_databases() {
        let dir = tempfile::tempdir().unwrap();
        let gemini_base = dir.path().join(".gemini");
        let acp_root = gemini_base.join("antigravity-acp").join("conversations");
        fs::create_dir_all(&acp_root).unwrap();
        fs::write(acp_root.join("acp.db"), b"not sqlite").unwrap();
        assert_eq!(offline_conversation_count_in(dir.path()), 0);

        let cli_root = gemini_base.join("antigravity-cli").join("conversations");
        fs::create_dir_all(&cli_root).unwrap();
        fs::write(cli_root.join("cli.db"), b"not sqlite").unwrap();
        assert_eq!(offline_conversation_count_in(dir.path()), 1);
    }

    #[test]
    fn partial_read_never_replaces_previously_complete_history() {
        let retention = CompleteHistoryRetention::default();
        let complete = LocalTokenHistorySummary {
            total_tokens: 500,
            session_count: 3,
            coverage: LocalHistoryCoverage::Complete,
            ..Default::default()
        };
        let partial = LocalTokenHistorySummary {
            total_tokens: 20,
            session_count: 1,
            coverage: LocalHistoryCoverage::Partial,
            lower_bound: true,
            ..Default::default()
        };

        // Nothing complete yet: the partial read is reported as it is.
        assert_eq!(retention.resolve("scope", partial.clone()), partial);
        assert_eq!(retention.resolve("scope", complete.clone()), complete);
        // A later partial or withheld read keeps the complete history.
        assert_eq!(retention.resolve("scope", partial.clone()), complete);
        assert_eq!(
            retention.resolve("scope", LocalTokenHistorySummary::withheld()),
            complete
        );
        // Another scope is unaffected.
        assert_eq!(retention.resolve("other", partial.clone()), partial);
        // A newer complete read replaces the retained one.
        let newer = LocalTokenHistorySummary {
            total_tokens: 700,
            ..complete.clone()
        };
        assert_eq!(retention.resolve("scope", newer.clone()), newer);
        assert_eq!(retention.resolve("scope", partial), newer);
        // Source absence is reported honestly, not masked by old history.
        assert_eq!(
            retention.resolve("scope", LocalTokenHistorySummary::default()),
            LocalTokenHistorySummary::default()
        );
    }

    /// Upstream 0.64 `AntigravityPricingRefreshTests`: an explicit refresh
    /// reprices through a rescan, offline pricing keeps the unpriced usage,
    /// and a rescan cannot replace a complete first scan with a partial one.
    #[tokio::test]
    async fn explicit_refresh_rescans_only_when_pricing_became_available() {
        use crate::spend_contract::LocalCostEstimate;
        let unpriced = LocalTokenHistorySummary {
            total_tokens: 396,
            session_count: 1,
            coverage: LocalHistoryCoverage::Complete,
            ..Default::default()
        };
        let repriced = LocalTokenHistorySummary {
            cost_estimate: LocalCostEstimate {
                known_subtotal_usd: Some(0.5),
                ..Default::default()
            },
            ..unpriced.clone()
        };
        let partial = LocalTokenHistorySummary {
            total_tokens: 198,
            session_count: 1,
            coverage: LocalHistoryCoverage::Partial,
            lower_bound: true,
            ..Default::default()
        };
        let no_rescan = || -> LocalTokenHistorySummary { panic!("must not rescan") };

        // Nothing unpriced: no refresh and no rescan.
        let kept = rescan_after_pricing_refresh(
            unpriced.clone(),
            None::<std::future::Ready<bool>>,
            no_rescan,
        )
        .await;
        assert_eq!(kept, unpriced);
        // Offline pricing keeps the unpriced usage without a rescan.
        let offline =
            rescan_after_pricing_refresh(unpriced.clone(), Some(async { false }), no_rescan).await;
        assert_eq!(offline, unpriced);
        // Pricing became available: the rescan's prices are published.
        let refreshed =
            rescan_after_pricing_refresh(unpriced.clone(), Some(async { true }), || {
                repriced.clone()
            })
            .await;
        assert_eq!(refreshed, repriced);
        // A rescan that became partial or lost its source keeps the complete scan.
        for rescanned in [partial.clone(), LocalTokenHistorySummary::default()] {
            let kept =
                rescan_after_pricing_refresh(unpriced.clone(), Some(async { true }), || rescanned)
                    .await;
            assert_eq!(kept, unpriced);
        }
        // A partial first scan takes a complete rescan.
        let upgraded =
            rescan_after_pricing_refresh(partial, Some(async { true }), || repriced.clone()).await;
        assert_eq!(upgraded, repriced);
    }

    #[test]
    fn additional_homes_default_to_the_primary_home_only() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            gemini_home_directories(dir.path(), None, &[]),
            vec![dir.path().join(".gemini")]
        );
    }

    #[test]
    fn gemini_cli_home_stays_the_primary_home_with_additional_homes_after_it() {
        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("isolated-gemini");
        let profile = dir.path().join("profile").join(".gemini");
        let homes = gemini_home_directories(
            dir.path(),
            Some(primary.to_str().unwrap()),
            &[profile.to_string_lossy().into_owned()],
        );
        assert_eq!(homes, vec![primary, profile]);
    }

    #[test]
    fn additional_homes_expand_tilde_and_ignore_empty_relative_and_nul_entries() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profiles").join("work").join(".gemini");
        let homes = gemini_home_directories(
            dir.path(),
            None,
            &[
                // Same as the primary home once `~` expands: dropped.
                "~/.gemini".to_string(),
                profile.to_string_lossy().into_owned(),
                String::new(),
                "   ".to_string(),
                "relative/.gemini".to_string(),
                "bad\0path".to_string(),
            ],
        );
        assert_eq!(homes, vec![dir.path().join(".gemini"), profile]);
    }

    #[test]
    fn missing_additional_home_is_kept_as_a_home_and_adds_no_history_later() {
        // Missing homes are not an error here: the reader treats their roots as NotFound.
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("not-created").join(".gemini");
        let homes =
            gemini_home_directories(dir.path(), None, &[missing.to_string_lossy().into_owned()]);
        assert_eq!(homes, vec![dir.path().join(".gemini"), missing]);
    }

    #[cfg(windows)]
    #[test]
    fn additional_homes_dedupe_case_insensitively_on_windows() {
        let dir = tempfile::tempdir().unwrap();
        let upper = dir.path().join(".GEMINI").to_string_lossy().into_owned();
        assert_eq!(
            gemini_home_directories(dir.path(), None, &[upper]),
            vec![dir.path().join(".gemini")]
        );
    }

    #[test]
    fn multiple_homes_switch_to_file_stem_identity() {
        assert_eq!(session_identity_for_homes(1), SessionIdentity::Path);
        assert_eq!(session_identity_for_homes(2), SessionIdentity::FileStem);
    }

    #[test]
    fn each_home_contributes_the_four_recognized_roots() {
        let dir = tempfile::tempdir().unwrap();
        let profile = dir.path().join("profile").join(".gemini");
        let roots = configured_database_roots_from_values(
            dir.path(),
            None,
            &[profile.to_string_lossy().into_owned()],
        );
        assert_eq!(roots.len(), 8);
        assert_eq!(
            roots[4],
            profile.join("antigravity-cli").join("conversations")
        );
        assert_eq!(roots[5], profile.join("antigravity"));
        assert_eq!(roots[6], profile.join("antigravity").join("conversations"));
        assert_eq!(
            roots[7],
            profile.join("antigravity-acp").join("conversations")
        );
    }
}
