//! CodeBuddy (Tencent) provider — soft-fork addition.
//!
//! Fetches account credit packages from the China billing API:
//! `POST https://www.codebuddy.cn/billing/meter/get-user-resource`
//!
//! Auth sources (priority):
//! 1. Manual Cookie header (Settings / token accounts)
//! 2. `~/.codebuddy/cb_cookie.txt` (same file as codebuddy-statusline)
//! 3. Local CodeBuddy CLI/IDE login token (see `read_login_token`)
//! 4. Browser cookies for `codebuddy.cn` / `www.codebuddy.cn`
//!
//! The login token comes from the shared auth store the CodeBuddy CLI/IDE
//! maintains. It is sent as `Authorization: Bearer` + `X-Domain` and is only
//! used when it is a plaintext string that has not expired; an encrypted
//! `$wbEncrypted` envelope or a stale token falls back to the cookie sources.
//! A token the server rejects (HTTP 401/403) is retried once with browser
//! cookies, so a revoked token never hides a valid web session.
//!
//! Auto mode falls back to the shared `~/.codebuddy/cb_credits.json` cache on
//! *transient* web failures only (network/429/5xx/WAF-HTML). Expired or invalid
//! credentials (HTTP 401/403, auth-flavoured API responses) propagate as
//! `AuthRequired` so the user is prompted to re-authenticate instead of
//! silently reading stale credit data.
//!
//! The cache stores typed numeric totals (`CreditTotals`) plus a SHA-256
//! fingerprint of the cookie that produced them (`accountHash`). After a
//! cookie was resolved, a cache belonging to a different account is rejected,
//! so that account never sees another account's stale credits. With no
//! resolved cookie (Auto) or in CLI mode there is nothing to compare, and the
//! cache is read as it is. Caches written by external statusline
//! helpers (no fingerprint) are still accepted.
//!
//! Totals prefer the current billing cycle's `CycleCapacity*` fields and fall
//! back to the lifetime `Capacity*` fields. A monthly package keeps its
//! lifetime `CapacityUsed` at 0 while the cycle is in use, so the cycle fields
//! are the only accurate counters for it.
//!
//! EdgeOne note: UA must look like Chrome without `Edg/` or the WAF returns 401.

use async_trait::async_trait;
use chrono::{DateTime, TimeZone as _, Utc};
use reqwest::{Client, StatusCode, Url};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, RateWindow, SourceMode,
    UsageSnapshot,
};
use crate::providers::{
    BoundedBodyError, normalize_cookie_pairs, read_bounded_response, strip_cookie_prefix,
};

const CN_API: &str = "https://www.codebuddy.cn/billing/meter/get-user-resource";
const CN_ORIGIN: &str = "https://www.codebuddy.cn";
const CN_REFERER: &str = "https://www.codebuddy.cn/profile/plans-usage";
const PRODUCT_CODE: &str = "p_tcaca";
/// Chrome UA without Edg/ — Edge UA is rejected by Tencent EdgeOne on this path.
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/150.0.0.0 Safari/537.36";

/// Default package codes covering main credits + personal subscription packs.
/// Override via env `CB_PACKAGE_CODES` (JSON array string) when the account differs.
const DEFAULT_PACKAGE_CODES: &[&str] = &[
    "TCACA_code_007_nzdH5h4Nl0",
    "TCACA_code_029_6wCGEWquYy",
    "TCACA_code_030_BjSt89qTvr",
    "TCACA_code_008_cfWoLwvjU4",
    "TCACA_code_002_AkiJS3ZHF5",
    "TCACA_code_023_4xbGhMrE6q",
    "TCACA_code_026_BaESVICNoi",
    "TCACA_code_027_0FCGVA6vSa",
];

/// Upper bounds for env overrides — a misconfigured/huge override should make
/// the request smaller and obvious, not larger and weird.
const MAX_PACKAGE_CODES: usize = 64;
const MAX_PACKAGE_CODE_LEN: usize = 128;
/// Billing payloads are a few KB; anything larger is a hostile/broken endpoint.
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
/// The shared cache is a small JSON object; refuse reading anything larger.
const MAX_CACHE_BYTES: u64 = 1024 * 1024;

pub struct CodeBuddyProvider {
    client: Client,
    /// Billing API endpoint; override via `CB_API_URL` (validated).
    api_url: String,
}

impl CodeBuddyProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(std::time::Duration::from_secs(20))
                .build()
                .unwrap_or_else(|_| Client::new()),
            api_url: configured_api_url(),
        }
    }

    async fn fetch_web(
        &self,
        credential: &Credential,
    ) -> Result<ProviderFetchResult, FetchFailure> {
        // One retry for transient proxy/WAF/network flakes (common on EdgeOne).
        let mut last_failure: Option<FetchFailure> = None;
        for attempt in 0..2u8 {
            match self.fetch_web_once(credential).await {
                Ok((snapshot, totals)) => {
                    // Persist typed totals so Auto can soft-fail on the next
                    // transient flake. Failures here never mask the fetch.
                    if let Some(path) = credits_cache_path() {
                        let fingerprint = credential_fingerprint(credential.secret());
                        if let Err(err) = write_credits_cache(&path, &totals, Some(&fingerprint)) {
                            tracing::debug!(%err, "CodeBuddy: failed to write local credits cache");
                        }
                    }
                    return Ok(ProviderFetchResult::new(snapshot, "web"));
                }
                Err(fail) => {
                    if !fail.is_transient() || attempt == 1 {
                        return Err(fail);
                    }
                    last_failure = Some(fail);
                    tokio::time::sleep(std::time::Duration::from_millis(350)).await;
                }
            }
        }
        Err(
            last_failure.unwrap_or(FetchFailure::Permanent(ProviderError::Other(
                "CodeBuddy fetch failed".into(),
            ))),
        )
    }

    async fn fetch_web_once(
        &self,
        credential: &Credential,
    ) -> Result<(UsageSnapshot, CreditTotals), FetchFailure> {
        let body = request_body();
        let mut request = self
            .client
            .post(&self.api_url)
            .header("Accept", "application/json, text/plain, */*")
            .header("Accept-Language", "zh-CN,zh;q=0.9,en;q=0.7")
            .header("Content-Type", "application/json")
            .header("Origin", CN_ORIGIN)
            .header("Referer", CN_REFERER)
            .header("User-Agent", USER_AGENT)
            .header("x-client-platform", "web")
            .header("sec-fetch-dest", "empty")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-site", "same-origin")
            .json(&body);
        request = match credential {
            Credential::Cookie(cookie) => request.header("Cookie", cookie),
            Credential::Bearer(token) => request
                .header("Authorization", format!("Bearer {token}"))
                .header("X-Domain", "www.codebuddy.cn"),
        };
        let response = request
            .send()
            .await
            .map_err(|e| FetchFailure::Transient(ProviderError::Network(e)))?;

        if let Some(fail) = failure_for_status(response.status()) {
            return Err(fail);
        }
        let bytes = read_bounded_response(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|error| match error {
                BoundedBodyError::TooLarge => FetchFailure::Permanent(response_too_large()),
                BoundedBodyError::Read(e) => FetchFailure::Transient(ProviderError::Network(e)),
            })?;
        // EdgeOne sometimes returns HTML 200/401 pages instead of JSON.
        if looks_like_html(&bytes) {
            return Err(FetchFailure::Transient(ProviderError::Other(
                "CodeBuddy WAF/HTML response (retry later)".into(),
            )));
        }
        let value: Value = serde_json::from_slice(&bytes).map_err(|e| {
            FetchFailure::Transient(ProviderError::Parse(format!(
                "Failed to parse CodeBuddy response: {e}"
            )))
        })?;
        // Shape/auth problems in a well-formed payload won't heal on retry.
        let totals = totals_from_api_payload(&value).map_err(FetchFailure::Permanent)?;
        Ok((snapshot_from_totals(&totals), totals))
    }

    fn fetch_local_cache(
        &self,
        fingerprint: Option<&str>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let path = credits_cache_path().ok_or_else(|| {
            ProviderError::Other("Could not resolve ~/.codebuddy/cb_credits.json".into())
        })?;
        let value = read_credits_cache(&path)?;
        // Isolation: never serve one account's stale credits to another.
        // Fingerprint-free caches (external statusline helpers) are accepted.
        if let (Some(expected), Some(cached)) = (
            fingerprint,
            value.get("accountHash").and_then(|v| v.as_str()),
        ) && cached != expected
        {
            return Err(ProviderError::Other(
                "CodeBuddy cache belongs to a different account".into(),
            ));
        }
        let totals = totals_from_cache_json(&value)?;
        Ok(ProviderFetchResult::new(
            snapshot_from_totals(&totals),
            "cli",
        ))
    }

    fn resolve_credential(&self, ctx: &FetchContext) -> Result<Credential, ProviderError> {
        if let Some(normalized) = ctx
            .manual_cookie_header
            .as_deref()
            .and_then(normalize_cookie_header)
        {
            return Ok(Credential::Cookie(normalized));
        }
        if saved_cookie_is_unusable(ctx) {
            return Err(ProviderError::NoCookies);
        }
        if let Some(from_file) = read_cookie_file() {
            return Ok(Credential::Cookie(from_file));
        }
        // A selected token account must not pick up the machine's own login.
        let account_selected = ctx.token_account_isolated || ctx.token_account_kind.is_some();
        if !account_selected && let Some(token) = read_login_token() {
            return Ok(Credential::Bearer(token));
        }
        self.browser_cookie_credential()
    }

    /// One browser session for `codebuddy.cn`, as a Cookie credential.
    fn browser_cookie_credential(&self) -> Result<Credential, ProviderError> {
        let header =
            crate::providers::browser_cookie_header(&["codebuddy.cn", "www.codebuddy.cn"])?;
        normalize_cookie_header(&header)
            .map(Credential::Cookie)
            .ok_or(ProviderError::NoCookies)
    }

    /// Fetch with `credential`; when a login token is rejected, retry once with
    /// browser cookies. A stale or revoked CLI/IDE token must not hide a valid
    /// web session, but cookies are only tried after an auth failure so the
    /// transient retry/cache semantics above are unchanged.
    async fn fetch_web_with_browser_fallback<F>(
        &self,
        credential: Credential,
        browser_cookie: F,
    ) -> (Credential, Result<ProviderFetchResult, FetchFailure>)
    where
        F: FnOnce() -> Result<Credential, ProviderError>,
    {
        let failure = match self.fetch_web(&credential).await {
            Ok(result) => return (credential, Ok(result)),
            Err(failure) => failure,
        };
        if !matches!(credential, Credential::Bearer(_)) || !is_auth_failure(&failure) {
            return (credential, Err(failure));
        }
        match browser_cookie() {
            Ok(fallback) => {
                let result = self.fetch_web(&fallback).await;
                (fallback, result)
            }
            // No browser session to fall back to: report the token rejection.
            Err(_) => (credential, Err(failure)),
        }
    }
}

/// What the provider sends to the billing API.
#[derive(Debug)]
enum Credential {
    /// A `Cookie:` header.
    Cookie(String),
    /// A Bearer token from the local CodeBuddy login state.
    Bearer(String),
}

impl Credential {
    fn secret(&self) -> &str {
        match self {
            Self::Cookie(value) | Self::Bearer(value) => value,
        }
    }
}

impl Default for CodeBuddyProvider {
    fn default() -> Self {
        Self::new()
    }
}

/// Typed credit totals extracted from the API payload or the on-disk cache.
/// The display label and the cache file are both *derived from* this value —
/// never the other way around.
#[derive(Debug, Clone, Copy, PartialEq)]
struct CreditTotals {
    total: f64,
    used: f64,
    remaining: f64,
    reset: Option<DateTime<Utc>>,
}

/// Typed classification of a web-fetch failure: transient failures may be
/// retried and may soft-fail to the local cache in Auto mode; permanent
/// failures (auth, shape, hostile input) propagate immediately.
#[derive(Debug)]
enum FetchFailure {
    Transient(ProviderError),
    Permanent(ProviderError),
}

impl FetchFailure {
    fn is_transient(&self) -> bool {
        matches!(self, FetchFailure::Transient(_))
    }

    fn into_error(self) -> ProviderError {
        match self {
            FetchFailure::Transient(err) | FetchFailure::Permanent(err) => err,
        }
    }
}

/// Auto mode may soft-fail to the cache for *transient* failures only.
/// `AuthRequired` must always surface so the user re-authenticates.
fn cache_fallback_allowed(source_mode: SourceMode, failure: &FetchFailure) -> bool {
    matches!(source_mode, SourceMode::Auto) && failure.is_transient()
}

/// Classify an HTTP status without any string matching.
fn failure_for_status(status: StatusCode) -> Option<FetchFailure> {
    if status.is_success() {
        return None;
    }
    if status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN {
        return Some(FetchFailure::Permanent(ProviderError::AuthRequired));
    }
    if status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error() {
        return Some(FetchFailure::Transient(ProviderError::Other(format!(
            "CodeBuddy temporary HTTP {status}"
        ))));
    }
    Some(FetchFailure::Permanent(ProviderError::Other(format!(
        "CodeBuddy get-user-resource returned HTTP {status}"
    ))))
}

/// A rejected credential (401/403 or an auth-flavoured payload) is the only
/// failure a different credential can heal.
fn is_auth_failure(failure: &FetchFailure) -> bool {
    matches!(
        failure,
        FetchFailure::Permanent(ProviderError::AuthRequired)
    )
}

fn response_too_large() -> ProviderError {
    ProviderError::Other(format!(
        "CodeBuddy response exceeds {MAX_RESPONSE_BYTES} bytes"
    ))
}

fn looks_like_html(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .find(|b| !b.is_ascii_whitespace())
        .is_some_and(|b| *b == b'<')
}

/// Resolve the billing endpoint: `CB_API_URL` override, validated, else the
/// default CN API. `http:` is accepted only for loopback hosts (local mocks).
fn configured_api_url() -> String {
    match std::env::var("CB_API_URL") {
        Ok(raw) => match validate_api_url(&raw) {
            Ok(url) => url,
            Err(reason) => {
                tracing::warn!(%reason, "CodeBuddy: ignoring invalid CB_API_URL override");
                CN_API.to_string()
            }
        },
        Err(_) => CN_API.to_string(),
    }
}

fn validate_api_url(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("empty URL".into());
    }
    let url = Url::parse(trimmed).map_err(|e| format!("invalid URL: {e}"))?;
    let allowed = match url.scheme() {
        "https" => true,
        // Url::host_str() is None for IPv6 literals (Host::Ipv6); ::1 is the
        // only IPv6 loopback address, so check the parsed authority directly.
        "http" => {
            url.host_str().is_some_and(is_loopback_host) || url.authority().starts_with("[::1]")
        }
        _ => false,
    };
    if allowed {
        Ok(url.to_string())
    } else {
        Err(format!(
            "endpoint must be https (http only for loopback): {trimmed}"
        ))
    }
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn request_body() -> Value {
    json!({
        "PageNumber": 1,
        "PageSize": 200,
        "ProductCode": PRODUCT_CODE,
        "Status": [0, 3],
        "OnlyValidPeriod": true,
        "PackageCodes": package_codes(),
    })
}

fn package_codes() -> Vec<String> {
    if let Ok(raw) = std::env::var("CB_PACKAGE_CODES") {
        let parsed = match serde_json::from_str::<Value>(&raw) {
            Ok(Value::Array(items)) => validated_package_codes(&items),
            _ => Vec::new(),
        };
        if parsed.is_empty() {
            tracing::warn!("CodeBuddy: CB_PACKAGE_CODES had no usable entries; using defaults");
        } else {
            return parsed;
        }
    }
    DEFAULT_PACKAGE_CODES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

/// Filter env-supplied package codes: strings only, trimmed, bounded length,
/// no control characters, capped count.
fn validated_package_codes(items: &[Value]) -> Vec<String> {
    items
        .iter()
        .filter_map(|v| v.as_str())
        .map(str::trim)
        .filter(|s| {
            !s.is_empty() && s.len() <= MAX_PACKAGE_CODE_LEN && !s.chars().any(|c| c.is_control())
        })
        .take(MAX_PACKAGE_CODES)
        .map(str::to_string)
        .collect()
}

fn env_path(key: &str) -> Option<PathBuf> {
    std::env::var(key)
        .ok()
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn codebuddy_home() -> Option<PathBuf> {
    env_path("CODEBUDDY_HOME").or_else(|| dirs::home_dir().map(|h| h.join(".codebuddy")))
}

fn cookie_file_path() -> Option<PathBuf> {
    env_path("CB_COOKIE_FILE").or_else(|| codebuddy_home().map(|h| h.join("cb_cookie.txt")))
}

fn credits_cache_path() -> Option<PathBuf> {
    env_path("CB_CREDITS_FILE").or_else(|| codebuddy_home().map(|h| h.join("cb_credits.json")))
}

/// Login state written by the CodeBuddy CLI/IDE (shared auth store).
const AUTH_FILE_NAME: &str = "Tencent-Cloud.coding-copilot.info";
/// The auth file is a few KB; anything larger is not the file we expect.
const MAX_AUTH_BYTES: u64 = 1024 * 1024;

fn auth_file_path() -> Option<PathBuf> {
    env_path("CB_AUTH_FILE").or_else(|| {
        dirs::data_local_dir().map(|root| {
            root.join("CodeBuddyExtension")
                .join("Data")
                .join("Public")
                .join("auth")
                .join(AUTH_FILE_NAME)
        })
    })
}

fn read_login_token() -> Option<String> {
    let path = auth_file_path()?;
    let metadata = std::fs::metadata(&path).ok()?;
    if metadata.len() > MAX_AUTH_BYTES {
        return None;
    }
    let raw = std::fs::read_to_string(&path).ok()?;
    let value: Value = serde_json::from_str(&raw).ok()?;
    access_token_from_auth_json(&value)
}

/// Extract a plaintext Bearer token from the shared login state.
///
/// Returns `None` for a missing token, an encrypted `$wbEncrypted` envelope
/// (newer Tencent clients store the token as an object), or an access token
/// past the file's `expiresAt`. Without a refresh implementation a stale token
/// cannot be used, so the caller falls back to cookies.
fn access_token_from_auth_json(value: &Value) -> Option<String> {
    let auth = value.get("auth")?;
    let token = auth.get("accessToken")?.as_str()?.trim();
    if token.is_empty() {
        return None;
    }
    if !auth
        .get("tokenType")
        .and_then(Value::as_str)
        .is_some_and(|token_type| token_type.eq_ignore_ascii_case("bearer"))
    {
        return None;
    }
    let expires_at = DateTime::<Utc>::from_timestamp_millis(auth.get("expiresAt")?.as_i64()?)?;
    if expires_at <= Utc::now() {
        return None;
    }
    Some(token.to_string())
}

fn read_cookie_file() -> Option<String> {
    let path = cookie_file_path()?;
    let raw = std::fs::read_to_string(path).ok()?;
    normalize_cookie_header(&raw)
}

fn saved_cookie_is_unusable(ctx: &FetchContext) -> bool {
    !ctx.automatic_cookie_source
        && ctx
            .manual_cookie_header
            .as_deref()
            .filter(|raw| !raw.trim().is_empty())
            .is_some_and(|raw| normalize_cookie_header(raw).is_none())
}

fn normalize_cookie_header(raw: &str) -> Option<String> {
    // Strip BOM, caret-escapes from Windows "Copy as cURL", and Cookie: prefix.
    let header = raw.trim().trim_start_matches('\u{feff}').replace('^', "");
    normalize_cookie_pairs(strip_cookie_prefix(header.trim()))
}

/// First 8 bytes of SHA-256(secret), hex — 16 chars, no credential material.
/// Used as an account discriminator for the local credits cache; never logged.
fn credential_fingerprint(secret: &str) -> String {
    let digest = Sha256::digest(secret.as_bytes());
    let mut out = String::with_capacity(16);
    for byte in &digest[..8] {
        use std::fmt::Write as _;
        // Formatting a fingerprint char can only fail on IO errors, which
        // String writes never raise; discarding is correct.
        let _written_hex = write!(out, "{byte:02x}");
    }
    out
}

/// Extract typed credit totals from a `get-user-resource` payload.
fn totals_from_api_payload(value: &Value) -> Result<CreditTotals, ProviderError> {
    let code = value.get("code").and_then(|c| c.as_i64()).unwrap_or(-1);
    if code != 0 {
        let msg = value
            .get("msg")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown error");
        if msg.to_ascii_lowercase().contains("auth")
            || msg.contains("登录")
            || msg.contains("未登录")
        {
            return Err(ProviderError::AuthRequired);
        }
        return Err(ProviderError::Other(format!(
            "CodeBuddy API code={code}: {msg}"
        )));
    }

    let accounts = value
        .pointer("/data/Response/Data/Accounts")
        .and_then(|a| a.as_array())
        .ok_or_else(|| {
            ProviderError::Parse(
                "CodeBuddy response missing data.Response.Data.Accounts (check PackageCodes)"
                    .into(),
            )
        })?;

    if accounts.is_empty() {
        return Err(ProviderError::Parse(
            "CodeBuddy returned zero packages — set CB_PACKAGE_CODES from browser cURL body".into(),
        ));
    }

    let mut total = 0.0_f64;
    let mut used = 0.0_f64;
    let mut remaining = 0.0_f64;
    let mut reset: Option<DateTime<Utc>> = None;

    for account in accounts {
        let package_size = capacity_credits(account, CapacityKind::Size).unwrap_or(0.0);
        let package_used = capacity_credits(account, CapacityKind::Used).unwrap_or(0.0);
        total += package_size;
        used += package_used;
        remaining += capacity_credits(account, CapacityKind::Remain)
            .unwrap_or_else(|| (package_size - package_used).max(0.0));
        if let Some(reset_at) = expire_time(account) {
            reset = Some(reset.map_or(reset_at, |prev| prev.min(reset_at)));
        }
    }

    CreditTotals::normalized(total, used, remaining, reset)
}

impl CreditTotals {
    /// Reconcile partial sums: prefer summed remaining, recompute used when it
    /// is missing, and clamp every field to non-negative.
    fn normalized(
        mut total: f64,
        mut used: f64,
        mut remaining: f64,
        reset: Option<DateTime<Utc>>,
    ) -> Result<CreditTotals, ProviderError> {
        if !(total.is_finite() && used.is_finite() && remaining.is_finite()) {
            return Err(ProviderError::Parse(
                "CodeBuddy payload contains non-finite credit values".into(),
            ));
        }
        if remaining > 0.0 && total > 0.0 && used <= 0.0 {
            used = (total - remaining).max(0.0);
        }
        if used < 0.0 {
            used = 0.0;
        }
        if total < 0.0 {
            total = 0.0;
        }
        if remaining < 0.0 {
            remaining = (total - used).max(0.0);
        }
        Ok(CreditTotals {
            total,
            used,
            remaining,
            reset,
        })
    }
}

/// Build the tray snapshot from typed totals — the label is derived, never
/// the other way around.
fn snapshot_from_totals(totals: &CreditTotals) -> UsageSnapshot {
    let used_percent = if totals.total > 0.0 {
        (totals.used / totals.total * 100.0).clamp(0.0, 100.0)
    } else if totals.used > 0.0 {
        100.0
    } else {
        0.0
    };
    // Keep this short — tray card puts it on the right of the metric row
    // (`.menu-metric__reset { white-space: nowrap }`), so long copy overflows.
    let description = Some(format_credits_short(totals.remaining, totals.total));
    UsageSnapshot::new(RateWindow::with_details(
        used_percent,
        None,
        totals.reset,
        description,
    ))
    .with_login_method("CodeBuddy CN")
}

/// Serialize the shared cache from typed totals. Values are preserved exactly
/// (no display formatting); `resetsAt` and `accountHash` are optional.
fn cache_json_from_totals(totals: &CreditTotals, fingerprint: Option<&str>) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("total".into(), json!(totals.total));
    obj.insert("used".into(), json!(totals.used));
    obj.insert("remaining".into(), json!(totals.remaining));
    obj.insert("source".into(), json!("api"));
    obj.insert("updatedAt".into(), json!(Utc::now().to_rfc3339()));
    if let Some(reset) = totals.reset {
        obj.insert("resetsAt".into(), json!(reset.to_rfc3339()));
    }
    if let Some(fingerprint) = fingerprint {
        obj.insert("accountHash".into(), json!(fingerprint));
    }
    Value::Object(obj)
}

/// Parse and validate the shared cache into typed totals.
fn totals_from_cache_json(value: &Value) -> Result<CreditTotals, ProviderError> {
    let total = number_field(value, &["total"])
        .ok_or_else(|| ProviderError::Parse("cb_credits.json missing total".into()))?;
    if !total.is_finite() || total < 0.0 {
        return Err(ProviderError::Parse(format!(
            "cb_credits.json invalid total: {total}"
        )));
    }
    let used = number_field(value, &["used"]).unwrap_or(0.0).max(0.0);
    let remaining = number_field(value, &["remaining"])
        .map(|r| r.max(0.0))
        .unwrap_or_else(|| (total - used).max(0.0));
    // Prefer real package expiry from cache if present; do not treat updatedAt
    // as a quota reset (that previously looked like a bogus reset countdown).
    let reset = value
        .get("resetsAt")
        .and_then(|v| v.as_str())
        .and_then(parse_datetime);
    Ok(CreditTotals {
        total,
        used,
        remaining,
        reset,
    })
}

fn write_credits_cache(
    path: &Path,
    totals: &CreditTotals,
    fingerprint: Option<&str>,
) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let json = cache_json_from_totals(totals, fingerprint);
    std::fs::write(
        path,
        serde_json::to_string_pretty(&json).map_err(|e| e.to_string())?,
    )
    .map_err(|e| e.to_string())
}

fn read_credits_cache(path: &Path) -> Result<Value, ProviderError> {
    let metadata = std::fs::metadata(path).map_err(|_| {
        ProviderError::Other(format!(
            "No CodeBuddy cookie and no local cache at {}",
            path.display()
        ))
    })?;
    if metadata.len() > MAX_CACHE_BYTES {
        return Err(ProviderError::Other(format!(
            "CodeBuddy cache at {} is too large ({} bytes)",
            path.display(),
            metadata.len()
        )));
    }
    let raw = std::fs::read_to_string(path)
        .map_err(|e| ProviderError::Other(format!("Failed to read CodeBuddy cache: {e}")))?;
    serde_json::from_str(&raw).map_err(|e| ProviderError::Parse(format!("Invalid cache: {e}")))
}

/// Compact credit label for the tray metric row: `1,234 / 5,678 left`.
fn format_credits_short(remaining: f64, total: f64) -> String {
    format!(
        "{} / {} left",
        format_credit_number(remaining),
        format_credit_number(total)
    )
}

fn format_credit_number(value: f64) -> String {
    if !value.is_finite() {
        return "0".into();
    }
    let rounded = (value * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 0.001 {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "value just rounded and verified integral within 0.001, so the i64 cast loses nothing"
        )]
        format_int_with_commas(rounded.round() as i64)
    } else {
        let s = format!("{rounded:.2}");
        let trimmed = s.trim_end_matches('0').trim_end_matches('.');
        // Insert commas into the integer part only.
        if let Some((whole, frac)) = trimmed.split_once('.') {
            format!(
                "{}.{}",
                format_int_with_commas(whole.parse().unwrap_or(0)),
                frac
            )
        } else {
            format_int_with_commas(trimmed.parse().unwrap_or(0))
        }
    }
}

fn format_int_with_commas(value: i64) -> String {
    let negative = value < 0;
    let digits = value.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    let mut s: String = out.chars().rev().collect();
    if negative {
        s.insert(0, '-');
    }
    s
}

/// Which credit counter to read from a package.
#[derive(Debug, Clone, Copy)]
enum CapacityKind {
    Size,
    Used,
    Remain,
}

/// Read one of a package's credit counters, preferring the current billing
/// cycle's `CycleCapacity*` fields over the lifetime `Capacity*` fields.
///
/// A monthly package (`CapacityType = 4`) keeps its lifetime `CapacityUsed` at
/// 0 while the cycle is in use, so summing the lifetime fields reports 0% used.
/// Every package also carries `CycleCapacity*` (equal to the lifetime value for
/// one-off packs), so the cycle value is the correct counter for both.
fn capacity_credits(account: &Value, kind: CapacityKind) -> Option<f64> {
    match kind {
        CapacityKind::Size => number_field(
            account,
            &[
                "CycleCapacitySizePrecise",
                "CycleCapacitySize",
                "CapacitySizePrecise",
                "CapacitySize",
            ],
        ),
        CapacityKind::Used => number_field(
            account,
            &[
                "CycleCapacityUsedPrecise",
                "CycleCapacityUsed",
                "CapacityUsedPrecise",
                "CapacityUsed",
            ],
        ),
        CapacityKind::Remain => number_field(
            account,
            &[
                "CycleCapacityRemainPrecise",
                "CycleCapacityRemain",
                "CapacityRemainPrecise",
                "CapacityRemain",
            ],
        ),
    }
}

fn expire_time(account: &Value) -> Option<DateTime<Utc>> {
    // `DeductionEndTime` is the package's deduction window end (epoch millis).
    // `ExpiredTime` is often an empty string on auto-renewing packs, so fall
    // back to `CycleEndTime`, which the API writes as China Standard Time with
    // no zone suffix.
    [
        "DeductionEndTime",
        "deductionEndTime",
        "ExpiredTime",
        "expiredTime",
        "ExpireTime",
        "expireTime",
        "ExpireTimeStamp",
        "EndTime",
        "endTime",
        "ValidEndTime",
    ]
    .iter()
    .find_map(|key| account.get(key).and_then(datetime_from_value))
    .or_else(|| {
        ["CycleEndTime", "cycleEndTime"]
            .iter()
            .find_map(|key| account.get(key).and_then(china_datetime_from_value))
    })
}

/// Parse a China Standard Time timestamp (`YYYY-MM-DD HH:MM:SS`, no zone).
fn china_datetime_from_value(value: &Value) -> Option<DateTime<Utc>> {
    let raw = value.as_str()?;
    let naive = chrono::NaiveDateTime::parse_from_str(raw.trim(), "%Y-%m-%d %H:%M:%S").ok()?;
    let offset = chrono::FixedOffset::east_opt(8 * 3600)?;
    offset
        .from_local_datetime(&naive)
        .single()
        .map(|dt| dt.with_timezone(&Utc))
}

/// Accept a datetime as either an epoch number/float-string or a date string.
fn datetime_from_value(value: &Value) -> Option<DateTime<Utc>> {
    if let Some(s) = value.as_str() {
        return parse_datetime(s);
    }
    value.as_f64().and_then(epoch_seconds_or_millis)
}

fn parse_datetime(raw: &str) -> Option<DateTime<Utc>> {
    if let Ok(number) = raw.parse::<f64>() {
        return epoch_seconds_or_millis(number);
    }
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
        .or_else(|| {
            // "2026-08-07 12:00:00" style
            chrono::NaiveDateTime::parse_from_str(raw, "%Y-%m-%d %H:%M:%S")
                .ok()
                .map(|ndt| ndt.and_utc())
        })
}

fn epoch_seconds_or_millis(number: f64) -> Option<DateTime<Utc>> {
    let seconds = if number > 10_000_000_000.0 {
        number / 1000.0
    } else {
        number
    };
    #[allow(
        clippy::cast_possible_truncation,
        reason = "epoch seconds far exceed i64 range yield None from from_timestamp anyway; truncation only for absurd inputs that fail validation next"
    )]
    DateTime::<Utc>::from_timestamp(seconds as i64, 0)
}

/// Multi-key numeric lookup; missing keys must not short-circuit later keys.
fn number_field(value: &Value, keys: &[&str]) -> Option<f64> {
    keys.iter().find_map(|key| match value.get(*key)? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    })
}

#[async_trait]
impl Provider for CodeBuddyProvider {
    fn id(&self) -> ProviderId {
        ProviderId::CodeBuddy
    }

    /// Browser cookies come last, after the cookie file and the local login
    /// token. If the shell imported them up front as a manual cookie, they
    /// would hide the token.
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => match self.resolve_credential(ctx) {
                Ok(credential) => {
                    let (used, outcome) = self
                        .fetch_web_with_browser_fallback(credential, || {
                            self.browser_cookie_credential()
                        })
                        .await;
                    // Key the cache by the credential that produced the
                    // outcome, so a cookie fallback never adopts the token's
                    // fingerprint.
                    let fingerprint = credential_fingerprint(used.secret());
                    match outcome {
                        Ok(result) => Ok(result),
                        Err(fail) => {
                            // Transient flakes in Auto may soft-fail to the
                            // local cache; auth/permanent failures propagate.
                            if !cache_fallback_allowed(ctx.source_mode, &fail) {
                                return Err(fail.into_error());
                            }
                            match self.fetch_local_cache(Some(&fingerprint)) {
                                Ok(result) => Ok(result),
                                Err(_) => Err(fail.into_error()),
                            }
                        }
                    }
                }
                Err(err)
                    if matches!(ctx.source_mode, SourceMode::Auto)
                        && !saved_cookie_is_unusable(ctx) =>
                {
                    // No credentials at all: Auto may soft-fail to the shared
                    // cache (written by us or by statusline helpers).
                    self.fetch_local_cache(None).or(Err(err))
                }
                Err(err) => Err(err),
            },
            SourceMode::Cli => self.fetch_local_cache(None),
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(ctx.source_mode)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web, SourceMode::Cli]
    }

    /// Stays `false` although `SourceMode::Cli` is listed (existing behavior).
    fn supports_cli(&self) -> bool {
        false
    }
}

#[cfg(test)]
mod tests;
