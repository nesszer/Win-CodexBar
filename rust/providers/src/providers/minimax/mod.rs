//! MiniMax provider implementation
//!
//! Fetches usage data from MiniMax AI API
//! MiniMax stores API keys locally or in environment

mod billing;
mod coding_plan;
mod coding_plan_html;
mod local_storage;
mod remains_api;
mod token_plan;

// Re-exports for local storage import
#[allow(
    unused_imports,
    reason = "imports needed for future MiniMax provider wiring"
)]
pub use local_storage::{ImportError, MiniMaxLocalStorageImporter, MiniMaxSession};

pub use crate::provider_config::minimax_region::MiniMaxRegion;
pub(super) use crate::provider_config::minimax_region::WebEndpoints;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use std::path::PathBuf;

use crate::browser::session_scan::{BrowserCookieScan, BrowserCookieStore, SystemCookieStore};
use crate::core::{
    EnvAuthConfig, FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::is_login_redirect;
use billing::{
    MiniMaxBillingRecord, MiniMaxBillingSummary, aggregate_billing, attach_billing_summary,
    billing_record_predates_window, parse_billing_page, parse_billing_summary,
};

const JSON_ACCEPT: &str = "application/json, text/plain, */*";
const BILLING_PAGE_LIMIT: usize = 200;
const BILLING_TIME_BUDGET: std::time::Duration = std::time::Duration::from_secs(20);
const HTML_ACCEPT: &str = "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";

/// The current China console's `base_resp` code for a session it does not know.
const INVALID_API_KEY_STATUS: i64 = 1016;

/// Hosts a MiniMax sign-in redirect lands on. A cookie request redirected
/// to one of them has an expired session (upstream #5696).
const LOGIN_HOSTS: [&str; 3] = [
    "account.minimax.io",
    "account.minimax.cn",
    "account.minimaxi.com",
];

fn http_client() -> Result<reqwest::Client, ProviderError> {
    crate::core::credentialed_http_client_builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| ProviderError::Other(e.to_string()))
}

fn is_auth_status(status: reqwest::StatusCode) -> bool {
    status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN
}

/// The current China console's usage-page client: it does not follow
/// redirects, so a sign-in redirect reaches the quota-API fallback instead
/// of the sign-in page's 401/403.
fn page_http_client() -> Result<reqwest::Client, ProviderError> {
    crate::core::credentialed_http_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(30))
        .build()
        .map_err(|e| ProviderError::Other(e.to_string()))
}

/// On the current China console, 1016 "invalid api key" is a stale session.
fn reject_stale_session(
    endpoints: &WebEndpoints,
    json: &serde_json::Value,
) -> Result<(), ProviderError> {
    if endpoints.invalid_key_is_stale_session
        && coding_plan::base_resp_status_code(json) == Some(INVALID_API_KEY_STATUS)
    {
        return Err(ProviderError::AuthRequired);
    }
    Ok(())
}

/// 401/403 read as AuthRequired and other failures as
/// "MiniMax {what} returned status {status}". With `unavailable_is_parse`,
/// 302/404/405 read as Parse so the caller tries its next URL.
fn check_status(
    status: reqwest::StatusCode,
    what: &str,
    unavailable_is_parse: bool,
) -> Result<(), ProviderError> {
    if is_auth_status(status) {
        return Err(ProviderError::AuthRequired);
    }
    if status.is_success() {
        return Ok(());
    }
    let message = format!("MiniMax {what} returned status {status}");
    if unavailable_is_parse
        && (status == reqwest::StatusCode::FOUND
            || status == reqwest::StatusCode::NOT_FOUND
            || status == reqwest::StatusCode::METHOD_NOT_ALLOWED)
    {
        return Err(ProviderError::Parse(message));
    }
    Err(ProviderError::Other(message))
}

/// Browser-shaped console GET: cookie, `accept`, the optional XHR marker,
/// then the Chrome UA, language, origin and the endpoints' coding-plan referer.
fn console_get(
    client: &reqwest::Client,
    url: &str,
    cookie_header: &str,
    endpoints: &WebEndpoints,
    accept: &str,
    xhr: bool,
) -> reqwest::RequestBuilder {
    let mut request = client
        .get(url)
        .header("Cookie", cookie_header)
        .header("Accept", accept);
    if xhr {
        request = request.header("X-Requested-With", "XMLHttpRequest");
    }
    if let Some(timeout) = endpoints.request_timeout {
        request = request.timeout(timeout);
    }
    request
        .header("User-Agent", MiniMaxProvider::WEB_USER_AGENT)
        .header("Accept-Language", "en-US,en;q=0.9")
        .header("Origin", endpoints.region.request_origin(url))
        .header("Referer", endpoints.referer.as_str())
}

/// MiniMax provider
#[derive(Default)]
pub struct MiniMaxProvider;

impl MiniMaxProvider {
    pub fn new() -> Self {
        Self
    }

    pub fn region_from_settings(value: Option<&str>) -> MiniMaxRegion {
        MiniMaxRegion::from_settings_value(value)
    }

    pub fn dashboard_url_for_region(value: Option<&str>) -> String {
        Self::region_from_settings(value).coding_plan_url()
    }

    pub fn cookie_domain_for_region(value: Option<&str>) -> &'static str {
        crate::provider_config::minimax_region::cookie_domain_for_region(value)
    }

    /// Get MiniMax config directory
    fn get_minimax_config_path() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            dirs::config_dir().map(|p| p.join("minimax"))
        }
        #[cfg(not(target_os = "windows"))]
        {
            dirs::home_dir().map(|p| p.join(".minimax"))
        }
    }

    /// Read MiniMax API key. A saved key (`ctx.api_key`) wins over
    /// `MINIMAX_API_KEY`; the group id still comes from the environment.
    async fn read_api_key(
        &self,
        saved_key: Option<&str>,
    ) -> Result<(String, String), ProviderError> {
        // Check environment variables first
        let group_id = std::env::var("MINIMAX_GROUP_ID").ok();
        let env_key = remains_api::env_minimax_key(|name| std::env::var(name).ok());
        if let Some(pair) = group_id.zip(legacy_api_key(saved_key, env_key)) {
            return Ok(pair);
        }

        // Check config file
        let config_path = Self::get_minimax_config_path()
            .ok_or_else(|| ProviderError::NotInstalled("MiniMax config not found".to_string()))?;

        let config_file = config_path.join("config.json");
        if config_file.exists() {
            let content = tokio::fs::read_to_string(&config_file)
                .await
                .map_err(|e| ProviderError::Other(e.to_string()))?;

            let json: serde_json::Value =
                serde_json::from_str(&content).map_err(|e| ProviderError::Parse(e.to_string()))?;

            let group_id = json
                .get("group_id")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            let api_key = json
                .get("api_key")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());

            if let (Some(gid), Some(key)) = (group_id, api_key) {
                return Ok((gid, key));
            }
        }

        Err(ProviderError::AuthRequired)
    }

    /// Fetch usage via MiniMax API with region fallback
    async fn fetch_via_web(
        &self,
        ctx: &FetchContext,
        region: MiniMaxRegion,
    ) -> Result<ProviderFetchResult, ProviderError> {
        // Prefer the coding-plan remains endpoint (Win-CodexBar #425): the
        // console's usage/plan pages are client-rendered (Next.js `ssr:false`),
        // so no server HTML ever contains real numbers, even with a valid
        // cookie. The underlying `coding_plan/remains` endpoint instead
        // accepts a plain `Authorization: Bearer <api_key>` with no cookie at
        // all (no group_id needed), and returns the same `model_remains`
        // shape the cookie-based parser already understands. This key can
        // come from Settings (GUI-stored) or the environment, independent of
        // the dual group_id+api_key credential the legacy billing endpoint
        // below requires.
        if let Some(key) = Self::read_plain_api_key(ctx) {
            match remains_api::fetch_remains_via_api_key(&key, region).await {
                Ok(result) => return Ok(result),
                // Endpoint/shape incompatibility may still use the legacy
                // group-id path. Auth and transport failures are authoritative.
                Err(ProviderError::Parse(_)) => {}
                Err(error) => return Err(error),
            }
        }

        let (group_id, api_key) = self.read_api_key(ctx.api_key.as_deref()).await?;
        match self.fetch_from_region(&group_id, &api_key, region).await {
            Ok(result) => Ok(result),
            Err(ProviderError::AuthRequired) if region == MiniMaxRegion::Global => {
                self.fetch_from_region(&group_id, &api_key, MiniMaxRegion::ChinaMainland)
                    .await
            }
            Err(e) => Err(e),
        }
    }

    /// A plain MiniMax API key from Settings or `MINIMAX_API_KEY`.
    fn read_plain_api_key(ctx: &FetchContext) -> Option<String> {
        remains_api::read_plain_api_key(ctx)
    }

    /// Fetch from a specific region endpoint
    async fn fetch_from_region(
        &self,
        group_id: &str,
        api_key: &str,
        region: MiniMaxRegion,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let client = http_client()?;

        let base_url = region.api_base_url();
        let resp = client
            .get(format!(
                "{}/v1/billing/usage?group_id={}",
                base_url, group_id
            ))
            .header("Authorization", format!("Bearer {}", api_key))
            .header("MM-API-Source", "CodexBar")
            .send()
            .await?;
        check_status(resp.status(), "API", false)?;

        let json: serde_json::Value = resp
            .json()
            .await
            .map_err(|e| ProviderError::Parse(e.to_string()))?;

        let usage = self.parse_usage_response(&json)?;
        Ok(self.result_with_optional_billing(usage, "api", &json))
    }

    fn parse_usage_response(
        &self,
        json: &serde_json::Value,
    ) -> Result<UsageSnapshot, ProviderError> {
        // Parse MiniMax billing response
        let base_resp = json.get("base_resp");
        if let Some(base) = base_resp {
            let status_code = base
                .get("status_code")
                .and_then(|v| v.as_i64())
                .unwrap_or(-1);
            if status_code != 0 {
                return Err(ProviderError::Parse(
                    base.get("status_msg")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Unknown error")
                        .to_string(),
                ));
            }
        }

        let used_credits = json
            .get("used_amount")
            .or_else(|| json.get("total_amount"))
            .and_then(|v| v.as_f64())
            .unwrap_or(0.0);

        let credit_limit = json
            .get("total_quota")
            .or_else(|| json.get("quota"))
            .and_then(|v| v.as_f64())
            .unwrap_or(100.0);

        let used_percent = if credit_limit > 0.0 {
            (used_credits / credit_limit) * 100.0
        } else {
            0.0
        };

        let plan = json
            .get("plan_name")
            .or_else(|| json.get("current_plan_title"))
            .or_else(|| json.get("current_subscribe_title"))
            .or_else(|| json.get("combo_title"))
            .or_else(|| json.pointer("/current_combo_card/title"))
            .or_else(|| json.get("plan_type"))
            .or_else(|| json.get("type"))
            .and_then(|v| v.as_str())
            .unwrap_or("MiniMax");

        let usage = UsageSnapshot::new(RateWindow::new(used_percent)).with_login_method(plan);

        Ok(usage)
    }

    /// Fetch the billing history summary (best-effort enrichment; never fatal).
    async fn fetch_billing_summary(
        &self,
        cookie_header: &str,
        region: MiniMaxRegion,
    ) -> Result<MiniMaxBillingSummary, ProviderError> {
        let client = http_client()?;
        let url = region.billing_history_url();
        let fetch = fetch_billing_history(&client, &url, cookie_header, Utc::now());
        match tokio::time::timeout(BILLING_TIME_BUDGET, fetch).await {
            Ok(result) => result,
            Err(_) => Err(ProviderError::Other(
                "MiniMax billing history timed out".into(),
            )),
        }
    }

    /// User-Agent string for coding-plan web requests (matches the upstream
    /// Chrome UA; kept local to minimax so we don't couple to opencodego).
    const WEB_USER_AGENT: &'static str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

    /// Fetch quota from the coding-plan page with a remains-API fallback.
    /// Mirrors upstream `MiniMaxUsageFetcher` cookie/web flow (issue #246).
    async fn fetch_coding_plan_with_cookie(
        &self,
        cookie_header: &str,
        endpoints: &WebEndpoints,
    ) -> Result<UsageSnapshot, ProviderError> {
        let client = if endpoints.page_follows_redirects {
            http_client()?
        } else {
            page_http_client()?
        };

        let response = console_get(
            &client,
            &endpoints.coding_plan_url,
            cookie_header,
            endpoints,
            HTML_ACCEPT,
            false,
        )
        .send()
        .await?;
        let now = Utc::now();
        if !endpoints.page_follows_redirects && response.status().is_redirection() {
            tracing::debug!(
                "MiniMax coding plan redirected ({}); trying remains API",
                response.status()
            );
            return self
                .fetch_coding_plan_remains_fallback(cookie_header, endpoints, now)
                .await;
        }
        // Upstream #4832: a redirected or missing page moves on to the remains API.
        match check_status(response.status(), "coding plan", true) {
            Ok(()) => {}
            Err(ProviderError::Parse(msg)) => {
                tracing::debug!("{msg}; trying remains API");
                return self
                    .fetch_coding_plan_remains_fallback(cookie_header, endpoints, now)
                    .await;
            }
            Err(err) => return Err(err),
        }

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();

        // 200 with JSON content-type → parse_coding_plan_value
        if content_type.contains("application/json") {
            let json: serde_json::Value = response.json().await.map_err(|e| {
                ProviderError::Parse(format!("Failed to parse coding plan JSON: {e}"))
            })?;
            reject_stale_session(endpoints, &json)?;
            match coding_plan::parse_coding_plan_value(&json, now) {
                Ok(snapshot) => return coding_plan_html::to_usage_snapshot(&snapshot, now),
                Err(ProviderError::Parse(msg)) => {
                    tracing::debug!(
                        "MiniMax coding plan JSON parse failed: {msg}; trying remains API"
                    );
                }
                Err(e) => return Err(e),
            }
            // JSON Parse-error fall-through → remains fallback (response consumed)
            return self
                .fetch_coding_plan_remains_fallback(cookie_header, endpoints, now)
                .await;
        }

        // 200 other → read text → parse_coding_plan_html
        let html = response
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("Failed to read coding plan HTML: {e}")))?;
        match coding_plan_html::parse_coding_plan_html(&html, now) {
            Ok(snapshot) => match &snapshot {
                // Empty-services → remains fallback
                coding_plan::MiniMaxCodingPlanSnapshot::Services(rows) if rows.is_empty() => {}
                _ => return coding_plan_html::to_usage_snapshot(&snapshot, now),
            },
            Err(ProviderError::Parse(msg)) => {
                tracing::debug!("MiniMax coding plan HTML parse failed: {msg}; trying remains API");
            }
            Err(e) => return Err(e),
        }
        // remains fallback (response already consumed by .text())
        self.fetch_coding_plan_remains_fallback(cookie_header, endpoints, now)
            .await
    }

    /// Remains-API fallback over `endpoints.remains_urls`. Move to
    /// the next URL only on HTTP 302/404/405, network error, or parse failure;
    /// AuthRequired and other statuses stop the chain.
    async fn fetch_coding_plan_remains_fallback(
        &self,
        cookie_header: &str,
        endpoints: &WebEndpoints,
        now: DateTime<Utc>,
    ) -> Result<UsageSnapshot, ProviderError> {
        let mut last_err: Option<ProviderError> = None;
        for url in &endpoints.remains_urls {
            match self
                .fetch_remains_once(cookie_header, url, endpoints, now)
                .await
            {
                Ok(snapshot) => return coding_plan_html::to_usage_snapshot(&snapshot, now),
                Err(err) => {
                    let should_try_next =
                        matches!(err, ProviderError::Parse(_) | ProviderError::Network(_));
                    last_err = Some(err);
                    if !should_try_next {
                        break;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| ProviderError::Parse("Missing MiniMax remains URL.".into())))
    }

    /// One remains-API request, returning the parsed snapshot.
    async fn fetch_remains_once(
        &self,
        cookie_header: &str,
        url: &str,
        endpoints: &WebEndpoints,
        now: DateTime<Utc>,
    ) -> Result<coding_plan::MiniMaxCodingPlanSnapshot, ProviderError> {
        let client = http_client()?;

        let response = console_get(&client, url, cookie_header, endpoints, JSON_ACCEPT, true)
            .send()
            .await?;
        if !cookie_header.trim().is_empty() && is_login_redirect(&response, &LOGIN_HOSTS) {
            return Err(ProviderError::AuthRequired);
        }
        check_status(response.status(), "remains", true)?;

        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_lowercase();
        if content_type.contains("application/json") {
            let json: serde_json::Value = response
                .json()
                .await
                .map_err(|e| ProviderError::Parse(format!("Failed to parse remains JSON: {e}")))?;
            reject_stale_session(endpoints, &json)?;
            return coding_plan::parse_coding_plan_value(&json, now);
        }

        // Non-JSON remains response → treat as HTML
        let html = response
            .text()
            .await
            .map_err(|e| ProviderError::Parse(format!("Failed to read remains text: {e}")))?;
        coding_plan_html::parse_coding_plan_html(&html, now)
    }

    /// Full cookie/web fetch: quota from coding plan + best-effort billing.
    async fn fetch_with_cookie(
        &self,
        cookie_header: &str,
        endpoints: &WebEndpoints,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let region = endpoints.region;
        let snapshot = match self
            .fetch_coding_plan_with_cookie(cookie_header, endpoints)
            .await
        {
            Ok(snapshot) => snapshot,
            Err(err)
                if endpoints.legacy_extras
                    && coding_plan::is_token_plan_without_coding_plan(&err) =>
            {
                // Token Plan accounts have no coding-plan subscription: the
                // legacy remains endpoint answers base_resp 2062 ("no active
                // token plan subscription"). Fall back to the console
                // token-plan endpoints (issue #254); when they carry nothing,
                // surface the original coding-plan error unchanged.
                match token_plan::fetch_token_plan_with_cookie(self, cookie_header, region).await {
                    Ok(result) => return Ok(result),
                    Err(token_plan_err @ ProviderError::AuthRequired) => {
                        return Err(token_plan_err);
                    }
                    Err(token_plan_err) => {
                        tracing::debug!(
                            "MiniMax token-plan fallback unavailable: {token_plan_err}"
                        );
                        return Err(err);
                    }
                }
            }
            Err(err) => return Err(err),
        };
        let mut result = ProviderFetchResult::new(snapshot, "web");
        if !endpoints.legacy_extras {
            return Ok(result);
        }

        // Best-effort billing enrichment — never kills the fetch.
        if let Ok(summary) = self.fetch_billing_summary(cookie_header, region).await {
            result = attach_billing_summary(result, summary);
        } else {
            tracing::warn!("MiniMax billing history unavailable; quota from coding plan only");
        }
        Ok(result)
    }

    /// Browser sessions, one browser at a time: each cookie goes only to the
    /// console of the domain it was read from (`endpoints_for`), and a
    /// failed session moves on to the next. `NoCookies` when the cookie
    /// source forbids browser import, the context belongs to a token
    /// account, or no browser holds a session.
    async fn fetch_with_browser_cookies<S: BrowserCookieStore>(
        &self,
        ctx: &FetchContext,
        store: S,
        region: MiniMaxRegion,
        endpoints_for: impl Fn(&str) -> WebEndpoints,
    ) -> Result<ProviderFetchResult, ProviderError> {
        if ctx.manual_cookie_missing
            || ctx.token_account_kind.is_some()
            || ctx.token_account_isolated
        {
            return Err(ProviderError::NoCookies);
        }
        let mut scan = BrowserCookieScan::with_store(store, region.cookie_search_domains())
            .browser_major()
            .per_domain_sessions();
        let mut failure: Option<ProviderError> = None;
        for candidate in scan.by_ref() {
            let endpoints = endpoints_for(&candidate.domain);
            match self
                .fetch_with_cookie(&candidate.header(), &endpoints)
                .await
            {
                Ok(result) => return Ok(result),
                // A rejected session says more than a transport or schema error.
                Err(error) => {
                    if failure.is_none() || matches!(error, ProviderError::AuthRequired) {
                        failure = Some(error);
                    }
                }
            }
        }
        Err(failure
            .unwrap_or_else(|| crate::providers::map_browser_cookie_error(scan.exhaustion_error())))
    }

    /// The cookie stage of Auto and Web: a given header (saved, pasted or a
    /// token account's) is the only session tried; without one, browsers.
    async fn fetch_with_web_session<S: BrowserCookieStore>(
        &self,
        ctx: &FetchContext,
        store: S,
        region: MiniMaxRegion,
        stored_legs: &[WebEndpoints],
        endpoints_for: impl Fn(&str) -> WebEndpoints,
    ) -> Result<ProviderFetchResult, ProviderError> {
        if let Some(cookie_header) = stored_cookie(ctx) {
            let mut failure = ProviderError::NoCookies;
            for endpoints in stored_legs {
                match self.fetch_with_cookie(cookie_header, endpoints).await {
                    Ok(result) => return Ok(result),
                    Err(error) => failure = error,
                }
            }
            return Err(failure);
        }
        self.fetch_with_browser_cookies(ctx, store, region, endpoints_for)
            .await
    }

    async fn fetch_with_system_web_session(
        &self,
        ctx: &FetchContext,
        region: MiniMaxRegion,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let env_ctx: FetchContext;
        let ctx = match env_session_cookie(
            ctx,
            |name| std::env::var(name).ok(),
            || {
                crate::settings::Settings::load()
                    .cookie_source(ProviderId::MiniMax)
                    .to_string()
            },
        ) {
            Some(header) => {
                env_ctx = FetchContext {
                    manual_cookie_header: Some(header),
                    ..ctx.clone()
                };
                &env_ctx
            }
            None => ctx,
        };
        self.fetch_with_web_session(
            ctx,
            SystemCookieStore,
            region,
            &region.stored_cookie_legs(),
            |domain| region.browser_cookie_endpoints(domain),
        )
        .await
    }
    fn result_with_optional_billing(
        &self,
        usage: UsageSnapshot,
        source_label: &str,
        json: &serde_json::Value,
    ) -> ProviderFetchResult {
        let Ok(summary) = parse_billing_summary(json) else {
            return ProviderFetchResult::new(usage, source_label);
        };
        attach_billing_summary(ProviderFetchResult::new(usage, source_label), summary)
    }

    /// Probe for MiniMax installation (credentials check)
    async fn probe_cli(&self) -> Result<UsageSnapshot, ProviderError> {
        // Check if API key is configured
        let has_env_vars = remains_api::env_minimax_key(|name| std::env::var(name).ok()).is_some();
        let has_config = Self::get_minimax_config_path()
            .map(|p| p.join("config.json").exists())
            .unwrap_or(false);

        if has_env_vars || has_config {
            let usage =
                UsageSnapshot::new(RateWindow::new(0.0)).with_login_method("MiniMax (configured)");
            Ok(usage)
        } else {
            Err(ProviderError::NotInstalled(
                "MiniMax API not configured. Set MINIMAX_API_KEY and MINIMAX_GROUP_ID environment variables".to_string()
            ))
        }
    }
}

async fn fetch_billing_history(
    client: &reqwest::Client,
    url: &str,
    cookie_header: &str,
    now: DateTime<Utc>,
) -> Result<MiniMaxBillingSummary, ProviderError> {
    let mut records: Vec<MiniMaxBillingRecord> = Vec::new();
    let mut total: Option<i64> = None;
    let mut stopped = false;
    for page in 1..=BILLING_PAGE_LIMIT {
        let response = client
            .get(url)
            .query(&[
                ("page", page.to_string()),
                ("limit", "100".to_string()),
                ("aggregate", "false".to_string()),
            ])
            .header("Cookie", cookie_header)
            .header("Accept", JSON_ACCEPT)
            .header("X-Requested-With", "XMLHttpRequest")
            .send()
            .await?;
        check_status(response.status(), "billing", false)?;
        let json: serde_json::Value = response
            .json()
            .await
            .map_err(|e| ProviderError::Parse(format!("Failed to parse MiniMax billing: {e}")))?;
        let parsed = parse_billing_page(&json)?;
        total = parsed.total_cnt.or(total);
        if parsed.records.is_empty() {
            stopped = true;
            break;
        }
        let predates = parsed
            .records
            .iter()
            .any(|record| billing_record_predates_window(record, now));
        records.extend(parsed.records);
        if predates
            || total.is_some_and(|total| i64::try_from(records.len()).is_ok_and(|len| len >= total))
        {
            stopped = true;
            break;
        }
    }
    if !stopped {
        return Err(ProviderError::Other("Incomplete billing history".into()));
    }
    if records.is_empty() {
        return Err(ProviderError::Parse(
            "MiniMax billing records not present".to_string(),
        ));
    }
    Ok(aggregate_billing(&records, now))
}

fn value_i64(value: Option<&serde_json::Value>) -> Option<i64> {
    match value? {
        serde_json::Value::Number(number) => number.as_i64(),
        serde_json::Value::String(text) => text.trim().replace(',', "").parse().ok(),
        _ => None,
    }
}

fn scalar_string(value: Option<&serde_json::Value>) -> Option<String> {
    match value? {
        serde_json::Value::String(text) => Some(text.clone()),
        serde_json::Value::Number(number) => Some(number.to_string()),
        serde_json::Value::Bool(flag) => Some(flag.to_string()),
        _ => None,
    }
}

fn format_count(value: i64) -> String {
    let raw = value.to_string();
    let mut out = String::with_capacity(raw.len() + raw.len() / 3);
    for (idx, ch) in raw.chars().rev().enumerate() {
        if idx > 0 && idx % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

#[async_trait]
impl Provider for MiniMaxProvider {
    fn automatic_metric_prioritizes_exhausted_window(&self) -> bool {
        false
    }

    fn id(&self) -> ProviderId {
        ProviderId::MiniMax
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching MiniMax usage");
        let region = MiniMaxRegion::from_settings_value(ctx.api_region.as_deref());
        // A selected cookie account reads its own web session, even when a
        // Coding Plan key is also set (standard `sk-api-` keys cannot read quota).
        if ctx.token_account_kind.is_some()
            && matches!(ctx.source_mode, SourceMode::Auto | SourceMode::Web)
        {
            return self.fetch_with_system_web_session(ctx, region).await;
        }

        match ctx.source_mode {
            SourceMode::Auto => {
                // A given cookie header, else browser sessions.
                if let Ok(result) = self.fetch_with_system_web_session(ctx, region).await {
                    return Ok(result);
                }
                // Fall through to API keys.
                if let Ok(result) = self.fetch_via_web(ctx, region).await {
                    return Ok(result);
                }
                let usage = self.probe_cli().await?;
                Ok(ProviderFetchResult::new(usage, "cli"))
            }
            SourceMode::Web => match self.fetch_with_system_web_session(ctx, region).await {
                Err(ProviderError::NoCookies) => self.fetch_via_web(ctx, region).await,
                other => other,
            },
            SourceMode::Cli => {
                let usage = self.probe_cli().await?;
                Ok(ProviderFetchResult::new(usage, "cli"))
            }
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(SourceMode::OAuth)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web, SourceMode::Cli]
    }

    /// The shell would hand in one browser's cookies for one domain; the
    /// provider routes each browser cookie by its domain and moves on after a
    /// rejected session (upstream #4832).
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    fn env_auth_modes(
        &self,
        env: &std::collections::HashMap<String, String>,
        config: EnvAuthConfig<'_>,
    ) -> Vec<&'static str> {
        let has_value = |name: &str| env.get(name).is_some_and(|value| !value.trim().is_empty());
        let mut modes = Vec::new();
        if remains_api::env_minimax_key(|name| env.get(name).cloned()).is_some() {
            modes.push("api_key");
        }
        if MINIMAX_COOKIE_ENVS.iter().any(|name| has_value(name)) && config.cookie_source == "auto"
        {
            modes.push("manual_cookie");
        }
        modes
    }
}

/// The key for the legacy billing path: a saved key wins over `MINIMAX_API_KEY`.
fn legacy_api_key(saved: Option<&str>, env_key: Option<String>) -> Option<String> {
    saved
        .map(str::trim)
        .filter(|key| !key.is_empty())
        .map(str::to_owned)
        .or(env_key)
}

const MINIMAX_COOKIE_ENVS: [&str; 2] = ["MINIMAX_COOKIE", "MINIMAX_COOKIE_HEADER"];

/// The cookie in `MINIMAX_COOKIE` or `MINIMAX_COOKIE_HEADER`, read through
/// `lookup`: the first name with a usable value wins. Surrounding quotes and
/// a `Cookie:` label are stripped; an empty or rejected value moves on.
fn env_cookie(lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    MINIMAX_COOKIE_ENVS
        .into_iter()
        .filter_map(lookup)
        .find_map(|raw| {
            let value = strip_matching_quotes(raw.trim());
            crate::providers::normalize_cookie_header(value)
        })
}

/// Removes one matching pair of surrounding single or double quotes.
fn strip_matching_quotes(value: &str) -> &str {
    if matches!(value, "\"" | "'") {
        return "";
    }
    for quote in ['"', '\''] {
        if let Some(inner) = value
            .strip_prefix(quote)
            .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    value
}

/// The environment cookie that Auto uses as the session. It applies only
/// when the cookie source is exactly `auto` and the context carries no
/// other cookie choice: a stored or pasted header, a missing manual cookie,
/// or a token account. `cookie_source` is read only once a value is found.
fn env_session_cookie(
    ctx: &FetchContext,
    lookup: impl Fn(&str) -> Option<String>,
    cookie_source: impl FnOnce() -> String,
) -> Option<String> {
    if stored_cookie(ctx).is_some()
        || ctx.manual_cookie_missing
        || ctx.token_account_kind.is_some()
        || ctx.token_account_isolated
    {
        return None;
    }
    let cookie = env_cookie(lookup)?;
    (cookie_source() == "auto").then_some(cookie)
}

/// The pasted or stored cookie header, when there is one.
fn stored_cookie(ctx: &FetchContext) -> Option<&str> {
    ctx.manual_cookie_header
        .as_deref()
        .filter(|cookie| !cookie.trim().is_empty())
}

#[cfg(test)]
mod http_tests;

#[cfg(test)]
mod tests;
