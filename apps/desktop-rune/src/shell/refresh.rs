//! Live refresh of the enabled providers on a background runtime. Piece B owns this module.
//! The fetch flow is the GPUI spike's `fetch_all` without its last-good cache and burndown.

use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use codexbar::core::{
    FetchContext, ProviderError, ProviderFetchResult, ProviderId, RateWindow, TokenAccountStore,
};
use codexbar::logging::safe_error_message;
use codexbar::providers::fetch_context_builder::build_fetch_context;
use codexbar::providers::instantiate_provider;
use codexbar::settings::{ApiKeys, ManualCookies, Settings};
use serde_json::{Value, json};

const MAX_CONCURRENT: usize = 4;
const ADAPTIVE_INTERVAL: Duration = Duration::from_secs(300);
const LOW_POWER_FLOOR: Duration = Duration::from_secs(30 * 60);
const POLL_SLICE: Duration = Duration::from_secs(5);

static REQUESTS: Mutex<Option<mpsc::Sender<()>>> = Mutex::new(None);

/// Starts the refresh thread unless the panel is seeded from `CODEXBAR_SEED_USAGE_JSON`.
pub fn start() {
    if std::env::var_os("CODEXBAR_SEED_USAGE_JSON").is_some() {
        return;
    }
    let (sender, receiver) = mpsc::channel::<()>();
    if let Ok(mut slot) = REQUESTS.lock() {
        *slot = Some(sender);
    }
    std::thread::spawn(move || {
        super::publish_providers(fetch_all());
        let mut last = Instant::now();
        loop {
            let requested = match receiver.recv_timeout(POLL_SLICE) {
                Ok(()) => true,
                Err(mpsc::RecvTimeoutError::Timeout) => false,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            };
            let due = refresh_interval(&Settings::load())
                .is_some_and(|interval| last.elapsed() >= interval);
            if requested || due {
                super::publish_providers(fetch_all());
                last = Instant::now();
            }
        }
    });
}

/// The automatic refresh period, mirroring the GPUI shell: adaptive uses a fixed 5 minutes,
/// 0 disables it, and low power mode raises a set interval to at least 30 minutes.
fn refresh_interval(settings: &Settings) -> Option<Duration> {
    if settings.adaptive_refresh {
        return Some(ADAPTIVE_INTERVAL);
    }
    if settings.refresh_interval_secs == 0 {
        return None;
    }
    let requested = Duration::from_secs(settings.refresh_interval_secs);
    if settings.low_power_mode_preference.resolve(false) {
        Some(requested.max(LOW_POWER_FLOOR))
    } else {
        Some(requested)
    }
}

pub fn request() {
    if let Ok(slot) = REQUESTS.lock() {
        if let Some(sender) = slot.as_ref() {
            let _ = sender.send(());
        }
    }
}

fn fetch_timeout(id: ProviderId, ctx: &FetchContext) -> Duration {
    let provider = match id {
        ProviderId::Claude | ProviderId::Codex | ProviderId::Copilot => 75,
        ProviderId::LiteLLM if ctx.optional_details_enabled => 40,
        _ => 35,
    };
    let context = ctx.web_timeout.saturating_add(5).min(65);
    Duration::from_secs(provider.max(context))
}

pub fn fetch_all() -> Vec<Value> {
    let settings = Settings::load();
    let ids = settings.get_enabled_provider_ids();
    let cookies = ManualCookies::load();
    let keys = ApiKeys::load();
    let accounts = TokenAccountStore::new().load().unwrap_or_default();
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(MAX_CONCURRENT)
        .enable_all()
        .build()
    else {
        return Vec::new();
    };
    let permits = Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT));
    let tasks: Vec<_> = ids
        .into_iter()
        .map(|id| {
            let account = accounts.get(&id).and_then(|a| a.active_account());
            let ctx = build_fetch_context(id, &settings, &cookies, &keys, account);
            let permits = Arc::clone(&permits);
            runtime.spawn(async move {
                let Ok(_permit) = permits.acquire_owned().await else {
                    return error_value(id, &ProviderError::Timeout);
                };
                let provider = instantiate_provider(id);
                let outcome =
                    tokio::time::timeout(fetch_timeout(id, &ctx), provider.fetch_usage(&ctx))
                        .await
                        .unwrap_or(Err(ProviderError::Timeout));
                match outcome {
                    Ok(result) => snapshot_value(id, &result),
                    Err(err) => error_value(id, &err),
                }
            })
        })
        .collect();
    runtime.block_on(async {
        let mut values = Vec::with_capacity(tasks.len());
        for task in tasks {
            if let Ok(value) = task.await {
                values.push(value);
            }
        }
        values
    })
}

fn snapshot_value(id: ProviderId, result: &ProviderFetchResult) -> Value {
    let usage = &result.usage;
    json!({
        "providerId": id.cli_name(),
        "displayName": id.display_name(),
        "sourceLabel": result.source_label,
        "updatedAt": usage.updated_at.to_rfc3339(),
        "error": null,
        "errorState": "ready",
        "primaryLabel": usage.primary_label,
        "primary": window_value(&usage.primary),
        "secondaryLabel": usage.secondary_label,
        "secondary": usage.secondary.as_ref().map(window_value),
    })
}

fn window_value(window: &RateWindow) -> Value {
    json!({
        "usedPercent": window.used_percent,
        "remainingPercent": (100.0 - window.used_percent).clamp(0.0, 100.0),
        "windowMinutes": window.window_minutes,
        "resetsAt": window.resets_at.map(|at| at.to_rfc3339()),
        "resetDescription": window.reset_description,
        "isInformational": window.is_informational,
    })
}

fn error_value(id: ProviderId, err: &ProviderError) -> Value {
    json!({
        "providerId": id.cli_name(),
        "displayName": id.display_name(),
        "error": safe_error_message(err),
        "errorState": serde_json::to_value(err.state_kind()).unwrap_or(Value::Null),
        "primary": null,
        "secondary": null,
    })
}
