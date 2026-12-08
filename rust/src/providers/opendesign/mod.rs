//! OpenDesign workspace subscription quota provider (upstream CodexBar #4859).
//!
//! Browser-session (cookie) provider for `https://amr-api.open-design.ai`:
//! - `GET /api/v1/workspaces/current` gives the active workspace ID and name.
//! - `GET /api/v1/workspaces/{id}/billing/coding-plan-usage` (header
//!   `X-Vela-Workspace-Id`) gives the five-hour and weekly credit allowances.
//!
//! Windows are matched by `durationSeconds`, never by array position. A zero
//! used amount is a measured zero. Missing, malformed or mismatched data fails
//! explicitly. Response bodies never appear in error messages.

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use regex_lite::Regex;
use reqwest::{
    Client, StatusCode,
    header::{ACCEPT, COOKIE},
};
use serde_json::Value;
use std::sync::LazyLock;
use std::time::Duration;

use crate::browser::cookies::CookieRequestScope;
use crate::browser::session_scan::{BrowserCookieStore, SystemCookieStore};
use crate::core::{
    FetchContext, ManualEmptyCookiePolicy, Provider, ProviderError, ProviderFetchResult,
    ProviderId, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{
    BoundedBodyError, browser_cookie_request_sessions_from, normalize_cookie_header,
    read_bounded_response,
};

const DEFAULT_BASE_URL: &str = "https://amr-api.open-design.ai";
/// Automatic browser sessions. The better-auth session cookie is read from the
/// `open-design.ai` parent domain, and only the cookies a browser sends to the
/// API host are kept. Settings "Import from browser" uses the same scope.
const COOKIE_SCOPE: CookieRequestScope = CookieRequestScope {
    scan_domain: "open-design.ai",
    host: "amr-api.open-design.ai",
};
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const FIVE_HOUR_SECONDS: f64 = 18_000.0;
const WEEKLY_SECONDS: f64 = 604_800.0;
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

const MISSING_CREDENTIAL: &str = "Sign in to OpenDesign, then refresh CodexBar.";
const SIGN_IN_URL: &str = "https://open-design.ai/cloud/login";
const REQUEST_FAILED: &str = "OpenDesign request failed. Try again later.";
const ACCESS_DENIED: &str = "OpenDesign billing access was denied.";
const FORMAT_CHANGED: &str = "OpenDesign usage response format changed.";
const UNAVAILABLE: &str = "OpenDesign subscription usage is unavailable for this workspace.";

static WORKSPACE_ID: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9_-]{1,128}$").expect("static workspace id regex"));
static RESETS_AT_PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d{4}-\d{2}-\d{2}T").expect("static resets-at regex"));
static CREDIT_STRING: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\d+(\.\d+)?$").expect("static credit regex"));

pub struct OpenDesignProvider {
    client: Client,
    base_url: String,
}

/// The active workspace from `/api/v1/workspaces/current`.
#[derive(Debug, Clone, PartialEq)]
struct Workspace {
    id: String,
    name: Option<String>,
    membership_tier: Option<String>,
}

/// One recognised allowance window from the usage response.
#[derive(Debug, Clone, PartialEq)]
struct Allowance {
    used: f64,
    limit: f64,
    resets_at: Option<DateTime<Utc>>,
}

/// The parsed `coding-plan-usage` response.
#[derive(Debug, Clone, PartialEq)]
struct Usage {
    tier: Option<String>,
    five_hour: Option<Allowance>,
    weekly: Option<Allowance>,
}

impl OpenDesignProvider {
    pub fn new() -> Self {
        Self::with_base_url(DEFAULT_BASE_URL)
    }

    fn with_base_url(base_url: impl Into<String>) -> Self {
        let client = crate::core::credentialed_http_client_builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .expect("OpenDesign HTTP client configuration is valid");
        Self {
            client,
            base_url: base_url.into(),
        }
    }

    /// Pasted header first, then each browser's session for the API host.
    /// Only a rejected session (401) moves on to the next one; every other
    /// outcome is final. Browsers are read only when `ctx` allows it.
    async fn fetch_web<S: BrowserCookieStore>(
        &self,
        ctx: &FetchContext,
        store: S,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let timeout = Duration::from_secs(ctx.web_timeout.max(1)).min(REQUEST_TIMEOUT);
        if let Some(raw) = ctx.manual_cookie_header.as_deref() {
            let cookie = normalize_cookie_header(raw).ok_or_else(missing_credential)?;
            return self.fetch_with_cookie(&cookie, timeout).await;
        }
        if ctx.manual_cookie_missing {
            return Err(missing_credential());
        }

        let mut sessions = browser_cookie_request_sessions_from(store, ctx, COOKIE_SCOPE);
        let mut rejected = false;
        for header in sessions.by_ref() {
            let Some(cookie) = normalize_cookie_header(&header) else {
                continue;
            };
            match self.fetch_with_cookie(&cookie, timeout).await {
                Err(ProviderError::AuthRequired) => rejected = true,
                result => return result,
            }
        }
        if rejected {
            return Err(missing_credential());
        }
        match sessions.exhaustion_error() {
            ProviderError::NoCookies => Err(missing_credential()),
            error => Err(error),
        }
    }

    async fn fetch_with_cookie(
        &self,
        cookie: &str,
        timeout: Duration,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let current = self
            .get_json(
                &format!("{}/api/v1/workspaces/current", self.base_url),
                cookie,
                None,
                timeout,
            )
            .await?;
        let workspace = parse_workspace(&current)?;
        let usage_url = format!(
            "{}/api/v1/workspaces/{}/billing/coding-plan-usage",
            self.base_url, workspace.id
        );
        let body = self
            .get_json(&usage_url, cookie, Some(&workspace.id), timeout)
            .await?;
        let usage = parse_usage(&body, &workspace.id)?;
        build_result(&usage, &workspace)
    }

    /// One GET carrying every cookie a browser would send to amr-api.open-design.ai
    /// (no name filter). Response bodies are read only on 200 and never reach an
    /// error message.
    async fn get_json(
        &self,
        url: &str,
        cookie: &str,
        workspace_id: Option<&str>,
        timeout: Duration,
    ) -> Result<Value, ProviderError> {
        let mut request = self
            .client
            .get(url)
            .timeout(timeout)
            .header(ACCEPT, "application/json")
            .header(COOKIE, cookie);
        if let Some(id) = workspace_id {
            request = request.header("X-Vela-Workspace-Id", id);
        }
        let response = request.send().await?;
        let status = response.status();
        match status {
            StatusCode::OK => {}
            StatusCode::UNAUTHORIZED => return Err(ProviderError::AuthRequired),
            StatusCode::FORBIDDEN => return Err(ProviderError::Other(ACCESS_DENIED.into())),
            _ => return Err(ProviderError::Other(REQUEST_FAILED.into())),
        }
        let bytes = read_bounded_response(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|error| match error {
                BoundedBodyError::Read(error) => ProviderError::Network(error),
                BoundedBodyError::TooLarge => format_changed(),
            })?;
        serde_json::from_slice(&bytes).map_err(|_| format_changed())
    }
}

impl Default for OpenDesignProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for OpenDesignProvider {
    fn id(&self) -> ProviderId {
        ProviderId::OpenDesign
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching OpenDesign subscription usage");
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_web(ctx, SystemCookieStore).await,
            SourceMode::Cli | SourceMode::OAuth => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    fn cookie_source_scopes_session_only(&self) -> bool {
        true
    }

    /// The shell would import only the first browser's cookies; the provider
    /// tries each browser so a rejected session can move to the next one.
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    /// Settings "Import from browser" uses the same parent-domain scope.
    fn cookie_request_scope(&self) -> Option<CookieRequestScope> {
        Some(COOKIE_SCOPE)
    }

    /// Off and an empty Manual source send no cookie and read no browser, in
    /// the app and the CLI alike.
    fn manual_empty_cookie_policy(&self) -> ManualEmptyCookiePolicy {
        ManualEmptyCookiePolicy::FailClosedWeb
    }
}

fn parse_workspace(body: &Value) -> Result<Workspace, ProviderError> {
    let id = body
        .get("workspaceId")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|id| WORKSPACE_ID.is_match(id))
        .ok_or_else(format_changed)?;
    Ok(Workspace {
        id: id.to_string(),
        name: optional_text(body, "workspaceName"),
        membership_tier: optional_text(body, "personalMembershipTier"),
    })
}

/// Validates the usage response. Windows are matched by duration: a duplicate
/// recognised duration is malformed, an unknown duration is ignored.
fn parse_usage(body: &Value, workspace_id: &str) -> Result<Usage, ProviderError> {
    if body.get("workspaceId").and_then(Value::as_str) != Some(workspace_id) {
        return Err(format_changed());
    }
    let windows = body
        .get("windows")
        .and_then(Value::as_array)
        .ok_or_else(format_changed)?;
    let eligible = body
        .get("eligible")
        .and_then(Value::as_bool)
        .ok_or_else(format_changed)?;
    if !eligible {
        return Err(ProviderError::Other(UNAVAILABLE.into()));
    }

    let mut five_hour = None;
    let mut weekly = None;
    for window in windows {
        // Only a numeric duration can match; anything else is an unrecognised window.
        let Some(duration) = window.get("durationSeconds").and_then(Value::as_f64) else {
            continue;
        };
        let slot = if duration == FIVE_HOUR_SECONDS {
            &mut five_hour
        } else if duration == WEEKLY_SECONDS {
            &mut weekly
        } else {
            continue;
        };
        if slot.is_some() {
            return Err(format_changed());
        }
        let used = non_negative_amount(window.get("usedCredits"))?;
        let limit = non_negative_amount(window.get("limitCredits"))?;
        if limit <= 0.0 {
            return Err(format_changed());
        }
        // A malformed or absent reset time is dropped, as upstream does
        // (opendesign.js, steipete/CodexBar PR #4859): the window keeps its
        // usage and has no reset time.
        let resets_at = window
            .get("resetsAt")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|raw| RESETS_AT_PREFIX.is_match(raw))
            .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
            .map(|date| date.with_timezone(&Utc));
        *slot = Some(Allowance {
            used,
            limit,
            resets_at,
        });
    }

    if five_hour.is_none() && weekly.is_none() {
        return Err(ProviderError::Other(UNAVAILABLE.into()));
    }
    Ok(Usage {
        tier: optional_text(body, "tier"),
        five_hour,
        weekly,
    })
}

fn build_result(
    usage: &Usage,
    workspace: &Workspace,
) -> Result<ProviderFetchResult, ProviderError> {
    let five_hour = usage
        .five_hour
        .as_ref()
        .map(|allowance| window(allowance, 300));
    let weekly = usage
        .weekly
        .as_ref()
        .map(|allowance| window(allowance, 10_080));
    // The bridge labels the primary window from the session label, so a
    // weekly-only workspace gets the shared "no active session" placeholder and
    // keeps its weekly allowance as the secondary window.
    let (primary, secondary) = match (five_hour, weekly) {
        (Some(primary), secondary) => (primary, secondary),
        (None, Some(weekly)) => (
            RateWindow::no_active_session().hidden_on_card(),
            Some(weekly),
        ),
        (None, None) => return Err(ProviderError::Other(UNAVAILABLE.into())),
    };
    let mut snapshot = UsageSnapshot::new(primary);
    if let Some(secondary) = secondary {
        snapshot = snapshot.with_secondary(secondary);
    }
    if let Some(name) = workspace.name.clone() {
        snapshot = snapshot.with_organization(name);
    }
    if let Some(tier) = usage
        .tier
        .clone()
        .or_else(|| workspace.membership_tier.clone())
    {
        snapshot = snapshot.with_login_method(tier);
    }
    Ok(ProviderFetchResult::new(snapshot, "web").with_account_identity(workspace.id.clone()))
}

fn window(allowance: &Allowance, window_minutes: u32) -> RateWindow {
    RateWindow::with_details(
        allowance.used / allowance.limit * 100.0,
        Some(window_minutes),
        allowance.resets_at,
        None,
    )
    .with_quota(allowance.limit, "credits")
}

/// A credit amount: a non-negative JSON number, or a decimal string. Anything
/// else (including null and out-of-range values) is malformed.
fn non_negative_amount(value: Option<&Value>) -> Result<f64, ProviderError> {
    let amount = match value {
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(raw)) if CREDIT_STRING.is_match(raw) => raw.parse::<f64>().ok(),
        _ => None,
    };
    amount
        .filter(|amount| amount.is_finite() && *amount >= 0.0 && *amount <= MAX_SAFE_INTEGER)
        .ok_or_else(format_changed)
}

fn optional_text(body: &Value, key: &str) -> Option<String> {
    body.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

fn missing_credential() -> ProviderError {
    ProviderError::BrowserSignInRequired {
        message: MISSING_CREDENTIAL.into(),
        sign_in_url: SIGN_IN_URL.into(),
    }
}

fn format_changed() -> ProviderError {
    ProviderError::Parse(FORMAT_CHANGED.into())
}

#[cfg(test)]
mod tests;
