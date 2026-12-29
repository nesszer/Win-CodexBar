use super::credential_alerts::{self, FetchAttempt};
use super::provider_refresh::{
    ProviderRefreshCompletion, ProviderRefreshReservation, complete_provider_refresh,
    record_provider_refresh_result, reserve_provider_refresh, unpinned_refresh_ids,
};
use super::warning_identity::WarningIdentity;
use super::*;
use chrono::{Local, Utc};
use codexbar::core::{
    HookUsageWindow, ProviderPlanObservation, RefreshInteraction, scope_refresh_interaction,
};
use codexbar::notifications::{LimitResetObservation, LimitResetSample, WarningScope};
use codexbar::refresh_slots::{SlotRelease, run_with_slot};
use serde::Serialize;
use std::sync::Arc;

pub(crate) mod cli_usage_cache;
mod fetch_context;
mod notify;
mod reset_backfill;

#[cfg(test)]
pub(crate) use fetch_context::provider_cookie_domain;
pub(crate) use fetch_context::{build_fetch_context, provider_fetch_timeout};
#[cfg(test)]
pub(super) use notify::limit_reset_sample;
pub(super) use notify::quota_notification_account_identity;
use notify::update_tray_and_notifications;

const MAX_CONCURRENT_PROVIDER_FETCHES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RefreshScope {
    AllEnabled,
    AutoResume,
}

impl RefreshScope {
    fn provider_ids(self, settings: &Settings, enabled_ids: &[ProviderId]) -> Vec<ProviderId> {
        match self {
            Self::AllEnabled => enabled_ids.to_vec(),
            Self::AutoResume => crate::auto_resume::enabled_provider_ids(settings),
        }
    }

    fn refresh_account_lanes(self) -> bool {
        matches!(self, Self::AllEnabled)
    }

    /// Upstream polls status pages from its full and per-provider refreshes
    /// (`UsageStore.swift:842`). The 60-second auto-resume probe is
    /// Windows-only, so it must not add status rounds of its own.
    fn polls_status(self) -> bool {
        matches!(self, Self::AllEnabled)
    }

    /// Whether a refresh with no providers to fetch still emits
    /// `refresh-complete`. Disabling the last enabled provider supersedes the
    /// running batch, which never emits `refresh-complete` for its
    /// `refresh-started`; the follow-up full refresh finds no providers, so it
    /// ends that batch in the UI instead. The 60-second auto-resume probe has
    /// an empty list whenever auto-resume is off and stays silent.
    ///
    /// The event is sent only while `current_generation` still equals the
    /// generation the refresh read before loading settings. A stale empty
    /// refresh (the user re-enabled a provider after it read the settings)
    /// must not end the newer batch's `refresh-started` in the UI.
    ///
    /// With no providers enabled, every timer tick and every stale-gated
    /// flyout open also takes this path, so each one emits
    /// `refresh-complete` 0/0. Today's listeners only reset busy state or
    /// re-read data, so this is harmless; a new listener with side effects
    /// must tolerate repeated 0/0 events.
    fn reports_empty_refresh(self, expected_generation: u64, current_generation: u64) -> bool {
        matches!(self, Self::AllEnabled) && expected_generation == current_generation
    }
}

/// Account changes supersede the old identity's cache and any in-flight batch.
pub(crate) fn invalidate_account_usage(
    state: &mut AppState,
    id: ProviderId,
) -> ProviderUsageSnapshot {
    state.provider_refresh_generation = state.provider_refresh_generation.wrapping_add(1);
    state.is_refreshing = false;
    state.provider_refresh_started_at = None;
    super::provider_refresh::invalidate_provider_credentials(state, id);
    let pending = ProviderUsageSnapshot::from_error(
        id,
        instantiate_provider(id).metadata(),
        format!("Account changed. Refreshing {} usage…", id.display_name()),
        codexbar::core::ProviderStateKind::Unknown,
    );
    state.provider_cache.push(pending.clone());
    pending
}

pub(crate) fn upsert_provider_cache(
    cache: &mut Vec<ProviderUsageSnapshot>,
    snapshot: ProviderUsageSnapshot,
) {
    if let Some(existing) = cache
        .iter_mut()
        .find(|existing| existing.provider_id == snapshot.provider_id)
    {
        *existing = snapshot;
    } else {
        cache.push(snapshot);
    }
}

/// Drop cached snapshots for providers that are no longer enabled.
pub(crate) fn prune_provider_cache_to_enabled(
    cache: &mut Vec<ProviderUsageSnapshot>,
    enabled_ids: &[ProviderId],
) {
    cache.retain(|snapshot| {
        enabled_ids
            .iter()
            .any(|id| id.cli_name() == snapshot.provider_id)
    });
}

/// Invalidate in-flight publish work and remove disabled providers from cache.
///
/// Also clears the refresh lock so a follow-up force refresh can start immediately
/// (otherwise `reserve_provider_refresh` no-ops while a superseded batch still holds
/// `is_refreshing`, and newly enabled providers never get a replacement run).
pub(crate) fn invalidate_provider_refresh_and_prune_disabled(
    state: &tauri::State<'_, Mutex<AppState>>,
    enabled_ids: &[ProviderId],
) -> Result<(), String> {
    let mut guard = state.lock().map_err(|e| e.to_string())?;
    guard.provider_refresh_generation = guard.provider_refresh_generation.wrapping_add(1);
    guard.is_refreshing = false;
    guard.provider_refresh_started_at = None;
    prune_provider_cache_to_enabled(&mut guard.provider_cache, enabled_ids);
    // Drop transient-failure counters for providers that left the enabled set.
    guard
        .transient_provider_failure_counts
        .retain(|id, _| enabled_ids.contains(id));
    guard
        .last_good_owners
        .retain(|id, _| enabled_ids.contains(id));
    guard
        .provider_cache_updated_at_by_provider
        .retain(|id, _| enabled_ids.contains(id));
    guard.auto_resume.clear_disabled(enabled_ids);
    Ok(())
}

pub(crate) fn is_current_provider_refresh_generation(guard: &AppState, generation: u64) -> bool {
    guard.provider_refresh_generation == generation
}

/// Core refresh logic, usable from both the Tauri command and tray menu actions.
pub(crate) async fn do_refresh_providers(app: &tauri::AppHandle) -> Result<(), String> {
    do_refresh_providers_with_outcome(app).await.map(|_| ())
}

pub(crate) async fn do_refresh_providers_with_outcome(
    app: &tauri::AppHandle,
) -> Result<ProviderRefreshOutcome, String> {
    do_refresh_providers_with_policy(app, true, RefreshScope::AllEnabled).await
}

pub(crate) async fn do_refresh_providers_if_stale(app: &tauri::AppHandle) -> Result<(), String> {
    do_refresh_providers_with_policy(app, false, RefreshScope::AllEnabled)
        .await
        .map(|_| ())
}

/// Refresh only enabled providers with the opt-in exact-session watcher. This
/// keeps a 60-second resume probe from shortening or repeating unrelated
/// provider work.
pub(crate) async fn do_refresh_auto_resume_providers_if_stale(
    app: &tauri::AppHandle,
) -> Result<(), String> {
    do_refresh_providers_with_policy(app, false, RefreshScope::AutoResume)
        .await
        .map(|_| ())
}

/// Ends a published batch. `refresh-complete` is sent even if `publish` fails,
/// and under the state lock only while no newer batch is running, so it cannot
/// end that batch's spinner.
fn finish_published_refresh(
    state: &Mutex<AppState>,
    publish: impl FnOnce() -> Result<(), String>,
    emit_complete: impl FnOnce(),
) -> Result<(), String> {
    let published = publish();
    {
        let guard = state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if !guard.is_refreshing {
            emit_complete();
        }
    }
    published
}

async fn do_refresh_providers_with_policy(
    app: &tauri::AppHandle,
    force: bool,
    scope: RefreshScope,
) -> Result<ProviderRefreshOutcome, String> {
    let state = app.state::<Mutex<AppState>>();
    let (expected_generation, credential_epochs) = {
        let guard = state.lock().map_err(|e| e.to_string())?;
        (
            guard.provider_refresh_generation,
            guard.provider_credential_epochs.clone(),
        )
    };
    let settings = Settings::load();
    let enabled_ids = settings.get_enabled_provider_ids();
    let refresh_ids = scope.provider_ids(&settings, &enabled_ids);
    if let Ok(mut guard) = state.lock() {
        guard
            .notification_manager
            .retire_credential_episodes_except(&enabled_ids);
    }
    if refresh_ids.is_empty() {
        // Emit under the lock, so a newer batch cannot reserve and start between
        // the check and the event. A poisoned lock skips the event rather than
        // risk ending a newer batch.
        if let Ok(guard) = state.lock()
            && scope.reports_empty_refresh(expected_generation, guard.provider_refresh_generation)
        {
            events::emit_refresh_complete(app, 0, 0);
        }
        return Ok(ProviderRefreshOutcome::Skipped {
            reason: ProviderRefreshSkipReason::NoEnabledProviders,
        });
    }

    let inputs = ProviderRefreshInputs::load(settings, enabled_ids);
    let (refresh_ids, reservation) = {
        let mut guard = state.lock().map_err(|e| e.to_string())?;
        let refresh_ids = unpinned_refresh_ids(&guard, force, &refresh_ids);
        let reservation =
            reserve_provider_refresh(&mut guard, force, &refresh_ids, expected_generation);
        (refresh_ids, reservation)
    };
    let generation = match reservation {
        ProviderRefreshReservation::Reserved { generation } => generation,
        ProviderRefreshReservation::Skipped(reason) => {
            // Settings or account identity changed while inputs were loading,
            // another batch owns the refresh, or the cache is already fresh.
            return Ok(ProviderRefreshOutcome::Skipped { reason });
        }
    };
    if scope.polls_status() {
        crate::status_poller::spawn_poll(app, &inputs.settings, &refresh_ids, force);
    }

    // Ensure cache only contains currently enabled providers for this generation.
    if scope == RefreshScope::AllEnabled
        && let Ok(mut guard) = state.lock()
        && is_current_provider_refresh_generation(&guard, generation)
    {
        prune_provider_cache_to_enabled(&mut guard.provider_cache, &inputs.enabled_ids);
    }

    // A batch superseded before this point never emits `refresh-complete`, so it
    // must not start the spinner either. Emit under the lock, so an empty refresh
    // cannot report completion between the check and the event.
    if let Ok(guard) = state.lock()
        && is_current_provider_refresh_generation(&guard, generation)
    {
        events::emit_refresh_started(
            app,
            refresh_ids
                .iter()
                .map(|id| id.cli_name().to_string())
                .collect(),
        );
    }
    let enabled_count = refresh_ids.len();

    // Non-forced refreshes are automatic (timer, auto-resume, stale-gated launch and
    // poll refreshes). Forced refreshes come from a user action or a follow-up to one.
    let interaction = if force {
        RefreshInteraction::UserInitiated
    } else {
        RefreshInteraction::Background
    };
    let handles = spawn_provider_refreshes(
        app,
        &inputs,
        &refresh_ids,
        generation,
        &credential_epochs,
        scope.refresh_account_lanes(),
        interaction,
    );
    if scope == RefreshScope::AllEnabled {
        super::claude_swap_usage::spawn_background_pool_read(app, &inputs.settings, false);
    }
    for handle in handles {
        let _ = handle.await;
    }

    let completion =
        complete_provider_refresh(&mut *state.lock().map_err(|e| e.to_string())?, generation);
    let error_count = match completion {
        ProviderRefreshCompletion::Published { error_count } => error_count,
        ProviderRefreshCompletion::Superseded { current_generation } => {
            // Superseded by a newer generation (or invalidate). Do not clear UI
            // "refreshing" for dead work or stamp tray from incomplete work.
            return Ok(ProviderRefreshOutcome::Superseded {
                generation,
                current_generation,
            });
        }
    };
    let finished = finish_published_refresh(
        &state,
        || {
            let tray = update_tray_and_notifications(
                app,
                &state,
                &inputs.settings,
                &inputs.token_accounts,
                &credential_epochs,
            );
            cli_usage_cache::publish(&state);
            tray
        },
        || events::emit_refresh_complete(app, enabled_count, error_count),
    );
    crate::auto_refresh::schedule_refresh_enrichment(&inputs.settings);
    finished?;

    Ok(ProviderRefreshOutcome::Published { generation })
}

struct ProviderRefreshInputs {
    settings: Settings,
    enabled_ids: Vec<ProviderId>,
    manual_cookies: ManualCookies,
    api_keys: ApiKeys,
    token_accounts: HashMap<ProviderId, ProviderAccountData>,
    token_accounts_unreadable: bool,
}

impl ProviderRefreshInputs {
    fn load(settings: Settings, enabled_ids: Vec<ProviderId>) -> Self {
        let manual_cookies = ManualCookies::load();
        let api_keys = ApiKeys::load();
        let loaded = TokenAccountStore::new().load();
        let token_accounts_unreadable = loaded.is_err();
        let token_accounts = loaded.unwrap_or_else(|e| {
            tracing::warn!("failed to load token accounts for provider refresh: {e}");
            HashMap::new()
        });

        Self {
            settings,
            enabled_ids,
            manual_cookies,
            api_keys,
            token_accounts,
            token_accounts_unreadable,
        }
    }
}

#[derive(Clone, Copy)]
struct RefreshStamp {
    generation: u64,
    credential_epoch: u64,
}

fn spawn_provider_refreshes(
    app: &tauri::AppHandle,
    inputs: &ProviderRefreshInputs,
    provider_ids: &[ProviderId],
    generation: u64,
    credential_epochs: &std::collections::HashMap<ProviderId, u64>,
    refresh_account_lanes: bool,
    interaction: RefreshInteraction,
) -> Vec<tokio::task::JoinHandle<()>> {
    let mut handles = Vec::with_capacity(provider_ids.len());
    let fetch_permits = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_PROVIDER_FETCHES));

    for id in provider_ids {
        let id = *id;
        let app_handle = app.clone();
        let fetch_permits = Arc::clone(&fetch_permits);
        let mut ctx = build_fetch_context(
            id,
            &inputs.settings,
            &inputs.manual_cookies,
            &inputs.api_keys,
            &inputs.token_accounts,
        );
        codexbar::providers::admit_key_lane(
            id,
            &inputs.settings,
            !inputs.token_accounts_unreadable,
            &mut ctx,
        );
        // Resolved here rather than inside the fetch: forecast history is keyed by
        // account, and the managed-account id is the only discriminator Codex exposes.
        let active_account = inputs
            .settings
            .selected_token_account(id, inputs.token_accounts.get(&id));
        let token_account_id = active_account.map(|account| account.id);
        let token_account_label = active_account.and_then(|account| header_label(&account.label));
        let hooks_enabled = inputs.settings.hooks_enabled;
        let pace_work_days = inputs.settings.weekly_progress_work_days;
        let stamp = RefreshStamp {
            generation,
            credential_epoch: credential_epochs.get(&id).copied().unwrap_or(0),
        };

        let release = if instantiate_provider(id).spawns_cli_child() {
            SlotRelease::Never
        } else {
            SlotRelease::AfterHold
        };
        handles.push(tokio::spawn(async move {
            run_with_slot(fetch_permits, release, move || {
                scope_refresh_interaction(
                    interaction,
                    refresh_provider(
                        app_handle,
                        id,
                        ctx,
                        stamp,
                        ActiveTokenAccount {
                            id: token_account_id,
                            label: token_account_label,
                        },
                        hooks_enabled,
                        pace_work_days,
                    ),
                )
            })
            .await
            .ok();
        }));
    }

    // ADR 0003 multi-account lanes: when Codex is enabled, refresh every
    // account snapshot (ambient + managed) on the same cycle, bounded by the
    // shared fetch semaphore. The ambient account still publishes the single
    // "codex" provider snapshot used by tray/menu; the lanes fill the account
    // snapshot store consumed by the Settings accounts panel.
    if refresh_account_lanes && provider_ids.contains(&ProviderId::Codex) {
        let app_handle = app.clone();
        let fetch_permits = Arc::clone(&fetch_permits);
        handles.push(tokio::spawn(async move {
            super::codex_accounts::refresh_codex_account_lanes(
                app_handle,
                fetch_permits,
                generation,
            )
            .await;
        }));
    }

    if refresh_account_lanes && provider_ids.contains(&ProviderId::Claude) {
        let app_handle = app.clone();
        let permits = Arc::clone(&fetch_permits);
        handles.push(tokio::spawn(async move {
            super::refresh_claude_account_lanes(app_handle, permits, generation).await;
        }));
    }

    handles
}

/// The active token account a refresh runs under: its id scopes forecast
/// history; its label is header display only.
struct ActiveTokenAccount {
    id: Option<uuid::Uuid>,
    label: Option<String>,
}

/// A token-account label fit for the card header, or `None` when blank.
fn header_label(label: &str) -> Option<String> {
    let label = label.trim();
    (!label.is_empty()).then(|| label.to_string())
}

async fn refresh_provider(
    app: tauri::AppHandle,
    id: ProviderId,
    ctx: FetchContext,
    stamp: RefreshStamp,
    token_account: ActiveTokenAccount,
    hooks_enabled: bool,
    pace_work_days: Option<u8>,
) {
    let RefreshStamp {
        generation,
        credential_epoch,
    } = stamp;
    let (mut snapshot, account_identity, retention, fresh_usage, reset_credits, upcoming_reset) =
        fetch_provider_snapshot(id, ctx, token_account.id, pace_work_days).await;
    snapshot.account_label = token_account.label;
    let token_account_id = token_account.id;
    let fresh_snapshot = snapshot.error.is_none();
    let fresh_usage = fresh_usage.filter(|_| fresh_snapshot);
    // Captured before last-good preservation can swap in a cached snapshot.
    let fetch_attempt = FetchAttempt::of(&snapshot);

    // Loaded after the fetch, so a toggle changed while the request was in flight
    // takes effect, and before the lock, so nothing waits on the settings file.
    let save_count = Settings::save_count();
    let settings = Settings::load();
    let state = app.state::<Mutex<AppState>>();
    let mut account_usage_to_persist: Option<CacheSnapshot> = None;
    let published = if let Ok(mut guard) = state.lock() {
        if !super::provider_refresh::refresh_result_is_current(
            &guard,
            id,
            generation,
            credential_epoch,
        ) {
            tracing::debug!(
                provider = id.cli_name(),
                generation,
                current = guard.provider_refresh_generation,
                credential_epoch,
                "dropping provider refresh result superseded by generation or changed credentials"
            );
            None
        } else {
            let snapshot = preserve_last_good_transient_failure_with_policy(
                &mut guard,
                id,
                snapshot,
                retention.policy,
                &retention.failure_ownership,
            );
            if fresh_snapshot {
                record_last_good_owner(&mut guard, id, retention.fresh_owner);
            }
            // F6 (upstream 0.48.0): backfill missing reset timestamps from the
            // cached snapshot before persisting and publishing.
            let cached = guard
                .provider_cache
                .iter()
                .find(|c| c.provider_id == snapshot.provider_id && c.error.is_none())
                .cloned();
            let mut snapshot = snapshot;
            reset_backfill::codex_reset_backfill(&mut snapshot, cached.as_ref());
            cli_usage_cache::record_refresh(
                &mut guard.cli_usage_entries,
                id,
                fresh_usage.as_ref(),
                token_account_id.is_some(),
                snapshot.error.is_some(),
            );
            upsert_provider_cache(&mut guard.provider_cache, snapshot.clone());
            record_provider_refresh_result(&mut guard, id, fresh_snapshot);
            if observe_refresh(&mut guard, id, token_account_id, fresh_snapshot, &snapshot) {
                account_usage_to_persist = Some(snapshot_after_change(&mut guard));
            }
            // Checked again before each notice, so a save made meanwhile applies.
            let settings = settings.reload_if_saved_since(save_count);
            let credential_alerts = match fetch_attempt {
                FetchAttempt::Failed(kind) if kind.needs_sign_in() => {
                    Some(codexbar::notifications::CredentialAlertPolicy::from_settings(&settings))
                }
                _ => None,
            };
            credential_alerts::observe_attempt(
                &mut guard.notification_manager,
                credential_alerts,
                id,
                token_account_id,
                fetch_attempt,
                &snapshot,
                cached.as_ref(),
            );
            let settings = settings.reload_if_saved_since(save_count);
            // Codex reset-credit expiry notices. Only a fresh, successful fetch that
            // carries credits can post one; the receipts keep repeats silent.
            if let (true, Some(observation)) = (fresh_snapshot, reset_credits.as_ref()) {
                guard
                    .notification_manager
                    .observe_reset_credits(id, observation, &settings);
            }
            let settings = settings.reload_if_saved_since(save_count);
            // Upcoming weekly-reset warnings (upstream #4849): the provider
            // attaches the observation to its fetch result; warn 24 h and 1 h
            // before the boundary while quota is unused. Only a fresh
            // snapshot can move the boundary; the owner key matches the reset
            // detector's, and receipts commit only after the toast shows.
            if let (true, Some(weekly)) = (fresh_snapshot, upcoming_reset) {
                let label = snapshot
                    .account_label
                    .as_deref()
                    .filter(|label| !label.trim().is_empty())
                    .or(snapshot.account_email.as_deref())
                    .filter(|label| !label.trim().is_empty())
                    .or(snapshot.account_organization.as_deref());
                let account = WarningIdentity::new(
                    id,
                    &snapshot.source_label,
                    snapshot.account_email.as_deref(),
                    snapshot.account_organization.as_deref(),
                    token_account_id,
                )
                .limit_reset_account(label, settings.hide_personal_info);
                guard.notification_manager.observe_upcoming_reset(
                    id,
                    Some(weekly),
                    account.as_ref(),
                    &settings,
                    Utc::now(),
                );
            }
            // Emit while still holding the state lock so an old result can never
            // be delivered after the pending card of a newer credential change.
            events::emit_provider_updated(&app, &snapshot, &settings);
            Some(snapshot)
        }
    } else {
        None
    };
    if let Some(cache) = account_usage_to_persist {
        persist(&cache);
    }

    if let Some(snapshot) = published
        && fresh_snapshot
    {
        dispatch_usage_updated_hook(
            hooks_enabled,
            id,
            &snapshot,
            account_identity.as_deref(),
            token_account_id,
        );
        crate::auto_resume::observe_fresh_snapshot(
            &app,
            id,
            &snapshot,
            token_account_id,
            account_identity.as_deref(),
            credential_epoch,
        )
        .await;
    }
}

/// Publish the current successful snapshot to opt-in external hooks. The event
/// carries both quota windows in one payload and is rate-limited per provider
/// account so periodic refreshes cannot create a hook storm.
fn dispatch_usage_updated_hook(
    hooks_enabled: bool,
    provider: ProviderId,
    snapshot: &ProviderUsageSnapshot,
    account_identity: Option<&str>,
    token_account_id: Option<uuid::Uuid>,
) {
    if !hooks_enabled {
        return;
    }
    let settings = Settings::load();
    let account = if settings.hide_personal_info {
        None
    } else {
        account_identity
            .map(str::trim)
            .filter(|identity| !identity.is_empty())
    };
    let rate_limit_scope = quota_notification_account_identity(snapshot, token_account_id);
    let rate_limit_scope = if rate_limit_scope.is_empty() {
        None
    } else {
        Some(format!("provider-account:{rate_limit_scope}"))
    };
    let (primary, secondary, plan) = usage_updated_hook_inputs(snapshot);
    codexbar::core::dispatch_usage_updated_hook(
        hooks_enabled,
        provider.cli_name(),
        &primary,
        secondary.as_ref(),
        account,
        plan.as_ref(),
        rate_limit_scope,
    );
}

/// Quota windows and plan provenance for the usage_updated hook. Split out of
/// the dispatch so tests can check that the plan reaches the hook inputs.
fn usage_updated_hook_inputs(
    snapshot: &ProviderUsageSnapshot,
) -> (
    HookUsageWindow,
    Option<HookUsageWindow>,
    Option<ProviderPlanObservation>,
) {
    let primary = HookUsageWindow {
        used_percent: snapshot.primary.used_percent,
        window_minutes: snapshot.primary.window_minutes,
        resets_at: snapshot.primary.resets_at.clone(),
        is_informational: snapshot.primary.is_informational,
    };
    let secondary = snapshot.secondary.as_ref().map(|window| HookUsageWindow {
        used_percent: window.used_percent,
        window_minutes: window.window_minutes,
        resets_at: window.resets_at.clone(),
        is_informational: window.is_informational,
    });
    (primary, secondary, snapshot.plan_observation.clone())
}

#[cfg(test)]
pub(super) fn preserve_last_good_transient_failure(
    guard: &mut AppState,
    id: ProviderId,
    snapshot: ProviderUsageSnapshot,
    error: &codexbar::core::ProviderError,
) -> ProviderUsageSnapshot {
    let policy = instantiate_provider(id).last_good_failure_policy_for_error(error);
    preserve_last_good_transient_failure_with_policy(
        guard,
        id,
        snapshot,
        Some(policy),
        &error.failure_ownership(),
    )
}

/// Remember which live session produced the fresh snapshot now cached for
/// `id`, or forget any earlier owner when the fresh snapshot has none.
pub(super) fn record_last_good_owner(
    guard: &mut AppState,
    id: ProviderId,
    owner: Option<codexbar::core::LastGoodOwner>,
) {
    match owner {
        Some(owner) => {
            guard.last_good_owners.insert(id, owner);
        }
        None => {
            guard.last_good_owners.remove(&id);
        }
    }
}

fn preserve_last_good_transient_failure_with_policy(
    guard: &mut AppState,
    id: ProviderId,
    snapshot: ProviderUsageSnapshot,
    policy: Option<codexbar::core::LastGoodFailurePolicy>,
    ownership: &codexbar::core::FailureOwnership,
) -> ProviderUsageSnapshot {
    use codexbar::core::LastGoodFailurePolicy as Policy;

    let policy = policy.unwrap_or(Policy::Replace);
    // A failure tied to a live session may keep only a snapshot that the same
    // session produced. Anything else shows the error.
    if snapshot.error.is_none()
        || policy == Policy::Replace
        || !ownership.allows_retention(guard.last_good_owners.get(&id))
    {
        guard.transient_provider_failure_counts.remove(&id);
        return snapshot;
    }

    let Some(mut previous) = guard
        .provider_cache
        .iter()
        .find(|cached| cached.provider_id == id.cli_name() && cached.error.is_none())
        .cloned()
    else {
        return snapshot;
    };
    previous
        .display_details
        .retain(|row| row.hides_at.is_none_or(|at| at > Utc::now()));
    // Preserved quota remains useful for display, but the failed current
    // attempt cannot prove that Claude CLI is available for account actions.
    previous.has_successful_claude_cli_quota = false;
    // The retained snapshot is shown because this quota refresh failed, so the
    // card dims its quota bars (the error text is cleared on this path).
    previous.quota_refresh_failed = true;

    let count = guard
        .transient_provider_failure_counts
        .entry(id)
        .or_insert(0);
    let preserve = match policy {
        Policy::Preserve => true,
        Policy::PreserveOnce | Policy::PreserveOnceThenSurface if *count == 0 => {
            *count = 1;
            true
        }
        Policy::PreserveOnce | Policy::PreserveOnceThenSurface => {
            *count = count.saturating_add(1);
            false
        }
        Policy::Replace => false,
    };
    if preserve {
        tracing::warn!(
            provider = id.cli_name(),
            error = snapshot.error.as_deref().unwrap_or_default(),
            "preserving last good provider snapshot after transient failure"
        );
        return previous;
    }
    if policy == Policy::PreserveOnceThenSurface {
        previous.error = snapshot.error;
        previous.error_state = snapshot.error_state;
        previous.fetch_duration_ms = snapshot.fetch_duration_ms;
        return previous;
    }
    snapshot
}

/// What a refresh tells the shell about keeping or replacing the last good
/// snapshot.
#[derive(Default)]
struct RefreshRetention {
    /// Failure handling when a prior good snapshot exists.
    policy: Option<codexbar::core::LastGoodFailurePolicy>,
    /// Session the failed request belonged to, when the provider can tell.
    failure_ownership: codexbar::core::FailureOwnership,
    /// Session that produced a fresh snapshot.
    fresh_owner: Option<codexbar::core::LastGoodOwner>,
}

async fn fetch_provider_snapshot(
    id: ProviderId,
    ctx: FetchContext,
    token_account_id: Option<uuid::Uuid>,
    pace_work_days: Option<u8>,
) -> (
    ProviderUsageSnapshot,
    Option<String>,
    RefreshRetention,
    Option<codexbar::core::UsageSnapshot>,
    Option<codexbar::core::ResetCreditsObservation>,
    Option<codexbar::core::UpcomingResetWeekly>,
) {
    let provider = instantiate_provider(id);
    let metadata = provider.metadata().clone();
    let started = std::time::Instant::now();

    let outcome = tokio::time::timeout(
        provider_fetch_timeout(id, &ctx),
        codexbar::browser::choice::scoped_for(id, provider.fetch_usage(&ctx)),
    )
    .await
    .unwrap_or_else(|_| Err(codexbar::core::ProviderError::Timeout));
    let (mut snapshot, account_identity, retention, fresh_usage, reset_credits, upcoming_reset) =
        match outcome {
            Ok(result) => {
                let account_identity = result.account_identity().map(ToOwned::to_owned);
                (
                    ProviderUsageSnapshot::from_fetch_result(
                        id,
                        &metadata,
                        &result,
                        token_account_id,
                        pace_work_days,
                    ),
                    account_identity,
                    RefreshRetention {
                        fresh_owner: result.last_good_owner.clone(),
                        ..RefreshRetention::default()
                    },
                    Some(result.usage),
                    result.reset_credits,
                    result.upcoming_reset,
                )
            }
            Err(e) => (
                ProviderUsageSnapshot::from_error(
                    id,
                    &metadata,
                    codexbar::logging::safe_error_message(&e),
                    provider.error_state_kind(&e),
                ),
                None,
                RefreshRetention {
                    policy: Some(provider.last_good_failure_policy_for_error(&e)),
                    failure_ownership: e.failure_ownership(),
                    fresh_owner: None,
                },
                None,
                None,
                None,
            ),
        };

    record_provider_fetch_duration(id, &mut snapshot, started);
    (
        snapshot,
        account_identity,
        retention,
        fresh_usage,
        reset_credits,
        upcoming_reset,
    )
}

fn record_provider_fetch_duration(
    id: ProviderId,
    snapshot: &mut ProviderUsageSnapshot,
    started: std::time::Instant,
) {
    let fetch_duration_ms = started.elapsed().as_millis();
    snapshot.fetch_duration_ms = Some(fetch_duration_ms);
    if fetch_duration_ms > 5_000 {
        tracing::warn!(
            provider = id.cli_name(),
            fetch_duration_ms,
            "slow provider refresh"
        );
    }
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct DeepSeekPricingStatus {
    pub period: &'static str,
    pub current_local_time: String,
    pub next_transition_local_time: Option<String>,
    pub effective_local_time: String,
}

#[tauri::command]
pub fn get_deepseek_pricing_status(
    state: tauri::State<'_, Mutex<AppState>>,
) -> Option<DeepSeekPricingStatus> {
    let settings = Settings::load();
    if !settings.enabled_providers.contains("deepseek") {
        return None;
    }
    let now = Utc::now();
    let schedule = codexbar::providers::deepseek::pricing::status_at(now);
    let period = match schedule.period {
        codexbar::providers::deepseek::pricing::PricingPeriod::Standard => "standard",
        codexbar::providers::deepseek::pricing::PricingPeriod::Peak => "peak",
        codexbar::providers::deepseek::pricing::PricingPeriod::OffPeak => "offPeak",
    };
    if let Ok(mut app_state) = state.lock() {
        app_state
            .notification_manager
            .notify_pricing_transition(period, &settings);
    }
    let local = |instant: chrono::DateTime<Utc>| {
        instant
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S %Z")
            .to_string()
    };
    Some(DeepSeekPricingStatus {
        period,
        current_local_time: Local::now().format("%Y-%m-%d %H:%M:%S %Z").to_string(),
        next_transition_local_time: schedule.next_transition.map(local),
        effective_local_time: local(codexbar::providers::deepseek::pricing::EFFECTIVE_AT),
    })
}

#[tauri::command]
pub async fn refresh_providers(app: tauri::AppHandle) -> Result<(), String> {
    do_refresh_providers(&app).await
}

#[tauri::command]
pub async fn refresh_providers_if_stale(app: tauri::AppHandle) -> Result<(), String> {
    do_refresh_providers_if_stale(&app).await
}

#[tauri::command]
pub fn get_cached_providers(
    state: tauri::State<'_, Mutex<AppState>>,
) -> Vec<ProviderUsagePresentationSnapshot> {
    let snapshots = state
        .lock()
        .map(|guard| guard.provider_cache.clone())
        .unwrap_or_default();
    let settings = Settings::load();

    snapshots
        .into_iter()
        .map(|mut snapshot| {
            snapshot
                .display_details
                .retain(|row| row.hides_at.is_none_or(|at| at > Utc::now()));
            ProviderUsagePresentationSnapshot::new(snapshot, &settings)
        })
        .collect()
}

#[cfg(test)]
mod refresh_scope_tests {
    use super::RefreshScope;

    #[test]
    fn only_full_refreshes_poll_status_pages() {
        assert!(RefreshScope::AllEnabled.polls_status());
        assert!(!RefreshScope::AutoResume.polls_status());
    }

    #[test]
    fn only_full_refreshes_report_an_empty_provider_list() {
        assert!(RefreshScope::AllEnabled.reports_empty_refresh(7, 7));
        assert!(!RefreshScope::AutoResume.reports_empty_refresh(7, 7));
    }

    #[test]
    fn a_superseded_empty_refresh_stays_silent() {
        assert!(!RefreshScope::AllEnabled.reports_empty_refresh(7, 8));
        assert!(!RefreshScope::AutoResume.reports_empty_refresh(7, 8));
    }
}
#[cfg(test)]
mod usage_updated_hook_tests {
    use super::*;
    use codexbar::core::PlanSource;

    #[test]
    fn hook_inputs_carry_plan_provenance_but_not_the_display_label() {
        let observed = ProviderUsageSnapshot {
            plan_observation: ProviderPlanObservation::new(
                Some("pro"),
                PlanSource::UsageResponse,
                chrono::Utc::now(),
            ),
            ..Default::default()
        };
        let (_, _, plan) = usage_updated_hook_inputs(&observed);
        assert_eq!(plan, observed.plan_observation);
        assert_eq!(
            plan.as_ref().map(|plan| plan.raw_plan.as_str()),
            Some("pro")
        );

        let labelled = ProviderUsageSnapshot {
            plan_name: Some("ChatGPT Pro".to_string()),
            ..Default::default()
        };
        let (_, _, plan) = usage_updated_hook_inputs(&labelled);
        assert!(plan.is_none());
    }
}

#[cfg(test)]
mod finish_refresh_tests {
    use super::*;

    #[test]
    fn a_tray_error_still_emits_complete_and_is_returned() {
        let state = Mutex::new(AppState::new());
        let emitted = std::cell::Cell::new(false);
        let result = finish_published_refresh(&state, || Err("tray".into()), || emitted.set(true));
        assert!(emitted.get());
        assert_eq!(result, Err("tray".to_string()));
    }

    #[test]
    fn a_newer_running_batch_keeps_its_spinner() {
        let state = Mutex::new(AppState::new());
        let emitted = std::cell::Cell::new(false);
        let result = finish_published_refresh(
            &state,
            || {
                state.lock().unwrap().is_refreshing = true;
                Ok(())
            },
            || emitted.set(true),
        );
        assert_eq!(result, Ok(()));
        assert!(!emitted.get());
    }

    #[test]
    fn complete_is_emitted_while_holding_the_state_lock() {
        let state = Mutex::new(AppState::new());
        let ran = std::cell::Cell::new(false);
        let result = finish_published_refresh(
            &state,
            || Ok(()),
            || {
                assert!(state.try_lock().is_err());
                ran.set(true);
            },
        );
        assert_eq!(result, Ok(()));
        assert!(ran.get());
    }
}

#[cfg(test)]
mod predictive_warning_tests;
