//! Live provider data for the GPUI shell: the same codexbar refresh the Tauri
//! shell runs (settings, stored cookies, API keys, token accounts, the one
//! provider factory, per-provider timeout), turned straight into the panel
//! model without the webview bridge. Ports the card-lane pace, daily targets
//! and monthly-limit blocks of commands/bridge.rs; forecasts live in Settings.
//! Also carries what credential alerts and warning identity need: the typed
//! failure kind (`error_state`), the token-account id of the active account and
//! the account organization. Fetch errors keep their `ProviderStateKind`
//! instead of collapsing to a string. Not ported: the last-good snapshot that
//! Tauri falls back to on failure (this shell fetches statelessly).

use std::time::Duration;

use chrono::{DateTime, Utc};
use codexbar::core::{
    BlockedWindows, FetchContext, PaceStage, ProviderFetchResult, ProviderId, ProviderStateKind,
    RateWindow as CoreWindow, UsagePace, build_fetch_context, instantiate_provider,
};
use codexbar::settings::{ApiKeys, ManualCookies, Settings};

use crate::model::{self, Lane, Pace, Provider, RateWindow};

const SESSION_FALLBACK_MINUTES: u32 = 300;
const WEEKLY_FALLBACK_MINUTES: u32 = 10_080;
/// Same bound as the Tauri refresh engine (MAX_CONCURRENT_PROVIDER_FETCHES).
const MAX_CONCURRENT: usize = 4;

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
    let provider = match id {
        ProviderId::Claude | ProviderId::Codex | ProviderId::Copilot => 75,
        ProviderId::LiteLLM if ctx.optional_details_enabled => 40,
        _ => 35,
    };
    let context = ctx.web_timeout.saturating_add(5).min(65);
    Duration::from_secs(provider.max(context))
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

fn to_provider(
    id: ProviderId,
    result: Result<ProviderFetchResult, (String, ProviderStateKind)>,
    work_days: Option<u8>,
    now: DateTime<Utc>,
) -> Provider {
    let meta = instantiate_provider(id).metadata().clone();
    let mut p = Provider {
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
    p.plan = u.login_method.clone();
    p.email = u.account_email.clone();
    p.organization = u.account_organization.clone();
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
    p.windows.retain(|(_, w, _)| !w.hidden);
    p
}

/// Fetch every enabled provider once. Blocking: run it off the UI thread.
pub fn fetch_all() -> Vec<Provider> {
    let settings = Settings::load();
    let ids = settings.get_enabled_provider_ids();
    let cookies = ManualCookies::load();
    let keys = ApiKeys::load();
    let accounts = codexbar::core::TokenAccountStore::new()
        .load()
        .unwrap_or_default();
    let work_days = settings.weekly_progress_work_days;
    let Ok(rt) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(MAX_CONCURRENT)
        .enable_all()
        .build()
    else {
        return Vec::new();
    };
    // Active token-account id per enabled provider, in `ids` order.
    let account_ids: Vec<Option<String>> = ids
        .iter()
        .map(|id| {
            accounts
                .get(id)
                .and_then(|a| a.active_account())
                .map(|a| a.id.to_string())
        })
        .collect();
    let permits = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT));
    let tasks: Vec<_> = ids
        .iter()
        .map(|&id| {
            let account = accounts.get(&id).and_then(|a| a.active_account());
            let ctx = build_fetch_context(id, &settings, &cookies, &keys, account);
            let permits = permits.clone();
            rt.spawn(async move {
                let _permit = permits.acquire_owned().await;
                let provider = instantiate_provider(id);
                let outcome =
                    tokio::time::timeout(fetch_timeout(id, &ctx), provider.fetch_usage(&ctx))
                        .await
                        .unwrap_or(Err(codexbar::core::ProviderError::Timeout));
                outcome.map_err(|e| (codexbar::logging::safe_error_message(&e), e.state_kind()))
            })
        })
        .collect();
    let now = Utc::now();
    rt.block_on(async {
        let mut out = Vec::with_capacity(tasks.len());
        for (idx, (task, &id)) in tasks.into_iter().zip(&ids).enumerate() {
            let result = task
                .await
                .unwrap_or_else(|e| Err((e.to_string(), ProviderStateKind::Unknown)));
            let mut p = to_provider(id, result, work_days, now);
            p.token_account_id = account_ids[idx].clone();
            out.push(p);
        }
        out
    })
}
