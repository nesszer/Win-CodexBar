//! Live provider data for the GPUI shell: the same codexbar refresh the Tauri
//! shell runs (settings, stored cookies, API keys, token accounts, the one
//! provider factory, per-provider timeout), turned straight into the panel
//! model without the webview bridge. Ports the card-lane pace, daily targets
//! and monthly-limit blocks of commands/bridge.rs; forecasts live in Settings.
//! Also carries what credential alerts and warning identity need: the typed
//! failure kind (`error_state`), the token-account id of the active account and
//! the account organization. Fetch errors keep their `ProviderStateKind`
//! instead of collapsing to a string.
//! Ported: Tauri's last-good fallback. A failed refresh keeps the previous good
//! snapshot (rows and live detail) when the failure's policy and ownership allow
//! it, and marks the provider stale (model::is_stale). The failure text shows
//! only when nothing is retained.
//! Ported: per-account Codex lanes. After the Codex fetch, each stored account
//! fetches its own snapshot as Tauri's background refresh does (60 s cap, four
//! at once). The needs-auth flag and last good snapshot go to the
//! `model::codex_lane_needs_auth` registry, which codex_accounts.rs reads.
//! Not ported: lane snapshots are not saved to the snapshot store, so a restart
//! drops them until the next refresh.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use codexbar::codex_accounts::{
    AccountStore, AccountUsageSnapshot, CodexAccount, CodexAccountApi, CodexAccountManager,
};
use codexbar::core::{
    AccountList, BlockedWindows, FailureOwnership, FetchContext, LastGoodFailurePolicy,
    LastGoodOwner, PaceStage, PlanUtilizationHistoryEntry, PlanUtilizationSeriesHistory,
    PlanUtilizationSeriesName, ProviderFetchResult, ProviderId, ProviderStateKind,
    QuotaBurndownModel, RateWindow as CoreWindow, RefreshInteraction, UsagePace,
    load_persisted_history, record_provider_windows, scope_refresh_interaction,
};
use codexbar::providers::{
    account_lists_for, build_fetch_context, instantiate_provider, records_quota_burndown,
};
use codexbar::refresh_slots::{SlotRelease, run_with_slot};
use codexbar::settings::{ApiKeys, ManualCookies, Settings};
use futures::future::BoxFuture;
use futures::stream::{FuturesUnordered, StreamExt};

use crate::model::{self, Lane, Pace, Provider, RateWindow};

const SESSION_FALLBACK_MINUTES: u32 = 300;
const WEEKLY_FALLBACK_MINUTES: u32 = 10_080;
/// Same bound as the Tauri refresh engine (MAX_CONCURRENT_PROVIDER_FETCHES).
const MAX_CONCURRENT: usize = 8;
/// Codex account lanes fetched at once.
const MAX_CONCURRENT_CODEX_LANES: usize = 4;
/// Same bound as the Tauri refresh engine (DEFAULT_FETCH_TIMEOUT_SECONDS) for each Codex lane.
const CODEX_LANE_TIMEOUT_SECONDS: u64 = 60;

pub(crate) fn stage_str(stage: PaceStage) -> &'static str {
    match stage {
        PaceStage::OnTrack => "on_track",
        PaceStage::SlightlyAhead => "slightly_ahead",
        PaceStage::Ahead => "ahead",
        PaceStage::FarAhead => "far_ahead",
        PaceStage::SlightlyBehind => "slightly_behind",
        PaceStage::Behind => "behind",
        PaceStage::FarBehind => "far_behind",
    }
}

/// Mirrors fetch_context.rs in the Tauri shell.
fn fetch_timeout(id: ProviderId, ctx: &FetchContext) -> Duration {
    id.fetch_timeout(ctx.optional_details_enabled, ctx.web_timeout)
}

/// pace.rs \`WindowPaceSnapshot::for_lane\` for card lanes.
fn lane_pace(
    id: ProviderId,
    card: bool,
    w: &CoreWindow,
    default_minutes: u32,
    now: DateTime<Utc>,
    work_days: Option<u8>,
) -> Option<Pace> {
    if w.is_informational {
        return None;
    }
    let capability = id.pace_capability();
    let (pace, reset_window) = if card && capability.supports_reset_window_pace(w, now) {
        (capability.reset_window_pace(w, now, work_days)?, true)
    } else {
        (
            UsagePace::weekly(w, Some(now), default_minutes, work_days)?,
            false,
        )
    };
    Some(Pace {
        stage: stage_str(pace.stage).to_string(),
        delta: pace.delta_percent,
        expected: pace.expected_used_percent,
        actual: pace.actual_used_percent,
        eta: pace.eta_seconds,
        will_last: pace.will_last_to_reset,
        reset_window,
    })
}

/// Bridge `RateWindowSnapshot` for one lane; the row formats the reset text.
fn window(
    id: ProviderId,
    allows_pace: bool,
    w: &CoreWindow,
    pace: Option<Pace>,
    block: Option<Option<DateTime<Utc>>>,
    now: DateTime<Utc>,
) -> RateWindow {
    RateWindow {
        used: w.used_percent,
        remaining: w.remaining_percent(),
        minutes: w.window_minutes.map(f64::from),
        reset: w
            .reset_description
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned),
        resets_at: w.resets_at,
        regenerates: w.reset_regenerates,
        hidden: w.hidden_on_card,
        informational: w.is_informational,
        exhausted: w.is_exhausted(),
        extra_id: None,
        pace,
        description_is_detail: w.description_is_detail,
        usage_known: w.usage_known(),
        daily_target: allows_pace
            .then(|| {
                id.pace_capability()
                    .monthly_daily_target(w, now, &chrono::Local)
            })
            .flatten()
            .map(|t| model::DailyTarget {
                amount: t.amount,
                unit: t.unit,
            }),
        block,
    }
}

pub(crate) fn to_provider(
    id: ProviderId,
    result: Result<ProviderFetchResult, (String, ProviderStateKind)>,
    work_days: Option<u8>,
    now: DateTime<Utc>,
) -> Provider {
    let meta = id.metadata();
    let mut p = Provider {
        hidden_windows: Vec::new(),
        id: id.cli_name().to_string(),
        name: id.display_name().to_string(),
        plan: None,
        email: None,
        updated_at: None,
        error: None,
        pace_authoritative: true,
        windows: Vec::new(),
        source_label: String::new(),
        cost: None,
        error_state: ProviderStateKind::Ready,
        token_account_id: None,
        organization: None,
        account_identity: None,
        balance_text: None,
        balance_label: None,
        has_successful_claude_cli_quota: false,
        retained: false,
        display_details: Vec::new(),
    };
    let result = match result {
        Ok(r) => r,
        Err((message, kind)) => {
            p.error = Some(message);
            p.error_state = kind;
            return p;
        }
    };
    let u = &result.usage;
    p.balance_text = id
        .is_balance_only()
        .then(|| {
            let headline = &u.primary;
            if !headline.is_informational
                && (headline.window_minutes.is_some() || headline.resets_at.is_some())
            {
                return None;
            }
            headline
                .reset_description
                .as_deref()
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        })
        .flatten();
    // tray_presentation::balance_status_label: with no meter in the headline, the
    // first declared balance detail row is the balance (Nous, Meshy).
    if p.balance_text.is_none()
        && u.primary.is_informational
        && let Some(row) = id.balance_display_detail_ids().iter().find_map(|key| {
            result
                .display_details()
                .iter()
                .find(|row| row.id() == *key && !row.value().trim().is_empty())
        })
    {
        p.balance_text = Some(row.value().trim().to_owned());
        p.balance_label = Some(row.title().to_owned());
    }
    let allows = result.pace_authoritative;
    p.pace_authoritative = allows;
    let blocked = BlockedWindows::evaluate(id, u, now);
    let block = |is: bool| is.then_some(blocked.resets_at);
    let lane = |w: &CoreWindow, card: bool, minutes: u32, is_blocked: bool| {
        let pace = allows
            .then(|| lane_pace(id, card, w, minutes, now, work_days))
            .flatten();
        window(id, allows, w, pace, block(is_blocked), now)
    };
    p.source_label = result.source_label.clone();
    p.cost = result
        .cost
        .as_ref()
        .map(crate::usage_spend::CostSnapshotBridge::from_core);
    p.display_details = result
        .display_details()
        .iter()
        .map(model::DisplayDetail::from)
        .collect();
    p.plan = u.login_method.clone();
    p.email = u.account_email.clone();
    p.organization = u.account_organization.clone();
    p.account_identity = result.account_identity().map(str::to_owned);
    p.has_successful_claude_cli_quota = result.has_successful_claude_cli_quota;
    p.updated_at = Some(u.updated_at.timestamp() as f64);
    let primary_label = u
        .primary_label
        .clone()
        .unwrap_or_else(|| meta.session_label.to_string());
    p.windows.push((
        primary_label,
        lane(&u.primary, true, SESSION_FALLBACK_MINUTES, blocked.primary),
        Lane::Primary,
    ));
    if let Some(w) = &u.secondary {
        let label = u
            .secondary_label
            .clone()
            .unwrap_or_else(|| meta.weekly_label.to_string());
        p.windows.push((
            label,
            lane(w, true, WEEKLY_FALLBACK_MINUTES, blocked.secondary),
            Lane::Secondary,
        ));
    }
    if let Some(w) = &u.model_specific {
        p.windows.push((
            "Model-specific".into(),
            lane(w, true, WEEKLY_FALLBACK_MINUTES, blocked.model_specific),
            Lane::Tertiary,
        ));
    }
    if let Some(w) = &u.tertiary {
        p.windows.push((
            "Tertiary".into(),
            lane(w, true, WEEKLY_FALLBACK_MINUTES, blocked.tertiary),
            Lane::Tertiary,
        ));
    }
    for (i, e) in u.extra_rate_windows.iter().enumerate() {
        let is_blocked = blocked.extra.get(i).copied().unwrap_or(false);
        let mut w = lane(&e.window, false, WEEKLY_FALLBACK_MINUTES, is_blocked);
        w.extra_id = Some(e.id.clone());
        p.windows.push((e.title.clone(), w, Lane::Extra));
    }
    (p.hidden_windows, p.windows) = std::mem::take(&mut p.windows)
        .into_iter()
        .partition(|(_, w, _)| w.hidden);
    p
}

const PENDING_PREFIX: &str = "Account changed. Refreshing ";

/// Whether `provider` is the pending card for a credential change, not a fetch result.
pub fn is_pending(provider: &Provider) -> bool {
    provider
        .error
        .as_deref()
        .is_some_and(|error| error.starts_with(PENDING_PREFIX))
}

/// The pending card for an enabled provider whose credentials just changed,
/// matching Tauri's invalidate_account_usage snapshot.
pub fn pending_provider(id: ProviderId) -> Provider {
    let message = format!("{PENDING_PREFIX}{} usage…", id.display_name());
    let now = Utc::now();
    let mut provider = to_provider(id, Err((message, ProviderStateKind::Unknown)), None, now);
    provider.updated_at = Some(now.timestamp() as f64);
    provider
}

/// The last successful fetch per provider cli name. A failed refresh falls back
/// to it (Tauri's last-good snapshot).
#[derive(Clone)]
struct LastGood {
    provider: Provider,
    detail: model::LiveDetail,
    owner: Option<LastGoodOwner>,
    /// Failures in a row already served from this snapshot.
    failures: u32,
}

#[derive(Default)]
struct LastGoodStore {
    entries: HashMap<String, LastGood>,
    epochs: HashMap<ProviderId, u64>,
}

static LAST_GOOD: OnceLock<Mutex<LastGoodStore>> = OnceLock::new();

fn last_good() -> MutexGuard<'static, LastGoodStore> {
    LAST_GOOD
        .get_or_init(|| Mutex::new(LastGoodStore::default()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Snapshot of each provider's credential epoch.
pub fn credential_epochs() -> HashMap<ProviderId, u64> {
    last_good().epochs.clone()
}

/// Bumps `id`'s epoch and drops its last-good snapshot.
pub fn forget_credentials(id: ProviderId) {
    let mut cache = last_good();
    {
        let epoch = cache.epochs.entry(id).or_default();
        *epoch = epoch.wrapping_add(1);
    }
    cache.entries.remove(id.cli_name());
}

/// Whether `id`'s credentials changed since `epochs` was taken.
pub fn superseded(id: ProviderId, epochs: &HashMap<ProviderId, u64>) -> bool {
    let current = last_good().epochs.get(&id).copied().unwrap_or(0);
    current != epochs.get(&id).copied().unwrap_or(0)
}

/// Whether a failed refresh keeps the cached snapshot, given the provider's
/// policy and how many failures in a row it has already covered (Tauri's rule).
fn retain_on_failure(policy: LastGoodFailurePolicy, failures: u32) -> bool {
    match policy {
        LastGoodFailurePolicy::Replace => false,
        LastGoodFailurePolicy::Preserve => true,
        LastGoodFailurePolicy::PreserveOnce | LastGoodFailurePolicy::PreserveOnceThenSurface => {
            failures == 0
        }
    }
}

/// One provider's row and live detail for this round. A failed refresh falls
/// back to the last good snapshot when the failure's policy and ownership allow
/// it. The bool is true when the row is that retained snapshot (stale).
fn settle(
    id: ProviderId,
    fresh: Result<ProviderFetchResult, (String, ProviderStateKind)>,
    failure: Option<(LastGoodFailurePolicy, FailureOwnership)>,
    work_days: Option<u8>,
    now: DateTime<Utc>,
    started_epoch: u64,
) -> Option<(Provider, model::LiveDetail, bool)> {
    let key = id.cli_name().to_string();
    let mut cache = last_good();
    if cache.epochs.get(&id).copied().unwrap_or(0) != started_epoch {
        return None;
    }
    let (message, kind) = match fresh {
        Ok(result) => {
            let owner = result.last_good_owner.clone();
            let detail = live_detail(id, Some(&result), now);
            let provider = to_provider(id, Ok(result), work_days, now);
            let entry = LastGood {
                provider: provider.clone(),
                detail: detail.clone(),
                owner,
                failures: 0,
            };
            cache.entries.insert(key, entry);
            return Some((provider, detail, false));
        }
        Err(e) => e,
    };
    let previous = cache.entries.remove(&key);
    let retained = match (previous, failure) {
        (Some(last), Some((policy, ownership)))
            if ownership.allows_retention(last.owner.as_ref()) =>
        {
            Some((last, policy))
        }
        _ => None,
    };
    match retained {
        Some((mut last, policy)) if retain_on_failure(policy, last.failures) => {
            last.failures += 1;
            let mut provider = last.provider.clone();
            provider.error = None;
            let detail = last.detail.clone();
            cache.entries.insert(key, last);
            Some((provider, detail, true))
        }
        Some((last, LastGoodFailurePolicy::PreserveOnceThenSurface)) => {
            // The failure is shown once: the cached rows with the fresh error.
            let mut provider = last.provider;
            provider.error = Some(message);
            provider.error_state = kind;
            Some((provider, last.detail, true))
        }
        _ => Some((
            to_provider(id, Err((message, kind)), work_days, now),
            model::LiveDetail::default(),
            false,
        )),
    }
}

/// One refresh round, before the UI-thread filter and publish.
#[derive(Default)]
pub struct FetchRound {
    pub rows: Vec<Provider>,
    pub details: Vec<(String, model::LiveDetail)>,
    pub stale: HashSet<String>,
}

/// Outcome of one provider fetch: the result, and the failure policy when it failed.
pub(crate) type FetchOutcome = (
    Result<ProviderFetchResult, (String, ProviderStateKind)>,
    Option<(LastGoodFailurePolicy, FailureOwnership)>,
);

/// One enabled provider's fetch, run on the round's runtime by `settle_round`.
pub(crate) struct ProviderFetch {
    pub id: ProviderId,
    pub account_id: Option<String>,
    pub outcome: BoxFuture<'static, FetchOutcome>,
}

/// Runs the fetches on `rt`. Each provider settles as soon as its fetch ends, and
/// `on_settled` sees it then, in completion order. The returned round keeps settings order.
pub(crate) fn settle_round(
    rt: &tokio::runtime::Runtime,
    fetches: Vec<ProviderFetch>,
    epochs: &HashMap<ProviderId, u64>,
    work_days: Option<u8>,
    now: DateTime<Utc>,
    mut on_settled: impl FnMut(&Provider, &model::LiveDetail, bool),
) -> FetchRound {
    let handles: Vec<_> = fetches
        .into_iter()
        .enumerate()
        .map(|(index, fetch)| (index, fetch.id, fetch.account_id, rt.spawn(fetch.outcome)))
        .collect();
    let mut settled = rt.block_on(async {
        let mut pending: FuturesUnordered<_> =
            handles
                .into_iter()
                .map(|(index, id, account_id, handle)| async move {
                    (index, id, account_id, handle.await)
                })
                .collect();
        let mut settled = Vec::with_capacity(pending.len());
        while let Some((index, id, account_id, joined)) = pending.next().await {
            let (fresh, failure) =
                joined.unwrap_or_else(|e| (Err((e.to_string(), ProviderStateKind::Unknown)), None));
            let started_epoch = epochs.get(&id).copied().unwrap_or(0);
            // Before `settle`, so its burndown includes this reading and the file
            // write happens outside the last-good lock that the UI thread takes.
            if let Ok(result) = &fresh
                && !superseded(id, epochs)
            {
                record_quota_history(id, result, now);
            }
            let Some((mut p, detail, is_stale)) =
                settle(id, fresh, failure, work_days, now, started_epoch)
            else {
                continue;
            };
            p.token_account_id = account_id;
            p.retained = is_stale;
            on_settled(&p, &detail, is_stale);
            settled.push((index, id, p, detail, is_stale));
        }
        settled
    });
    settled.sort_by_key(|(index, ..)| *index);
    let mut round = FetchRound::default();
    for (_, id, p, detail, is_stale) in settled {
        let name = id.cli_name().to_string();
        if is_stale {
            round.stale.insert(name.clone());
        }
        round.details.push((name, detail));
        round.rows.push(p);
    }
    round
}

/// Runs one provider's fetch under the round's permits and timeout.
async fn fetch_one(
    id: ProviderId,
    ctx: FetchContext,
    permits: std::sync::Arc<tokio::sync::Semaphore>,
    interaction: RefreshInteraction,
) -> FetchOutcome {
    let release = if instantiate_provider(id).spawns_cli_child() {
        SlotRelease::Never
    } else {
        SlotRelease::AfterHold
    };
    run_with_slot(permits, release, move || async move {
        // Built only once the slot is held: the web client reads the proxy
        // setting when it is built, and that setting can change while waiting.
        let provider = instantiate_provider(id);
        let fetch = scope_refresh_interaction(
            interaction,
            codexbar::browser::choice::scoped_for(id, provider.fetch_usage(&ctx)),
        );
        let outcome = tokio::time::timeout(fetch_timeout(id, &ctx), fetch)
            .await
            .unwrap_or(Err(codexbar::core::ProviderError::Timeout));
        match outcome {
            Ok(result) => (Ok(result), None),
            Err(e) => {
                let policy = provider.last_good_failure_policy_for_error(&e);
                let ownership = e.failure_ownership();
                let message = codexbar::logging::safe_error_message(&e);
                (Err((message, e.state_kind())), Some((policy, ownership)))
            }
        }
    })
    .await
    .unwrap_or_else(|e| (Err((e.to_string(), ProviderStateKind::Unknown)), None))
}

/// Fetch every enabled provider once. Blocking: run it off the UI thread.
/// Each provider's fetch sees `interaction` as the current one.
pub fn fetch_all(
    epochs: &HashMap<ProviderId, u64>,
    interaction: RefreshInteraction,
    on_settled: impl FnMut(&Provider, &model::LiveDetail, bool),
) -> FetchRound {
    let lane_round = model::next_codex_lane_round();
    let settings = Settings::load();
    let ids = settings.get_enabled_provider_ids();
    let cookies = ManualCookies::load();
    let keys = ApiKeys::load();
    let loaded = codexbar::core::TokenAccountStore::new().load();
    let accounts_unreadable = loaded.is_err();
    let accounts = loaded.unwrap_or_default();
    let work_days = settings.weekly_progress_work_days;
    let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(MAX_CONCURRENT)
        .enable_all()
        .build()
    else {
        return FetchRound::default();
    };
    // Active token-account id per enabled provider, in `ids` order.
    let account_ids: Vec<Option<String>> = ids
        .iter()
        .map(|id| {
            settings
                .selected_token_account(*id, accounts.get(id))
                .map(|a| a.id.to_string())
        })
        .collect();
    let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT));
    let fetches: Vec<ProviderFetch> = ids
        .iter()
        .enumerate()
        .map(|(idx, &id)| {
            let account = settings.selected_token_account(id, accounts.get(&id));
            let mut ctx = build_fetch_context(id, &settings, &cookies, &keys, account);
            codexbar::providers::admit_key_lane(id, &settings, !accounts_unreadable, &mut ctx);
            ProviderFetch {
                id,
                account_id: account_ids[idx].clone(),
                outcome: Box::pin(fetch_one(id, ctx, permits.clone(), interaction)),
            }
        })
        .collect();
    let now = Utc::now();
    let round = settle_round(&rt, fetches, epochs, work_days, now, on_settled);
    // Codex lanes run after the provider fetch, as Tauri does. A failed account
    // load keeps the registry as it was.
    let lane_owner = ids
        .iter()
        .copied()
        .find(|&id| account_lists_for(id).contains(&AccountList::CodexManaged));
    let lanes = match lane_owner {
        Some(_) => fetch_codex_lanes(&rt),
        None => Some(Vec::new()),
    };
    // Lanes read before a credential change wait for the follow-up round, as rows do.
    let outdated = lane_owner.is_some_and(|id| superseded(id, epochs));
    if let Some(lanes) = lanes.filter(|_| !outdated) {
        model::set_codex_lanes(lane_round, lanes);
    }
    // Drop cached snapshots for providers that are no longer enabled.
    let enabled: HashSet<String> = ids.iter().map(|id| id.cli_name().to_string()).collect();
    last_good().entries.retain(|name, _| enabled.contains(name));
    round
}

/// Loads and reconciles the stored Codex account list, as the Tauri shell does.
pub(crate) fn load_codex_accounts() -> Result<Vec<CodexAccount>, String> {
    let stored = AccountStore::new()
        .load_accounts()
        .map_err(|error| error.to_string())?;
    let manager = CodexAccountManager::new();
    let managed = manager
        .discover_managed_accounts(&stored)
        .unwrap_or_default();
    let ambient = manager.discover_ambient_account(&stored);
    Ok(reconcile(&stored, &managed, ambient))
}

/// Per-account Codex lane fetch, run as Tauri's background refresh runs it: four
/// at once, 60 s each. Returns `None` when the account list can't load.
fn fetch_codex_lanes(
    rt: &tokio::runtime::Runtime,
) -> Option<Vec<(String, model::LaneState<AccountUsageSnapshot>)>> {
    let accounts = load_codex_accounts().ok()?;
    let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_CODEX_LANES));
    let outcomes = rt.block_on(async {
        let mut tasks = Vec::with_capacity(accounts.len());
        for account in accounts {
            let permits = permits.clone();
            tasks.push(tokio::spawn(async move {
                let _permit = permits.acquire_owned().await;
                let api = CodexAccountApi::new();
                let workspace = account.effective_workspace_account_id();
                let fetch = api.fetch_snapshot_for_workspace(
                    &account.codex_home_path,
                    account.email_hint.as_deref(),
                    workspace.as_deref(),
                    true,
                );
                let outcome = match tokio::time::timeout(
                    Duration::from_secs(CODEX_LANE_TIMEOUT_SECONDS),
                    fetch,
                )
                .await
                {
                    Err(_elapsed) => model::LaneOutcome::Skipped,
                    Ok(Ok(snapshot)) if snapshot_belongs(&account, &snapshot) => {
                        model::LaneOutcome::Fetched(snapshot)
                    }
                    Ok(Ok(_)) => model::LaneOutcome::Skipped,
                    Ok(Err(error)) if error.state_kind().needs_sign_in() => {
                        model::LaneOutcome::NeedsSignIn
                    }
                    Ok(Err(_)) => model::LaneOutcome::Failed,
                };
                (account, outcome)
            }));
        }
        let mut out = Vec::with_capacity(tasks.len());
        for task in tasks {
            if let Ok(pair) = task.await {
                out.push(pair);
            }
        }
        out
    });
    Some(
        outcomes
            .into_iter()
            .map(|(account, outcome)| {
                let id = account.id.to_string();
                let lane = model::next_lane_state(model::codex_lane(&id), outcome);
                (id, lane)
            })
            .collect(),
    )
}

/// Reconciles the stored accounts with the discovered managed and ambient ones.
fn reconcile(
    existing: &[CodexAccount],
    managed: &[CodexAccount],
    ambient: Option<CodexAccount>,
) -> Vec<CodexAccount> {
    let mut merged: Vec<CodexAccount> = managed.to_vec();
    if let Some(ambient) = ambient {
        if let Some(entry) = merged.iter_mut().find(|a| a.matches(&ambient)) {
            entry.merge_from(&ambient);
        } else {
            merged.push(ambient);
        }
    }
    let mut out: Vec<CodexAccount> = existing
        .iter()
        .filter(|a| a.source.owns_files())
        .filter(|a| {
            !managed.iter().any(|fresh| {
                fresh.standardized_home_path() == a.standardized_home_path() && !fresh.matches(a)
            })
        })
        .map(|a| {
            let mut a = a.clone();
            if let Some(fresh) = managed.iter().find(|fresh| fresh.matches(&a)) {
                a.merge_from(fresh);
            }
            a
        })
        .collect();
    for candidate in &merged {
        if !out.iter().any(|a| a.matches(candidate)) {
            out.push(candidate.clone());
        }
    }
    out
}

/// A snapshot counts only for the workspace it was fetched for.
pub(crate) fn snapshot_belongs(account: &CodexAccount, s: &AccountUsageSnapshot) -> bool {
    let workspace = s
        .provider_account_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_lowercase);
    match (account.effective_workspace_account_id(), workspace) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Live-only fields for one provider from its fetch result (the burndown and
/// OpenAI API usage that the bridge sends as `quotaBurndown` and `openAiApiUsage`).
fn live_detail(
    id: ProviderId,
    result: Option<&ProviderFetchResult>,
    now: DateTime<Utc>,
) -> model::LiveDetail {
    let Some(result) = result else {
        return model::LiveDetail::default();
    };
    let usage = &result.usage;
    let key = history_account_key(result);
    model::LiveDetail {
        burndown: quota_burndown(
            id,
            key.as_deref(),
            &usage.primary,
            usage.secondary.as_ref(),
            now,
        ),
        open_ai_api_usage: result.open_ai_api_usage.clone(),
        display_details: result
            .display_details()
            .iter()
            .map(model::DisplayDetail::from)
            .collect(),
    }
}

/// Saves this fetch's session and weekly readings for the burndown chart, under the
/// bridge's rule (`session_equivalent_forecast_for`): Claude and Codex, with a weekly window.
/// Unlike the bridge, it skips an answer the provider served again, and one that
/// doesn't name its account: the next account without a name would show it as its own.
fn record_quota_history(id: ProviderId, result: &ProviderFetchResult, now: DateTime<Utc>) {
    let usage = &result.usage;
    if records_quota_burndown(id)
        && !result.reused
        && let Some(weekly) = usage.secondary.as_ref()
        && let Some(key) = history_account_key(result)
    {
        // A retained weekly is the last published one, so it is not a new reading.
        let weekly = (!result.weekly_reused).then_some(weekly);
        record_provider_windows(id.cli_name(), Some(&key), &usage.primary, weekly, now);
    }
}

/// The account that owns this result's quota history, as the result names it: email,
/// then organization, plus the workspace the provider names (Codex quotas are per workspace).
/// The selected token account is not used (the bridge's `forecast_account_key` puts it
/// first): a fetch can use another login, and an edited account can hold another one.
fn history_account_key(result: &ProviderFetchResult) -> Option<String> {
    let name = |value: &Option<String>| {
        let value = value.as_deref()?.trim();
        (!value.is_empty()).then(|| value.to_ascii_lowercase())
    };
    let usage = &result.usage;
    let account = name(&usage.account_email)
        .or_else(|| name(&usage.account_organization).map(|org| format!("org:{org}")))?;
    Some(match result.quota_history_workspace() {
        Some(workspace) => format!("{account}|workspace:{workspace}"),
        None => account,
    })
}

/// Mirrors the bridge's `quota_burndown_for`: Claude and Codex only; the session
/// window first, then the weekly window.
fn quota_burndown(
    id: ProviderId,
    account_key: Option<&str>,
    session: &CoreWindow,
    weekly: Option<&CoreWindow>,
    now: DateTime<Utc>,
) -> Option<model::QuotaBurndown> {
    if !records_quota_burndown(id) {
        return None;
    }
    let histories = load_persisted_history(id.cli_name(), account_key);
    let live = |series: &'static str, window: &CoreWindow| {
        let entries = series_entries(&histories, series);
        let model = QuotaBurndownModel::build_with_usage_decrease_tolerance(
            &entries,
            window,
            now,
            id.usage_decrease_tolerance_percent(),
        )?;
        // The bridge drops a window without a length.
        window.window_minutes?;
        Some(model::QuotaBurndown { model })
    };
    live("session", session).or_else(|| weekly.and_then(|w| live("weekly", w)))
}

/// The history entries for `"session"` or `"weekly"`; empty when none are saved.
fn series_entries(
    histories: &[PlanUtilizationSeriesHistory],
    series: &str,
) -> Vec<PlanUtilizationHistoryEntry> {
    histories
        .iter()
        .find(|h| match series {
            "session" => h.name == PlanUtilizationSeriesName::Session,
            _ => h.name == PlanUtilizationSeriesName::Weekly,
        })
        .map(|h| h.entries.clone())
        .unwrap_or_default()
}

#[cfg(test)]
mod history_account_key_tests {
    use super::*;
    use codexbar::core::UsageSnapshot;

    /// `identity` is the account identity (not a history workspace); `workspace` is the
    /// workspace the provider names for quota history.
    fn key(
        email: Option<&str>,
        organization: Option<&str>,
        identity: &str,
        workspace: &str,
    ) -> Option<String> {
        let mut usage = UsageSnapshot::new(CoreWindow::new(1.0));
        usage.account_email = email.map(str::to_string);
        usage.account_organization = organization.map(str::to_string);
        let result = ProviderFetchResult::new(usage, "test")
            .with_account_identity(identity)
            .with_quota_history_workspace(workspace);
        history_account_key(&result)
    }

    #[test]
    fn email_wins_then_organization() {
        let claude = |email, org| key(email, org, "credential", "");
        assert_eq!(
            claude(Some("  A@X.io "), Some("Org")).as_deref(),
            Some("a@x.io")
        );
        assert_eq!(
            claude(Some("  "), Some(" Org ")).as_deref(),
            Some("org:org")
        );
        assert_eq!(claude(None, None), None);
    }

    // The Tauri app lowers ASCII letters only; another rule starts a second chart.
    #[test]
    fn accented_capitals_keep_the_key_the_tauri_app_saved() {
        assert_eq!(
            key(Some("\u{c9}LISE@X.io"), None, "", "").as_deref(),
            Some("\u{c9}lise@x.io")
        );
    }

    // An account identity such as Claude's credential name never adds a workspace.
    #[test]
    fn account_identity_alone_never_adds_a_workspace() {
        assert_eq!(
            key(Some("a@x.io"), None, "credential", "").as_deref(),
            Some("a@x.io")
        );
        assert_eq!(
            key(Some("a@x.io"), None, "claude-credential:x", "").as_deref(),
            Some("a@x.io")
        );
        assert_eq!(
            key(Some("a@x.io"), None, "ws-9", "").as_deref(),
            Some("a@x.io")
        );
    }

    #[test]
    fn quota_history_workspace_adds_the_workspace_when_a_name_exists() {
        assert_eq!(
            key(Some("a@x.io"), None, "", "ws-1").as_deref(),
            Some("a@x.io|workspace:ws-1")
        );
        assert_eq!(
            key(None, Some(" Org "), "", "ws-1").as_deref(),
            Some("org:org|workspace:ws-1")
        );
        // The identity is ignored when a workspace is named.
        assert_eq!(
            key(Some("a@x.io"), None, "ws-9", "ws-1").as_deref(),
            Some("a@x.io|workspace:ws-1")
        );
        assert_eq!(key(Some("a@x.io"), None, "", "").as_deref(), Some("a@x.io"));
        // Members of one workspace have their own quotas.
        assert_eq!(key(None, None, "", "ws-1"), None);
    }
}

#[cfg(test)]
mod last_good_tests {
    use super::*;
    use codexbar::core::UsageSnapshot;

    #[test]
    fn retain_on_failure_follows_the_policy_and_failure_count() {
        use LastGoodFailurePolicy::*;
        assert!(!retain_on_failure(Replace, 0));
        assert!(retain_on_failure(Preserve, 0));
        assert!(retain_on_failure(Preserve, 5));
        assert!(retain_on_failure(PreserveOnce, 0));
        assert!(!retain_on_failure(PreserveOnce, 1));
        assert!(retain_on_failure(PreserveOnceThenSurface, 0));
        assert!(!retain_on_failure(PreserveOnceThenSurface, 1));
    }

    fn ok_result(used: f64) -> ProviderFetchResult {
        ProviderFetchResult::new(UsageSnapshot::new(CoreWindow::new(used)), "test")
    }

    #[test]
    fn superseded_settle_neither_returns_nor_stores_a_result() {
        let id = ProviderId::Claude;
        let other = ProviderId::Gemini;
        forget_credentials(id);
        forget_credentials(other);
        let snapshot = credential_epochs();
        let started = snapshot.get(&id).copied().unwrap_or(0);
        forget_credentials(id);

        let result = settle(id, Ok(ok_result(10.0)), None, None, Utc::now(), started);
        assert!(result.is_none());
        assert!(!last_good().entries.contains_key(id.cli_name()));

        let other_epoch = credential_epochs().get(&other).copied().unwrap_or(0);
        let (provider, _, stale) = settle(
            other,
            Ok(ok_result(20.0)),
            None,
            None,
            Utc::now(),
            other_epoch,
        )
        .expect("another provider is still current");
        assert_eq!(provider.id, other.cli_name());
        assert!(!stale);
        assert!(last_good().entries.contains_key(other.cli_name()));
    }

    #[test]
    fn forget_credentials_stops_a_later_failure_from_showing_the_old_snapshot() {
        let id = ProviderId::Grok;
        forget_credentials(id);
        let epoch = credential_epochs().get(&id).copied().unwrap_or(0);
        let (_, _, stale) =
            settle(id, Ok(ok_result(42.0)), None, None, Utc::now(), epoch).expect("current settle");
        assert!(!stale);
        assert!(last_good().entries.contains_key(id.cli_name()));

        forget_credentials(id);
        assert!(!last_good().entries.contains_key(id.cli_name()));

        let new_epoch = credential_epochs().get(&id).copied().unwrap_or(0);
        assert_ne!(new_epoch, epoch);
        let (provider, _, stale) = settle(
            id,
            Err(("failed".to_string(), ProviderStateKind::Unknown)),
            Some((LastGoodFailurePolicy::Preserve, FailureOwnership::Unchecked)),
            None,
            Utc::now(),
            new_epoch,
        )
        .expect("new epoch settle");
        assert!(!stale);
        assert!(provider.error.is_some());
        assert!(!last_good().entries.contains_key(id.cli_name()));
    }
}

#[cfg(test)]
mod settle_round_tests {
    use super::*;
    use codexbar::core::UsageSnapshot;
    use futures::channel::oneshot;
    use std::sync::mpsc;

    const SETTLE_TIMEOUT: Duration = Duration::from_secs(10);
    const GATE_TIMEOUT: Duration = Duration::from_secs(5);

    fn ok_result(used: f64) -> ProviderFetchResult {
        ProviderFetchResult::new(UsageSnapshot::new(CoreWindow::new(used)), "test")
    }

    fn ready(id: ProviderId, used: f64) -> ProviderFetch {
        ProviderFetch {
            id,
            account_id: None,
            outcome: Box::pin(async move { (Ok(ok_result(used)), None) }),
        }
    }

    /// Finishes once the settle callback opens `gate`. The timeout keeps a broken
    /// settle from hanging the test.
    fn gated(id: ProviderId, gate: oneshot::Receiver<()>, used: f64) -> ProviderFetch {
        ProviderFetch {
            id,
            account_id: None,
            outcome: Box::pin(async move {
                match tokio::time::timeout(GATE_TIMEOUT, gate).await {
                    Ok(Ok(())) => (Ok(ok_result(used)), None),
                    _ => (
                        Err(("gate never opened".to_string(), ProviderStateKind::Unknown)),
                        None,
                    ),
                }
            }),
        }
    }

    /// Runs `settle_round` on its own thread so a hang fails as a timeout. `gates` maps
    /// a provider id to the gate that its settle callback opens. Returns the callback
    /// order and the round.
    fn run_round(
        fetches: Vec<ProviderFetch>,
        mut gates: HashMap<String, oneshot::Sender<()>>,
    ) -> (Vec<String>, FetchRound) {
        // Tests that change credentials hold the same lock.
        let _guard = crate::view_tests::save_lock();
        let epochs = credential_epochs();
        let (callback_tx, callback_rx) = mpsc::channel::<String>();
        let (round_tx, round_rx) = mpsc::channel::<FetchRound>();
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("test runtime");
            let round = settle_round(&rt, fetches, &epochs, None, Utc::now(), |provider, _, _| {
                callback_tx.send(provider.id.clone()).ok();
                if let Some(gate) = gates.remove(&provider.id) {
                    gate.send(()).ok();
                }
            });
            round_tx.send(round).ok();
        });
        let round = round_rx
            .recv_timeout(SETTLE_TIMEOUT)
            .expect("settle_round finished in time");
        let callbacks: Vec<String> = callback_rx.try_iter().collect();
        (callbacks, round)
    }

    #[test]
    fn a_fast_provider_settles_while_a_slow_one_is_still_pending() {
        let (gate_tx, gate_rx) = oneshot::channel();
        let (callbacks, round) = run_round(
            vec![
                gated(ProviderId::Ollama, gate_rx, 2.0),
                ready(ProviderId::Kiro, 1.0),
            ],
            HashMap::from([("kiro".to_string(), gate_tx)]),
        );
        assert_eq!(callbacks, vec!["kiro", "ollama"]);
        let ollama = round
            .rows
            .iter()
            .find(|p| p.id == "ollama")
            .expect("ollama row");
        assert!(ollama.error.is_none());
        assert!(matches!(ollama.error_state, ProviderStateKind::Ready));
    }

    #[test]
    fn reversed_completion_keeps_settings_order() {
        let (ollama_tx, ollama_rx) = oneshot::channel();
        let (kiro_tx, kiro_rx) = oneshot::channel();
        let (callbacks, round) = run_round(
            vec![
                gated(ProviderId::Ollama, ollama_rx, 1.0),
                gated(ProviderId::Kiro, kiro_rx, 2.0),
                ready(ProviderId::Perplexity, 3.0),
            ],
            HashMap::from([
                ("perplexity".to_string(), kiro_tx),
                ("kiro".to_string(), ollama_tx),
            ]),
        );
        assert_eq!(callbacks, vec!["perplexity", "kiro", "ollama"]);
        let names: Vec<&str> = round.rows.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(names, vec!["ollama", "kiro", "perplexity"]);
    }

    fn recorded(id: ProviderId, session: f64) -> usize {
        load_persisted_history(id.cli_name(), None)
            .iter()
            .flat_map(|series| &series.entries)
            .filter(|entry| entry.used_percent == session)
            .count()
    }

    fn with_windows(id: ProviderId, session: f64) -> ProviderFetch {
        let mut usage =
            UsageSnapshot::new(CoreWindow::with_details(session, Some(300), None, None));
        usage.secondary = Some(CoreWindow::with_details(1.0, Some(10_080), None, None));
        ProviderFetch {
            id,
            account_id: None,
            outcome: Box::pin(async move { (Ok(ProviderFetchResult::new(usage, "test")), None) }),
        }
    }

    // Two accounts that both come without a name would otherwise share one chart.
    #[test]
    fn a_fetch_without_an_account_adds_no_quota_history() {
        // Codex: another test changes Claude's credentials, which would drop this round.
        let (id, session) = (ProviderId::Codex, 42.25);
        assert_eq!(recorded(id, session), 0);
        run_round(vec![with_windows(id, session)], HashMap::new());
        assert_eq!(recorded(id, session), 0);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod quota_history_file_tests {
    use super::*;
    use codexbar::core::UsageSnapshot;
    use std::path::{Path, PathBuf};
    use std::time::{SystemTime, UNIX_EPOCH};

    const CHILD_ROOT_ENV: &str = "CODEXBAR_QUOTA_HISTORY_TEST_ROOT";
    const CHILD_STAGE_ENV: &str = "CODEXBAR_QUOTA_HISTORY_TEST_STAGE";
    const CLAUDE_EMAIL: &str = "claude@example.com";

    fn bucket(key: &str) -> String {
        format!("sha256:{}", codexbar::core::sha256_hex(key.as_bytes()))
    }

    fn history_file(root: &Path, provider: &str) -> PathBuf {
        root.join("CodexBar")
            .join("history")
            .join(format!("{provider}-burndown-v1.json"))
    }

    fn read_history(root: &Path, provider: &str) -> serde_json::Value {
        let path = history_file(root, provider);
        let raw = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
        serde_json::from_str(&raw).expect("history json")
    }

    fn series_count(doc: &serde_json::Value, account: &str, name: &str) -> usize {
        doc["accounts"][account]
            .as_array()
            .and_then(|series| series.iter().find(|s| s["name"] == name))
            .and_then(|s| s["entries"].as_array())
            .map(Vec::len)
            .unwrap_or(0)
    }

    fn claude_counts(root: &Path) -> (usize, usize) {
        let doc = read_history(root, "claude");
        (
            series_count(&doc, &bucket(CLAUDE_EMAIL), "session"),
            series_count(&doc, &bucket(CLAUDE_EMAIL), "weekly"),
        )
    }

    fn series_values(doc: &serde_json::Value, account: &str, name: &str) -> Vec<f64> {
        doc["accounts"][account]
            .as_array()
            .and_then(|series| series.iter().find(|s| s["name"] == name))
            .and_then(|s| s["entries"].as_array())
            .map(|entries| {
                entries
                    .iter()
                    .map(|e| e["used_percent"].as_f64().expect("used_percent"))
                    .collect()
            })
            .unwrap_or_default()
    }

    fn codex_buckets(root: &Path) -> Vec<(String, Vec<f64>, Vec<f64>)> {
        let doc = read_history(root, "codex");
        let accounts = doc["accounts"].as_object().expect("accounts object");
        let mut buckets: Vec<_> = accounts
            .iter()
            .map(|(key, series)| {
                let series = series.as_array().expect("series array");
                let values = |name: &str| -> Vec<f64> {
                    series
                        .iter()
                        .find(|s| s["name"] == name)
                        .and_then(|s| s["entries"].as_array())
                        .map(|entries| {
                            entries
                                .iter()
                                .map(|e| e["used_percent"].as_f64().expect("used_percent"))
                                .collect()
                        })
                        .unwrap_or_default()
                };
                (key.clone(), values("session"), values("weekly"))
            })
            .collect();
        buckets.sort_by(|a, b| a.0.cmp(&b.0));
        buckets
    }

    fn usage_fetch(
        id: ProviderId,
        account_id: Option<&str>,
        email: Option<&str>,
        session: f64,
        weekly: f64,
        session_reset: DateTime<Utc>,
        weekly_reset: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> ProviderFetch {
        let mut usage = UsageSnapshot::new(CoreWindow::with_details(
            session,
            Some(300),
            Some(session_reset),
            None,
        ));
        usage.secondary = Some(CoreWindow::with_details(
            weekly,
            Some(10_080),
            Some(weekly_reset),
            None,
        ));
        usage.account_email = email.map(str::to_string);
        usage.updated_at = now;
        let result = ProviderFetchResult::new(usage, "test");
        ProviderFetch {
            id,
            account_id: account_id.map(str::to_string),
            outcome: Box::pin(async move { (Ok(result), None) }),
        }
    }

    fn failed_fetch(id: ProviderId) -> ProviderFetch {
        ProviderFetch {
            id,
            account_id: None,
            outcome: Box::pin(async move {
                (
                    Err(("failed".to_string(), ProviderStateKind::Unknown)),
                    Some((LastGoodFailurePolicy::Preserve, FailureOwnership::Unchecked)),
                )
            }),
        }
    }

    fn with_result(
        mut fetch: ProviderFetch,
        edit: impl FnOnce(ProviderFetchResult) -> ProviderFetchResult + Send + 'static,
    ) -> ProviderFetch {
        let outcome = fetch.outcome;
        fetch.outcome = Box::pin(async move {
            let (result, failure) = outcome.await;
            (result.map(edit), failure)
        });
        fetch
    }

    fn weekly_only_claude_fetch(
        weekly: f64,
        weekly_reset: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> ProviderFetch {
        let mut usage = UsageSnapshot::new(CoreWindow::no_active_session());
        usage.secondary = Some(CoreWindow::with_details(
            weekly,
            Some(10_080),
            Some(weekly_reset),
            None,
        ));
        usage.account_email = Some(CLAUDE_EMAIL.to_string());
        usage.updated_at = now;
        ProviderFetch {
            id: ProviderId::Claude,
            account_id: Some("claude-acct-1".to_string()),
            outcome: Box::pin(async move { (Ok(ProviderFetchResult::new(usage, "test")), None) }),
        }
    }

    fn run_settle(
        fetches: Vec<ProviderFetch>,
        epochs: &HashMap<ProviderId, u64>,
        now: DateTime<Utc>,
    ) -> FetchRound {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("test runtime");
        settle_round(&rt, fetches, epochs, None, now, |_, _, _| {})
    }

    fn claude_detail(round: &FetchRound) -> &crate::model::LiveDetail {
        &round
            .details
            .iter()
            .find(|(name, _)| name == "claude")
            .expect("claude detail")
            .1
    }

    fn seed_claude(
        root: &Path,
        now1: DateTime<Utc>,
        session_reset: DateTime<Utc>,
        weekly_reset: DateTime<Utc>,
    ) {
        let session_reset_text = session_reset.to_rfc3339();
        let weekly_reset_text = weekly_reset.to_rfc3339();
        let mut session_entries = Vec::with_capacity(60);
        let mut weekly_entries = Vec::with_capacity(60);
        for i in 0..60 {
            let captured =
                (now1 - chrono::Duration::minutes(90) + chrono::Duration::minutes(i)).to_rfc3339();
            session_entries.push(serde_json::json!({
                "captured_at": captured.clone(),
                "used_percent": 1.0 + i as f64 * 0.5,
                "resets_at": session_reset_text.clone(),
            }));
            weekly_entries.push(serde_json::json!({
                "captured_at": captured,
                "used_percent": 10.0 + i as f64 * 0.1,
                "resets_at": weekly_reset_text.clone(),
            }));
        }
        let doc = serde_json::json!({
            "version": 1,
            "accounts": {
                bucket(CLAUDE_EMAIL): [
                    {"name": "session", "window_minutes": 300, "entries": session_entries},
                    {"name": "weekly", "window_minutes": 10_080, "entries": weekly_entries},
                ]
            }
        });
        let path = history_file(root, "claude");
        std::fs::create_dir_all(path.parent().expect("history parent"))
            .expect("create history dir");
        std::fs::write(
            path,
            serde_json::to_string_pretty(&doc).expect("encode seed"),
        )
        .expect("write seed history");
    }

    fn run_child(root: &Path, stage: &str) {
        let output = std::process::Command::new(std::env::current_exe().expect("current exe"))
            .args([
                "--exact",
                "live::quota_history_file_tests::quota_history_file_child",
                "--ignored",
                "--nocapture",
            ])
            .env("XDG_CONFIG_HOME", root)
            .env(CHILD_ROOT_ENV, root)
            .env(CHILD_STAGE_ENV, stage)
            .output()
            .expect("spawn child test");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "child stage {stage} failed (status {:?})\nstdout:\n{stdout}\nstderr:\n{stderr}",
            output.status
        );
    }

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("clock after epoch")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "codexbar-quota-history-{}-{nanos}",
                std::process::id()
            ));
            std::fs::create_dir_all(&path).expect("create temp dir");
            Self(std::fs::canonicalize(&path).expect("canonicalize temp dir"))
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn settle_round_grows_saved_quota_history_files() {
        let temp = TempDir::new();
        run_child(temp.path(), "first_session");
        run_child(temp.path(), "after_restart");
    }

    #[test]
    fn readings_go_to_the_account_the_fetch_names() {
        let temp = TempDir::new();
        run_child(temp.path(), "account_named_by_fetch");
    }

    #[test]
    fn weekly_only_claude_saves_weekly_history() {
        let temp = TempDir::new();
        run_child(temp.path(), "weekly_only_claude");
    }

    #[test]
    fn codex_retained_weekly_saves_only_fresh_session() {
        let temp = TempDir::new();
        run_child(temp.path(), "codex_retained_weekly");
    }

    #[test]
    #[ignore]
    fn quota_history_file_child() {
        let Some(root) = std::env::var_os(CHILD_ROOT_ENV) else {
            return;
        };
        assert_eq!(
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
            Some(root.as_os_str()),
            "child must run with XDG_CONFIG_HOME set to the test root"
        );
        use chrono::TimeZone;
        let now1 = Utc.with_ymd_and_hms(2026, 12, 20, 12, 0, 0).unwrap();
        let session_reset = now1 + chrono::Duration::hours(3);
        let weekly_reset = now1 + chrono::Duration::days(5);
        let stage = std::env::var(CHILD_STAGE_ENV).expect("stage env");
        let root = PathBuf::from(root);
        match stage.as_str() {
            "first_session" => {
                // (a) Older saved history the chart must keep showing.
                seed_claude(&root, now1, session_reset, weekly_reset);

                // (b) One successful Claude and Codex refresh adds one reading each.
                let epochs = credential_epochs();
                let round = run_settle(
                    vec![
                        usage_fetch(
                            ProviderId::Claude,
                            Some("claude-acct-1"),
                            Some(CLAUDE_EMAIL),
                            40.0,
                            20.0,
                            session_reset,
                            weekly_reset,
                            now1,
                        ),
                        usage_fetch(
                            ProviderId::Codex,
                            None,
                            Some("codex-a@example.com"),
                            25.0,
                            12.0,
                            session_reset,
                            weekly_reset,
                            now1,
                        ),
                    ],
                    &epochs,
                    now1,
                );
                assert_eq!(claude_counts(&root), (61, 61));
                let samples = &claude_detail(&round)
                    .burndown
                    .as_ref()
                    .expect("claude burndown")
                    .model
                    .samples;
                assert_eq!(samples.len(), 61);
                assert!(
                    (samples.last().expect("last sample").remaining_percent - 60.0).abs() < 1e-9
                );
                let codex = codex_buckets(&root);
                assert_eq!(codex.len(), 1);
                assert!(codex[0].0.starts_with("sha256:"));
                assert_eq!(codex[0].1, vec![25.0]);
                assert_eq!(codex[0].2, vec![12.0]);

                // (c) A second refresh grows Claude past the old 56 cap and keeps
                // the two Codex accounts in separate buckets.
                let now2 = now1 + chrono::Duration::minutes(10);
                let round = run_settle(
                    vec![
                        usage_fetch(
                            ProviderId::Claude,
                            Some("claude-acct-1"),
                            Some(CLAUDE_EMAIL),
                            45.0,
                            22.0,
                            session_reset,
                            weekly_reset,
                            now2,
                        ),
                        usage_fetch(
                            ProviderId::Codex,
                            None,
                            Some("codex-b@example.com"),
                            80.0,
                            50.0,
                            session_reset,
                            weekly_reset,
                            now2,
                        ),
                    ],
                    &epochs,
                    now2,
                );
                assert_eq!(claude_counts(&root), (62, 62));
                let samples = &claude_detail(&round)
                    .burndown
                    .as_ref()
                    .expect("claude burndown")
                    .model
                    .samples;
                assert_eq!(samples.len(), 62);
                let codex = codex_buckets(&root);
                assert_eq!(codex.len(), 2);
                assert!(codex.iter().all(|(key, _, _)| key.starts_with("sha256:")));
                let mut pairs: Vec<(f64, f64)> = codex
                    .iter()
                    .map(|(_, session, weekly)| {
                        assert_eq!(session.len(), 1, "one session reading per account");
                        assert_eq!(weekly.len(), 1, "one weekly reading per account");
                        (session[0], weekly[0])
                    })
                    .collect();
                pairs.sort_by(|a, b| a.partial_cmp(b).expect("finite used percent"));
                assert_eq!(pairs, vec![(25.0, 12.0), (80.0, 50.0)]);

                // (d) A failed refresh adds nothing and marks Claude stale.
                let now3 = now1 + chrono::Duration::minutes(20);
                let round = run_settle(vec![failed_fetch(ProviderId::Claude)], &epochs, now3);
                assert!(round.stale.contains("claude"));
                assert_eq!(claude_counts(&root), (62, 62));

                // (e) A successful fetch with superseded credentials adds nothing.
                let now4 = now1 + chrono::Duration::minutes(30);
                let stale_epochs = credential_epochs();
                forget_credentials(ProviderId::Claude);
                let round = run_settle(
                    vec![usage_fetch(
                        ProviderId::Claude,
                        Some("claude-acct-1"),
                        Some(CLAUDE_EMAIL),
                        55.0,
                        30.0,
                        session_reset,
                        weekly_reset,
                        now4,
                    )],
                    &stale_epochs,
                    now4,
                );
                assert!(round.rows.iter().all(|p| p.id != "claude"));
                assert_eq!(claude_counts(&root), (62, 62));
            }
            "after_restart" => {
                let now5 = now1 + chrono::Duration::minutes(40);
                let epochs = credential_epochs();
                let round = run_settle(
                    vec![usage_fetch(
                        ProviderId::Claude,
                        Some("claude-acct-1"),
                        Some(CLAUDE_EMAIL),
                        50.0,
                        25.0,
                        session_reset,
                        weekly_reset,
                        now5,
                    )],
                    &epochs,
                    now5,
                );
                assert_eq!(claude_counts(&root), (63, 63));
                let samples = &claude_detail(&round)
                    .burndown
                    .as_ref()
                    .expect("claude burndown")
                    .model
                    .samples;
                assert_eq!(samples.len(), 63);
                assert_eq!(
                    samples.first().expect("first sample").captured_at,
                    now1 - chrono::Duration::minutes(90)
                );
                let last = samples.last().expect("last sample");
                assert_eq!(last.captured_at, now5);
                assert!((last.remaining_percent - 50.0).abs() < 1e-9);
            }
            "account_named_by_fetch" => {
                seed_claude(&root, now1, session_reset, weekly_reset);
                let refresh = |id: ProviderId,
                               email: Option<&str>,
                               identity: &str,
                               reused: bool,
                               minutes: i64| {
                    let now = now1 + chrono::Duration::minutes(minutes);
                    // Codex names its workspace for quota history; other providers name an identity.
                    let workspace = id == ProviderId::Codex;
                    // The same saved account stays selected throughout.
                    let mut fetch = usage_fetch(
                        id,
                        Some("claude-acct-1"),
                        email,
                        70.0,
                        35.0,
                        session_reset,
                        weekly_reset,
                        now,
                    );
                    let identity = identity.to_string();
                    fetch.outcome = Box::pin(async move {
                        let (result, failure) = fetch.outcome.await;
                        let result = result.map(|mut result| {
                            result.reused = reused;
                            if workspace {
                                result.with_quota_history_workspace(identity)
                            } else {
                                result.with_account_identity(identity)
                            }
                        });
                        (result, failure)
                    });
                    run_settle(vec![fetch], &credential_epochs(), now)
                };
                let saved = |provider: &str, key: &str| {
                    let doc = read_history(&root, provider);
                    series_count(&doc, &bucket(key), "session")
                };
                let buckets = |provider: &str| {
                    read_history(&root, provider)["accounts"]
                        .as_object()
                        .expect("accounts object")
                        .len()
                };
                let samples = |round: &FetchRound| {
                    let burndown = round.details[0].1.burndown.as_ref();
                    burndown.expect("burndown").model.samples.len()
                };
                let claude = ProviderId::Claude;

                // Another login answers for the selected account: a manual cookie, the
                // PC's own sign-in, or a credential replaced by an edit.
                let round = refresh(claude, Some("other@example.com"), "", false, 0);
                assert_eq!(saved("claude", "other@example.com"), 1);
                assert_eq!(samples(&round), 1);
                assert_eq!(claude_counts(&root), (60, 60));
                assert_eq!(
                    round.rows[0].token_account_id.as_deref(),
                    Some("claude-acct-1")
                );

                // An answer served again is shown with the saved chart, not saved.
                let round = refresh(claude, Some(CLAUDE_EMAIL), "", true, 5);
                assert_eq!(claude_counts(&root), (60, 60));
                assert!(samples(&round) >= 60);

                // Without a name, nothing is saved.
                refresh(claude, None, "claude-credential:x", false, 10);
                assert_eq!(claude_counts(&root), (60, 60));
                assert_eq!(buckets("claude"), 2);

                // One Codex email in two workspaces keeps two histories.
                let codex = ProviderId::Codex;
                refresh(codex, Some("dev@example.com"), "ws-1", false, 0);
                let round = refresh(codex, Some("dev@example.com"), "ws-2", false, 5);
                assert_eq!(samples(&round), 1);
                assert_eq!(saved("codex", "dev@example.com|workspace:ws-1"), 1);
                assert_eq!(saved("codex", "dev@example.com|workspace:ws-2"), 1);
                assert_eq!(buckets("codex"), 2);
            }
            "weekly_only_claude" => {
                // A Claude answer with no 5-hour session still saves its weekly reading.
                let weekly_reset = now1 + chrono::Duration::days(5);
                let epochs = credential_epochs();
                run_settle(
                    vec![weekly_only_claude_fetch(30.0, weekly_reset, now1)],
                    &epochs,
                    now1,
                );
                let now2 = now1 + chrono::Duration::minutes(5);
                let round = run_settle(
                    vec![weekly_only_claude_fetch(35.0, weekly_reset, now2)],
                    &epochs,
                    now2,
                );
                let doc = read_history(&root, "claude");
                let account = bucket(CLAUDE_EMAIL);
                assert_eq!(series_count(&doc, &account, "session"), 0);
                assert_eq!(series_values(&doc, &account, "weekly"), vec![30.0, 35.0]);
                let samples = &claude_detail(&round)
                    .burndown
                    .as_ref()
                    .expect("claude burndown")
                    .model
                    .samples;
                assert_eq!(samples.len(), 2);
            }
            "codex_retained_weekly" => {
                let codex = ProviderId::Codex;
                let epochs = credential_epochs();
                // A fresh reading saves both windows.
                let fresh = with_result(
                    usage_fetch(
                        codex,
                        None,
                        Some("dev@example.com"),
                        20.0,
                        40.0,
                        session_reset,
                        weekly_reset,
                        now1,
                    ),
                    |result| result.with_quota_history_workspace("ws-1"),
                );
                run_settle(vec![fresh], &epochs, now1);
                // The session is fresh; the weekly is the last published one.
                let now2 = now1 + chrono::Duration::minutes(5);
                let retained = with_result(
                    usage_fetch(
                        codex,
                        None,
                        Some("dev@example.com"),
                        30.0,
                        40.0,
                        session_reset,
                        weekly_reset,
                        now2,
                    ),
                    |mut result| {
                        result.weekly_reused = true;
                        result.with_quota_history_workspace("ws-1")
                    },
                );
                let round = run_settle(vec![retained], &epochs, now2);
                let doc = read_history(&root, "codex");
                let account = bucket("dev@example.com|workspace:ws-1");
                assert_eq!(series_values(&doc, &account, "session"), vec![20.0, 30.0]);
                assert_eq!(series_values(&doc, &account, "weekly"), vec![40.0]);
                assert!(
                    round.rows[0]
                        .windows
                        .iter()
                        .any(|(_, window, _)| (window.used - 40.0).abs() < 1e-9),
                    "the retained weekly still displays at 40"
                );
            }
            other => panic!("unknown stage {other}"),
        }
    }
}
