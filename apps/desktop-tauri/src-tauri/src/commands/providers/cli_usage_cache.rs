//! Publishes the opt-in usage cache the `codexbar` CLI falls back to
//! (upstream 0.77.0 #4554 `UsageStore+CLIUsageCache`). The file format and
//! the CLI side live in `codexbar::cli_usage_cache`.

use std::collections::HashMap;
use std::path::Path;

use codexbar::cli_usage_cache::{self, Entry};
use codexbar::core::{ProviderId, UsageSnapshot};
use codexbar::settings::Settings;

use crate::commands::ProviderUsageSnapshot;
use crate::state::AppState;

/// Serializes cache publishes from reading state through writing the file, so
/// an older publisher cannot overwrite a newer file or recreate a withdrawn one.
static PUBLISH_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Record the outcome of one provider refresh. Only a fresh fetch under the
/// default account (no active token account or managed account) matches what
/// the CLI fetches by itself; anything else withdraws the provider's entry.
/// A failure that kept a last-good snapshot keeps the entry it came from.
pub(super) fn record_refresh(
    entries: &mut HashMap<ProviderId, Entry>,
    id: ProviderId,
    fresh_usage: Option<&UsageSnapshot>,
    uses_token_account: bool,
    published_has_error: bool,
) {
    let entry = match fresh_usage {
        Some(usage) if !uses_token_account => Entry::new(id, usage),
        Some(_) => None,
        None if !published_has_error => return,
        None => None,
    };
    match entry {
        Some(entry) => {
            entries.insert(id, entry);
        }
        None => {
            entries.remove(&id);
        }
    }
}

/// The entries to publish, or `None` to withdraw the file. Providers whose
/// cached snapshot is gone or an error (disabled, account changed, failed)
/// are left out, so a previous account's usage is never republished.
pub(super) fn entries_to_publish(
    share_usage_with_cli: bool,
    entries: &HashMap<ProviderId, Entry>,
    provider_cache: &[ProviderUsageSnapshot],
) -> Option<Vec<Entry>> {
    if !share_usage_with_cli {
        return None;
    }
    Some(
        provider_cache
            .iter()
            .filter(|snapshot| snapshot.error.is_none())
            .filter_map(|snapshot| {
                let id = ProviderId::from_cli_name(&snapshot.provider_id)?;
                entries.get(&id).cloned()
            })
            .collect(),
    )
}

/// Write or withdraw the cache at `path`. Failures are logged, never shown:
/// the cache is a convenience for the CLI.
pub(super) fn publish_to(path: &Path, entries: Option<Vec<Entry>>) {
    if entries.is_some()
        && let Some(parent) = path.parent()
        && let Err(error) = std::fs::create_dir_all(parent)
    {
        tracing::warn!("CLI usage cache directory could not be created: {error}");
        return;
    }
    if let Err(error) = cli_usage_cache::publish(path, entries) {
        tracing::warn!("CLI usage cache could not be updated: {error}");
    }
}

/// Publish under the publish lock, reading the sharing choice inside it.
fn publish_locked(
    path: &Path,
    read_share_choice: impl FnOnce() -> bool,
    state: &std::sync::Mutex<AppState>,
) {
    let _publish = PUBLISH_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let share_usage_with_cli = read_share_choice();
    let entries = {
        let Ok(guard) = state.lock() else {
            return;
        };
        if guard.proof_config.is_some() {
            return;
        }
        entries_to_publish(
            share_usage_with_cli,
            &guard.cli_usage_entries,
            &guard.provider_cache,
        )
    };
    publish_to(path, entries);
}

/// Publish the current state to the default cache path. Proof-harness runs
/// carry synthetic data and never touch the real config directory.
pub(crate) fn publish(state: &std::sync::Mutex<AppState>) {
    let Some(path) = cli_usage_cache::default_path() else {
        return;
    };
    publish_locked(&path, || Settings::load().share_usage_with_cli, state);
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::cli_usage_cache::CliUsageCache;
    use codexbar::core::{ProviderStateKind, RateWindow};
    use codexbar::providers::instantiate_provider;

    fn usage() -> UsageSnapshot {
        let mut usage = UsageSnapshot::new(RateWindow::with_details(42.0, Some(300), None, None));
        usage.account_email = Some("person@example.com".to_string());
        usage
    }

    fn ok_snapshot(id: ProviderId) -> ProviderUsageSnapshot {
        let mut snapshot = ProviderUsageSnapshot::from_error(
            id,
            instantiate_provider(id).metadata(),
            "placeholder".to_string(),
            ProviderStateKind::Unknown,
        );
        snapshot.error = None;
        snapshot
    }

    fn error_snapshot(id: ProviderId) -> ProviderUsageSnapshot {
        ProviderUsageSnapshot::from_error(
            id,
            instantiate_provider(id).metadata(),
            "Authentication required".to_string(),
            ProviderStateKind::NeedsAuthentication,
        )
    }

    #[test]
    fn default_account_fetches_are_recorded_and_token_accounts_withdraw() {
        let mut entries = HashMap::new();
        record_refresh(
            &mut entries,
            ProviderId::Codex,
            Some(&usage()),
            false,
            false,
        );
        assert!(entries.contains_key(&ProviderId::Codex));

        record_refresh(&mut entries, ProviderId::Codex, Some(&usage()), true, false);
        assert!(!entries.contains_key(&ProviderId::Codex));
    }

    #[test]
    fn failures_keep_the_entry_only_while_a_last_good_snapshot_is_published() {
        let mut entries = HashMap::new();
        record_refresh(
            &mut entries,
            ProviderId::Claude,
            Some(&usage()),
            false,
            false,
        );
        record_refresh(&mut entries, ProviderId::Claude, None, false, false);
        assert!(entries.contains_key(&ProviderId::Claude));
        record_refresh(&mut entries, ProviderId::Claude, None, false, true);
        assert!(!entries.contains_key(&ProviderId::Claude));
    }

    #[test]
    fn sharing_off_withdraws_and_errored_or_missing_providers_are_left_out() {
        let mut entries = HashMap::new();
        for id in [ProviderId::Codex, ProviderId::Claude, ProviderId::Gemini] {
            record_refresh(&mut entries, id, Some(&usage()), false, false);
        }
        let cache = vec![
            ok_snapshot(ProviderId::Codex),
            error_snapshot(ProviderId::Claude),
        ];

        assert!(entries_to_publish(false, &entries, &cache).is_none());
        let published = entries_to_publish(true, &entries, &cache).unwrap();
        let providers: Vec<&str> = published
            .iter()
            .map(|entry| entry.provider.as_str())
            .collect();
        assert_eq!(providers, ["codex"]);
    }

    fn test_cache_path(tag: &str) -> std::path::PathBuf {
        std::env::temp_dir()
            .join(format!(
                "codexbar-cli-usage-cache-{}-{}-{tag}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_nanos())
                    .unwrap_or(0)
            ))
            .join("CodexBar")
            .join("cli-usage-cache.json")
    }

    fn state_for(id: ProviderId) -> std::sync::Mutex<AppState> {
        let mut state = AppState::new();
        let mut entries = HashMap::new();
        record_refresh(&mut entries, id, Some(&usage()), false, false);
        state.cli_usage_entries = entries;
        state.provider_cache.push(ok_snapshot(id));
        std::sync::Mutex::new(state)
    }

    #[test]
    fn two_publishers_cannot_interleave_so_the_later_reader_wins() {
        let path = test_cache_path("interleave");
        let old_state = state_for(ProviderId::Codex);
        let new_state = state_for(ProviderId::Claude);
        let (first_in_choice_tx, first_in_choice_rx) = std::sync::mpsc::channel();
        let (release_first_tx, release_first_rx) = std::sync::mpsc::channel::<()>();
        let (second_started_tx, second_started_rx) = std::sync::mpsc::channel();
        let second_in_choice = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        let first_path = path.clone();
        let first = std::thread::spawn(move || {
            publish_locked(
                &first_path,
                || {
                    first_in_choice_tx.send(()).unwrap();
                    release_first_rx.recv().unwrap();
                    true
                },
                &old_state,
            );
        });
        first_in_choice_rx.recv().unwrap();

        let second_path = path.clone();
        let second_in_choice_clone = second_in_choice.clone();
        let second = std::thread::spawn(move || {
            second_started_tx.send(()).unwrap();
            publish_locked(
                &second_path,
                || {
                    second_in_choice_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                    true
                },
                &new_state,
            );
        });
        second_started_rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        release_first_tx.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();

        assert!(second_in_choice.load(std::sync::atomic::Ordering::SeqCst));
        let loaded = CliUsageCache::load(&path).unwrap();
        let providers: Vec<&str> = loaded
            .entries
            .iter()
            .map(|entry| entry.provider.as_str())
            .collect();
        assert_eq!(providers, ["claude"]);
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn a_publisher_that_waits_while_sharing_is_off_removes_the_file() {
        let path = test_cache_path("withdraw");
        let state = std::sync::Arc::new(state_for(ProviderId::Codex));
        let first_state = state.clone();
        let (first_in_choice_tx, first_in_choice_rx) = std::sync::mpsc::channel();
        let (release_first_tx, release_first_rx) = std::sync::mpsc::channel::<()>();
        let (second_started_tx, second_started_rx) = std::sync::mpsc::channel();
        let second_choice_ran = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));

        let first_path = path.clone();
        let first = std::thread::spawn(move || {
            publish_locked(
                &first_path,
                || {
                    first_in_choice_tx.send(()).unwrap();
                    release_first_rx.recv().unwrap();
                    true
                },
                &first_state,
            );
        });
        first_in_choice_rx.recv().unwrap();

        let second_path = path.clone();
        let second_choice_clone = second_choice_ran.clone();
        let second = std::thread::spawn(move || {
            second_started_tx.send(()).unwrap();
            publish_locked(
                &second_path,
                || {
                    second_choice_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                    false
                },
                &state,
            );
        });
        second_started_rx.recv().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        release_first_tx.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();

        assert!(second_choice_ran.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(path.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn publish_writes_without_identity_and_sharing_off_removes_the_file() {
        let dir = std::env::temp_dir().join(format!(
            "codexbar-cli-usage-cache-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let path = dir.join("CodexBar").join("cli-usage-cache.json");
        let mut entries = HashMap::new();
        record_refresh(
            &mut entries,
            ProviderId::Codex,
            Some(&usage()),
            false,
            false,
        );
        let cache = vec![ok_snapshot(ProviderId::Codex)];

        publish_to(&path, entries_to_publish(true, &entries, &cache));
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("person@example.com"), "{raw}");
        let loaded = CliUsageCache::load(&path).unwrap();
        assert_eq!(loaded.entries.len(), 1);

        publish_to(&path, entries_to_publish(false, &entries, &cache));
        assert!(!path.exists());
    }
}
