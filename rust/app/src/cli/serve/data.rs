//! `/usage` and `/cost` data route handlers.
//!
//! Moved verbatim from the pre-0.48.0 serve module; the only 0.48.0 change is
//! the additive `daily` field on `/cost` — the web dashboard's daily spend bar
//! charts ride this array (upstream #2722 fetches `/cost` for the same data).
//!
//! `--request-timeout` (upstream parity) bounds both routes. Each provider gets
//! 0.8 of the request timeout: `/usage` fetches providers concurrently against
//! one deadline counted from the request start, and `/cost` scans them one
//! after another, each with a fresh budget capped at the request deadline. A
//! provider out of budget becomes a "timed out" row while its work carries on
//! in [`ServeOperations`], so the next request joins it rather than starting
//! another fetch. Upstream also serves the late result from a response cache;
//! this port has none, which is why the timeout is off by default.
//!
//! `/usage` error rows carry `errorKind` (and `signInUrl` for a browser
//! sign-in), like `usage --json`; see [`crate::cli::error_kind`]. `/cost`
//! timeout and failure rows carry `errorKind` too.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use futures::future::join_all;
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::cli::cost_period::{cost_totals_json, rolling_window_days, stamp_period, window_days};
use crate::cli::error_kind::{
    ERROR_KIND_TIMEOUT, ERROR_KIND_UNKNOWN, error_row, provider_error_row,
};
use crate::cli::usage::{
    LoadedAccounts, ProviderSelection, apply_stored_credentials, scope_key_lane_to, usage_pace_json,
};
use crate::core::{
    CostScanOptions, FetchContext, ProviderAccountData, ProviderFetchResult, ProviderId,
    SourceMode, TokenAccountSupport,
};
use crate::cost_reporting_period::CostReportingPeriod;
use crate::cost_scanner::{self, CostScanner};
use crate::providers::{
    close_unknown_account_lanes, instantiate_provider, unreadable_accounts_fail_closed,
};
use crate::settings::{ApiKeys, ManualCookies, Settings};

use super::collection::{AccountFetchEnvelope, ClaudeAccountsInput};
use super::dashboard::source::{PreparedUsageAccounts, prepare_usage_accounts};
use super::forced_spacing::ForcedSpacing;
use super::json_response;
use super::operations::{OperationMiss, ServeOperations};

/// Share of the request timeout each provider gets (upstream
/// `serveProviderTimeout`), so provider rows time out before the request
/// answers 504.
const PROVIDER_TIMEOUT_SHARE: f64 = 0.8;

/// Web fetch timeout, in seconds, while `--request-timeout` is off.
const DEFAULT_WEB_TIMEOUT_SECS: u64 = 60;

/// Deadlines for one `/usage` or `/cost` request (upstream
/// `serveRequestDeadline`, `serveProviderTimeout` and
/// `serveCostProviderDeadline`).
#[derive(Debug, Clone, Copy)]
pub(super) struct RequestBudget {
    started: Instant,
    timeout: Option<Duration>,
}

impl RequestBudget {
    /// Start the clock for one request; `None` disables every deadline.
    pub(super) fn start(timeout: Option<Duration>) -> Self {
        Self {
            started: Instant::now(),
            timeout,
        }
    }

    /// When the whole response is due; past it the route answers 504.
    pub(super) fn request_deadline(&self) -> Option<Instant> {
        self.timeout.map(|timeout| self.started + timeout)
    }

    fn provider_timeout(&self) -> Option<Duration> {
        self.timeout
            .map(|timeout| timeout.mul_f64(PROVIDER_TIMEOUT_SHARE))
    }

    /// `/usage` provider deadline, counted from the request start.
    fn usage_provider_deadline(&self) -> Option<Instant> {
        self.provider_timeout()
            .map(|timeout| self.started + timeout)
    }

    /// `/cost` deadline for a scan that starts at `now`: a full provider
    /// budget, never past the request deadline.
    fn cost_provider_deadline(&self, now: Instant) -> Option<Instant> {
        let provider = now + self.provider_timeout()?;
        Some(
            self.request_deadline()
                .map_or(provider, |request| provider.min(request)),
        )
    }

    /// Provider web fetch timeout: the provider budget (upstream passes it as
    /// `webTimeout`), or 60 s while the request timeout is off.
    fn web_timeout_secs(&self) -> u64 {
        self.provider_timeout()
            .map_or(DEFAULT_WEB_TIMEOUT_SECS, |timeout| timeout.as_secs().max(1))
    }
}

/// In-flight `/usage` fetches and `/cost` scans, shared by every request.
#[derive(Debug, Clone, Default)]
pub(super) struct DataOperations {
    usage: ServeOperations<Value>,
    cost: ServeOperations<Value>,
}

/// `/usage` provider selection. Upstream `serveProviderSelection`: an absent
/// or empty `provider` query follows the enabled providers, like a plain
/// `codexbar usage`; `enabled` runs only in that case.
pub(super) fn usage_selection(
    provider: Option<&str>,
    enabled: impl FnOnce() -> Vec<ProviderId>,
) -> anyhow::Result<ProviderSelection> {
    ProviderSelection::from_arg_or_enabled(provider.filter(|raw| !raw.is_empty()), enabled)
}

pub(super) async fn usage_response(
    provider: Option<&str>,
    budget: RequestBudget,
    force: bool,
    all_accounts: bool,
    operations: &DataOperations,
    spacing: &ForcedSpacing,
) -> String {
    let settings = Settings::load();
    let selection = match usage_selection(provider, || settings.get_enabled_provider_ids()) {
        Ok(selection) => selection,
        Err(error) => {
            return json_response(400, json!({ "error": error.to_string() }));
        }
    };
    let ctx = FetchContext {
        web_timeout: budget.web_timeout_secs(),
        // Serve `/usage` is a background poll read: keep the short optional-
        // join grace (upstream #2583), unlike `codexbar usage` which blocks
        // for the full completeness window.
        requires_optional_usage_completeness: false,
        ..FetchContext::default()
    };

    // Each provider's token accounts, saved cookies and stored keys are read
    // off the request task, once per request: the operation key, the fallback
    // row and any expanded account rows all come from the same read.
    let providers = selection.as_list();
    let redact_accounts = settings.hide_personal_info;
    let pace_work_days = settings.weekly_progress_work_days;
    let web_timeout = ctx.web_timeout;
    let prepared: HashMap<ProviderId, PreparedUsage> = tokio::task::spawn_blocking({
        let providers = providers.clone();
        let settings = settings.clone();
        let base_ctx = ctx.clone();
        move || {
            let raw_accounts: Result<HashMap<ProviderId, ProviderAccountData>, String> =
                crate::core::TokenAccountStore::new()
                    .load()
                    .map_err(|error| error.to_string());
            let cookies = ManualCookies::load();
            let api_keys = ApiKeys::load();
            let mut prepared = HashMap::new();
            for provider_id in providers {
                prepared.insert(
                    provider_id,
                    prepare_usage_provider(
                        provider_id,
                        &settings,
                        &base_ctx,
                        all_accounts,
                        redact_accounts,
                        &raw_accounts,
                        &cookies,
                        &api_keys,
                        web_timeout,
                    ),
                );
            }
            prepared
        }
    })
    .await
    .unwrap_or_default();
    let keys: HashMap<ProviderId, String> = prepared
        .iter()
        .map(|(id, entry)| (*id, entry.key.clone()))
        .collect();
    let prepared = std::sync::Arc::new(std::sync::Mutex::new(prepared));
    let rows = collect_usage_rows(
        providers,
        budget.usage_provider_deadline(),
        force,
        |provider_id| {
            keys.get(&provider_id).cloned().unwrap_or_else(|| {
                usage_operation_key(
                    provider_id,
                    all_accounts,
                    Some("unreadable"),
                    redact_accounts,
                    SourceMode::Auto,
                    "unavailable",
                )
            })
        },
        operations,
        spacing,
        move |provider_id| {
            let prepared = std::sync::Arc::clone(&prepared);
            async move {
                let entry = prepared
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .remove(&provider_id);
                let Some(entry) = entry else {
                    return usage_miss_row(provider_id, OperationMiss::Failed);
                };
                let (provider_ctx, accounts) = (entry.ctx, entry.accounts);
                // An expanded provider's account section builds each account's
                // own context (the stored key is only its fallback there). The
                // provider row below runs with the stored credentials, and only
                // when no section comes back.
                if let Some(section) = accounts.finish(web_timeout).await {
                    return Value::Array(account_usage_rows(
                        provider_id,
                        section,
                        pace_work_days,
                        redact_accounts,
                    ));
                }
                fetch_usage_row(provider_id, provider_ctx, pace_work_days).await
            }
        },
    )
    .await;
    json_response(200, Value::Array(rows))
}

struct PreparedUsage {
    ctx: FetchContext,
    key: String,
    accounts: PreparedUsageAccounts,
}

/// One provider's `/usage` preparation from the request's single read of the
/// token accounts, saved cookies and stored keys.
#[allow(
    clippy::too_many_arguments,
    reason = "one provider's preparation takes the request's single read and settings"
)]
fn prepare_usage_provider(
    provider_id: ProviderId,
    settings: &Settings,
    base_ctx: &FetchContext,
    all_accounts: bool,
    redact_accounts: bool,
    raw_accounts: &Result<HashMap<ProviderId, ProviderAccountData>, String>,
    cookies: &ManualCookies,
    api_keys: &ApiKeys,
    web_timeout: u64,
) -> PreparedUsage {
    let loaded = loaded_accounts_from(provider_id, settings, raw_accounts);
    let mut provider_ctx = base_ctx.clone();
    if !instantiate_provider(provider_id).cookies_off_keeps_key_lane()
        && let Err(error) =
            apply_stored_credentials(provider_id, settings, &loaded, &mut provider_ctx)
    {
        tracing::warn!(provider = provider_id.cli_name(), %error, "stored credentials unavailable");
        close_unknown_account_lanes(&mut provider_ctx);
    }
    scope_key_lane_to(
        provider_id,
        settings,
        &loaded,
        || cookies.clone(),
        &mut provider_ctx,
    );
    let accounts = if all_accounts {
        prepare_usage_accounts(
            provider_id,
            settings,
            raw_accounts,
            cookies,
            api_keys,
            web_timeout,
        )
    } else {
        PreparedUsageAccounts::None
    };
    let active_account = if all_accounts {
        accounts.key_part()
    } else {
        account_key_part(provider_id, settings, &loaded)
    };
    let cookie_choice = cookie_key_part(settings, provider_id, &provider_ctx);
    let mut key = usage_operation_key(
        provider_id,
        all_accounts,
        active_account.as_deref(),
        redact_accounts,
        provider_ctx.source_mode,
        &cookie_choice,
    );
    if all_accounts {
        // The account rows follow the saved usage source, which the provider
        // row's effective source does not show for every provider.
        key.push_str(":usage-source=");
        key.push_str(settings.usage_source(provider_id));
    }
    PreparedUsage {
        ctx: provider_ctx,
        key,
        accounts,
    }
}

fn loaded_accounts_from(
    provider_id: ProviderId,
    settings: &Settings,
    raw: &Result<HashMap<ProviderId, ProviderAccountData>, String>,
) -> LoadedAccounts {
    if !TokenAccountSupport::is_supported(provider_id) {
        return Ok(None);
    }
    match raw {
        Ok(accounts) => Ok(Some(
            accounts.get(&provider_id).cloned().unwrap_or_default(),
        )),
        Err(error) if unreadable_accounts_fail_closed(provider_id, settings) => {
            Err(anyhow::anyhow!("{error}"))
        }
        Err(_) => Ok(None),
    }
}

/// Rows for an expanded provider's account section: one row per account,
/// plus an error row when the section is incomplete.
fn account_usage_rows(
    provider_id: ProviderId,
    section: ClaudeAccountsInput,
    pace_work_days: Option<u8>,
    redact: bool,
) -> Vec<Value> {
    let mut rows: Vec<Value> = match section.accounts {
        Ok(accounts) => accounts
            .into_iter()
            .enumerate()
            .map(|(index, account)| {
                account_usage_row(provider_id, index, account, pace_work_days, redact)
            })
            .collect(),
        Err(error) => {
            // The section error can name the token store's path, which holds the
            // Windows user name, so it is neutral while personal info is hidden.
            let error = if redact {
                format!("{} account list unavailable", provider_id.cli_name())
            } else {
                error
            };
            vec![error_row(provider_id, &error, ERROR_KIND_UNKNOWN, None)]
        }
    };
    if section.incomplete {
        let message = format!("{} account list incomplete", provider_id.cli_name());
        rows.push(error_row(provider_id, &message, ERROR_KIND_UNKNOWN, None));
    }
    rows
}

/// One account's `/usage` row: the provider row plus an `account` field. The
/// field holds the label, or `Account N` (1-based) while `redact` is set, so
/// rows stay apart without naming the account. Error text is neutral while
/// redacted, because an account's error can name the account.
fn account_usage_row(
    provider_id: ProviderId,
    index: usize,
    account: AccountFetchEnvelope,
    pace_work_days: Option<u8>,
    redact: bool,
) -> Value {
    let AccountFetchEnvelope { label, fetch, .. } = account;
    let mut row = match fetch {
        Ok(mut result) => {
            if redact {
                redact_identity(&mut result);
            }
            usage_row(provider_id, result, pace_work_days)
        }
        Err(_) if redact => error_row(
            provider_id,
            &format!("{} account usage failed", provider_id.cli_name()),
            ERROR_KIND_UNKNOWN,
            None,
        ),
        Err(error) => error_row(provider_id, &error, ERROR_KIND_UNKNOWN, None),
    };
    let name = if redact {
        format!("Account {}", index + 1)
    } else {
        label
    };
    row["account"] = json!(name);
    row
}

/// Drops the identity fields an account row would otherwise carry while
/// personal info is hidden: email, organization and the cost's account id. The
/// plan (`loginMethod`) stays.
fn redact_identity(result: &mut ProviderFetchResult) {
    result.usage.account_email = None;
    result.usage.account_organization = None;
    if let Some(cost) = result.cost.as_mut() {
        cost.account_id = None;
    }
}

/// One provider's `/usage` row.
async fn fetch_usage_row(
    provider_id: ProviderId,
    ctx: FetchContext,
    pace_work_days: Option<u8>,
) -> Value {
    let provider = instantiate_provider(provider_id);
    match crate::browser::choice::scoped_for(provider_id, provider.fetch_usage(&ctx)).await {
        Ok(result) => usage_row(provider_id, result, pace_work_days),
        Err(error) => provider_error_row(provider.as_ref(), &error),
    }
}

/// A successful `/usage` row. `pace` uses the same rules as `usage --json`
/// and is omitted when no lane yields one.
fn usage_row(
    provider_id: ProviderId,
    result: ProviderFetchResult,
    pace_work_days: Option<u8>,
) -> Value {
    let pace = usage_pace_json(provider_id, &result.usage, pace_work_days);
    let mut row = json!({
        "provider": provider_id.cli_name(),
        "source": result.source_label,
        "usage": result.usage,
        "cost": result.cost,
    });
    if let Some(pace) = pace {
        row["pace"] = pace;
    }
    row
}

/// The single-flight key of one provider's `/usage` measurement. An
/// `allAccounts` request has its own key, so its account rows never join a
/// plain fetch of the same provider, and a plain request never joins theirs.
/// Expanded rows are rendered with the privacy setting of the request that
/// started the fetch, so with `all_accounts` a request in the other privacy
/// mode (`redact`) gets its own key and does not join that fetch.
fn usage_operation_key(
    provider_id: ProviderId,
    all_accounts: bool,
    active_account: Option<&str>,
    redact: bool,
    source: SourceMode,
    cookie_choice: &str,
) -> String {
    let source = match source {
        SourceMode::Auto => "auto",
        SourceMode::OAuth => "oauth",
        SourceMode::Web => "web",
        SourceMode::Cli => "cli",
    };
    let mut key = format!(
        "{}:source={source}:cookie={cookie_choice}",
        provider_id.cli_name()
    );
    if let Some(account) = active_account {
        key.push_str(":account=");
        key.push_str(account);
    }
    if all_accounts {
        key.push_str(":all-accounts");
        if redact {
            key.push_str(":redacted");
        }
    }
    key
}

/// The cookie source and a hash of the effective cookie header, never the
/// cookie itself. Changing cookies Off, the saved cookie or its source starts a
/// new measurement.
fn cookie_key_part(settings: &Settings, provider_id: ProviderId, ctx: &FetchContext) -> String {
    let mut part = settings.cookie_source(provider_id).to_string();
    if let Some(header) = ctx.manual_cookie_header.as_deref() {
        let mut hasher = DefaultHasher::new();
        header.hash(&mut hasher);
        part.push_str(&format!(":header={:x}", hasher.finish()));
    }
    if ctx.manual_cookie_missing {
        part.push_str(":missing");
    }
    part
}

/// What the operation key says about the token account a plain fetch runs with
/// under the request's `settings`: its id and a hash of its credential, so a
/// replaced cookie starts a new fetch. A fetch refused because the accounts
/// could not be read never shares an operation with one that has no account
/// (`None`). The key stays in memory and is never logged.
fn account_key_part(
    provider_id: ProviderId,
    settings: &Settings,
    loaded: &LoadedAccounts,
) -> Option<String> {
    let Ok(data) = loaded else {
        return Some("unreadable".to_string());
    };
    settings
        .selected_token_account(provider_id, data.as_ref())
        .map(|account| {
            let mut hasher = DefaultHasher::new();
            account.token.hash(&mut hasher);
            format!("{}:{:x}", account.id, hasher.finish())
        })
}

/// `/usage` rows in `providers` order (upstream `serveCollectUsageOutputs`).
/// Providers are fetched concurrently; one still running at `deadline`
/// becomes a timeout row, and its fetch carries on for a later request to
/// join. A `force` request starts a new measurement only once the provider's
/// forced-start spacing has passed; it joins a running one without waiting.
/// A fetch may yield several rows as a JSON array (one per account); they are
/// spliced in place.
async fn collect_usage_rows<F, Fut>(
    providers: Vec<ProviderId>,
    deadline: Option<Instant>,
    force: bool,
    key_of: impl Fn(ProviderId) -> String,
    operations: &DataOperations,
    spacing: &ForcedSpacing,
    fetch: F,
) -> Vec<Value>
where
    F: Fn(ProviderId) -> Fut,
    Fut: Future<Output = Value> + Send + 'static,
{
    let fetch = &fetch;
    let key_of = &key_of;
    join_all(providers.into_iter().map(|provider_id| async move {
        let key = key_of(provider_id);
        let value = operations
            .usage
            .value_gated(
                &key,
                deadline,
                || spacing.gate(provider_id.cli_name(), force),
                || fetch(provider_id),
            )
            .await;
        match value {
            Ok(Value::Array(rows)) => rows,
            Ok(row) => vec![row],
            Err(miss) => vec![usage_miss_row(provider_id, miss)],
        }
    }))
    .await
    .into_iter()
    .flatten()
    .collect()
}

/// Row for a provider whose `/usage` fetch gave no value in time.
fn usage_miss_row(provider_id: ProviderId, miss: OperationMiss) -> Value {
    let name = provider_id.cli_name();
    let (error, kind) = match miss {
        OperationMiss::TimedOut => (format!("{name} usage timed out"), ERROR_KIND_TIMEOUT),
        OperationMiss::Failed => (format!("{name} usage failed"), ERROR_KIND_UNKNOWN),
    };
    error_row(provider_id, &error, kind, None)
}

pub(super) async fn cost_response(
    provider: Option<&str>,
    budget: RequestBudget,
    operations: &DataOperations,
) -> String {
    let selection = match ProviderSelection::from_arg(provider) {
        Ok(selection) => selection,
        Err(error) => {
            return json_response(400, json!({ "error": error.to_string() }));
        }
    };
    // The saved selection is read per request, so a change in Settings (or a
    // month rollover for month to date) applies without restarting `serve`.
    // There is no `/cost` response cache; the scanners' own caches are keyed by
    // the resolved day range, so one period never reuses another's entries.
    let period = Settings::load().cost_reporting_period;
    let rows = collect_cost_rows(
        selection.as_list(),
        &period.raw(),
        budget,
        &operations.cost,
        |provider_id| scan_cost_row(provider_id, period),
    )
    .await;
    json_response(200, Value::Array(rows))
}

/// `/cost` rows in `providers` order (upstream `serveCollectCostPayloads`).
/// Scans run one after another; each gets its own provider budget from when
/// it starts, capped at the request deadline, and a scan still running then
/// becomes a timeout row.
async fn collect_cost_rows<F, Fut>(
    providers: Vec<ProviderId>,
    period_key: &str,
    budget: RequestBudget,
    operations: &ServeOperations<Value>,
    scan: F,
) -> Vec<Value>
where
    F: Fn(ProviderId) -> Fut,
    Fut: Future<Output = Value> + Send + 'static,
{
    let mut rows = Vec::with_capacity(providers.len());
    for provider_id in providers {
        let deadline = budget.cost_provider_deadline(Instant::now());
        let key = format!("{}|{period_key}", provider_id.cli_name());
        let row = operations
            .value(&key, deadline, || scan(provider_id))
            .await
            .unwrap_or_else(|miss| cost_miss_row(provider_id, miss));
        rows.push(row);
    }
    rows
}

/// Row for a provider whose `/cost` scan gave no value in time.
fn cost_miss_row(provider_id: ProviderId, miss: OperationMiss) -> Value {
    let name = provider_id.cli_name();
    let (error, kind) = match miss {
        OperationMiss::TimedOut => (format!("{name} cost refresh timed out"), ERROR_KIND_TIMEOUT),
        OperationMiss::Failed => (format!("{name} cost refresh failed"), ERROR_KIND_UNKNOWN),
    };
    error_row(provider_id, &error, kind, None)
}

/// One provider's `/cost` row. The scans read local history synchronously,
/// so they run on the blocking pool, where a request that stops waiting
/// cannot stall the server.
async fn scan_cost_row(provider_id: ProviderId, period: CostReportingPeriod) -> Value {
    tokio::task::spawn_blocking(move || cost_row(provider_id, period))
        .await
        .unwrap_or_else(|_| cost_miss_row(provider_id, OperationMiss::Failed))
}

/// Scan one provider's local cost history for `period` (blocking).
fn cost_row(provider_id: ProviderId, period: CostReportingPeriod) -> Value {
    let days = window_days(period);
    if provider_id == ProviderId::Antigravity {
        use crate::providers::antigravity::local_sessions;
        let history = local_sessions::summarize(days);
        // Upstream 0.64 `serve` refreshes unknown-model pricing in the
        // background; a later `/cost` read picks up the new prices. Blocking
        // pool threads run inside the runtime, so the refresh can be spawned.
        if let Some(refresh) = local_sessions::background_pricing_refresh(&history) {
            tokio::spawn(refresh);
        }
        let mut payload =
            crate::spend_contract::local_token_history_json("antigravity", &history, days);
        stamp_period(&mut payload, period);
        return payload;
    }
    if provider_id == ProviderId::Muse {
        let report = crate::providers::muse::local_usage::scan(days, None);
        let history: crate::spend_contract::LocalTokenHistorySummary = report.into();
        let mut payload = crate::spend_contract::local_token_history_json("muse", &history, days);
        stamp_period(&mut payload, period);
        return payload;
    }
    if let Some(history) = instantiate_provider(provider_id).local_token_history(days) {
        let mut payload =
            crate::spend_contract::local_token_history_json(provider_id.cli_name(), &history, days);
        stamp_period(&mut payload, period);
        return payload;
    }
    let scanner = CostScanner::for_period(period).with_options(CostScanOptions::app_driven());
    let (summary, daily) = match provider_id {
        ProviderId::Codex => (scanner.scan_codex(), None),
        ProviderId::Claude => {
            let snapshot = scanner.scan_claude_chart_snapshot_with_cancel(None);
            (
                snapshot.summary,
                Some((snapshot.daily_cost, snapshot.daily_incomplete)),
            )
        }
        ProviderId::Pi => (scanner.scan_pi(), None),
        _ => {
            return json!({
                "provider": provider_id.cli_name(),
                "supported": false,
                "error": "Local cost scanning not available for this provider"
            });
        }
    };
    // Claude's snapshot derives the summary, chart rows and incomplete markers
    // in one transcript walk. Other providers use the shared daily-history
    // path, capped at one year for All.
    let (daily_cost, daily_incomplete) = daily.unwrap_or_else(|| {
        cost_scanner::get_daily_cost_and_incomplete_history(
            provider_id.cli_name(),
            rolling_window_days(period),
        )
    });
    let mut payload = json!({
        "provider": provider_id.cli_name(),
        "supported": true,
        "days_scanned": days,
        "totals": cost_totals_json(provider_id.cli_name(), &summary),
        "cost": {
            "total_usd": summary.total_cost_usd,
            "currency": "USD"
        },
        "daily": daily_json_with_incomplete(daily_cost, &daily_incomplete),
        "tokens": {
            "input": summary.input_tokens,
            "output": summary.output_tokens,
            "cached": summary.cached_tokens
        },
        "sessions_count": summary.sessions_count,
        "by_model": summary.by_model,
    });
    // Only emitted when a scan excluded preliminary Claude proxy rows.
    if summary.incomplete_request_count > 0
        && let Some(object) = payload.as_object_mut()
    {
        object.insert(
            "incompleteRequestCount".to_string(),
            json!(summary.incomplete_request_count),
        );
    }
    stamp_period(&mut payload, period);
    payload
}

/// Dashboard-charts shape for one provider's daily spend: [{date, totalCost}].
/// Days with incomplete Claude requests also carry `incompleteRequestCount`.
#[cfg(test)]
fn daily_json(daily: Vec<(String, Option<f64>)>) -> serde_json::Value {
    daily_json_with_incomplete(daily, &[])
}

fn daily_json_with_incomplete(
    daily: Vec<(String, Option<f64>)>,
    incomplete: &[(String, u32)],
) -> serde_json::Value {
    serde_json::Value::Array(
        daily
            .into_iter()
            .map(|(date, cost_usd)| {
                let count = incomplete
                    .iter()
                    .find(|(day, _)| *day == date)
                    .map(|(_, count)| *count)
                    .filter(|count| *count > 0);
                let mut row = json!({ "date": date, "totalCost": cost_usd });
                if let (Some(count), Some(object)) = (count, row.as_object_mut()) {
                    object.insert("incompleteRequestCount".to_string(), json!(count));
                }
                row
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn budget(timeout: Option<Duration>) -> RequestBudget {
        RequestBudget::start(timeout)
    }

    /// Never resolves on its own; the paused test clock jumps to the deadline.
    async fn stuck_row() -> Value {
        std::future::pending::<Value>().await
    }

    fn ready_row(provider_id: ProviderId) -> Value {
        json!({ "provider": provider_id.cli_name(), "usage": {} })
    }

    /// The paused clock lands on whole-millisecond timer ticks.
    fn assert_elapsed(started: Instant, expected: Duration) {
        let elapsed = started.elapsed();
        assert!(
            elapsed >= expected && elapsed < expected + Duration::from_millis(5),
            "elapsed {elapsed:?}, expected {expected:?}"
        );
    }

    #[test]
    fn budget_off_sets_no_deadlines() {
        let off = budget(None);
        assert_eq!(off.request_deadline(), None);
        assert_eq!(off.usage_provider_deadline(), None);
        assert_eq!(off.cost_provider_deadline(Instant::now()), None);
        assert_eq!(off.web_timeout_secs(), 60);
    }

    #[test]
    fn providers_get_four_fifths_of_the_request_budget() {
        let budget = budget(Some(Duration::from_secs(10)));
        let started = budget.started;
        assert_eq!(
            budget.request_deadline(),
            Some(started + Duration::from_secs(10))
        );
        assert_eq!(
            budget.usage_provider_deadline(),
            Some(started + Duration::from_secs(8))
        );
        // A cost scan gets a full provider budget from its own start ...
        assert_eq!(
            budget.cost_provider_deadline(started + Duration::from_secs(1)),
            Some(started + Duration::from_secs(9))
        );
        // ... but never runs past the request deadline.
        assert_eq!(
            budget.cost_provider_deadline(started + Duration::from_secs(5)),
            Some(started + Duration::from_secs(10))
        );
        assert_eq!(budget.web_timeout_secs(), 8);
        let short = RequestBudget::start(Some(Duration::from_millis(500)));
        assert_eq!(
            short.web_timeout_secs(),
            1,
            "web timeouts stay at least 1 s"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn usage_rows_keep_order_and_time_out_only_the_slow_provider() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let budget = budget(Some(Duration::from_secs(10)));
        let started = Instant::now();
        let rows = collect_usage_rows(
            vec![ProviderId::Claude, ProviderId::Codex, ProviderId::Pi],
            budget.usage_provider_deadline(),
            false,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| async move {
                if provider_id == ProviderId::Claude {
                    stuck_row().await
                } else {
                    ready_row(provider_id)
                }
            },
        )
        .await;
        assert_elapsed(started, Duration::from_secs(8));
        assert_eq!(
            rows,
            vec![
                json!({
                    "provider": "claude",
                    "error": "claude usage timed out",
                    "errorKind": "timeout",
                }),
                json!({ "provider": "codex", "usage": {} }),
                json!({ "provider": "pi", "usage": {} }),
            ]
        );
        assert!(
            operations.usage.is_running(&usage_operation_key(
                ProviderId::Claude,
                false,
                None,
                false,
                SourceMode::Auto,
                "auto",
            )),
            "the slow fetch keeps running for the next request"
        );
    }

    /// One row that counts how many times its fetch runs.
    async fn counted_row(
        runs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        provider_id: ProviderId,
    ) -> Value {
        runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        ready_row(provider_id)
    }

    /// A row that takes 10 s to fetch and counts its runs.
    async fn slow_counted_row(
        runs: std::sync::Arc<std::sync::atomic::AtomicUsize>,
        provider_id: ProviderId,
    ) -> Value {
        runs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_secs(10)).await;
        ready_row(provider_id)
    }

    #[tokio::test(start_paused = true)]
    async fn forced_usage_waits_five_seconds_only_for_the_same_provider() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        collect_usage_rows(
            vec![ProviderId::Claude],
            None,
            false,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| async move { ready_row(provider_id) },
        )
        .await;

        let started = Instant::now();
        let fetched = std::sync::Arc::new(std::sync::Mutex::new(Vec::<(String, Duration)>::new()));
        let recorder = std::sync::Arc::clone(&fetched);
        let rows = collect_usage_rows(
            vec![ProviderId::Claude, ProviderId::Codex],
            None,
            true,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            move |provider_id| {
                let recorder = std::sync::Arc::clone(&recorder);
                async move {
                    recorder
                        .lock()
                        .unwrap()
                        .push((provider_id.cli_name().to_string(), started.elapsed()));
                    ready_row(provider_id)
                }
            },
        )
        .await;
        assert_eq!(
            rows,
            vec![ready_row(ProviderId::Claude), ready_row(ProviderId::Codex)]
        );
        let fetched = fetched.lock().unwrap().clone();
        let fetch_at = |name: &str| {
            fetched
                .iter()
                .find(|(provider, _)| provider == name)
                .map(|(_, elapsed)| *elapsed)
                .unwrap()
        };
        let claude = fetch_at("claude");
        assert!(
            claude >= Duration::from_secs(5)
                && claude < Duration::from_secs(5) + Duration::from_millis(5),
            "forced claude waits 5 s after the normal claude start, got {claude:?}"
        );
        assert!(
            fetch_at("codex") < Duration::from_millis(5),
            "a forced codex fetch does not wait for claude"
        );
    }

    /// Start of the one `claude` measurement that `collect_usage_rows` runs,
    /// measured from `base` when its fetch actually starts.
    async fn claude_fetch_start(
        operations: &DataOperations,
        spacing: &ForcedSpacing,
        base: Instant,
        force: bool,
        all_accounts: bool,
    ) -> Duration {
        let started = std::sync::Arc::new(std::sync::Mutex::new(None::<Duration>));
        let slot = std::sync::Arc::clone(&started);
        collect_usage_rows(
            vec![ProviderId::Claude],
            None,
            force,
            |id| usage_operation_key(id, all_accounts, None, false, SourceMode::Auto, "auto"),
            operations,
            spacing,
            move |provider_id| {
                let slot = std::sync::Arc::clone(&slot);
                async move {
                    *slot.lock().unwrap() = Some(base.elapsed());
                    ready_row(provider_id)
                }
            },
        )
        .await;
        let at = started.lock().unwrap();
        at.expect("the fetch ran")
    }

    #[tokio::test(start_paused = true)]
    async fn forced_spacing_is_not_reset_by_a_later_normal_start() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let base = Instant::now();
        claude_fetch_start(&operations, &spacing, base, false, false).await;
        // Forced plain start: due 5 s after the normal start at 0 s.
        let pending = tokio::spawn({
            let operations = operations.clone();
            let spacing = spacing.clone();
            async move { claude_fetch_start(&operations, &spacing, base, true, false).await }
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        // Normal all-accounts start at 1 s (its own key, no wait).
        let normal_all = claude_fetch_start(&operations, &spacing, base, false, true).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        // Forced all-accounts start at 2 s must still wait for the forced plain start.
        let forced_all = claude_fetch_start(&operations, &spacing, base, true, true).await;
        let forced_plain = pending.await.unwrap();
        assert!(
            normal_all < Duration::from_secs(2),
            "normal start does not wait"
        );
        assert!(
            forced_all >= forced_plain + Duration::from_secs(5),
            "forced starts 5 s apart: plain {forced_plain:?}, all-accounts {forced_all:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    // Pins the per-operation gate only: `ForcedSpacing` is reserved once per
    // operation, and the account fetches inside it are not gated again.
    async fn forced_all_accounts_measurement_waits_once_for_its_accounts() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let base = Instant::now();
        claude_fetch_start(&operations, &spacing, base, false, false).await;
        let rows = collect_usage_rows(
            vec![ProviderId::Claude],
            None,
            true,
            |id| usage_operation_key(id, true, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| async move {
                // Two accounts, one second each, inside one gated measurement.
                tokio::time::sleep(Duration::from_secs(1)).await;
                tokio::time::sleep(Duration::from_secs(1)).await;
                Value::Array(vec![ready_row(provider_id), ready_row(provider_id)])
            },
        )
        .await;
        assert_eq!(rows.len(), 2, "both account rows come from one measurement");
        // 5 s spacing after the plain start at 0 s, then 2 s of account fetches.
        assert_elapsed(base, Duration::from_secs(7));
    }

    /// The forced-start spacing belongs to the provider, so a plain and an
    /// `allAccounts` forced request for it cannot start back to back.
    #[tokio::test(start_paused = true)]
    async fn forced_spacing_is_shared_by_plain_and_all_account_usage() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        collect_usage_rows(
            vec![ProviderId::Claude],
            None,
            false,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| async move { ready_row(provider_id) },
        )
        .await;

        let started = Instant::now();
        let fetched = std::sync::Arc::new(std::sync::Mutex::new(Vec::<Duration>::new()));
        let recorder = std::sync::Arc::clone(&fetched);
        let rows = collect_usage_rows(
            vec![ProviderId::Claude],
            None,
            true,
            |id| usage_operation_key(id, true, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            move |provider_id| {
                let recorder = std::sync::Arc::clone(&recorder);
                async move {
                    recorder.lock().unwrap().push(started.elapsed());
                    ready_row(provider_id)
                }
            },
        )
        .await;
        assert_eq!(rows, vec![ready_row(ProviderId::Claude)]);
        let waited = fetched.lock().unwrap()[0];
        assert!(
            waited >= Duration::from_secs(5)
                && waited < Duration::from_secs(5) + Duration::from_millis(5),
            "the allAccounts fetch waits out the plain fetch's spacing, got {waited:?}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn forced_usage_joins_a_running_measurement() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let started = Instant::now();
        let (normal, forced) = tokio::join!(
            collect_usage_rows(
                vec![ProviderId::Claude],
                None,
                false,
                |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
                &operations,
                &spacing,
                |provider_id| { slow_counted_row(std::sync::Arc::clone(&runs), provider_id) }
            ),
            async {
                tokio::time::sleep(Duration::from_secs(1)).await;
                collect_usage_rows(
                    vec![ProviderId::Claude],
                    None,
                    true,
                    |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
                    &operations,
                    &spacing,
                    |provider_id| slow_counted_row(std::sync::Arc::clone(&runs), provider_id),
                )
                .await
            },
        );
        assert_eq!(
            runs.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the forced request joins the running fetch instead of starting one"
        );
        assert_eq!(normal, forced);
        assert_elapsed(started, Duration::from_secs(10));
    }

    #[tokio::test(start_paused = true)]
    async fn timed_out_forced_usage_keeps_waiting_for_its_slot() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        collect_usage_rows(
            vec![ProviderId::Claude],
            None,
            false,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| async move { ready_row(provider_id) },
        )
        .await;

        let runs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let rows = collect_usage_rows(
            vec![ProviderId::Claude],
            Some(Instant::now() + Duration::from_secs(1)),
            true,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| counted_row(std::sync::Arc::clone(&runs), provider_id),
        )
        .await;
        assert_eq!(
            rows,
            vec![json!({
                "provider": "claude",
                "error": "claude usage timed out",
                "errorKind": "timeout",
            })]
        );
        assert!(
            operations.usage.is_running(&usage_operation_key(
                ProviderId::Claude,
                false,
                None,
                false,
                SourceMode::Auto,
                "auto",
            )),
            "the waiting measurement keeps its slot"
        );
        assert_eq!(
            runs.load(std::sync::atomic::Ordering::SeqCst),
            0,
            "no fetch starts before the 5 s spacing"
        );
        tokio::time::sleep(Duration::from_secs(5)).await;
        assert_eq!(
            runs.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the fetch starts once the spacing has passed"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn normal_usage_requests_do_not_wait_between_starts() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let started = Instant::now();
        for _ in 0..2 {
            collect_usage_rows(
                vec![ProviderId::Claude],
                None,
                false,
                |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
                &operations,
                &spacing,
                |provider_id| async move { ready_row(provider_id) },
            )
            .await;
        }
        assert_elapsed(started, Duration::ZERO);
    }

    #[tokio::test(start_paused = true)]
    async fn usage_rows_wait_for_every_provider_without_a_deadline() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let rows = collect_usage_rows(
            vec![ProviderId::Codex, ProviderId::Claude],
            None,
            false,
            |id| usage_operation_key(id, false, None, false, SourceMode::Auto, "auto"),
            &operations,
            &spacing,
            |provider_id| async move {
                tokio::time::sleep(Duration::from_secs(120)).await;
                ready_row(provider_id)
            },
        )
        .await;
        assert_eq!(
            rows,
            vec![
                json!({ "provider": "codex", "usage": {} }),
                json!({ "provider": "claude", "usage": {} }),
            ]
        );
    }

    /// An active token account is part of the key: a request for another
    /// account runs its own fetch while the first account's fetch is in flight.
    #[tokio::test]
    async fn each_active_account_gets_its_own_usage_operation() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let gate = std::sync::Arc::new(tokio::sync::Notify::new());
        let first = tokio::spawn({
            let operations = operations.clone();
            let spacing = spacing.clone();
            let gate = std::sync::Arc::clone(&gate);
            async move {
                collect_usage_rows(
                    vec![ProviderId::Codex],
                    None,
                    false,
                    |id| {
                        usage_operation_key(
                            id,
                            false,
                            Some("account-a"),
                            false,
                            SourceMode::Auto,
                            "auto",
                        )
                    },
                    &operations,
                    &spacing,
                    move |_| {
                        let gate = std::sync::Arc::clone(&gate);
                        async move {
                            gate.notified().await;
                            json!({ "provider": "codex", "source": "account-a" })
                        }
                    },
                )
                .await
            }
        });
        while !operations.usage.is_running(&usage_operation_key(
            ProviderId::Codex,
            false,
            Some("account-a"),
            false,
            SourceMode::Auto,
            "auto",
        )) {
            tokio::task::yield_now().await;
        }

        let second = collect_usage_rows(
            vec![ProviderId::Codex],
            None,
            false,
            |id| {
                usage_operation_key(
                    id,
                    false,
                    Some("account-b"),
                    false,
                    SourceMode::Auto,
                    "auto",
                )
            },
            &operations,
            &spacing,
            |_| async { json!({ "provider": "codex", "source": "account-b" }) },
        )
        .await;
        assert_eq!(
            second,
            vec![json!({ "provider": "codex", "source": "account-b" })],
            "account-b's request does not join account-a's fetch"
        );
        gate.notify_one();
        assert_eq!(
            first.await.unwrap(),
            vec![json!({ "provider": "codex", "source": "account-a" })]
        );
    }

    #[test]
    fn the_operation_key_and_the_fetch_name_the_same_account() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let mut data = crate::core::ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new("A", "session=fixture-a"));
            data.add_account(crate::core::TokenAccount::new("B", "session=fixture-b"));
            data.set_active(1);
            let id = data.accounts[1].id.to_string();
            let mut replaced = data.clone();
            replaced.accounts[1].token = "session=fixture-c".to_string();
            let loaded: LoadedAccounts = Ok(Some(data));
            let settings = Settings::default();
            let mut ctx = FetchContext::default();
            scope_key_lane_to(
                ProviderId::Mistral,
                &settings,
                &loaded,
                ManualCookies::default,
                &mut ctx,
            );
            let part =
                |loaded: &LoadedAccounts| account_key_part(ProviderId::Mistral, &settings, loaded);
            let key = part(&loaded).unwrap();
            assert!(key.starts_with(&id));
            assert!(
                !key.contains("fixture"),
                "the key never holds the credential"
            );
            assert!(ctx.manual_cookie_header.unwrap().contains("fixture-b"));

            // The same account with a replaced cookie is another measurement.
            let replaced = part(&Ok(Some(replaced))).unwrap();
            assert!(replaced.starts_with(&id));
            assert_ne!(replaced, key);
            // A refused fetch never joins one that runs without an account.
            assert_eq!(part(&Ok(None)), None);
            assert!(part(&Err(anyhow::anyhow!("unreadable"))).is_some());
        });
    }

    #[test]
    fn usage_keys_separate_active_accounts_and_shapes() {
        let codex = ProviderId::Codex;
        assert_eq!(
            usage_operation_key(codex, false, None, false, SourceMode::Auto, "auto"),
            "codex:source=auto:cookie=auto"
        );
        assert_ne!(
            usage_operation_key(
                codex,
                false,
                Some("account-a"),
                false,
                SourceMode::Auto,
                "auto"
            ),
            usage_operation_key(
                codex,
                false,
                Some("account-b"),
                false,
                SourceMode::Auto,
                "auto"
            ),
        );
        assert_ne!(
            usage_operation_key(
                codex,
                false,
                Some("account-a"),
                false,
                SourceMode::Auto,
                "auto"
            ),
            usage_operation_key(
                codex,
                true,
                Some("account-a"),
                false,
                SourceMode::Auto,
                "auto"
            ),
        );
    }

    #[test]
    fn usage_keys_include_the_effective_source_and_cookie_without_the_cookie() {
        let codex = ProviderId::Codex;
        let mut settings = Settings::default();
        settings.set_cookie_source(codex, "manual");
        let mut ctx = FetchContext {
            source_mode: SourceMode::Auto,
            manual_cookie_header: Some("session=fixture-secret".to_string()),
            ..FetchContext::default()
        };
        let cookie = cookie_key_part(&settings, codex, &ctx);
        let manual = usage_operation_key(codex, false, None, false, SourceMode::Auto, &cookie);
        assert!(
            !manual.contains("fixture-secret"),
            "the key never holds the cookie"
        );
        assert_ne!(
            manual,
            usage_operation_key(codex, false, None, false, SourceMode::Web, &cookie),
            "the effective source is part of the key"
        );

        ctx.manual_cookie_header = Some("session=other".to_string());
        let replaced = cookie_key_part(&settings, codex, &ctx);
        assert_ne!(cookie, replaced);
        assert_ne!(
            manual,
            usage_operation_key(codex, false, None, false, SourceMode::Auto, &replaced),
            "a replaced cookie is another measurement"
        );

        settings.set_cookie_source(codex, "off");
        ctx.manual_cookie_header = None;
        ctx.manual_cookie_missing = true;
        let off_cookie = cookie_key_part(&settings, codex, &ctx);
        assert_ne!(
            manual,
            usage_operation_key(codex, false, None, false, SourceMode::Auto, &off_cookie),
            "cookies Off is another measurement"
        );
    }

    #[tokio::test]
    async fn changing_cookie_or_usage_source_starts_a_new_usage_operation() {
        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let gate = std::sync::Arc::new(tokio::sync::Notify::new());
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Codex, "manual");
        let mut ctx = FetchContext {
            source_mode: SourceMode::Auto,
            manual_cookie_header: Some("session=fixture-secret".to_string()),
            ..FetchContext::default()
        };
        let cookie_auto = cookie_key_part(&settings, ProviderId::Codex, &ctx);
        let key_auto = usage_operation_key(
            ProviderId::Codex,
            false,
            None,
            false,
            SourceMode::Auto,
            &cookie_auto,
        );
        assert!(
            !key_auto.contains("fixture-secret"),
            "the key never holds the cookie"
        );

        let first = tokio::spawn({
            let operations = operations.clone();
            let spacing = spacing.clone();
            let gate = std::sync::Arc::clone(&gate);
            let key = key_auto.clone();
            async move {
                collect_usage_rows(
                    vec![ProviderId::Codex],
                    None,
                    false,
                    move |_| key.clone(),
                    &operations,
                    &spacing,
                    move |_| {
                        let gate = std::sync::Arc::clone(&gate);
                        async move {
                            gate.notified().await;
                            json!({ "provider": "codex", "source": "auto" })
                        }
                    },
                )
                .await
            }
        });
        while !operations.usage.is_running(&key_auto) {
            tokio::task::yield_now().await;
        }

        // Cookies Off while the first fetch is still in flight starts a new
        // operation instead of joining it.
        settings.set_cookie_source(ProviderId::Codex, "off");
        ctx.manual_cookie_header = None;
        ctx.manual_cookie_missing = true;
        let cookie_off = cookie_key_part(&settings, ProviderId::Codex, &ctx);
        let key_off = usage_operation_key(
            ProviderId::Codex,
            false,
            None,
            false,
            SourceMode::Auto,
            &cookie_off,
        );
        assert_ne!(key_auto, key_off);
        let second = collect_usage_rows(
            vec![ProviderId::Codex],
            None,
            false,
            move |_| key_off.clone(),
            &operations,
            &spacing,
            |_| async { json!({ "provider": "codex", "source": "off" }) },
        )
        .await;
        assert_eq!(
            second,
            vec![json!({ "provider": "codex", "source": "off" })]
        );

        // A changed usage source also gets its own operation.
        let key_web = usage_operation_key(
            ProviderId::Codex,
            false,
            None,
            false,
            SourceMode::Web,
            &cookie_off,
        );
        assert_ne!(key_auto, key_web);
        let third = collect_usage_rows(
            vec![ProviderId::Codex],
            None,
            false,
            move |_| key_web.clone(),
            &operations,
            &spacing,
            |_| async { json!({ "provider": "codex", "source": "web" }) },
        )
        .await;
        assert_eq!(third, vec![json!({ "provider": "codex", "source": "web" })]);
        assert!(
            operations.usage.is_running(&key_auto),
            "the first fetch is still in flight"
        );

        gate.notify_one();
        assert_eq!(
            first.await.unwrap(),
            vec![json!({ "provider": "codex", "source": "auto" })]
        );
    }

    #[test]
    fn usage_preparation_applies_saved_cookies_and_blocks_off_like_usage() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let id = ProviderId::Lumo;
            let mut settings = Settings::default();
            settings.set_cookie_source(id, "manual");
            let raw: Result<HashMap<ProviderId, ProviderAccountData>, String> = Ok(HashMap::new());
            let base = FetchContext::default();

            let mut cookies = ManualCookies::default();
            cookies.set(id.cli_name(), "AUTH-fixture=token");
            cookies.save().expect("save cookies");
            let prepared = prepare_usage_provider(
                id,
                &settings,
                &base,
                false,
                false,
                &raw,
                &ManualCookies::load(),
                &ApiKeys::default(),
                60,
            );
            assert_eq!(
                prepared.ctx.manual_cookie_header.as_deref(),
                Some("AUTH-fixture=token")
            );
            assert!(!prepared.ctx.manual_cookie_missing);
            assert!(!prepared.key.contains("token"));

            // A malformed saved cookie reaches the provider unchanged, so it
            // fails closed instead of falling back to another login.
            let mut cookies = ManualCookies::default();
            cookies.set(id.cli_name(), "not-a-cookie");
            cookies.save().expect("save cookies");
            let prepared = prepare_usage_provider(
                id,
                &settings,
                &base,
                false,
                false,
                &raw,
                &ManualCookies::load(),
                &ApiKeys::default(),
                60,
            );
            assert_eq!(
                prepared.ctx.manual_cookie_header.as_deref(),
                Some("not-a-cookie")
            );
            assert!(!prepared.ctx.manual_cookie_missing);
            use crate::core::Provider as _;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            let error = runtime
                .block_on(
                    crate::providers::LumoProvider::with_base_url("http://127.0.0.1:9")
                        .fetch_usage(&prepared.ctx),
                )
                .expect_err("a malformed saved cookie fails closed");
            assert!(matches!(
                error,
                crate::core::ProviderError::NotInstalled(ref message)
                    if message == "Use a Lumo Code file login or set LUMO_COOKIE to one AUTH-<UID>=<value> cookie."
            ));

            // Cookies Off blocks the browser and sends no saved cookie.
            settings.set_cookie_source(id, "off");
            let prepared = prepare_usage_provider(
                id,
                &settings,
                &base,
                false,
                false,
                &raw,
                &ManualCookies::load(),
                &ApiKeys::default(),
                60,
            );
            assert_eq_none_and_missing(&prepared.ctx);
        });
    }

    fn assert_eq_none_and_missing(ctx: &FetchContext) {
        assert_eq!(ctx.manual_cookie_header, None);
        assert!(ctx.manual_cookie_missing);
    }

    #[test]
    fn all_accounts_plan_and_fallback_row_share_one_account_read() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let id = ProviderId::Mistral;
            let mut data = ProviderAccountData::new();
            data.add_account(crate::core::TokenAccount::new(
                "Work",
                "session=fixture-account",
            ));
            data.set_active(0);
            let raw = Ok(HashMap::from([(id, data)]));
            let settings = Settings::default();
            let loaded = loaded_accounts_from(id, &settings, &raw);
            let mut ctx = FetchContext::default();
            apply_stored_credentials(id, &settings, &loaded, &mut ctx).unwrap();
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                Some("session=fixture-account")
            );

            let prepared = prepare_usage_accounts(
                id,
                &settings,
                &raw,
                &ManualCookies::default(),
                &ApiKeys::default(),
                7,
            );
            match prepared {
                PreparedUsageAccounts::Plan(Ok(plan)) => assert_eq!(plan.rows.len(), 1),
                _ => panic!("the snapshot plans the Mistral account row"),
            }

            let empty: Result<HashMap<ProviderId, ProviderAccountData>, String> =
                Ok(HashMap::new());
            let prepared = prepare_usage_accounts(
                id,
                &settings,
                &empty,
                &ManualCookies::default(),
                &ApiKeys::default(),
                7,
            );
            assert!(matches!(prepared, PreparedUsageAccounts::None));
        });
    }

    #[test]
    fn usage_keys_separate_privacy_modes_only_for_all_accounts() {
        let codex = ProviderId::Codex;
        // An allAccounts fetch renders its expanded rows with the privacy
        // setting of the request that started it, so the modes never share it.
        assert_eq!(
            usage_operation_key(codex, true, None, true, SourceMode::Auto, "auto"),
            "codex:source=auto:cookie=auto:all-accounts:redacted"
        );
        assert_eq!(
            usage_operation_key(codex, true, None, false, SourceMode::Auto, "auto"),
            "codex:source=auto:cookie=auto:all-accounts"
        );
        assert_ne!(
            usage_operation_key(
                codex,
                true,
                Some("account-a"),
                true,
                SourceMode::Auto,
                "auto"
            ),
            usage_operation_key(
                codex,
                true,
                Some("account-a"),
                false,
                SourceMode::Auto,
                "auto"
            ),
        );
        // A plain request has no expanded rows, so the setting does not change its key.
        assert_eq!(
            usage_operation_key(codex, false, None, true, SourceMode::Auto, "auto"),
            usage_operation_key(codex, false, None, false, SourceMode::Auto, "auto"),
        );
        assert_eq!(
            usage_operation_key(
                codex,
                false,
                Some("account-a"),
                true,
                SourceMode::Auto,
                "auto"
            ),
            usage_operation_key(
                codex,
                false,
                Some("account-a"),
                false,
                SourceMode::Auto,
                "auto"
            ),
        );
    }

    /// A plain `/usage` and an `allAccounts` one for the same provider never
    /// share an operation, even with the same active account: the all-accounts
    /// request runs its own fetch while the plain one is still in flight, and
    /// each request gets its own rows. Every wait is bounded, so a shared key
    /// fails the test instead of hanging it.
    #[tokio::test]
    async fn plain_and_all_account_usage_never_share_an_operation() {
        let bound = Duration::from_secs(5);
        let plain_key = usage_operation_key(
            ProviderId::Codex,
            false,
            Some("acct-1"),
            false,
            SourceMode::Auto,
            "auto",
        );
        let all_key = usage_operation_key(
            ProviderId::Codex,
            true,
            Some("acct-1"),
            false,
            SourceMode::Auto,
            "auto",
        );
        assert_ne!(plain_key, all_key);

        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let gate = std::sync::Arc::new(tokio::sync::Notify::new());
        let plain = tokio::spawn({
            let operations = operations.clone();
            let spacing = spacing.clone();
            let gate = std::sync::Arc::clone(&gate);
            let key = plain_key.clone();
            async move {
                collect_usage_rows(
                    vec![ProviderId::Codex],
                    None,
                    false,
                    move |_| key.clone(),
                    &operations,
                    &spacing,
                    move |_| {
                        let gate = std::sync::Arc::clone(&gate);
                        async move {
                            gate.notified().await;
                            json!({ "provider": "codex", "source": "plain" })
                        }
                    },
                )
                .await
            }
        });
        tokio::time::timeout(bound, async {
            while !operations.usage.is_running(&plain_key) {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the plain fetch starts");

        let key = all_key.clone();
        let all = tokio::time::timeout(
            bound,
            collect_usage_rows(
                vec![ProviderId::Codex],
                None,
                false,
                move |_| key.clone(),
                &operations,
                &spacing,
                |_| async {
                    json!([
                        { "provider": "codex", "source": "all-a" },
                        { "provider": "codex", "source": "all-b" },
                    ])
                },
            ),
        )
        .await
        .expect("the all-accounts request does not wait on the plain fetch");
        assert_eq!(
            all,
            vec![
                json!({ "provider": "codex", "source": "all-a" }),
                json!({ "provider": "codex", "source": "all-b" }),
            ],
            "the all-accounts request runs its own fetch and keeps every account row"
        );
        assert!(
            operations.usage.is_running(&plain_key),
            "the plain fetch is still in flight"
        );

        gate.notify_one();
        let plain_rows = tokio::time::timeout(bound, plain)
            .await
            .expect("the plain request finishes once its fetch is released")
            .unwrap();
        assert_eq!(
            plain_rows,
            vec![json!({ "provider": "codex", "source": "plain" })],
            "the plain request keeps its own single row"
        );
    }

    /// While personal info is hidden, each account row drops the email,
    /// organization and cost account id from its usage, not only the label.
    #[test]
    fn account_rows_drop_identity_fields_while_personal_info_is_hidden() {
        use crate::core::{RateWindow, UsageSnapshot};
        let account = |index: usize| {
            let usage = UsageSnapshot::new(RateWindow::new(10.0))
                .with_email(format!("owner{index}-sentinel@mail.test"))
                .with_organization(format!("OrgSentinel{index} Ltd"));
            let mut result = ProviderFetchResult::new(usage, "oauth");
            result = result.with_cost(
                crate::core::CostSnapshot::new(1.0, "USD", "Monthly")
                    .with_account_id(format!("acct-sentinel-{index}")),
            );
            AccountFetchEnvelope {
                id: format!("token:{index}"),
                label: format!("LabelSentinel{index}"),
                active: index == 0,
                fetch: Ok(result),
            }
        };
        let section = || ClaudeAccountsInput {
            accounts: Ok(vec![account(0), account(1)]),
            incomplete: false,
        };

        let shown = Value::Array(account_usage_rows(
            ProviderId::Codex,
            section(),
            None,
            false,
        ))
        .to_string();
        assert!(
            shown.contains("owner0-sentinel@mail.test"),
            "plain rows keep the email"
        );

        let hidden =
            Value::Array(account_usage_rows(ProviderId::Codex, section(), None, true)).to_string();
        for secret in ["sentinel", "Sentinel", "@mail.test", "OrgSentinel", "Ltd"] {
            assert!(
                !hidden.contains(secret),
                "redacted body still has {secret}: {hidden}"
            );
        }
        assert!(hidden.contains("Account 2"));
    }

    /// Account rows carry the label in `account` only while personal info is
    /// shown; while hidden they carry `Account N` instead. Error text is
    /// neutral while hidden, including the section-level error.
    #[test]
    fn account_rows_hide_labels_and_error_text_while_personal_info_is_hidden() {
        let account = |fetch: Result<ProviderFetchResult, String>| AccountFetchEnvelope {
            id: "token:1".to_string(),
            label: "work@example.com".to_string(),
            active: true,
            fetch,
        };
        let failure = || Err("work@example.com: login expired".to_string());

        let shown = account_usage_row(ProviderId::Codex, 0, account(failure()), None, false);
        assert_eq!(shown["account"], "work@example.com");
        assert_eq!(shown["error"], "work@example.com: login expired");

        let hidden = account_usage_row(ProviderId::Codex, 1, account(failure()), None, true);
        assert_eq!(hidden["account"], "Account 2");
        assert_eq!(hidden["provider"], "codex");
        assert_eq!(hidden["error"], "codex account usage failed");
        assert!(!hidden.to_string().contains("example.com"));

        let section = ClaudeAccountsInput {
            accounts: Err("token accounts unavailable: C:\\Users\\alice\\store.json".to_string()),
            incomplete: false,
        };
        let rows = account_usage_rows(ProviderId::Claude, section, None, true);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["error"], "claude account list unavailable");
        assert!(!rows[0].to_string().contains("alice"));
    }

    #[tokio::test(start_paused = true)]
    async fn cost_rows_scan_in_order_with_a_fresh_capped_budget_each() {
        let operations = ServeOperations::<Value>::default();
        let budget = budget(Some(Duration::from_secs(10)));
        let started = Instant::now();
        let rows = collect_cost_rows(
            vec![ProviderId::Codex, ProviderId::Claude, ProviderId::Pi],
            "rolling:30",
            budget,
            &operations,
            |provider_id| async move {
                match provider_id {
                    // Codex outlives its 8 s budget; Claude then has the 2 s
                    // left before the request deadline and needs 1 s; Pi
                    // finishes at once inside the last second.
                    ProviderId::Codex => stuck_row().await,
                    ProviderId::Claude => {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        ready_row(provider_id)
                    }
                    _ => ready_row(provider_id),
                }
            },
        )
        .await;
        assert_elapsed(started, Duration::from_secs(9));
        assert_eq!(
            rows,
            vec![
                json!({
                    "provider": "codex",
                    "error": "codex cost refresh timed out",
                    "errorKind": "timeout",
                }),
                json!({ "provider": "claude", "usage": {} }),
                json!({ "provider": "pi", "usage": {} }),
            ]
        );
        assert!(operations.is_running("codex|rolling:30"));
    }

    #[tokio::test(start_paused = true)]
    async fn cost_scans_past_the_request_deadline_never_start() {
        use std::sync::{Arc, Mutex};

        let operations = ServeOperations::<Value>::default();
        let budget = budget(Some(Duration::from_secs(10)));
        let started = Instant::now();
        let scans = Arc::new(Mutex::new(Vec::new()));
        let rows = collect_cost_rows(
            vec![ProviderId::Codex, ProviderId::Claude, ProviderId::Pi],
            "all",
            budget,
            &operations,
            |provider_id| {
                let scans = Arc::clone(&scans);
                async move {
                    scans.lock().unwrap().push(provider_id.cli_name());
                    // Outlives whatever is left of the request budget.
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    ready_row(provider_id)
                }
            },
        )
        .await;
        // Codex times out at 8 s, Claude at the 10 s request deadline, and Pi
        // starts with no budget left.
        assert_elapsed(started, Duration::from_secs(10));
        assert_eq!(
            rows,
            vec![
                json!({
                    "provider": "codex",
                    "error": "codex cost refresh timed out",
                    "errorKind": "timeout",
                }),
                json!({
                    "provider": "claude",
                    "error": "claude cost refresh timed out",
                    "errorKind": "timeout",
                }),
                json!({
                    "provider": "pi",
                    "error": "pi cost refresh timed out",
                    "errorKind": "timeout",
                }),
            ]
        );
        assert_eq!(*scans.lock().unwrap(), vec!["codex", "claude"]);
        assert!(!operations.is_running("pi|all"), "Pi's scan never started");
    }

    #[test]
    fn miss_rows_name_the_provider_and_the_reason() {
        assert_eq!(
            usage_miss_row(ProviderId::Codex, OperationMiss::Failed),
            json!({ "provider": "codex", "error": "codex usage failed", "errorKind": "unknown" })
        );
        assert_eq!(
            cost_miss_row(ProviderId::Claude, OperationMiss::Failed),
            json!({
                "provider": "claude",
                "error": "claude cost refresh failed",
                "errorKind": "unknown",
            })
        );
    }

    #[test]
    fn usage_rows_carry_the_usage_json_pace() {
        use crate::core::{RateWindow, UsageSnapshot};

        // A 7-day window with 3 days left is 4/7 of the way through.
        let reset = chrono::Utc::now() + chrono::Duration::days(3);
        let usage = UsageSnapshot::new(RateWindow::new(10.0)).with_secondary(
            RateWindow::with_details(10.0, Some(10080), Some(reset), None),
        );
        let row = usage_row(
            ProviderId::Codex,
            ProviderFetchResult::new(usage, "oauth"),
            None,
        );

        assert_eq!(row["provider"], "codex");
        assert_eq!(row["source"], "oauth");
        let secondary = &row["pace"]["secondary"];
        let expected = secondary["expectedUsedPercent"].as_f64().expect("pace");
        assert!((expected - 400.0 / 7.0).abs() < 0.1, "{expected}");
        assert!(secondary["stage"].is_string());
        assert!(secondary["willLastToReset"].is_boolean());
        assert!(row["pace"]["primary"].is_null());
    }

    #[test]
    fn usage_row_pace_follows_weekly_work_days() {
        use chrono::{Datelike, Duration, Local, TimeZone, Utc};

        use crate::core::{RateWindow, UsageSnapshot};

        // A weekly window ending next local Monday 00:00, so Mon-Fri pace is
        // ahead of linear pace at any instant inside it.
        let today = Local::now().date_naive();
        let next_monday =
            today + Duration::days(7 - i64::from(today.weekday().num_days_from_monday()));
        let reset = Local
            .from_local_datetime(&next_monday.and_hms_opt(0, 0, 0).unwrap())
            .single()
            .unwrap()
            .with_timezone(&Utc);
        if reset - Utc::now() >= Duration::days(7) {
            return; // Monday 00:00 exactly or a DST-lengthened week.
        }
        // A spring-forward week starts the 10080-minute window on Sunday
        // 23:00 local, which linear pace counts and Mon-Fri pace doesn't.
        let week_start = (reset - Duration::days(7)).with_timezone(&Local);
        let local_monday = (next_monday - Duration::days(7))
            .and_hms_opt(0, 0, 0)
            .unwrap();
        if week_start.naive_local() != local_monday {
            return;
        }
        let usage = UsageSnapshot::new(RateWindow::new(10.0)).with_secondary(
            RateWindow::with_details(10.0, Some(10080), Some(reset), None),
        );
        let expected = |work_days: Option<u8>| {
            usage_row(
                ProviderId::Codex,
                ProviderFetchResult::new(usage.clone(), "oauth"),
                work_days,
            )["pace"]["secondary"]["expectedUsedPercent"]
                .as_f64()
                .unwrap()
        };

        assert!(expected(Some(5)) > expected(None));
    }

    #[test]
    fn usage_rows_omit_pace_when_no_lane_has_one() {
        use crate::core::{RateWindow, UsageSnapshot};

        let row = usage_row(
            ProviderId::Codex,
            ProviderFetchResult::new(UsageSnapshot::new(RateWindow::new(10.0)), "oauth"),
            None,
        );

        assert!(row.get("pace").is_none(), "{row}");
        assert!(row.get("usage").is_some());
    }

    #[test]
    fn daily_array_shape_matches_dashboard_charts_contract() {
        let daily = daily_json_with_incomplete(
            vec![
                ("2026-08-07".to_string(), Some(0.0)),
                ("2026-08-08".to_string(), Some(4.25)),
                ("2026-08-09".to_string(), None),
            ],
            &[("2026-08-09".to_string(), 2)],
        );
        let rows = daily.as_array().unwrap();
        assert!(rows[0].get("incompleteRequestCount").is_none());
        assert_eq!(rows[2]["incompleteRequestCount"], 2);
        assert_eq!(rows[0]["date"], "2026-08-07");
        assert_eq!(rows[1]["totalCost"], 4.25);
        assert_eq!(rows[0]["totalCost"], 0.0);
        assert!(rows[2]["totalCost"].is_null());
    }

    #[test]
    fn grok_cost_row_uses_local_session_history() {
        use chrono::{Days, Local, SecondsFormat, TimeZone, Utc};
        let _lock = crate::cli::cost::GROK_HOME_TEST_LOCK
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let temp = tempfile::tempdir().unwrap();
        let session = temp.path().join("sessions").join("project").join("session");
        std::fs::create_dir_all(&session).unwrap();
        let today = Local::now().date_naive();
        let yesterday = today.checked_sub_days(Days::new(1)).unwrap();
        let stamp = |date: chrono::NaiveDate, hour: u32, minute: u32| {
            Local
                .from_local_datetime(&date.and_hms_opt(hour, minute, 0).unwrap())
                .earliest()
                .unwrap()
                .with_timezone(&Utc)
                .to_rfc3339_opts(SecondsFormat::Secs, true)
        };
        let usage = format!(
            r#"{{"turns":[
              {{"endedAt":"{}","totalTokens":700,"costUsdTicks":10000000000}},
              {{"endedAt":"{}","totalTokens":125000,"costUsdTicks":850000000,
               "primaryModelId":"grok-4.7-build","inputTokens":125000,"cachedReadTokens":0,"outputTokens":0}},
              {{"endedAt":"{}","totalTokens":100}}
            ]}}"#,
            stamp(yesterday, 23, 59),
            stamp(today, 0, 1),
            stamp(today, 0, 2),
        );
        std::fs::write(session.join("usage.json"), usage).unwrap();
        let previous = std::env::var_os("GROK_HOME");
        struct Restore(Option<std::ffi::OsString>);
        impl Drop for Restore {
            fn drop(&mut self) {
                match &self.0 {
                    // SAFETY: the test holds GROK_HOME_TEST_LOCK, so no other test reads or
                    // writes the environment concurrently.
                    Some(value) => unsafe { std::env::set_var("GROK_HOME", value) },
                    // SAFETY: the test holds GROK_HOME_TEST_LOCK, so no other test reads or
                    // writes the environment concurrently.
                    None => unsafe { std::env::remove_var("GROK_HOME") },
                }
            }
        }
        let _restore = Restore(previous);
        // SAFETY: the test holds GROK_HOME_TEST_LOCK, so no other test reads or
        // writes the environment concurrently.
        unsafe { std::env::set_var("GROK_HOME", temp.path()) };

        let row = cost_row(ProviderId::Grok, CostReportingPeriod::Rolling(1));
        assert_eq!(row["provider"], "grok");
        assert_eq!(row["supported"], Value::Bool(true));
        assert_eq!(row["tokens"]["total"], 125_100);
        assert!(row["cost"]["total_usd"].is_null());
        assert_eq!(row["cost"]["known_subtotal_usd"], 0.25);
        assert_eq!(row["historyCoverage"], "complete");
        assert_eq!(row["reportingPeriod"], "rolling:1");
        assert_eq!(row["historyLabel"], "Today");
    }

    #[test]
    fn antigravity_cost_payload_is_token_only_and_preserves_partial_unknown() {
        use crate::spend_contract::{LocalHistoryCoverage, LocalTokenHistorySummary};
        let complete = crate::spend_contract::local_token_history_json(
            "antigravity",
            &LocalTokenHistorySummary {
                total_tokens: 42,
                session_count: 1,
                coverage: LocalHistoryCoverage::Complete,
                cost_estimate: Default::default(),
                ..Default::default()
            },
            30,
        );
        assert!(complete["cost"]["total_usd"].is_null());
        assert_eq!(complete["tokens"]["total"], 42);
        assert_eq!(complete["historyCoverage"], "complete");

        let partial = crate::spend_contract::local_token_history_json(
            "antigravity",
            &LocalTokenHistorySummary {
                total_tokens: 42,
                session_count: 1,
                coverage: LocalHistoryCoverage::Partial,
                cost_estimate: Default::default(),
                ..Default::default()
            },
            30,
        );
        assert!(partial["tokens"]["total"].is_null());
        assert_eq!(partial["historyCoverage"], "partial");
    }
    #[test]
    fn daily_rows_use_upstream_total_cost_key_only() {
        let daily = daily_json(vec![
            ("2026-08-07".to_string(), Some(0.0)),
            ("2026-08-08".to_string(), Some(4.25)),
            ("2026-08-09".to_string(), None),
        ]);
        let serialized = daily.to_string();
        assert!(
            serialized.contains("\"totalCost\""),
            "wire key is totalCost"
        );
        assert!(
            !serialized.contains("cost_usd") && !serialized.contains("costUSD"),
            "no stale daily cost keys may leak to the wire"
        );
    }

    #[test]
    fn daily_empty_array_has_no_rows() {
        let daily = daily_json(vec![]);
        assert_eq!(daily.as_array().unwrap().len(), 0);
    }

    #[test]
    fn malformed_saved_lumo_cookie_fails_closed_before_any_fallback_login() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            runtime.block_on(async {
                use crate::core::Provider as _;
                let id = ProviderId::Lumo;
                let mut settings = Settings::default();
                settings.set_cookie_source(id, "manual");
                let raw: Result<HashMap<ProviderId, ProviderAccountData>, String> =
                    Ok(HashMap::new());
                let base = FetchContext::default();

                let home = tempfile::tempdir().expect("temp dir");
                let lumo = home.path().join(".lumo");
                std::fs::create_dir_all(&lumo).expect("login dir");
                std::fs::write(
                    lumo.join("account.json"),
                    r#"{"store":"file","api_url":"https://lumo.proton.me/api","client_id":"linux-lumo-cli"}"#,
                )
                .expect("account file");
                std::fs::write(
                    lumo.join("credentials.json"),
                    r#"{"tokens":{"uid":"fixture-user","access_token":"fixture-token"}}"#,
                )
                .expect("credentials file");
                let env = HashMap::from([(
                    "LUMO_COOKIE".to_string(),
                    "AUTH-fixture-user=fixture-token".to_string(),
                )]);

                let mut cookies = ManualCookies::default();
                cookies.set(id.cli_name(), "\"\"");
                cookies.save().expect("save cookies");
                let prepared = prepare_usage_provider(
                    id,
                    &settings,
                    &base,
                    false,
                    false,
                    &raw,
                    &ManualCookies::load(),
                    &ApiKeys::default(),
                    60,
                );
                assert_eq!(
                    prepared.ctx.manual_cookie_header.as_deref(),
                    Some("\"\"")
                );
                let mut server = mockito::Server::new_async().await;
                let none = server
                    .mock("GET", crate::providers::lumo::BALANCE_PATH)
                    .expect(0)
                    .create_async()
                    .await;
                let provider = crate::providers::LumoProvider::with_fixture(
                    &server.url(),
                    env.clone(),
                    Some(home.path().to_path_buf()),
                );
                let error = provider
                    .fetch_usage(&prepared.ctx)
                    .await
                    .expect_err("a quoted empty saved cookie fails closed");
                assert!(matches!(
                    error,
                    crate::core::ProviderError::NotInstalled(ref message)
                        if message == "Use a Lumo Code file login or set LUMO_COOKIE to one AUTH-<UID>=<value> cookie."
                ));
                none.assert_async().await;

                // Control: with no saved cookie the valid fallback login is used.
                let prepared = prepare_usage_provider(
                    id,
                    &settings,
                    &base,
                    false,
                    false,
                    &raw,
                    &ManualCookies::default(),
                    &ApiKeys::default(),
                    60,
                );
                assert_eq!(prepared.ctx.manual_cookie_header, None);
                let one = server
                    .mock("GET", crate::providers::lumo::BALANCE_PATH)
                    .with_status(200)
                    .with_header("content-type", "application/json")
                    .with_body(r#"{"Code":1000,"Balance":"5"}"#)
                    .expect(1)
                    .create_async()
                    .await;
                let result = provider
                    .fetch_usage(&prepared.ctx)
                    .await
                    .expect("valid fallback login");
                one.assert_async().await;
                assert_eq!(result.display_details()[0].value(), "5 credits");
            });
        });
    }

    #[tokio::test(start_paused = true)]
    async fn expanded_usage_key_changes_when_a_waiting_accounts_token_rotates() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let operations = DataOperations::default();
        let spacing = ForcedSpacing::default();
        let normal = collect_usage_rows(
            vec![ProviderId::Mistral],
            None,
            false,
            |_| "mistral-normal".to_string(),
            &operations,
            &spacing,
            |provider_id| async move { json!({ "provider": provider_id.cli_name() }) },
        )
        .await;
        assert_eq!(normal, vec![json!({ "provider": "mistral" })]);

        let id = ProviderId::Mistral;
        let mut settings = Settings::default();
        settings.set_cookie_source(id, "manual");
        let base = FetchContext::default();
        let cookies = ManualCookies::default();
        let api_keys = ApiKeys::default();
        let mut data = ProviderAccountData::new();
        data.add_account(crate::core::TokenAccount::new("A", "ory_session_a=1"));
        data.add_account(crate::core::TokenAccount::new("B", "ory_session_b=old"));
        data.set_active(0);
        let raw = Ok(HashMap::from([(id, data.clone())]));

        let prepared = prepare_usage_provider(
            id, &settings, &base, true, false, &raw, &cookies, &api_keys, 60,
        );
        let key_1 = prepared.key.clone();
        assert!(!key_1.contains("ory_session"), "{key_1}");
        assert!(!key_1.contains("old"), "{key_1}");

        let runs = Arc::new(AtomicUsize::new(0));
        let runs_1 = Arc::clone(&runs);
        let operations_1 = operations.clone();
        let spacing_1 = spacing.clone();
        let poll_key = key_1.clone();
        let poll_1 = tokio::spawn(async move {
            collect_usage_rows(
                vec![ProviderId::Mistral],
                None,
                true,
                move |_| poll_key.clone(),
                &operations_1,
                &spacing_1,
                move |provider_id| {
                    let runs = Arc::clone(&runs_1);
                    async move {
                        runs.fetch_add(1, Ordering::SeqCst);
                        json!({ "provider": provider_id.cli_name(), "source": "poll1" })
                    }
                },
            )
            .await
        });
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert!(
            operations.usage.is_running(&key_1),
            "forced poll waits in ForcedSpacing under its key"
        );
        assert_eq!(runs.load(Ordering::SeqCst), 0);

        let mut rotated = data.clone();
        rotated.accounts[1].token = "ory_session_b=new".to_string();
        let raw_2 = Ok(HashMap::from([(id, rotated)]));
        let prepared_2 = prepare_usage_provider(
            id, &settings, &base, true, false, &raw_2, &cookies, &api_keys, 60,
        );
        let key_2 = prepared_2.key;
        assert_ne!(key_1, key_2);
        assert!(!key_2.contains("new"), "{key_2}");

        let poll_key = key_2.clone();
        let rows_2 = collect_usage_rows(
            vec![ProviderId::Mistral],
            None,
            false,
            move |_| poll_key.clone(),
            &operations,
            &spacing,
            |provider_id| async move {
                json!({ "provider": provider_id.cli_name(), "source": "new-b" })
            },
        )
        .await;
        assert_eq!(
            rows_2,
            vec![json!({ "provider": "mistral", "source": "new-b" })]
        );
        assert_eq!(
            runs.load(Ordering::SeqCst),
            0,
            "the rotated request does not join the waiting poll"
        );

        tokio::time::sleep(Duration::from_secs(5)).await;
        let rows_1 = poll_1.await.unwrap();
        assert_eq!(
            rows_1,
            vec![json!({ "provider": "mistral", "source": "poll1" })]
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_all_accounts_key_follows_the_saved_usage_source() {
        crate::cli::fetch_context::test_support::with_empty_config(|| {
            let id = ProviderId::Cursor;
            let raw: Result<HashMap<ProviderId, ProviderAccountData>, String> = Ok(HashMap::new());
            let cookies = ManualCookies::default();
            let api_keys = ApiKeys::default();
            let key_for = |source: &str| {
                let mut settings = Settings::default();
                settings.set_usage_source(id, source);
                prepare_usage_provider(
                    id,
                    &settings,
                    &FetchContext::default(),
                    true,
                    false,
                    &raw,
                    &cookies,
                    &api_keys,
                    60,
                )
                .key
            };
            assert_ne!(key_for("auto"), key_for("web"));
        });
    }
}
