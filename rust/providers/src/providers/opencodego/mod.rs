//! OpenCode Go provider implementation
//!
//! Separate workspace surface that shares the `opencode.ai` cookie domain with
//! the OpenCode provider. Auto prefers local SQLite usage (upstream #2316)
//! unless a workspace override scopes the fetch to web first, and overlays
//! API or browser-session quota onto the local estimate (upstream #4445);
//! Web is cookie scrape only; Cli is local-only.

mod cli_credential;
pub(crate) mod console;
pub mod cost_cli;
mod legacy;
pub(crate) use crate::opencodego_local as local;
mod session_overlay;
mod transport;
mod usage_api;

use async_trait::async_trait;
use chrono::Utc;
use reqwest::Client;
use std::sync::Arc;
use std::time::Duration;

use transport::{HttpWebTransport, WebTransport};

use crate::core::{
    CostSnapshot, FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, SourceMode, UsageSnapshot,
};

const BASE_URL: &str = "https://opencode.ai";
/// Source label for quota values reconstructed from the device-local SQLite history.
pub const LOCAL_ESTIMATE_SOURCE_LABEL: &str = "local estimate";
/// Source label of server quota read with the OpenCode CLI login over local history.
const LOCAL_CLI_SOURCE_LABEL: &str = "local+cli";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";

// Upstream 0.48.0 #2583 (F15) optional-Zen-balance bounds.
/// `optionalZenBalanceTimeout`: outer bound of the billing lookup.
const ZEN_BALANCE_TIMEOUT: Duration = Duration::from_secs(5);
/// `optionalZenBalanceStartDelay`: the usage page gets a head start.
const ZEN_BALANCE_START_DELAY: Duration = Duration::from_millis(25);
/// `optionalZenBalanceJoinGrace`: join bound for background/UI reads.
const ZEN_BALANCE_JOIN_GRACE: Duration = Duration::from_millis(250);

pub struct OpenCodeGoProvider {
    client: Client,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CookieCapabilities {
    console: bool,
    legacy: bool,
}

/// Console vs legacy session capabilities of an `opencode.ai` cookie header,
/// shared by OpenCode and OpenCode Go.
#[derive(Clone, Debug)]
pub(crate) struct WebCookieSession {
    header: String,
    capabilities: CookieCapabilities,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum OptionalZenBalance {
    Resolved(Option<f64>),
    LegacyBalanceRequired,
}

impl WebCookieSession {
    pub(crate) fn new(header: &str) -> Self {
        let has_cookie = |names: &[&str]| {
            header.split(';').any(|part| {
                let Some((name, value)) = part.trim().split_once('=') else {
                    return false;
                };
                names.contains(&name.trim()) && !value.trim().is_empty()
            })
        };
        Self {
            header: header.to_string(),
            capabilities: CookieCapabilities {
                console: has_cookie(&["__Host-console_session"]),
                legacy: has_cookie(&["auth", "__Host-auth"]),
            },
        }
    }

    pub(crate) fn header(&self) -> &str {
        &self.header
    }

    pub(crate) fn has_console_session(&self) -> bool {
        self.capabilities.console
    }

    pub(crate) fn can_recover_with_legacy(&self, error: &ProviderError) -> bool {
        self.capabilities.legacy
            && (matches!(
                error,
                ProviderError::AuthRequired
                    | ProviderError::Parse(_)
                    | ProviderError::Other(_)
                    | ProviderError::Timeout
            ) || error.is_transport_failure())
    }

    pub(crate) fn select_legacy_result<T>(
        &self,
        console_error: ProviderError,
        legacy_result: Result<T, ProviderError>,
    ) -> Result<T, ProviderError> {
        match legacy_result {
            Ok(value) => Ok(value),
            Err(_legacy_error)
                if self.capabilities.console
                    && !matches!(console_error, ProviderError::AuthRequired) =>
            {
                Err(console_error)
            }
            Err(legacy_error) => Err(legacy_error),
        }
    }
}

impl OpenCodeGoProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(std::time::Duration::from_secs(30))
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    fn workspace_id_from_context(workspace_id: Option<&str>) -> Option<String> {
        console::normalize_workspace_id(workspace_id)
    }

    /// Upstream `fetchZenBalance`: the dashboard HTML embeds the balance for
    /// some page states; the dedicated billing server-fn report (raw 1e-8 USD
    /// units behind a customerID marker) is the fallback. Optional enrichment
    /// — every failure degrades to `None`, never to a fetch error.
    async fn fetch_zen_balance<T: WebTransport>(
        transport: &T,
        workspace_id: &str,
        cookies: &WebCookieSession,
        timeout: Duration,
    ) -> OptionalZenBalance {
        let request_timeout = timeout.min(ZEN_BALANCE_TIMEOUT);
        match transport
            .fetch_console_balance(workspace_id, cookies.header(), request_timeout)
            .await
        {
            Ok(balance) => OptionalZenBalance::Resolved(balance),
            Err(error) if cookies.can_recover_with_legacy(&error) => {
                OptionalZenBalance::LegacyBalanceRequired
            }
            Err(_) => OptionalZenBalance::Resolved(None),
        }
    }

    /// Spawn the optional Zen balance task (25 ms start delay so the usage
    /// fetch gets the head start, per upstream). Resolves the workspace id
    /// inside the task when no override is pinned.
    fn spawn_zen_balance_task<T: WebTransport>(
        transport: Arc<T>,
        cookies: &WebCookieSession,
        workspace_id_override: Option<&str>,
        web_timeout: u64,
    ) -> (
        tokio::task::JoinHandle<OptionalZenBalance>,
        std::time::Instant,
    ) {
        let cookies = cookies.clone();
        let workspace_id_override = workspace_id_override.map(str::to_string);
        let timeout = Duration::from_secs(web_timeout.max(1));
        let started_at = std::time::Instant::now();
        let task = tokio::spawn(async move {
            tokio::time::sleep(ZEN_BALANCE_START_DELAY).await;
            let workspace_id = match workspace_id_override {
                Some(id) => id,
                None => match transport
                    .fetch_workspace_id(cookies.header(), Duration::from_secs(30))
                    .await
                {
                    Ok(id) => id,
                    Err(error) if cookies.can_recover_with_legacy(&error) => {
                        return OptionalZenBalance::LegacyBalanceRequired;
                    }
                    Err(_) => return OptionalZenBalance::Resolved(None),
                },
            };
            Self::fetch_zen_balance(transport.as_ref(), &workspace_id, &cookies, timeout).await
        });
        (task, started_at)
    }

    fn spawn_legacy_balance_task<T: WebTransport>(
        transport: Arc<T>,
        session: T::LegacySession,
        web_timeout: u64,
    ) -> (
        tokio::task::JoinHandle<OptionalZenBalance>,
        std::time::Instant,
    ) {
        let timeout = Duration::from_secs(web_timeout.max(1)).min(ZEN_BALANCE_TIMEOUT);
        let started_at = std::time::Instant::now();
        let task = tokio::spawn(async move {
            tokio::time::sleep(ZEN_BALANCE_START_DELAY).await;
            OptionalZenBalance::Resolved(
                transport
                    .fetch_legacy_balance(&session, timeout)
                    .await
                    .unwrap_or(None),
            )
        });
        (task, started_at)
    }

    /// Join the optional Zen balance task within the policy budget. A budget
    /// expiry cancels the in-flight HTTP work instead of leaking it.
    async fn join_zen_balance(
        mut task: tokio::task::JoinHandle<OptionalZenBalance>,
        started_at: std::time::Instant,
        requires_optional_usage_completeness: bool,
    ) -> Option<OptionalZenBalance> {
        let budget = zen_balance_join_budget(started_at, requires_optional_usage_completeness);
        match tokio::time::timeout(budget, &mut task).await {
            Ok(Ok(balance)) => Some(balance),
            Ok(Err(_)) | Err(_) => {
                task.abort();
                None
            }
        }
    }

    async fn resolve_legacy_balance<T: WebTransport>(
        transport: Arc<T>,
        cookies: &WebCookieSession,
        started_at: std::time::Instant,
        requires_optional_usage_completeness: bool,
    ) -> Option<f64> {
        let budget = zen_balance_join_budget(started_at, requires_optional_usage_completeness);
        if budget.is_zero() {
            return None;
        }
        tokio::time::timeout(budget, async {
            let session = transport.resolve_legacy_session(cookies).await.ok()?;
            transport
                .fetch_legacy_balance(&session, budget.min(ZEN_BALANCE_TIMEOUT))
                .await
                .unwrap_or(None)
        })
        .await
        .ok()
        .flatten()
    }

    async fn finish_zen_balance<T: WebTransport>(
        transport: Arc<T>,
        cookies: &WebCookieSession,
        task: tokio::task::JoinHandle<OptionalZenBalance>,
        started_at: std::time::Instant,
        requires_optional_usage_completeness: bool,
    ) -> Option<f64> {
        match Self::join_zen_balance(task, started_at, requires_optional_usage_completeness).await?
        {
            OptionalZenBalance::Resolved(balance) => balance,
            OptionalZenBalance::LegacyBalanceRequired => {
                Self::resolve_legacy_balance(
                    transport,
                    cookies,
                    started_at,
                    requires_optional_usage_completeness,
                )
                .await
            }
        }
    }

    async fn fetch_with_cookies(
        &self,
        ctx: &FetchContext,
        cookie_header: &str,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let transport = Arc::new(HttpWebTransport::new(self.client.clone()));
        Self::fetch_with_transport(ctx, cookie_header, transport).await
    }

    async fn fetch_with_transport<T: WebTransport>(
        ctx: &FetchContext,
        cookie_header: &str,
        transport: Arc<T>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let cookies = WebCookieSession::new(cookie_header);
        let workspace_id = match Self::workspace_id_from_context(ctx.workspace_id.as_deref()) {
            Some(workspace_id) => workspace_id,
            None => match transport
                .fetch_workspace_id(cookies.header(), Duration::from_secs(30))
                .await
            {
                Ok(workspace_id) => workspace_id,
                Err(console_error) if cookies.can_recover_with_legacy(&console_error) => {
                    return Self::fetch_legacy_with_cookies(
                        ctx,
                        &cookies,
                        console_error,
                        transport,
                    )
                    .await;
                }
                Err(error) => return Err(error),
            },
        };
        // F15 (#2583): start the optional Zen balance fetch in parallel with the
        // usage page and bound the join from task creation, so a slow balance
        // still lands in CLI/serve usage reads without stacking a second wait.
        let (zen_task, zen_started) = Self::spawn_zen_balance_task(
            Arc::clone(&transport),
            &cookies,
            Some(&workspace_id),
            ctx.web_timeout,
        );
        let console_result = transport
            .fetch_console_usage(
                &workspace_id,
                cookies.header(),
                Duration::from_secs(ctx.web_timeout.max(1)),
            )
            .await;
        let (usage, embedded_balance) = match console_result {
            Ok(console::ConsoleUsage::Snapshot(usage)) => (*usage, None),
            Ok(console::ConsoleUsage::NoSubscription) => {
                zen_task.abort();
                return Err(ProviderError::Parse(
                    session_overlay::NO_SUBSCRIPTION.to_string(),
                ));
            }
            Err(console_error) if cookies.can_recover_with_legacy(&console_error) => {
                zen_task.abort();
                return Self::fetch_legacy_with_cookies(ctx, &cookies, console_error, transport)
                    .await;
            }
            Err(error) => {
                zen_task.abort();
                return Err(error);
            }
        };
        let balance = match embedded_balance {
            Some(balance) => {
                zen_task.abort();
                Some(balance)
            }
            None => {
                Self::finish_zen_balance(
                    transport,
                    &cookies,
                    zen_task,
                    zen_started,
                    ctx.requires_optional_usage_completeness,
                )
                .await
            }
        };
        Ok(Self::with_zen_balance(usage, "web", balance))
    }

    async fn fetch_legacy_with_cookies<T: WebTransport>(
        ctx: &FetchContext,
        cookies: &WebCookieSession,
        console_error: ProviderError,
        transport: Arc<T>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let session = match transport.resolve_legacy_session(cookies).await {
            Ok(session) => session,
            Err(error) => return cookies.select_legacy_result(console_error, Err(error)),
        };
        Self::fetch_legacy_with_session(ctx, cookies, console_error, transport, session).await
    }

    async fn fetch_legacy_with_session<T: WebTransport>(
        ctx: &FetchContext,
        cookies: &WebCookieSession,
        console_error: ProviderError,
        transport: Arc<T>,
        session: T::LegacySession,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let (zen_task, zen_started) = Self::spawn_legacy_balance_task(
            Arc::clone(&transport),
            session.clone(),
            ctx.web_timeout,
        );
        let result = match cookies
            .select_legacy_result(console_error, transport.fetch_legacy_usage(&session).await)
        {
            Ok(result) => result,
            Err(error) => {
                zen_task.abort();
                return Err(error);
            }
        };
        let balance = match result.embedded_balance {
            Some(balance) => {
                zen_task.abort();
                Some(balance)
            }
            None => {
                match Self::join_zen_balance(
                    zen_task,
                    zen_started,
                    ctx.requires_optional_usage_completeness,
                )
                .await
                {
                    Some(OptionalZenBalance::Resolved(balance)) => balance,
                    Some(OptionalZenBalance::LegacyBalanceRequired) | None => None,
                }
            }
        };
        Ok(Self::with_zen_balance(result.usage, "web", balance))
    }

    /// Attach an optional Zen balance to the snapshot: informational extra
    /// window plus the cost row (existing bridge shape).
    fn with_zen_balance(
        mut usage: UsageSnapshot,
        source: &str,
        balance: Option<f64>,
    ) -> ProviderFetchResult {
        let Some(balance) = balance else {
            return ProviderFetchResult::new(usage, source);
        };
        usage = usage.with_extra_rate_window(
            "zen-balance",
            "Zen balance",
            RateWindow::with_details(0.0, None, None, Some(format!("${balance:.2}"))),
        );
        ProviderFetchResult::new(usage, source).with_cost(CostSnapshot::new(
            balance,
            "USD",
            "Zen balance",
        ))
    }
}

/// `(used percent, reset time)` of one OpenCode Go window.
type GoWindow = (f64, chrono::DateTime<Utc>);

/// Rolling 5h, weekly and calendar-month windows in the shared Go snapshot shape.
fn go_snapshot(
    rolling: GoWindow,
    weekly: Option<GoWindow>,
    monthly: Option<GoWindow>,
) -> UsageSnapshot {
    let window = |(percent, resets_at): GoWindow, minutes| {
        RateWindow::with_details(percent, minutes, Some(resets_at), None)
    };
    let mut snapshot =
        UsageSnapshot::new(window(rolling, Some(300))).with_login_method("OpenCode Go");
    if let Some(weekly) = weekly {
        snapshot = snapshot.with_secondary(window(weekly, Some(10080)));
    }
    if let Some(monthly) = monthly {
        let minutes = RateWindow::monthly_window_minutes(Some(monthly.1)).or(Some(43200));
        snapshot = snapshot.with_tertiary(window(monthly, minutes));
    }
    snapshot
}

impl Default for OpenCodeGoProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for OpenCodeGoProvider {
    fn id(&self) -> ProviderId {
        ProviderId::OpenCodeGo
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        tracing::debug!("Fetching OpenCode Go usage");

        if selected_api_account_requires_api_route(ctx)? {
            let api_key =
                usage_api::selected_account_api_key(ctx).ok_or(ProviderError::AuthRequired)?;
            return usage_api::fetch(&self.client, ctx, &api_key, "api").await;
        }

        match ctx.source_mode {
            SourceMode::Auto => {
                // Local-first unless workspace/token scope asks for web first
                // (manual cookie source is already mapped to Web by the shell).
                if Self::auto_prefers_web_first(ctx) {
                    match self.fetch_web(ctx).await {
                        Ok(result) => return Ok(result),
                        Err(e) if Self::web_error_allows_local_fallback(ctx, &e) => {
                            tracing::debug!(
                                "OpenCode Go web failed in scoped Auto; trying local: {e}"
                            );
                        }
                        Err(e) => return Err(e),
                    }
                    // The scoped session just failed; do not retry it as an overlay.
                    return self.fetch_local_with_balance(ctx, false).await;
                }

                match self.fetch_local_with_balance(ctx, true).await {
                    Ok(result) => return Ok(result),
                    Err(e) => {
                        tracing::debug!("OpenCode Go local failed in Auto; trying API/web: {e}");
                    }
                }
                let api_key = usage_api::resolve_api_key(ctx);
                if let Some(api_key) = &api_key {
                    match usage_api::fetch(&self.client, ctx, api_key, "api").await {
                        Ok(result) => return Ok(result),
                        Err(e) => {
                            tracing::debug!(
                                "OpenCode Go API failed in Auto; trying web: {}",
                                crate::logging::safe_error_message(&e)
                            )
                        }
                    }
                }
                let web = self.fetch_web(ctx).await;
                if web.is_ok() || api_key.is_some() {
                    return web;
                }
                // Without a configured key, a usable browser session comes
                // before the ambient CLI login (upstream #4771).
                match usage_api::usage_credential(ctx, cli_credential::load_cli_credential) {
                    Ok(Some((token, source))) if source == usage_api::CLI_SOURCE_LABEL => {
                        usage_api::fetch(&self.client, ctx, &token, source).await
                    }
                    Ok(_) => web,
                    Err(e) => {
                        tracing::debug!(
                            "OpenCode Go CLI login unavailable in Auto: {}",
                            crate::logging::safe_error_message(&e)
                        );
                        web
                    }
                }
            }
            SourceMode::Web => self.fetch_web(ctx).await,
            SourceMode::Cli => self.fetch_local_with_balance(ctx, false).await,
            SourceMode::OAuth => {
                let (api_key, source) = if ctx.token_account_isolated {
                    (
                        usage_api::selected_account_api_key(ctx)
                            .ok_or(ProviderError::AuthRequired)?,
                        "api",
                    )
                } else {
                    usage_api::usage_credential(ctx, cli_credential::load_cli_credential)?
                        .ok_or_else(|| {
                            ProviderError::NotInstalled(
                                "Missing OpenCode Go API key. Add one in Settings, set OPENCODE_API_KEY, or sign in with the OpenCode CLI."
                                    .to_string(),
                            )
                        })?
                };
                usage_api::fetch(&self.client, ctx, &api_key, source).await
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web, SourceMode::Cli]
    }

    /// The configured source wins over a manual cookie (upstream #4616). The
    /// cookie then scopes only the web session that Web or Auto may use.
    fn manual_cookie_keeps_usage_source(&self) -> bool {
        true
    }

    /// An API result needs a browser session only for the Zen balance, so the
    /// provider imports one when it will use it instead of on every refresh.
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }
}

/// Keep a selected API-key account on its own identity. Explicit web and local
/// sources cannot represent that account, so reject them instead of fetching
/// browser or device-wide data under the selected account's label.
fn selected_api_account_requires_api_route(ctx: &FetchContext) -> Result<bool, ProviderError> {
    if !ctx.token_account_isolated
        || ctx.token_account_kind != Some(crate::core::TokenAccountKind::ApiKey)
    {
        return Ok(false);
    }

    match ctx.source_mode {
        SourceMode::Auto | SourceMode::OAuth => Ok(true),
        SourceMode::Web | SourceMode::Cli => Err(ProviderError::Other(format!(
            "Selected OpenCode Go API-key account is incompatible with explicit {:?} source",
            ctx.source_mode
        ))),
    }
}

impl OpenCodeGoProvider {
    /// Auto prefers web when a workspace override or active token-account scope
    /// is present (upstream `requiresScopedWebStrategy`).
    fn auto_prefers_web_first(ctx: &FetchContext) -> bool {
        if ctx
            .workspace_id
            .as_deref()
            .is_some_and(|id| !id.trim().is_empty())
        {
            return true;
        }
        // Shell sets this when a token account is active for cookie/web scope.
        ctx.auto_prefer_web
    }

    fn web_error_allows_local_fallback(ctx: &FetchContext, err: &ProviderError) -> bool {
        // Upstream 0.53: an explicitly selected/manual token is an account
        // choice. Never mask that account's auth failure with account-agnostic
        // local SQLite estimates. Workspace-only scoping may still fall back.
        if matches!(err, ProviderError::AuthRequired | ProviderError::NoCookies)
            && (ctx.manual_cookie_header.is_some() || ctx.auto_prefer_web)
        {
            return false;
        }
        matches!(
            err,
            ProviderError::AuthRequired
                | ProviderError::NoCookies
                | ProviderError::Timeout
                | ProviderError::Network(_)
                | ProviderError::Parse(_)
                | ProviderError::Other(_)
        )
    }

    /// Local SQLite estimate plus the remote overlay, joined by
    /// [`join_local_estimate`].
    async fn fetch_local_with_balance(
        &self,
        ctx: &FetchContext,
        overlay_session: bool,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let scan = tokio::task::spawn_blocking(|| local::fetch_local_usage(Utc::now()));
        join_local_estimate(
            scan,
            LOCAL_HISTORY_SCAN_BUDGET,
            self.remote_overlay(ctx, overlay_session),
        )
        .await
    }

    /// Remote enrichment of the local estimate: API meters first, then (when
    /// `overlay_session` is set) Console quota from a provided or discovered
    /// browser session (upstream #4410 / #4445) and the CLI login, plus the
    /// bounded Zen balance (upstream #2583). Failures degrade to the estimate,
    /// never to an error.
    async fn remote_overlay(&self, ctx: &FetchContext, overlay_session: bool) -> RemoteOverlay {
        let transport = Arc::new(HttpWebTransport::new(self.client.clone()));
        let session = session_overlay::SessionCookie::for_context(ctx);

        if let Some(api_key) = usage_api::resolve_api_key(ctx)
            && let Ok(api_result) = usage_api::fetch(&self.client, ctx, &api_key, "local+api").await
        {
            let balance = Self::optional_session_balance(
                ctx,
                session.for_api_quota(ctx.source_mode),
                transport,
            )
            .await;
            return RemoteOverlay::Quota(Box::new(Self::with_session_balance(api_result, balance)));
        }
        if !overlay_session {
            return RemoteOverlay::Estimate(
                Self::optional_session_balance(ctx, session, transport).await,
            );
        }
        let overlay = match session {
            session_overlay::SessionCookie::Discover => {
                let sessions =
                    crate::providers::browser_cookie_sessions(ctx, session_overlay::COOKIE_DOMAINS);
                Self::sessions_quota(ctx, sessions, transport).await
            }
            session => {
                Self::session_quota(
                    ctx,
                    session.resolve(session_overlay::discover_browser_session),
                    transport,
                )
                .await
            }
        };
        match overlay {
            RemoteOverlay::Estimate(None) => self
                .cli_login_quota(ctx)
                .await
                .map_or(RemoteOverlay::Estimate(None), |quota| {
                    RemoteOverlay::Quota(Box::new(quota))
                }),
            overlay => overlay,
        }
    }

    /// Last source for the estimate (upstream #4771): a configured key or
    /// usable browser session already had its turn, so only a plain estimate
    /// without a browser account's Zen balance borrows the CLI login. Any
    /// failure keeps the estimate.
    async fn cli_login_quota(&self, ctx: &FetchContext) -> Option<ProviderFetchResult> {
        let token = match usage_api::usage_credential(ctx, cli_credential::load_cli_credential) {
            Ok(Some((token, source))) if source == usage_api::CLI_SOURCE_LABEL => token,
            Ok(_) => return None,
            Err(e) => {
                tracing::debug!(
                    "OpenCode Go CLI login unavailable; keeping estimate: {}",
                    crate::logging::safe_error_message(&e)
                );
                return None;
            }
        };
        match usage_api::fetch(&self.client, ctx, &token, LOCAL_CLI_SOURCE_LABEL).await {
            Ok(result) => Some(result),
            Err(e) => {
                tracing::debug!(
                    "OpenCode Go CLI quota unavailable; keeping estimate: {}",
                    crate::logging::safe_error_message(&e)
                );
                None
            }
        }
    }

    async fn optional_session_balance(
        ctx: &FetchContext,
        session: session_overlay::SessionCookie,
        transport: Arc<HttpWebTransport>,
    ) -> Option<f64> {
        if !ctx.include_credits {
            return None;
        }
        let cookie_header = session.resolve(session_overlay::discover_browser_session)?;
        Self::session_zen_balance(ctx, &cookie_header, transport).await
    }

    async fn fetch_web(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        if let Some(cookie_header) = &ctx.manual_cookie_header {
            return self.fetch_with_cookies(ctx, cookie_header).await;
        }
        if ctx.manual_cookie_missing {
            return Err(ProviderError::AuthRequired);
        }

        // A signed-out or unsubscribed browser session moves on to the next
        // browser's session. A provided cookie returned above, so its error is
        // immediate.
        let mut sessions =
            crate::providers::browser_cookie_sessions(ctx, session_overlay::COOKIE_DOMAINS);
        let transport = Arc::new(HttpWebTransport::new(self.client.clone()));
        let result = Self::fetch_web_sessions(ctx, sessions.by_ref(), transport).await;
        match result {
            Ok(result) => Ok(result),
            Err(BrowserSessionMiss::Failed(error)) => Err(error),
            Err(BrowserSessionMiss::Unsubscribed(error)) => Err(error),
            Err(BrowserSessionMiss::Rejected) => Err(ProviderError::AuthRequired),
            Err(BrowserSessionMiss::Empty) => match sessions.exhaustion_error() {
                ProviderError::NoCookies => Err(ProviderError::AuthRequired),
                error => Err(error),
            },
        }
    }

    async fn fetch_web_sessions<T: WebTransport>(
        ctx: &FetchContext,
        sessions: impl Iterator<Item = String>,
        transport: Arc<T>,
    ) -> Result<ProviderFetchResult, BrowserSessionMiss> {
        let mut rejected = false;
        let mut unsubscribed = None;
        for cookie_header in sessions {
            match Self::fetch_with_transport(ctx, &cookie_header, Arc::clone(&transport)).await {
                Ok(result) => return Ok(result),
                Err(ProviderError::AuthRequired) => rejected = true,
                Err(ProviderError::Parse(message))
                    if message == session_overlay::NO_SUBSCRIPTION =>
                {
                    unsubscribed.get_or_insert(ProviderError::Parse(message));
                }
                Err(error) => return Err(BrowserSessionMiss::Failed(error)),
            }
        }
        if let Some(error) = unsubscribed {
            return Err(BrowserSessionMiss::Unsubscribed(error));
        }
        if rejected {
            Err(BrowserSessionMiss::Rejected)
        } else {
            Err(BrowserSessionMiss::Empty)
        }
    }
}

/// Why a web fetch over browser sessions produced no usage.
#[derive(Debug)]
enum BrowserSessionMiss {
    Rejected,
    Unsubscribed(ProviderError),
    Empty,
    Failed(ProviderError),
}

/// Upstream #5062: Auto waits at most this long for local history.
const LOCAL_HISTORY_SCAN_BUDGET: Duration = Duration::from_secs(5);

/// What the remote sources add to the local estimate.
enum RemoteOverlay {
    /// Server quota; it replaces the local estimate.
    Quota(Box<ProviderFetchResult>),
    /// No server quota: the estimate stands, with this optional Zen balance.
    Estimate(Option<f64>),
}

impl RemoteOverlay {
    fn over(self, local: ProviderFetchResult) -> ProviderFetchResult {
        match self {
            Self::Quota(quota) => *quota,
            Self::Estimate(balance) => OpenCodeGoProvider::with_session_balance(local, balance),
        }
    }
}

type LocalScan = tokio::task::JoinHandle<Result<local::LocalUsageSnapshot, ProviderError>>;

fn local_scan_result(
    joined: Result<Result<local::LocalUsageSnapshot, ProviderError>, tokio::task::JoinError>,
) -> Result<local::LocalUsageSnapshot, ProviderError> {
    joined.map_err(|e| ProviderError::Other(format!("OpenCode Go local scan stopped: {e}")))?
}

fn local_fetch_result(snapshot: &local::LocalUsageSnapshot) -> ProviderFetchResult {
    let now = Utc::now();
    let at = |percent: f64, reset: i64| (percent, now + chrono::Duration::seconds(reset));
    let snap = go_snapshot(
        at(
            snapshot.rolling_usage_percent,
            snapshot.rolling_reset_in_sec,
        ),
        Some(at(
            snapshot.weekly_usage_percent,
            snapshot.weekly_reset_in_sec,
        )),
        Some(at(
            snapshot.monthly_usage_percent,
            snapshot.monthly_reset_in_sec,
        )),
    );
    // Upstream 0.51 (#2982): local SQLite quota reconstruction is useful
    // but it is not server-confirmed authority. Keep that distinction in
    // the data contract so CLI/React can present it without guessing.
    ProviderFetchResult::new(snap, LOCAL_ESTIMATE_SOURCE_LABEL)
        .with_non_authoritative_pace()
        .with_estimated_quota()
}

/// Upstream #5062: wait at most `budget` for the local scan, then ask the
/// remote sources. Server quota returns without the late scan, which keeps
/// running and warms the shared scan cache; otherwise wait for that scan.
async fn join_local_estimate(
    mut scan: LocalScan,
    budget: Duration,
    remote: impl std::future::Future<Output = RemoteOverlay>,
) -> Result<ProviderFetchResult, ProviderError> {
    let early = match tokio::time::timeout(budget, &mut scan).await {
        Ok(joined) => Some(local_scan_result(joined)?),
        Err(_) => None,
    };
    match (early, remote.await) {
        (None, RemoteOverlay::Quota(mut quota)) => {
            if let Some(source) = quota.source_label.strip_prefix("local+") {
                quota.source_label = source.to_string();
            }
            Ok(*quota)
        }
        (Some(local), remote) => Ok(remote.over(local_fetch_result(&local))),
        (None, remote) => Ok(remote.over(local_fetch_result(&local_scan_result(scan.await)?))),
    }
}

// ── F15 helpers ─────────────────────────────────────────────────────────────

/// The optional-balance join bound, measured from task creation (upstream
/// `optionalZenBalanceJoinTimeout`): usage-completeness reads get the remainder
/// of the 5 s optional-balance budget so a slow usage fetch cannot stack a
/// second full wait; background reads keep the short join grace.
fn zen_balance_join_budget(
    started_at: std::time::Instant,
    requires_optional_usage_completeness: bool,
) -> Duration {
    if !requires_optional_usage_completeness {
        return ZEN_BALANCE_JOIN_GRACE;
    }
    ZEN_BALANCE_TIMEOUT.saturating_sub(started_at.elapsed())
}

#[cfg(test)]
mod tests;
