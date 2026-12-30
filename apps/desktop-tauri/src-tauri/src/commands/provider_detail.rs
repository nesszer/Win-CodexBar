use super::*;
use chrono::{DateTime, Local, TimeZone, Utc};
use codexbar::core::pace_budget::{PaceWindowInput, pace_budget_in, pace_chart};

// ── Provider detail pane (Phase 6b) ──────────────────────────────────

/// DTO for the provider detail pane in the Settings Providers tab.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ProviderDetail {
    pub id: String,
    pub display_name: String,
    pub enabled: bool,
    pub auto_resume_after_quota_reset: bool,
    pub auto_resume_supported: bool,
    /// LiteLLM/Claude expose one opt-in extra breakdown; other providers do not.
    pub optional_details_supported: bool,
    pub optional_details_enabled: bool,

    // Identity
    pub email: Option<String>,
    pub plan: Option<String>,
    pub auth_type: Option<String>,
    pub source_label: Option<String>,
    pub organization: Option<String>,
    pub last_updated: Option<String>,

    // Usage windows — reuse existing RateWindowSnapshot shape.
    pub session: Option<RateWindowSnapshot>,
    pub weekly: Option<RateWindowSnapshot>,
    /// Provider-declared label for the session (primary) lane; None when the
    /// provider uses the generic "Session" wording.
    pub primary_label: Option<String>,
    /// Provider-declared label for the weekly (secondary) lane; None when the
    /// provider uses the generic "Weekly" wording.
    pub secondary_label: Option<String>,
    pub model_specific: Option<RateWindowSnapshot>,
    pub tertiary: Option<RateWindowSnapshot>,
    /// Locale key naming the tertiary lane when it carries a semantic label
    /// beyond "Tertiary" (upstream F5). Drives the settings metric picker.
    pub tertiary_label_key: Option<&'static str>,
    /// Id of the extra rate window holding the provider's monthly plan
    /// allowance (upstream 0.70.0 #4072). Offers the Monthly Plan metric in
    /// the settings metric picker.
    pub monthly_plan_window_id: Option<&'static str>,
    /// Offers the Tokens/min metric in the settings metric picker (upstream
    /// 0.75.0 #4495).
    pub tokens_per_minute_metric: bool,
    /// Provider-declared named extra allowances offered as menu bar metrics
    /// (upstream 0.73.0 #4269), available before the first refresh.
    pub named_extra_metrics: Vec<NamedExtraMetricOption>,
    /// Metric picker label for the primary lane when it is not a session
    /// window (upstream `menuBarLayoutPrimaryLabel`).
    pub primary_metric_label: Option<&'static str>,
    pub extra_rate_windows: Vec<NamedRateWindowSnapshot>,
    pub usage_items: Vec<ProviderUsageItemSnapshot>,
    pub hidden_usage_item_ids: Vec<String>,
    pub inventory: Vec<ProviderInventoryItemSnapshot>,
    pub display_details: Vec<ProviderDisplayDetailSnapshot>,
    /// Plan renewal / expiry dates for the Settings usage preview.
    pub subscription: Option<SubscriptionMetadataSnapshot>,

    // Cost / pace.
    pub cost: Option<CostSnapshotBridge>,
    pub pace: Option<PaceSnapshot>,
    /// Whether the fetch allows pace (the snapshot's `paceAuthoritative`).
    /// Sent only when false, so the Settings pane skips pace advice without
    /// its own copy of the rule.
    #[serde(
        default = "super::bridge::default_pace_authoritative",
        skip_serializing_if = "super::bridge::is_pace_authoritative"
    )]
    pub pace_authoritative: bool,
    /// Per-day OpenAI Admin API history for the Settings daily usage chart.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub open_ai_api_usage: Option<OpenAiApiUsageSnapshot>,

    // Error / state.
    pub last_error: Option<String>,
    /// Backend-classified availability state for the latest refresh.
    pub error_state: Option<codexbar::core::ProviderStateKind>,

    // URLs for quick-actions (button visibility).
    pub dashboard_url: Option<String>,
    pub status_page_url: Option<String>,
    pub buy_credits_url: Option<String>,

    // True if the shared backend has produced any snapshot yet.
    pub has_snapshot: bool,

    // Phase 6c — currently-persisted cookie source & region for round-tripping
    // into the settings UI pickers. `None` for providers that do not support
    // one of the pickers.
    pub usage_source: Option<String>,
    pub cookie_source: Option<String>,
    pub region: Option<String>,
    /// True when the Manual cookie source has no usable header and the
    /// provider opted in to failing closed (`manual_empty_cookie_policy`).
    /// Drives the "No cookie header pasted." hint and the switch-to-Auto action.
    pub manual_cookie_missing: bool,
    /// The provider sends a User-Agent saved with manual cookies (upstream
    /// 0.84.0 #4940); offers the User-Agent field under the Cookie header.
    pub accepts_manual_user_agent: bool,
    /// Offers the private sign-in window in the cookie section (#988).
    pub cookie_sign_in_supported: bool,
    /// Pace budget and chart per rate window (Settings usage details). Filled
    /// from the cached snapshot; `None` (left out of the payload) while there
    /// is no snapshot or no window has a budget or chart. ts-rs only makes
    /// `Option` fields optional, which is why this is not a bare `Vec`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub window_paces: Option<Vec<WindowPaceDetail>>,
    /// True when the provider login button opens the provider's CLI sign-in
    /// flow for the current usage source instead of the dashboard URL.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    #[ts(optional = nullable)]
    pub opens_cli_login: bool,
    /// Locale key for the Settings region picker heading (for example
    /// `Account` for Gemini's account slot, otherwise `ProviderRegion`).
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub region_heading_key: Option<String>,
}

/// A named extra allowance the settings metric picker can offer.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct NamedExtraMetricOption {
    /// Extra rate window id; the picker value is `extra:<id>`.
    pub id: &'static str,
    pub label: &'static str,
}

/// Additional usage allowed for one window, in percent of the window.
#[derive(Debug, Clone, Copy, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct PaceBudgetSnapshot {
    pub now: f64,
    pub next_hour: f64,
    pub next_five_hours: f64,
    pub today: f64,
}

/// Elapsed, used and projected usage for one window, in percent of the window.
#[derive(Debug, Clone, Copy, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct PaceChartSnapshot {
    pub elapsed_percent: f64,
    pub used_percent: f64,
    pub projected_percent: f64,
}

/// Pace budget and chart for one rate window. `window_id` is the card id:
/// `primary`, `secondary`, `model-specific`, `tertiary` or `extra-<id>`.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct WindowPaceDetail {
    pub window_id: String,
    pub budget: Option<PaceBudgetSnapshot>,
    pub chart: Option<PaceChartSnapshot>,
}

/// Pace budget and chart for every window of `snapshot` that has either one.
fn window_pace_details_in<Tz: TimeZone>(
    snapshot: &ProviderUsageSnapshot,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Vec<WindowPaceDetail> {
    let mut windows: Vec<(String, &RateWindowSnapshot)> =
        vec![("primary".to_string(), &snapshot.primary)];
    if let Some(window) = &snapshot.secondary {
        windows.push(("secondary".to_string(), window));
    }
    if let Some(window) = &snapshot.model_specific {
        windows.push(("model-specific".to_string(), window));
    }
    if let Some(window) = &snapshot.tertiary {
        windows.push(("tertiary".to_string(), window));
    }
    for extra in &snapshot.extra_rate_windows {
        windows.push((format!("extra-{}", extra.id), &extra.window));
    }
    windows
        .into_iter()
        .filter_map(|(window_id, window)| {
            let input = PaceWindowInput {
                used_percent: window.used_percent,
                remaining_percent: window.remaining_percent,
                window_minutes: window.window_minutes,
                resets_at: window.resets_at_utc(),
                is_exhausted: window.is_exhausted,
                reset_regenerates: window.reset_regenerates,
            };
            let budget = pace_budget_in(&input, now, tz).map(|budget| PaceBudgetSnapshot {
                now: budget.now,
                next_hour: budget.next_hour,
                next_five_hours: budget.next_five_hours,
                today: budget.today,
            });
            let chart = pace_chart(&input, now).map(|chart| PaceChartSnapshot {
                elapsed_percent: chart.elapsed_percent,
                used_percent: chart.used_percent,
                projected_percent: chart.projected_percent,
            });
            (budget.is_some() || chart.is_some()).then_some(WindowPaceDetail {
                window_id,
                budget,
                chart,
            })
        })
        .collect()
}

/// Same decision the refresh path makes in `build_fetch_context`, gated on the
/// provider's fail-closed policy so opening the pane never triggers a browser
/// cookie import.
fn manual_cookie_missing_for(id: ProviderId, settings: &Settings) -> bool {
    if settings.cookie_source(id) != "manual"
        || instantiate_provider(id).manual_empty_cookie_policy()
            != ManualEmptyCookiePolicy::FailClosedWeb
    {
        return false;
    }
    let token_accounts = TokenAccountStore::new().load().unwrap_or_default();
    build_fetch_context(
        id,
        settings,
        &ManualCookies::load(),
        &ApiKeys::load(),
        &token_accounts,
    )
    .manual_cookie_missing
}

pub(crate) fn build_provider_detail(
    provider_id: &str,
) -> Result<(ProviderDetail, Settings, ProviderId), String> {
    let id = parse_provider_arg(provider_id)?;

    let settings = Settings::load();
    let enabled = settings
        .enabled_providers
        .iter()
        .any(|p| p == id.cli_name());

    let provider = instantiate_provider(id);
    let metadata = provider.metadata();
    let resume_supported = auto_resume_supported(id);
    // The cached plan label is merged in `get_provider_detail`.
    let dashboard_url = provider_dashboard_url(id, &settings, None);

    let detail = ProviderDetail {
        id: id.cli_name().to_string(),
        display_name: id.display_name().to_string(),
        enabled,
        auto_resume_after_quota_reset: settings.auto_resume_after_quota_reset(id),
        auto_resume_supported: resume_supported,
        optional_details_supported: codexbar::settings::provider_has_optional_details(id),
        optional_details_enabled: settings.optional_details_enabled(id),
        email: None,
        plan: None,
        auth_type: None,
        source_label: None,
        organization: None,
        last_updated: None,
        session: None,
        weekly: None,
        primary_label: None,
        secondary_label: None,
        model_specific: None,
        tertiary: None,
        tertiary_label_key: metadata.tertiary_label_key,
        monthly_plan_window_id: provider.monthly_plan_window_id(),
        tokens_per_minute_metric: provider.reports_tokens_per_minute(),
        named_extra_metrics: id
            .named_extra_metrics()
            .iter()
            .map(|metric| NamedExtraMetricOption {
                id: metric.id,
                label: metric.label,
            })
            .collect(),
        primary_metric_label: provider.menu_bar_primary_label(),
        extra_rate_windows: Vec::new(),
        usage_items: Vec::new(),
        hidden_usage_item_ids: settings.hidden_usage_item_ids(id),
        inventory: Vec::new(),
        display_details: Vec::new(),
        subscription: None,
        cost: None,
        pace: None,
        pace_authoritative: true,
        open_ai_api_usage: None,
        last_error: None,
        error_state: None,
        dashboard_url: dashboard_url.clone(),
        status_page_url: metadata.status_page_url.map(|s| s.to_string()),
        // Buy-credits currently mirrors the dashboard URL for providers that
        // support credit top-ups; refine once a dedicated URL lands upstream.
        buy_credits_url: if metadata.supports_credits {
            dashboard_url
        } else {
            None
        },
        has_snapshot: false,
        usage_source: provider_usage_source_lookup(&settings, id.cli_name()),
        cookie_source: provider_cookie_source_lookup(&settings, id.cli_name()),
        region: provider_region_lookup(&settings, id.cli_name()),
        manual_cookie_missing: manual_cookie_missing_for(id, &settings),
        accepts_manual_user_agent: provider.accepts_manual_user_agent(),
        cookie_sign_in_supported: cookie_sign_in_supported(id),
        window_paces: None,
        opens_cli_login: provider.opens_cli_login(settings.usage_source(id)),
        region_heading_key: Some(provider.api_region_heading().name().to_string()),
    };

    Ok((detail, settings, id))
}

/// Return whether the exact-session resume control can safely be offered for
/// the currently selected credential lane. Managed token-account lanes cannot
/// be correlated with local process discovery, so the UI and command both fail
/// closed while one is active (or when its store cannot be read).
pub(crate) fn auto_resume_supported(id: ProviderId) -> bool {
    crate::auto_resume::supports_auto_resume(id) && crate::auto_resume::is_auto_resume_available(id)
}

/// Copies the latest cached snapshot onto the detail DTO. Kept free of Tauri
/// state so the copy (including `pace_authoritative`) can be tested directly.
pub(crate) fn merge_cached_snapshot(
    detail: &mut ProviderDetail,
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    parsed_provider_id: ProviderId,
) {
    merge_cached_snapshot_at(
        detail,
        snapshot,
        settings,
        parsed_provider_id,
        Utc::now(),
        &Local,
    );
}

/// [`merge_cached_snapshot`] with the clock and the local time zone injected,
/// so the pace budget and chart can be tested at a fixed instant.
pub(crate) fn merge_cached_snapshot_at<Tz: TimeZone>(
    detail: &mut ProviderDetail,
    snapshot: &ProviderUsageSnapshot,
    settings: &Settings,
    parsed_provider_id: ProviderId,
    now: DateTime<Utc>,
    tz: &Tz,
) {
    detail.email = snapshot.account_email.clone();
    detail.plan = snapshot.plan_name.clone();
    detail.organization = snapshot.account_organization.clone();
    detail.dashboard_url =
        provider_dashboard_url(parsed_provider_id, settings, snapshot.plan_name.as_deref());
    if parsed_provider_id == ProviderId::Helmcode {
        detail.dashboard_url = Some(
            codexbar::providers::helmcode::dashboard_url_for_organization(
                snapshot.account_organization.as_deref(),
            )
            .to_string(),
        );
    }
    detail.source_label = if snapshot.source_label.is_empty() {
        None
    } else {
        Some(snapshot.source_label.clone())
    };
    detail.pace_authoritative = snapshot.pace_authoritative;
    detail.last_updated = Some(snapshot.updated_at.clone());
    if snapshot.error.is_none() {
        detail.usage_items =
            super::usage_item_descriptors(Some(snapshot), settings, parsed_provider_id);
        detail.session = Some(snapshot.primary.clone());
        detail.weekly = snapshot.secondary.clone();
        detail.primary_label = snapshot.primary_label.clone();
        detail.secondary_label = snapshot.secondary_label.clone();
        detail.tertiary = snapshot.tertiary.clone();
        detail.extra_rate_windows = snapshot.extra_rate_windows.clone();
        detail.inventory = snapshot.inventory.clone();
        detail.display_details = snapshot.display_details.clone();
        detail
            .display_details
            .retain(|row| row.hides_at.is_none_or(|at| at > Utc::now()));
        detail.subscription = snapshot.subscription.clone();
        detail.cost = snapshot.cost.clone();
        detail.pace = snapshot.pace.clone();
        detail.open_ai_api_usage = snapshot.open_ai_api_usage.clone();
        let paces = window_pace_details_in(snapshot, now, tz);
        detail.window_paces = (!paces.is_empty()).then_some(paces);
    }
    // Shown verbatim behind "Show details"; redact again so every cache
    // path (refresh, seed, restore) reaches the pane scrubbed.
    detail.last_error = snapshot
        .error
        .as_deref()
        .map(codexbar::core::SecretRedactor::redact);
    detail.error_state = Some(snapshot.error_state);
    detail.has_snapshot = true;
}

#[tauri::command]
pub fn get_provider_detail(
    app: tauri::AppHandle,
    provider_id: String,
) -> Result<ProviderDetail, String> {
    let (mut detail, settings, parsed_provider_id) = build_provider_detail(&provider_id)?;

    // Merge the latest cached snapshot, if any.
    let state = app.state::<Mutex<AppState>>();
    if let Ok(guard) = state.lock()
        && let Some(snap) = guard
            .provider_cache
            .iter()
            .find(|s| s.provider_id == detail.id)
    {
        merge_cached_snapshot(&mut detail, snap, &settings, parsed_provider_id);
    }

    if detail.usage_items.is_empty() {
        detail.usage_items = super::usage_item_descriptors(None, &settings, parsed_provider_id);
    }

    Ok(detail)
}

#[tauri::command]
pub fn revoke_provider_credentials(
    app: tauri::AppHandle,
    provider_id: String,
) -> Result<(), String> {
    // Best-effort: drop every app-managed credential for this provider so the
    // caller can follow up with a fresh login or import. Missing entries are
    // silently ignored. Each store is tried even when an earlier one fails (an
    // unreadable store refuses to be overwritten), and every failure is
    // reported together.
    let id = parse_provider_arg(&provider_id)?;
    let provider_id = id.cli_name();
    crate::auto_resume::clear(&app, id);
    let mut failures: Vec<String> = Vec::new();
    let mut store_held_credentials = false;

    let removed_key = ApiKeys::update(|keys| {
        let had_key = keys.keys.contains_key(provider_id);
        keys.remove(provider_id);
        had_key
    });
    match removed_key {
        Err(error) => {
            failures.push(format!("API key: {error}"));
            store_held_credentials = true;
        }
        Ok(had_key) => store_held_credentials |= had_key,
    }

    let removed_cookie = ManualCookies::update(|cookies| {
        let had_cookie = cookies.cookies.contains_key(provider_id);
        cookies.remove(provider_id);
        had_cookie
    });
    match removed_cookie {
        Err(error) => {
            failures.push(format!("Manual cookie: {error}"));
            store_held_credentials = true;
        }
        Ok(had_cookie) => store_held_credentials |= had_cookie,
    }

    let token_store = TokenAccountStore::new();
    match token_store.load() {
        Ok(mut token_accounts) => {
            let removed_accounts = token_accounts.remove(&id);
            if removed_accounts.is_some() {
                store_held_credentials = true;
            }
            if removed_accounts.is_some()
                && let Err(error) = token_store.save(&token_accounts)
            {
                failures.push(format!("Token accounts: {error}"));
                store_held_credentials = true;
            } else {
                let removed_ids: Vec<uuid::Uuid> = removed_accounts
                    .iter()
                    .flat_map(|data| data.accounts.iter().map(|account| account.id))
                    .collect();
                forget_provider_accounts(&app, id, &removed_ids);
            }
        }
        Err(error) => {
            failures.push(format!("Token accounts: {error}"));
            store_held_credentials = true;
        }
    }

    let write_guard = Settings::lock_writes();
    let mut settings = Settings::load();
    if settings.management_api_token(id).is_some() {
        store_held_credentials = true;
        settings.set_management_api_token(id, None);
        if let Err(error) = settings.save() {
            failures.push(format!("Access token: {error}"));
        }
    }
    drop(write_guard);

    // Some stores may be cleared even when another failed, so drop the
    // freshness stamp whenever one held credentials or clearing failed.
    if store_held_credentials || !failures.is_empty() {
        super::provider_refresh::credentials_changed(&app, id);
    }

    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join(" "))
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CredentialStorageStatusBridge {
    pub manual_cookies: String,
    pub api_keys: String,
    pub token_accounts: String,
    /// Provider access tokens kept in `settings.json` (Vercel personal budget,
    /// OpenRouter management key).
    pub access_tokens: String,
}

pub(crate) fn credential_file_status_label(status: SecureFileStatus) -> String {
    match status {
        SecureFileStatus::Missing => "missing".to_string(),
        SecureFileStatus::Plaintext => "plaintext".to_string(),
        SecureFileStatus::Protected(protection) => format!("protected:{protection}"),
        SecureFileStatus::Unreadable(_) => "unreadable".to_string(),
    }
}

fn optional_credential_status(path: Option<std::path::PathBuf>) -> String {
    path.map(|path| credential_file_status_label(secure_file::status(&path)))
        .unwrap_or_else(|| "unavailable".to_string())
}

/// Access tokens share `settings.json` with ordinary preferences, so the file
/// existing says nothing about them; report its protection only while a token
/// is actually stored.
pub(crate) fn access_token_status(
    settings: &Settings,
    settings_file_status: impl FnOnce() -> String,
) -> String {
    let any_stored = ProviderId::all()
        .iter()
        .any(|id| settings.management_api_token(*id).is_some());
    if any_stored {
        settings_file_status()
    } else {
        "missing".to_string()
    }
}

#[tauri::command]
pub fn get_credential_storage_status() -> CredentialStorageStatusBridge {
    CredentialStorageStatusBridge {
        manual_cookies: optional_credential_status(ManualCookies::cookies_path()),
        api_keys: optional_credential_status(ApiKeys::keys_path()),
        token_accounts: credential_file_status_label(secure_file::status(
            &TokenAccountStore::default_path(),
        )),
        access_tokens: access_token_status(&Settings::load(), || {
            optional_credential_status(Settings::settings_path())
        }),
    }
}
