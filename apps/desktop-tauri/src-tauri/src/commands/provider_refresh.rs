use crate::commands::ProviderUsageSnapshot;
use crate::state::AppState;
use codexbar::core::ProviderId;
use codexbar::providers::providers_with_changed_inputs;
use codexbar::settings::Settings;
use tauri::Manager;

use super::PROVIDER_CACHE_STALE_AFTER;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderRefreshOutcome {
    Skipped {
        reason: ProviderRefreshSkipReason,
    },
    Published {
        generation: u64,
    },
    Superseded {
        generation: u64,
        current_generation: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ProviderRefreshSkipReason {
    NoEnabledProviders,
    Active { generation: u64 },
    InputSuperseded { expected: u64, current: u64 },
    CacheFresh { generation: u64 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderRefreshReservation {
    Reserved { generation: u64 },
    Skipped(ProviderRefreshSkipReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ProviderRefreshCompletion {
    Published { error_count: usize },
    Superseded { current_generation: u64 },
}

pub(crate) fn is_provider_cache_fresh(
    updated_at: Option<std::time::Instant>,
    stale_after: std::time::Duration,
) -> bool {
    updated_at
        .map(|updated| updated.elapsed() <= stale_after)
        .unwrap_or(false)
}

pub(super) fn reserve_provider_refresh(
    state: &mut AppState,
    force: bool,
    provider_ids: &[ProviderId],
    expected_generation: u64,
) -> ProviderRefreshReservation {
    if state.is_refreshing {
        return ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::Active {
            generation: state.provider_refresh_generation,
        });
    }
    if state.provider_refresh_generation != expected_generation {
        return ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::InputSuperseded {
            expected: expected_generation,
            current: state.provider_refresh_generation,
        });
    }
    if provider_cache_can_skip_refresh(state, force, provider_ids) {
        return ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::CacheFresh {
            generation: state.provider_refresh_generation,
        });
    }

    if force {
        // An explicit refresh replaces seeded snapshots with live data, so
        // later background refreshes must keep that data current.
        state
            .seeded_provider_ids
            .retain(|id| !provider_ids.contains(id));
    }
    state.provider_refresh_generation = state.provider_refresh_generation.wrapping_add(1);
    let generation = state.provider_refresh_generation;
    state.is_refreshing = true;
    state.provider_refresh_started_at = Some(std::time::Instant::now());
    ProviderRefreshReservation::Reserved { generation }
}

/// Providers a refresh should fetch. A non-forced refresh skips providers
/// whose proof-seeded snapshot is still cached, so seeding one provider does
/// not leave the others unrefreshed or the seed replaced by a live fetch.
pub(super) fn unpinned_refresh_ids(
    state: &AppState,
    force: bool,
    provider_ids: &[ProviderId],
) -> Vec<ProviderId> {
    if force {
        return provider_ids.to_vec();
    }
    provider_ids
        .iter()
        .copied()
        .filter(|id| !is_pinned_seed(state, *id))
        .collect()
}

fn is_pinned_seed(state: &AppState, id: ProviderId) -> bool {
    state.seeded_provider_ids.contains(&id)
        && state
            .provider_cache
            .iter()
            .any(|snapshot| snapshot.provider_id == id.cli_name())
}

fn provider_cache_can_skip_refresh(
    state: &AppState,
    force: bool,
    provider_ids: &[ProviderId],
) -> bool {
    let cache_has_all = provider_ids.iter().all(|id| {
        state
            .provider_cache
            .iter()
            .any(|snapshot| snapshot.provider_id == id.cli_name())
    });
    !force
        && cache_has_all
        && provider_ids.iter().all(|id| {
            is_provider_cache_fresh(
                state.provider_cache_updated_at_by_provider.get(id).copied(),
                PROVIDER_CACHE_STALE_AFTER,
            )
        })
}

/// Records that a refresh published a result for `id`, failed or not.
///
/// A failure counts too: the 30 s freshness window dedupes stale-gated
/// refreshes (launch, flyout, Settings, float bar, timer), and a provider that
/// is signed out or rate limited would otherwise make each of them refetch
/// every enabled provider. A forced refresh still retries at once.
pub(super) fn record_provider_refresh_result(state: &mut AppState, id: ProviderId, fresh: bool) {
    if !fresh {
        tracing::debug!(
            provider = id.cli_name(),
            "provider refresh failed; next stale-gated retry after the freshness window"
        );
    }
    state
        .provider_cache_updated_at_by_provider
        .insert(id, std::time::Instant::now());
}

/// Drops `id`'s freshness stamp so the next stale-gated refresh fetches it.
pub(crate) fn invalidate_provider_freshness(state: &mut AppState, id: ProviderId) {
    state.provider_cache_updated_at_by_provider.remove(&id);
}

/// Forgets everything held for `id`'s old credentials, so a running refresh
/// cannot publish them and last-good retention cannot bring them back.
pub(crate) fn invalidate_provider_credentials(state: &mut AppState, id: ProviderId) {
    let epoch = state.provider_credential_epochs.entry(id).or_default();
    *epoch = epoch.wrapping_add(1);
    state.auto_resume.clear_provider(id);
    invalidate_provider_freshness(state, id);
    state.transient_provider_failure_counts.remove(&id);
    state.last_good_owners.remove(&id);
    state.cli_usage_entries.remove(&id);
    state.seeded_provider_ids.remove(&id);
    state
        .provider_cache
        .retain(|snapshot| snapshot.provider_id != id.cli_name());
}

/// Whether a result of batch `generation`, started when `id` was at `epoch`,
/// may still be published.
pub(super) fn refresh_result_is_current(
    state: &AppState,
    id: ProviderId,
    generation: u64,
    epoch: u64,
) -> bool {
    state.provider_refresh_generation == generation && credentials_are_current(state, id, epoch)
}

/// Whether `id`'s credentials are still the ones it had at `epoch`.
pub(crate) fn credentials_are_current(state: &AppState, id: ProviderId, epoch: u64) -> bool {
    state
        .provider_credential_epochs
        .get(&id)
        .copied()
        .unwrap_or(0)
        == epoch
}

/// Applies credential changes for `changed_ids` under one state lock.
///
/// Enabled providers supersede a running fetch, store a pending card, and get
/// that card emitted while the lock is still held so UI event order matches
/// state order. Disabled providers only have their credentials forgotten.
/// Returns whether at least one enabled provider changed; `start_refresh` runs
/// once after the lock is released in that case.
pub(crate) fn apply_changed_providers<F, G>(
    state: &std::sync::Mutex<AppState>,
    changed_ids: &[ProviderId],
    enabled_ids: &[ProviderId],
    mut emit_pending: F,
    mut start_refresh: G,
) -> bool
where
    F: FnMut(&ProviderUsageSnapshot),
    G: FnMut(),
{
    let Ok(mut guard) = state.lock() else {
        return false;
    };
    let mut enabled_changed = false;
    for &id in changed_ids {
        if enabled_ids.contains(&id) {
            enabled_changed = true;
            let pending = super::invalidate_account_usage(&mut guard, id);
            emit_pending(&pending);
        } else {
            invalidate_provider_credentials(&mut guard, id);
        }
    }
    drop(guard);
    if enabled_changed {
        start_refresh();
    }
    enabled_changed
}

/// Starts a background refresh, not a forced one: Kiro's offline check and
/// Bedrock's cost reuse still apply to the providers that did not change. A
/// changed provider has no freshness stamp left, so it is always fetched.
pub(super) fn start_provider_refresh(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _ = crate::commands::do_refresh_providers_if_stale(&app).await;
    });
}

fn clear_and_notify_changed_inputs(
    app: &tauri::AppHandle,
    changed: &[ProviderId],
    settings: &Settings,
) -> bool {
    if changed.is_empty() {
        return false;
    }
    let enabled_ids = settings.get_enabled_provider_ids();
    let state = app.state::<std::sync::Mutex<AppState>>();
    let mut enabled_changed = false;
    apply_changed_providers(
        &state,
        changed,
        &enabled_ids,
        |pending| crate::events::emit_provider_updated(app, pending, settings),
        || enabled_changed = true,
    );
    // All three lock the state themselves, so they run after the guard is gone.
    crate::commands::cli_usage_cache::publish(&state);
    crate::tray_bridge::refresh_tray_presentation(app);
    crate::events::emit_settings_changed(app);
    enabled_changed
}

/// Call after a command changes what `id` will fetch with (API key, cookie,
/// token account, management token, revoke): drops the cached result, the
/// freshness stamp and pending auto-resume, supersedes a running fetch of
/// `id`, and starts one refresh when `id` is enabled.
pub(crate) fn credentials_changed(app: &tauri::AppHandle, id: ProviderId) {
    let settings = Settings::load();
    if clear_and_notify_changed_inputs(app, &[id], &settings) {
        start_provider_refresh(app);
    }
}

/// Call after a settings save, once the settings write lock is released.
pub(crate) fn inputs_changed(app: &tauri::AppHandle, before: &Settings, after: &Settings) {
    let changed = providers_with_changed_inputs(before, after);
    if clear_and_notify_changed_inputs(app, &changed, after) {
        start_provider_refresh(app);
    }
}

/// Clears the providers whose fetch inputs changed and emits their pending
/// cards, without starting a refresh. Returns whether an enabled provider
/// changed so the caller can start one refresh for the whole update.
pub(crate) fn clear_changed_inputs(
    app: &tauri::AppHandle,
    before: &Settings,
    after: &Settings,
) -> bool {
    let changed = providers_with_changed_inputs(before, after);
    clear_and_notify_changed_inputs(app, &changed, after)
}

pub(super) fn complete_provider_refresh(
    state: &mut AppState,
    generation: u64,
) -> ProviderRefreshCompletion {
    if state.provider_refresh_generation != generation {
        return ProviderRefreshCompletion::Superseded {
            current_generation: state.provider_refresh_generation,
        };
    }
    state.is_refreshing = false;
    state.provider_refresh_started_at = None;
    state.provider_cache_updated_at = Some(std::time::Instant::now());
    ProviderRefreshCompletion::Published {
        error_count: state
            .provider_cache
            .iter()
            .filter(|snapshot| snapshot.error.is_some())
            .count(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state_with_codex_seed() -> AppState {
        let mut state = AppState::new();
        state.provider_cache.push(
            crate::proof_harness::parse_seed_usage_snapshot(
                r#"{"providerId":"codex","primary":{"usedPercent":25.0}}"#,
            )
            .unwrap(),
        );
        state.seeded_provider_ids.insert(ProviderId::Codex);
        state
    }

    #[test]
    fn seeded_providers_are_pinned_per_provider() {
        let state = state_with_codex_seed();
        let enabled = [ProviderId::Codex, ProviderId::Claude];
        assert_eq!(
            unpinned_refresh_ids(&state, false, &enabled),
            vec![ProviderId::Claude]
        );
        assert_eq!(
            unpinned_refresh_ids(&state, false, &[ProviderId::Codex]),
            Vec::<ProviderId>::new()
        );
        // A forced refresh fetches every requested provider.
        assert_eq!(unpinned_refresh_ids(&state, true, &enabled), enabled);

        // An unseeded cache entry is not pinned.
        let mut unseeded = state_with_codex_seed();
        unseeded.seeded_provider_ids.clear();
        assert_eq!(
            unpinned_refresh_ids(&unseeded, false, &enabled),
            enabled.to_vec()
        );

        // A seed whose snapshot left the cache is no longer pinned.
        let mut evicted = state_with_codex_seed();
        evicted.provider_cache.clear();
        assert_eq!(
            unpinned_refresh_ids(&evicted, false, &enabled),
            enabled.to_vec()
        );
    }

    #[test]
    fn a_failed_fetch_keeps_stale_gated_refreshes_from_refetching_everything() {
        // One provider that fails (signed out, rate limited, offline) must not
        // make every stale-gated refresh in the next 30 s refetch all providers.
        let mut state = AppState::new();
        let ok = crate::proof_harness::parse_seed_usage_snapshot(
            r#"{"providerId":"codex","primary":{"usedPercent":25.0}}"#,
        )
        .unwrap();
        let mut failed = ok.clone();
        failed.provider_id = ProviderId::Claude.cli_name().to_string();
        failed.error = Some("Not signed in".into());
        state.provider_cache.push(ok);
        state.provider_cache.push(failed);
        record_provider_refresh_result(&mut state, ProviderId::Codex, true);
        record_provider_refresh_result(&mut state, ProviderId::Claude, false);

        let generation = state.provider_refresh_generation;
        let ids = [ProviderId::Codex, ProviderId::Claude];
        assert_eq!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::CacheFresh {
                generation
            })
        );
        // A forced refresh (the user's Refresh button) still retries it.
        assert!(matches!(
            reserve_provider_refresh(&mut state, true, &[ProviderId::Claude], generation),
            ProviderRefreshReservation::Reserved { .. }
        ));
    }

    #[test]
    fn switching_a_token_account_lets_the_next_refresh_fetch_it() {
        // After a switch from account A to B, a stale-gated refresh within the
        // freshness window must not skip and keep showing A's result.
        let mut state = AppState::new();
        let mut failed = crate::proof_harness::parse_seed_usage_snapshot(
            r#"{"providerId":"codex","primary":{"usedPercent":25.0}}"#,
        )
        .unwrap();
        failed.provider_id = ProviderId::Claude.cli_name().to_string();
        failed.error = Some("Not signed in".into());
        state.provider_cache.push(failed);
        record_provider_refresh_result(&mut state, ProviderId::Claude, false);
        let generation = state.provider_refresh_generation;
        let ids = [ProviderId::Claude];
        assert_eq!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::CacheFresh {
                generation
            })
        );

        invalidate_provider_freshness(&mut state, ProviderId::Claude);

        let generation = state.provider_refresh_generation;
        assert!(matches!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Reserved { .. }
        ));
    }

    #[test]
    fn fully_seeded_refresh_skips_as_cache_fresh() {
        let mut state = state_with_codex_seed();
        let generation = state.provider_refresh_generation;
        let ids = unpinned_refresh_ids(&state, false, &[ProviderId::Codex]);
        assert_eq!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::CacheFresh {
                generation
            })
        );
        assert!(!state.is_refreshing);
    }

    #[test]
    fn partially_seeded_refresh_reserves_only_unseeded_providers() {
        let mut state = state_with_codex_seed();
        let generation = state.provider_refresh_generation;
        let ids = unpinned_refresh_ids(&state, false, &[ProviderId::Codex, ProviderId::Claude]);
        assert_eq!(ids, vec![ProviderId::Claude]);
        assert!(matches!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Reserved { .. }
        ));
        assert!(state.seeded_provider_ids.contains(&ProviderId::Codex));
    }

    #[test]
    fn forced_refresh_unpins_the_providers_it_fetches() {
        let mut state = state_with_codex_seed();
        let generation = state.provider_refresh_generation;
        assert!(matches!(
            reserve_provider_refresh(&mut state, true, &[ProviderId::Codex], generation),
            ProviderRefreshReservation::Reserved { .. }
        ));
        assert!(state.seeded_provider_ids.is_empty());
    }

    #[test]
    fn stale_inputs_cannot_reserve_a_new_generation_after_invalidation() {
        let mut state = AppState::new();
        let expected_generation = state.provider_refresh_generation;
        state.provider_refresh_generation = state.provider_refresh_generation.wrapping_add(1);

        assert_eq!(
            reserve_provider_refresh(&mut state, true, &[ProviderId::Codex], expected_generation,),
            ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::InputSuperseded {
                expected: expected_generation,
                current: state.provider_refresh_generation,
            })
        );
        assert!(!state.is_refreshing);
    }

    #[test]
    fn matching_generation_reserves_the_next_generation() {
        let mut state = AppState::new();
        let expected_generation = state.provider_refresh_generation;

        let ProviderRefreshReservation::Reserved { generation } =
            reserve_provider_refresh(&mut state, true, &[ProviderId::Codex], expected_generation)
        else {
            panic!("refresh should be reserved");
        };

        assert_eq!(generation, expected_generation.wrapping_add(1));
        assert!(state.is_refreshing);
    }

    #[test]
    fn superseded_generation_cannot_publish_or_release_its_successor() {
        let mut state = AppState::new();
        let initial_generation = state.provider_refresh_generation;
        let ProviderRefreshReservation::Reserved {
            generation: first_generation,
        } = reserve_provider_refresh(&mut state, true, &[ProviderId::Claude], initial_generation)
        else {
            panic!("first refresh should be reserved");
        };

        state.provider_refresh_generation = state.provider_refresh_generation.wrapping_add(1);
        state.is_refreshing = false;
        let successor_input_generation = state.provider_refresh_generation;
        let ProviderRefreshReservation::Reserved {
            generation: successor_generation,
        } = reserve_provider_refresh(
            &mut state,
            true,
            &[ProviderId::Claude],
            successor_input_generation,
        )
        else {
            panic!("successor refresh should be reserved");
        };

        assert_eq!(
            complete_provider_refresh(&mut state, first_generation),
            ProviderRefreshCompletion::Superseded {
                current_generation: successor_generation
            }
        );
        assert!(state.is_refreshing);

        assert!(matches!(
            complete_provider_refresh(&mut state, successor_generation),
            ProviderRefreshCompletion::Published { .. }
        ));
        assert!(!state.is_refreshing);
    }

    #[test]
    fn credential_epoch_supersedes_running_results_for_that_provider_only() {
        let mut state = AppState::new();
        let generation = state.provider_refresh_generation;
        assert!(refresh_result_is_current(
            &state,
            ProviderId::Codex,
            generation,
            0
        ));

        invalidate_provider_credentials(&mut state, ProviderId::Codex);
        assert!(!refresh_result_is_current(
            &state,
            ProviderId::Codex,
            generation,
            0
        ));
        assert!(refresh_result_is_current(
            &state,
            ProviderId::Claude,
            generation,
            0
        ));
        assert!(refresh_result_is_current(
            &state,
            ProviderId::Codex,
            generation,
            1
        ));
    }

    #[test]
    fn invalidating_credentials_forgets_cached_seeded_failed_and_fresh_state() {
        let mut state = state_with_codex_seed();
        state.seeded_provider_ids.insert(ProviderId::Codex);
        state
            .transient_provider_failure_counts
            .insert(ProviderId::Codex, 1);
        record_provider_refresh_result(&mut state, ProviderId::Codex, false);
        state.cli_usage_entries.insert(
            ProviderId::Codex,
            codexbar::cli_usage_cache::Entry {
                provider: "codex".to_string(),
                usage: codexbar::core::UsageSnapshot::new(
                    codexbar::core::RateWindow::with_details(42.0, Some(300), None, None),
                ),
            },
        );

        invalidate_provider_credentials(&mut state, ProviderId::Codex);

        assert!(
            state
                .provider_cache
                .iter()
                .all(|snapshot| snapshot.provider_id != ProviderId::Codex.cli_name())
        );
        assert!(!state.seeded_provider_ids.contains(&ProviderId::Codex));
        assert!(!state.cli_usage_entries.contains_key(&ProviderId::Codex));
        assert!(
            !state
                .transient_provider_failure_counts
                .contains_key(&ProviderId::Codex)
        );
        assert!(
            !state
                .provider_cache_updated_at_by_provider
                .contains_key(&ProviderId::Codex)
        );
    }

    fn snapshot_for(id: ProviderId) -> crate::commands::ProviderUsageSnapshot {
        let mut snapshot = crate::proof_harness::parse_seed_usage_snapshot(
            r#"{"providerId":"codex","primary":{"usedPercent":25.0}}"#,
        )
        .unwrap();
        snapshot.provider_id = id.cli_name().to_string();
        snapshot
    }

    #[test]
    fn an_enabled_provider_change_replaces_its_card_and_starts_one_refresh() {
        let mut state = AppState::new();
        state.provider_cache.push(snapshot_for(ProviderId::Codex));
        state.provider_refresh_generation = 7;
        state.is_refreshing = true;
        let old_generation = 7;
        let old_epoch = state
            .provider_credential_epochs
            .get(&ProviderId::Codex)
            .copied()
            .unwrap_or(0);
        let state = std::sync::Mutex::new(state);
        let emitted = std::cell::RefCell::new(Vec::new());
        let starts = std::cell::Cell::new(0);

        let changed = apply_changed_providers(
            &state,
            &[ProviderId::Codex],
            &[ProviderId::Codex],
            |pending| emitted.borrow_mut().push(pending.clone()),
            || starts.set(starts.get() + 1),
        );

        assert!(changed);
        assert_eq!(starts.get(), 1);
        assert_eq!(emitted.borrow().len(), 1);
        let pending = emitted.borrow()[0].clone();
        assert_eq!(pending.provider_id, ProviderId::Codex.cli_name());
        assert!(pending.error.is_some());
        let state = state.into_inner().unwrap();
        assert_eq!(state.provider_cache.len(), 1);
        assert_eq!(state.provider_cache[0].provider_id, pending.provider_id);
        assert_eq!(state.provider_cache[0].error, pending.error);
        assert!(!state.is_refreshing);
        assert!(!refresh_result_is_current(
            &state,
            ProviderId::Codex,
            old_generation,
            old_epoch
        ));
    }

    #[test]
    fn a_background_refresh_runs_after_a_change_even_when_the_rest_is_fresh() {
        let ids = [ProviderId::Codex, ProviderId::Claude];
        let mut state = AppState::new();
        for id in ids {
            state.provider_cache.push(snapshot_for(id));
            record_provider_refresh_result(&mut state, id, true);
        }
        let generation = state.provider_refresh_generation;
        assert_eq!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Skipped(ProviderRefreshSkipReason::CacheFresh {
                generation
            })
        );
        let state = std::sync::Mutex::new(state);

        assert!(apply_changed_providers(
            &state,
            &[ProviderId::Codex],
            &ids,
            |_| {},
            || {},
        ));

        let mut state = state.into_inner().unwrap();
        let generation = state.provider_refresh_generation;
        assert!(matches!(
            reserve_provider_refresh(&mut state, false, &ids, generation),
            ProviderRefreshReservation::Reserved { .. }
        ));
    }

    #[test]
    fn three_enabled_provider_changes_share_one_refresh_start() {
        let state = std::sync::Mutex::new(AppState::new());
        let emitted = std::cell::RefCell::new(Vec::new());
        let starts = std::cell::Cell::new(0);
        let ids = [ProviderId::Codex, ProviderId::Claude, ProviderId::Cursor];

        let changed = apply_changed_providers(
            &state,
            &ids,
            &ids,
            |pending| emitted.borrow_mut().push(pending.clone()),
            || starts.set(starts.get() + 1),
        );

        assert!(changed);
        assert_eq!(starts.get(), 1);
        assert_eq!(emitted.borrow().len(), 3);
        let state = state.into_inner().unwrap();
        assert_eq!(state.provider_cache.len(), 3);
        assert!(
            state
                .provider_cache
                .iter()
                .all(|snapshot| snapshot.error.is_some())
        );
    }

    #[test]
    fn a_disabled_provider_change_clears_it_without_starting_a_refresh() {
        let mut state = AppState::new();
        state.provider_cache.push(snapshot_for(ProviderId::Codex));
        state.provider_cache.push(snapshot_for(ProviderId::Claude));
        state.provider_refresh_generation = 9;
        state.is_refreshing = true;
        let state = std::sync::Mutex::new(state);
        let emitted = std::cell::Cell::new(0);
        let starts = std::cell::Cell::new(0);

        let changed = apply_changed_providers(
            &state,
            &[ProviderId::Claude],
            &[ProviderId::Codex],
            |_| emitted.set(emitted.get() + 1),
            || starts.set(starts.get() + 1),
        );

        assert!(!changed);
        assert_eq!(emitted.get(), 0);
        assert_eq!(starts.get(), 0);
        let state = state.into_inner().unwrap();
        assert_eq!(state.provider_cache.len(), 1);
        assert_eq!(
            state.provider_cache[0].provider_id,
            ProviderId::Codex.cli_name()
        );
        assert_eq!(state.provider_refresh_generation, 9);
        assert!(state.is_refreshing);
        assert!(refresh_result_is_current(&state, ProviderId::Codex, 9, 0));
    }

    #[test]
    fn no_changed_providers_touch_nothing_and_run_no_callbacks() {
        let state = std::sync::Mutex::new(AppState::new());
        let emitted = std::cell::Cell::new(0);
        let starts = std::cell::Cell::new(0);

        let changed = apply_changed_providers(
            &state,
            &[],
            &[ProviderId::Codex],
            |_| emitted.set(emitted.get() + 1),
            || starts.set(starts.get() + 1),
        );

        assert!(!changed);
        assert_eq!(emitted.get(), 0);
        assert_eq!(starts.get(), 0);
        let state = state.into_inner().unwrap();
        assert_eq!(state.provider_refresh_generation, 0);
        assert!(state.provider_cache.is_empty());
        assert!(!state.is_refreshing);
        assert!(state.provider_credential_epochs.is_empty());
    }

    #[test]
    fn pending_cards_are_emitted_while_the_state_lock_is_held() {
        let state = std::sync::Mutex::new(AppState::new());
        let locked_inside_emit = std::cell::Cell::new(false);
        let unlocked_before_start = std::cell::Cell::new(false);

        let _ = apply_changed_providers(
            &state,
            &[ProviderId::Codex],
            &[ProviderId::Codex],
            |_pending| locked_inside_emit.set(state.try_lock().is_err()),
            || unlocked_before_start.set(state.try_lock().is_ok()),
        );

        assert!(locked_inside_emit.get());
        assert!(unlocked_before_start.get());
    }

    #[test]
    fn fetch_changing_commands_invalidate() {
        let rows: [(&str, &str, &str); 22] = [
            (
                include_str!("cookie_signin.rs"),
                "save_signed_in_cookie",
                "credentials_changed(",
            ),
            (
                include_str!("provider_refresh.rs"),
                "start_provider_refresh",
                "do_refresh_providers_if_stale(",
            ),
            (
                include_str!("provider_refresh.rs"),
                "credentials_changed",
                "start_provider_refresh(",
            ),
            (
                include_str!("provider_refresh.rs"),
                "inputs_changed",
                "start_provider_refresh(",
            ),
            (
                include_str!("settings.rs"),
                "update_settings",
                "start_provider_refresh(",
            ),
            (
                include_str!("provider_refresh.rs"),
                "clear_and_notify_changed_inputs",
                "cli_usage_cache::publish(",
            ),
            (
                include_str!("provider_refresh.rs"),
                "clear_and_notify_changed_inputs",
                "refresh_tray_presentation(",
            ),
            (
                include_str!("provider_refresh.rs"),
                "clear_and_notify_changed_inputs",
                "emit_settings_changed(",
            ),
            (
                include_str!("provider_settings.rs"),
                "set_provider_usage_source",
                "inputs_changed(",
            ),
            (
                include_str!("provider_settings.rs"),
                "set_provider_cookie_source",
                "inputs_changed(",
            ),
            (
                include_str!("provider_settings.rs"),
                "set_provider_region",
                "inputs_changed(",
            ),
            (
                include_str!("provider_settings.rs"),
                "set_provider_workspace_id",
                "inputs_changed(",
            ),
            (
                include_str!("provider_settings.rs"),
                "set_provider_gateway_url",
                "inputs_changed(",
            ),
            (
                include_str!("provider_settings.rs"),
                "set_provider_azure_api_version",
                "credentials_changed(",
            ),
            (
                include_str!("credential_detection.rs"),
                "set_jetbrains_ide_path",
                "inputs_changed(",
            ),
            (
                include_str!("settings.rs"),
                "update_settings",
                "clear_changed_inputs(",
            ),
            (
                include_str!("claude_accounts.rs"),
                "claude_account_save_current",
                "credentials_changed(",
            ),
            (
                include_str!("claude_accounts.rs"),
                "claude_account_remove",
                "credentials_changed(",
            ),
            (
                include_str!("codex_accounts.rs"),
                "codex_account_remove",
                "credentials_changed(",
            ),
            (
                include_str!("system.rs"),
                "run_copilot_device_login",
                "credentials_changed(",
            ),
            (
                include_str!("providers.rs"),
                "refresh_provider",
                "refresh_result_is_current(",
            ),
            (
                include_str!("providers.rs"),
                "refresh_provider",
                "reload_if_saved_since(save_count)",
            ),
        ];
        for (source, name, needle) in rows {
            let start = source
                .find(&format!("fn {name}("))
                .unwrap_or_else(|| panic!("{name} not found"));
            let body = &source[start..];
            let end = body.find("\n}").unwrap_or(body.len());
            assert!(body[..end].contains(needle), "{name} must call {needle}");
        }
        // Removal can fail after it deleted the fetched login, so nothing may
        // return between the removal and the credentials change.
        let accounts = include_str!("codex_accounts.rs");
        let removal = accounts
            .find(".remove_managed_files_if_owned(")
            .expect("removal call");
        let until_change = &accounts[removal..];
        let until_change = &until_change[..until_change
            .find("credentials_changed(")
            .expect("credentials change")];
        for line in until_change.lines().map(str::trim) {
            let returns =
                !line.starts_with("//") && (line.contains('?') || line.contains("return"));
            assert!(!returns, "{line}");
        }
        let login = include_str!("system.rs");
        let start = login.find("fn run_cli_provider_login(").expect("login fn");
        let body = &login[start..];
        let end = body.find("\n}").unwrap_or(body.len());
        assert!(body[..end].contains("credentials_changed(app, ProviderId::Kiro)"));
    }
}
