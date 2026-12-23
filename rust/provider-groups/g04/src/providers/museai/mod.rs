//! Muse (muse.ai) weekly usage from the signed-in web app.
//!
//! Ported from upstream CodexBar v0.73.0 (`Resources/Plugins/museai.js`,
//! `Providers/MuseAI/MuseAIProviderDescriptor.swift`). This is Meta's
//! personal agent at muse.ai, separate from Muse Code (`providers/muse`).
//! muse.ai has no usage API: the settings dialog's Next.js server action
//! `fetchSubscriptionAction` is posted with the session cookies. Its ID
//! changes on every deploy, so a stale ID (HTTP 400, 404 or 409, upstream
//! #5051) triggers a bounded scan of the page's chunks for the new one.
//! Upstream keeps the ID in plugin storage; Windows keeps it in memory for
//! the life of the app. Static chunks receive no cookies, and neither cookies nor
//! response bodies are logged or echoed in errors.

mod model;
#[cfg(test)]
mod tests;

use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use reqwest::{
    Client, RequestBuilder,
    header::{ACCEPT, CONTENT_TYPE, COOKIE, LOCATION, ORIGIN, USER_AGENT},
};

use crate::core::{
    FetchContext, ManualEmptyCookiePolicy, Provider, ProviderError, ProviderFetchResult,
    ProviderId, ProviderMetadata, ProviderStateKind, SourceMode,
};
use crate::providers::{BoundedBodyError, read_bounded_response};

const BASE_URL: &str = "https://muse.ai";
const ORIGIN_VALUE: &str = "https://muse.ai";
const COOKIE_DOMAIN: &str = "muse.ai";
const DASHBOARD_URL: &str = "https://muse.ai/?settings_tab=general";
const SIGN_IN_URL: &str = "https://muse.ai";
/// A redirect here means muse.ai treats the session as signed out.
const SIGN_IN_REDIRECT: &str = "https://auth.muse.ai/";
/// Upstream sends a fixed Chrome 143 User-Agent (macOS); Windows sends the
/// Windows form of the same version.
const BROWSER_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36";
const ACTION_BODY: &str = r#"[{"includeAgreement":true}]"#;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
/// Upstream discovery limits.
const MAX_PAGE_CHUNKS: usize = 192;
const MAX_SETTINGS_CHUNKS: usize = 32;
const CHUNK_BATCH: usize = 8;
const MAX_DISCOVERY_TEXT: usize = 12 * 1024 * 1024;
const MAX_ACTION_BYTES: usize = 1024 * 1024;
/// How long the settings chunks are searched alone before the remaining page
/// chunks are searched alongside them.
const SETTINGS_HEAD_START: Duration = Duration::from_secs(2);

const SESSION_EXPIRED: &str = "muse.ai session expired. Sign in at muse.ai and refresh.";
const MISSING_SESSION: &str = "No muse.ai session found. Sign in at muse.ai in the selected browser, or paste a Cookie header in Settings.";
const COOKIES_OFF: &str = "muse.ai cookies are disabled.";

/// The last working action ID, shared by every provider instance in the app.
static SHARED_ACTION_ID: LazyLock<Arc<Mutex<Option<String>>>> =
    LazyLock::new(|| Arc::new(Mutex::new(None)));

pub struct MuseAIProvider {
    metadata: ProviderMetadata,
    client: Option<Client>,
    base_url: String,
    action_id: Arc<Mutex<Option<String>>>,
}

impl MuseAIProvider {
    pub fn new() -> Self {
        let client = crate::core::credentialed_http_client_builder()
            .cookie_store(false)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .ok();
        Self::with_parts(BASE_URL, client, Arc::clone(&SHARED_ACTION_ID))
    }

    #[cfg(test)]
    fn with_client(base_url: &str, client: Client, action_id: Option<&str>) -> Self {
        Self::with_parts(
            base_url.trim_end_matches('/'),
            Some(client),
            Arc::new(Mutex::new(action_id.map(str::to_owned))),
        )
    }

    fn with_parts(
        base_url: &str,
        client: Option<Client>,
        action_id: Arc<Mutex<Option<String>>>,
    ) -> Self {
        Self {
            metadata: ProviderMetadata {
                id: ProviderId::MuseAI,
                display_name: "Muse (muse.ai)",
                session_label: "Weekly",
                weekly_label: "Plan",
                supports_opus: false,
                supports_credits: false,
                default_enabled: false,
                is_primary: false,
                dashboard_url: Some(DASHBOARD_URL),
                status_page_url: None,
                tertiary_label_key: None,
            },
            client,
            base_url: base_url.to_owned(),
            action_id,
        }
    }

    fn stored_action_id(&self) -> Option<String> {
        self.action_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn store_action_id(&self, id: Option<String>) {
        *self
            .action_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = id;
    }

    async fn fetch_web(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        let cookie = session_cookie(ctx)?;
        let client = self.client.as_ref().ok_or_else(|| {
            ProviderError::Other("Could not create a secure muse.ai HTTP client.".into())
        })?;
        let site = Site {
            client,
            base_url: &self.base_url,
            timeout: Duration::from_secs(ctx.web_timeout.max(1)).min(REQUEST_TIMEOUT),
        };
        // Windows has one session per refresh, so a rejected session is
        // reported as expired right away.
        let Some((reply, action_id)) = self.subscription(&site, &cookie).await? else {
            return Err(ProviderError::Other(SESSION_EXPIRED.into()));
        };
        if reply.status != 200 {
            return Err(http_failure(reply.status));
        }
        let result = model::result(&reply.body)?;
        // Upstream saves the ID only after a usable subscription response.
        self.store_action_id(Some(action_id));
        Ok(result)
    }

    /// Upstream `subscription`: the stored action first, then one
    /// rediscovery. `None` means muse.ai treated the session as signed out.
    async fn subscription(
        &self,
        site: &Site<'_>,
        cookie: &str,
    ) -> Result<Option<(Reply, String)>, ProviderError> {
        if let Some(action_id) = self.stored_action_id() {
            let reply = site.post_action(cookie, &action_id).await?;
            if !reply.needs_rediscovery() {
                return Ok((!reply.is_signed_out()).then_some((reply, action_id)));
            }
        }
        self.store_action_id(None);
        let Some(action_id) = discover(site, cookie).await? else {
            return Ok(None);
        };
        let reply = site.post_action(cookie, &action_id).await?;
        if reply.needs_rediscovery() {
            return Err(model::discovery_failure());
        }
        Ok((!reply.is_signed_out()).then_some((reply, action_id)))
    }
}

impl Default for MuseAIProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for MuseAIProvider {
    fn id(&self) -> ProviderId {
        ProviderId::MuseAI
    }

    fn metadata(&self) -> &ProviderMetadata {
        &self.metadata
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_web(ctx).await,
            // The shell maps an Off cookie source to Cli for web-only
            // providers; upstream reports that cookies are disabled.
            SourceMode::Cli => Err(ProviderError::Other(COOKIES_OFF.into())),
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(SourceMode::OAuth)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    fn supports_web(&self) -> bool {
        true
    }

    /// An empty Manual source fails closed with the sign-in message instead
    /// of reporting that cookies are disabled.
    fn manual_empty_cookie_policy(&self) -> ManualEmptyCookiePolicy {
        ManualEmptyCookiePolicy::FailClosedWeb
    }

    fn error_state_kind(&self, error: &ProviderError) -> ProviderStateKind {
        match error {
            ProviderError::Other(message) if message == SESSION_EXPIRED => {
                ProviderStateKind::ExpiredSession
            }
            _ => error.state_kind(),
        }
    }
}

/// The pasted or shell-resolved Cookie header, else the selected browser's
/// muse.ai cookies. Upstream sends whatever the session holds.
fn session_cookie(ctx: &FetchContext) -> Result<String, ProviderError> {
    let header = match ctx.manual_cookie_header.as_deref() {
        Some(header) => crate::providers::normalize_cookie_header(header),
        None if ctx.manual_cookie_missing => None,
        None => match crate::providers::browser_cookie_header(&[COOKIE_DOMAIN]) {
            Ok(header) => crate::providers::normalize_cookie_header(&header),
            Err(error) => {
                tracing::debug!(%error, "muse.ai browser session is unavailable");
                None
            }
        },
    };
    header
        .filter(|header| !header.trim().is_empty())
        .ok_or_else(|| ProviderError::BrowserSignInRequired {
            message: MISSING_SESSION.into(),
            sign_in_url: SIGN_IN_URL.into(),
        })
}

fn http_failure(status: u16) -> ProviderError {
    ProviderError::Other(format!("muse.ai returned HTTP {status}."))
}

/// Upstream `discover`: current deploys bundle the action into one of the
/// page's own chunks (upstream #5735). Earlier ones kept it in the lazy settings
/// module. As soon as that module is known it is searched, with a short head
/// start over the remaining page chunks. After that both searches run together,
/// so a slow one cannot use up the fetch deadline before the other finds the
/// action. `None` means the session is signed out.
async fn discover(site: &Site<'_>, cookie: &str) -> Result<Option<String>, ProviderError> {
    let page = site.page(cookie).await?;
    if page.is_signed_out() {
        return Ok(None);
    }
    if page.status != 200 {
        return Err(http_failure(page.status));
    }
    let paths = model::chunk_paths(&page.body);
    let paths = &paths[..paths.len().min(MAX_PAGE_CHUNKS)];
    let mut text = String::new();
    let mut batches = paths.chunks(CHUNK_BATCH);
    while let Some(batch) = batches.next() {
        let bodies = site.chunks(batch).await;
        if let Some(id) = bodies.iter().find_map(|body| model::action_id(body)) {
            return Ok(Some(id));
        }
        text.push('\n');
        text.push_str(&bodies.join("\n"));
        if text.len() > MAX_DISCOVERY_TEXT {
            return Err(model::discovery_failure());
        }
        if let Some(settings) = model::settings_chunk_paths(&text) {
            let settings = &settings[..settings.len().min(MAX_SETTINGS_CHUNKS)];
            return search_settings_and_pages(
                find_action(site, settings.chunks(CHUNK_BATCH)),
                find_action(site, batches),
            )
            .await
            .map(Some)
            .ok_or_else(model::discovery_failure);
        }
    }
    Err(model::discovery_failure())
}

/// The first action ID found by either search. The settings search runs alone
/// for `SETTINGS_HEAD_START`, which spares the page chunks when it succeeds.
async fn search_settings_and_pages(
    settings: impl Future<Output = Option<String>>,
    pages: impl Future<Output = Option<String>>,
) -> Option<String> {
    tokio::pin!(settings, pages);
    if let Ok(found) = tokio::time::timeout(SETTINGS_HEAD_START, &mut settings).await {
        return match found {
            Some(id) => Some(id),
            None => pages.await,
        };
    }
    tokio::select! {
        found = &mut settings => match found {
            Some(id) => Some(id),
            None => pages.await,
        },
        found = &mut pages => match found {
            Some(id) => Some(id),
            None => settings.await,
        },
    }
}

/// The action ID in the first batch of chunks that holds one.
async fn find_action<'a>(
    site: &Site<'_>,
    batches: impl Iterator<Item = &'a [String]>,
) -> Option<String> {
    for batch in batches {
        let bodies = site.chunks(batch).await;
        if let Some(id) = bodies.iter().find_map(|body| model::action_id(body)) {
            return Some(id);
        }
    }
    None
}

struct Reply {
    status: u16,
    location: Option<String>,
    body: String,
}

impl Reply {
    /// Upstream `signedOut`: 401, 403, a redirect to the sign-in host, or the
    /// logged-out landing page that muse.ai serves with HTTP 200 (upstream #5276).
    fn is_signed_out(&self) -> bool {
        matches!(self.status, 401 | 403)
            || self
                .location
                .as_deref()
                .is_some_and(|location| location.starts_with(SIGN_IN_REDIRECT))
            || model::is_logged_out_page(&self.body)
    }

    /// Upstream `actionNeedsRediscovery`: a redeployed muse.ai answers a
    /// stale action ID with 400, 404 or 409.
    fn needs_rediscovery(&self) -> bool {
        !self.is_signed_out() && matches!(self.status, 400 | 404 | 409)
    }
}

struct Site<'a> {
    client: &'a Client,
    base_url: &'a str,
    timeout: Duration,
}

impl Site<'_> {
    async fn post_action(&self, cookie: &str, action_id: &str) -> Result<Reply, ProviderError> {
        let request = self
            .client
            .post(format!("{}/", self.base_url))
            .header(COOKIE, cookie)
            .header(ACCEPT, "text/x-component")
            .header(CONTENT_TYPE, "text/plain;charset=UTF-8")
            .header("Next-Action", action_id)
            .header(ORIGIN, ORIGIN_VALUE)
            // muse.ai answers 403 to server actions that do not look like
            // same-origin browser fetches.
            .header("Sec-Fetch-Site", "same-origin")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Dest", "empty")
            .header(USER_AGENT, BROWSER_USER_AGENT)
            .body(ACTION_BODY);
        self.send(request, MAX_ACTION_BYTES)
            .await?
            .ok_or_else(|| ProviderError::Parse("Unexpected muse.ai response.".into()))
    }

    async fn page(&self, cookie: &str) -> Result<Reply, ProviderError> {
        let request = self
            .client
            .get(format!("{}/", self.base_url))
            .header(COOKIE, cookie)
            .header(ACCEPT, "text/html")
            .header(USER_AGENT, BROWSER_USER_AGENT);
        self.send(request, MAX_DISCOVERY_TEXT)
            .await?
            .ok_or_else(model::discovery_failure)
    }

    /// Fetches one batch of static chunks without cookies. A failed or
    /// oversized chunk reads as empty, as upstream treats failures.
    async fn chunks(&self, paths: &[String]) -> Vec<String> {
        let requests = paths.iter().map(|path| async move {
            let request = self
                .client
                .get(format!("{}{path}", self.base_url))
                .header(ACCEPT, "*/*")
                .header(USER_AGENT, BROWSER_USER_AGENT);
            match self.send(request, MAX_DISCOVERY_TEXT).await {
                Ok(Some(reply)) if reply.status == 200 => reply.body,
                _ => String::new(),
            }
        });
        futures::future::join_all(requests).await
    }

    /// `Ok(None)` when the body exceeds `max_bytes`.
    async fn send(
        &self,
        request: RequestBuilder,
        max_bytes: usize,
    ) -> Result<Option<Reply>, ProviderError> {
        let response = request.timeout(self.timeout).send().await?;
        let status = response.status().as_u16();
        let location = response
            .headers()
            .get(LOCATION)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        match read_bounded_response(response, max_bytes).await {
            Ok(body) => Ok(Some(Reply {
                status,
                location,
                body: String::from_utf8_lossy(&body).into_owned(),
            })),
            Err(BoundedBodyError::TooLarge) => Ok(None),
            Err(BoundedBodyError::Read(error)) => Err(ProviderError::Network(error)),
        }
    }
}
