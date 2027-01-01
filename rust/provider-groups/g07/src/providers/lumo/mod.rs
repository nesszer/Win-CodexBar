//! Proton Lumo API credit balance provider.
//!
//! Ported from upstream CodexBar v0.88.2 (`Resources/Plugins/lumo.ts`,
//! `Providers/Lumo/LumoProviderDescriptor.swift`, `LumoSession.swift`). One
//! `GET https://lumo.proton.me/api/payments/v5/products/lumo-credit` per
//! refresh using either the read-only Lumo Code file login or one `AUTH`
//! cookie. Response bodies, the UID and the token are never echoed in errors
//! or logs, and the login files are never written.

#[cfg(test)]
mod tests;

mod session;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use reqwest::{
    Client,
    header::{ACCEPT, AUTHORIZATION, COOKIE},
};
use serde_json::Value;

use crate::browser::cookies::{Cookie, CookieRequestScope};
use crate::browser::session_scan::CookieHeaderFn;
use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    ProviderStateKind, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, read_bounded_response};

use session::Session;

const API_BASE: &str = "https://lumo.proton.me";
#[doc(hidden)]
pub const BALANCE_PATH: &str = "/api/payments/v5/products/lumo-credit";
const COOKIE_SCOPE: CookieRequestScope = CookieRequestScope {
    scan_domain: "lumo.proton.me",
    host: "lumo.proton.me",
};
const COOKIE_DOMAIN: &str = "lumo.proton.me";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION: &str = "API balance";
const ROW_LABEL: &str = "Balance";
const USER_AGENT: &str = concat!("CodexBar/", env!("CARGO_PKG_VERSION"));
const FILE_SOURCE_LABEL: &str = "Lumo Code";
const COOKIE_SOURCE_LABEL: &str = "cookie";

const MISSING_LOGIN: &str =
    "Use a Lumo Code file login or set LUMO_COOKIE to one AUTH-<UID>=<value> cookie.";
const FILE_EXPIRED: &str =
    "Lumo Code session expired. Run lumo keys to renew it, or lumo login to sign in again.";
const COOKIE_EXPIRED: &str = "Lumo session expired. Replace the AUTH cookie from lumo.proton.me.";
const CLIENT_VERSION: &str =
    "Proton rejected the Lumo client version. Update CodexBar and try again.";
const PERMISSION_DENIED: &str = "Check that your account can view the Lumo API balance.";
const RATE_LIMITED: &str = "Lumo is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "Lumo could not report the API credit balance. Try again later.";
const INVALID_BALANCE: &str =
    "Lumo returned an invalid credit balance. Update CodexBar and try again.";

type EnvFn = dyn Fn(&str) -> Option<String> + Send + Sync;

pub struct LumoProvider {
    client: Client,
    base_url: String,
    env: Box<EnvFn>,
    home: Option<PathBuf>,
}

impl LumoProvider {
    pub fn new() -> Self {
        Self {
            client: build_client(),
            base_url: API_BASE.to_owned(),
            env: Box::new(|key: &str| std::env::var(key).ok()),
            home: dirs::home_dir(),
        }
    }

    /// Points the provider at a test server. Reads no environment variable and no home
    /// directory, so only a saved cookie can sign in.
    #[doc(hidden)]
    pub fn with_base_url(base_url: &str) -> Self {
        Self {
            client: build_client(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            env: Box::new(|_: &str| None),
            home: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn with_fixture(
        base_url: &str,
        env: std::collections::HashMap<String, String>,
        home: Option<PathBuf>,
    ) -> Self {
        Self {
            client: build_client(),
            base_url: base_url.trim_end_matches('/').to_owned(),
            env: Box::new(move |key: &str| env.get(key).cloned()),
            home,
        }
    }

    async fn send(&self, session: &Session) -> Result<reqwest::Response, ProviderError> {
        let mut request = self
            .client
            .get(format!("{}{BALANCE_PATH}", self.base_url))
            .header(ACCEPT, "application/vnd.protonmail.v1+json")
            .header("x-pm-uid", &session.uid)
            .header("User-Agent", USER_AGENT);
        request = match &session.client_id {
            Some(client_id) => request
                .header("x-pm-appversion", format!("{client_id}@0.6.8"))
                .header(AUTHORIZATION, format!("Bearer {}", session.token)),
            None => request
                .header("x-pm-appversion", "web-lumo@2.1.2.4")
                .header(COOKIE, format!("AUTH-{}={}", session.uid, session.token)),
        };
        Ok(request.send().await?)
    }

    async fn fetch_balance(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let session = session::read(
            ctx.manual_cookie_header.as_deref(),
            &*self.env,
            self.home.clone(),
        )
        .ok_or_else(missing_login)?;
        let is_file = session.client_id.is_some();
        let mut retried = false;
        loop {
            let response = self.send(&session).await?;
            let status = response.status().as_u16();
            let retry_after = response
                .headers()
                .get("retry-after")
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned);
            let body = match read_bounded_response(response, MAX_RESPONSE_BYTES).await {
                Ok(body) => body,
                Err(BoundedBodyError::TooLarge) => {
                    if status == 200 {
                        return Err(invalid_balance());
                    }
                    Vec::new()
                }
                Err(BoundedBodyError::Read(error)) => {
                    if status == 200 {
                        return Err(ProviderError::Network(error));
                    }
                    Vec::new()
                }
            };
            let parsed: Option<Value> = serde_json::from_slice(&body).ok();
            let code = parsed
                .as_ref()
                .and_then(|value| value.get("Code"))
                .and_then(Value::as_i64);

            if status == 505 || code == Some(5003) {
                return Err(ProviderError::Other(CLIENT_VERSION.into()));
            }
            if status == 401 || (300..400).contains(&status) {
                return Err(ProviderError::Other(
                    if is_file {
                        FILE_EXPIRED
                    } else {
                        COOKIE_EXPIRED
                    }
                    .into(),
                ));
            }
            if status == 403 {
                return Err(ProviderError::Other(PERMISSION_DENIED.into()));
            }
            if status == 429 {
                let seconds = retry_after
                    .as_deref()
                    .and_then(|value| parse_retry_after(value, Utc::now()));
                if let Some(seconds) = seconds {
                    if seconds <= 10 && !retried {
                        retried = true;
                        tokio::time::sleep(Duration::from_secs(seconds)).await;
                        continue;
                    }
                    let unit = if seconds == 1 { "second" } else { "seconds" };
                    return Err(ProviderError::Other(format!(
                        "Lumo is rate limiting requests. Try again in {seconds} {unit}."
                    )));
                }
                return Err(ProviderError::Other(RATE_LIMITED.into()));
            }
            if status != 200 {
                return Err(ProviderError::Other(REQUEST_FAILED.into()));
            }
            if code != Some(1000) {
                return Err(invalid_balance());
            }
            let raw = parsed
                .as_ref()
                .and_then(|value| value.get("Balance"))
                .and_then(Value::as_str)
                .ok_or_else(invalid_balance)?;
            if !valid_balance(raw) {
                return Err(invalid_balance());
            }
            let value = credit_value(raw);
            return Ok(build_result(
                value,
                if is_file {
                    FILE_SOURCE_LABEL
                } else {
                    COOKIE_SOURCE_LABEL
                },
            ));
        }
    }
}

impl Default for LumoProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for LumoProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Lumo
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_balance(ctx).await,
            SourceMode::OAuth | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    /// The shell must never preload a browser session during a refresh; the
    /// provider only reads the file login or the explicit cookie.
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    fn cookie_request_scope(&self) -> Option<CookieRequestScope> {
        Some(COOKIE_SCOPE)
    }

    fn profile_cookie_header(&self) -> Option<CookieHeaderFn> {
        Some(auth_cookie_header)
    }

    fn error_state_kind(&self, error: &ProviderError) -> ProviderStateKind {
        match error {
            ProviderError::Other(message)
                if message == FILE_EXPIRED || message == COOKIE_EXPIRED =>
            {
                ProviderStateKind::ExpiredSession
            }
            _ => error.state_kind(),
        }
    }
}

fn build_client() -> Client {
    crate::core::credentialed_http_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(REQUEST_TIMEOUT)
        .build()
        .unwrap_or_else(|_| Client::new())
}

fn missing_login() -> ProviderError {
    ProviderError::NotInstalled(MISSING_LOGIN.into())
}

fn invalid_balance() -> ProviderError {
    ProviderError::Parse(INVALID_BALANCE.into())
}

/// Keeps only the single `AUTH-<UID>` cookie for `lumo.proton.me` from one
/// browser profile. Repeated rows of one name rank by longest path, then
/// latest expiry. Zero or multiple distinct UIDs yield `None` so no account
/// is guessed.
fn auth_cookie_header(cookies: &[Cookie]) -> Option<String> {
    let mut best: BTreeMap<&str, &Cookie> = BTreeMap::new();
    for cookie in cookies {
        if cookie.domain.trim_start_matches('.') != COOKIE_DOMAIN {
            continue;
        }
        let Some(uid) = cookie.name.strip_prefix("AUTH-") else {
            continue;
        };
        if !session::valid(uid, &cookie.value) {
            continue;
        }
        let rank = |c: &Cookie| (c.path.len(), c.expires.unwrap_or(0));
        match best.get(uid) {
            Some(current) if rank(current) >= rank(cookie) => {}
            _ => {
                best.insert(uid, cookie);
            }
        }
    }
    if best.len() != 1 {
        return None;
    }
    let (uid, cookie) = best.iter().next()?;
    Some(format!("AUTH-{uid}={}", cookie.value))
}

/// `Retry-After` as a positive number of seconds, either delta-seconds or an
/// RFC 2822 date relative to `now`.
fn parse_retry_after(value: &str, now: DateTime<Utc>) -> Option<u64> {
    let trimmed = value.trim();
    if !trimmed.is_empty() && trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
        return trimmed.parse::<u64>().ok().filter(|seconds| *seconds > 0);
    }
    let date = DateTime::parse_from_rfc2822(trimmed).ok()?;
    let delta = date.with_timezone(&Utc).signed_duration_since(now);
    let millis = delta.num_milliseconds();
    if millis <= 0 {
        return None;
    }
    let seconds = (i128::from(millis) + 999) / 1000;
    u64::try_from(seconds).ok().filter(|seconds| *seconds > 0)
}

/// `-?[0-9]+(\.[0-9]+)?`, at most 64 bytes.
fn valid_balance(raw: &str) -> bool {
    if raw.is_empty() || raw.len() > 64 {
        return false;
    }
    let bytes = raw.as_bytes();
    let mut index = 0;
    if bytes[0] == b'-' {
        index = 1;
    }
    let start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == start {
        return false;
    }
    if index == bytes.len() {
        return true;
    }
    if bytes[index] != b'.' {
        return false;
    }
    index += 1;
    let fraction_start = index;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    index > fraction_start && index == bytes.len()
}

/// Formats Proton's balance string without losing digits or adding thousands
/// separators. Zero or negative amounts show `0`.
fn credit_value(raw: &str) -> String {
    let amount = if raw.starts_with('-')
        || raw
            .bytes()
            .filter(|byte| byte.is_ascii_digit())
            .all(|byte| byte == b'0')
    {
        "0".to_owned()
    } else if raw.contains('.') {
        raw.trim_end_matches('0').trim_end_matches('.').to_owned()
    } else {
        raw.to_owned()
    };
    if amount == "1" {
        "1 credit".to_owned()
    } else {
        format!("{amount} credits")
    }
}

fn build_result(value: String, source_label: &str) -> ProviderFetchResult {
    let usage = UsageSnapshot::new(
        RateWindow::informational(value.clone())
            .hidden_on_card()
            .with_description_as_detail(),
    )
    .with_primary_label(ROW_LABEL);
    let rows = [ProviderDisplayDetail::new("balance", ROW_LABEL, value)
        .and_then(|row| row.with_section_title(SECTION))]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    ProviderFetchResult::new(usage, source_label).with_display_details(rows)
}
