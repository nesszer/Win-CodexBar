//! Google Developer Program: the monthly Gen AI credit that Google AI Pro and
//! Ultra include, read with the signed-in Google session at
//! me.developers.google.com/benefits.
//!
//! Ported from upstream CodexBar (`Resources/Plugins/googledeveloper.ts`,
//! `Providers/GoogleDeveloper/GoogleDeveloperProviderDescriptor.swift`, #5035).
//! The benefits page and its batchexecute RPC are undocumented, so any drift is
//! a parse failure, never a guessed value. Cookies, tokens and account emails
//! are never logged or echoed in errors.

/// Display rows hold at most 512 characters, so the billing ids are joined
/// only while they fit; a longer list keeps the leading ids instead of
/// dropping the whole row.
fn bounded_billing_ids(ids: &[String]) -> String {
    const MAX_CHARS: usize = 512;
    let mut joined = String::new();
    for id in ids {
        let separator = if joined.is_empty() { "" } else { ", " };
        if joined.chars().count() + separator.len() + id.chars().count() > MAX_CHARS {
            break;
        }
        joined.push_str(separator);
        joined.push_str(id);
    }
    joined
}

#[cfg(test)]
mod tests;

use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Local, Utc};
use reqwest::{
    Client, StatusCode, Url,
    header::{ACCEPT, CONTENT_TYPE, COOKIE, ORIGIN, REFERER},
};
use serde_json::{Value, json};

use crate::browser::cookies::CookieRequestScope;
use crate::browser::session_scan::{BrowserCookieStore, SystemCookieStore};
use crate::core::{
    CostSnapshot, FetchContext, ManualEmptyCookiePolicy, Provider, ProviderDisplayDetail,
    ProviderError, ProviderFetchResult, ProviderId, ProviderMetadata, ProviderStateKind,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::locale::LocaleKey;
use crate::providers::{
    BoundedBodyError, BrowserCookieSessions, browser_cookie_request_sessions_from, format,
    normalize_cookie_header, read_bounded_response,
};

const BASE_URL: &str = "https://me.developers.google.com";
#[doc(hidden)]
pub const BENEFITS_PATH: &str = "/benefits";
const DASHBOARD_URL: &str = "https://me.developers.google.com/benefits";
const BENEFITS_HINT: &str = "me.developers.google.com/benefits";
const SIGN_IN_URL: &str = "https://me.developers.google.com/";
/// Google session cookies live on `.google.com`; only the ones a browser
/// sends to me.developers.google.com are used.
pub(crate) const COOKIE_SCOPE: CookieRequestScope = CookieRequestScope {
    scan_domain: "google.com",
    host: "me.developers.google.com",
};
const TOKEN_KEY: &str = "SNlM0e";
const EMAIL_KEY: &str = "oPEP7c";
#[doc(hidden)]
pub const RPC_ID: &str = "Ro0AYc";
/// Benefit type of the monthly Gen AI and Cloud credit of Google AI Pro/Ultra.
const CREDIT_BENEFIT_TYPE: i64 = 19;
/// Accounts a profile can expose through the `authuser` index.
const MAX_ACCOUNTS: u32 = 8;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(60);
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
const NANOS_PER_UNIT: i128 = 1_000_000_000;
const NANOS_PER_UNIT_F64: f64 = 1_000_000_000.0;
const BILLING_SECTION: &str = "Billing";
const CLOUD_CREDITS_SECTION: &str = "Cloud credits";

const COOKIES_OFF: &str = "Google Developer Program cookies are disabled.";
const MISSING_SESSION: &str = "No Google Developer Program session cookies found. Sign in at me.developers.google.com/benefits or paste a Cookie header.";
const SESSION_EXPIRED: &str = "Google session expired or invalid. Sign in at me.developers.google.com/benefits or paste a Cookie header.";
const NO_CREDIT: &str = "No Cloud credit found. Check your Google Developer Program benefits.";
const PARSE_FAILED: &str =
    "Google Developer Program returned an unrecognized response. Update CodexBar and try again.";
const RATE_LIMITED: &str = "Google Developer Program is rate limiting requests. Try again later.";
const UNAVAILABLE: &str = "Google Developer Program request failed. Try refreshing later.";

pub struct GoogleDeveloperProvider {
    metadata: ProviderMetadata,
    client: Option<Client>,
    base_url: String,
    /// The clock that decides which grants have expired. Production reads the
    /// wall clock; tests pin it so fixture expiries do not drift.
    #[doc(hidden)]
    pub clock: fn() -> DateTime<Utc>,
}

/// What one browser session produced.
enum SessionOutcome {
    Usage(Box<ProviderFetchResult>),
    /// Signed out or rejected; the next browser session may be tried.
    Rejected,
}

/// The batchexecute reply for one account.
enum Rpc {
    /// The Google session was rejected while reading benefits.
    Denied,
    /// The RPC returned an error entry for this account; the account is skipped.
    Failed,
    Payload(String),
}

/// A Google Money value in nano-units of its currency.
struct Money {
    currency: String,
    nanos: i128,
}

struct AppliedCredit {
    granted: Money,
    remaining: Money,
    /// Billing accounts of the applied grants, without the resource prefix,
    /// each listed once.
    billing_ids: Vec<String>,
    /// The soonest expiry among unexpired grants that still hold a balance.
    expires: Option<DateTime<Utc>>,
    /// The latest issue date among unexpired grants.
    granted_at: Option<DateTime<Utc>>,
}

enum Credit {
    /// The unexpired applied grants, summed.
    Applied(Box<AppliedCredit>),
    /// Applied grants exist but all have expired. Nothing is spendable, and
    /// the grants still hide the "Not applied" status.
    Lapsed,
    /// The credit exists but no billing account carries it yet.
    Unapplied,
    /// The account has no Cloud credit benefit.
    Absent,
}

impl GoogleDeveloperProvider {
    pub fn new() -> Self {
        Self::with_base_url(BASE_URL)
    }

    #[doc(hidden)]
    pub fn with_base_url(base_url: &str) -> Self {
        let client = crate::core::credentialed_http_client_builder()
            .cookie_store(false)
            .redirect(reqwest::redirect::Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .ok();
        Self {
            metadata: ProviderMetadata {
                id: ProviderId::GoogleDeveloper,
                display_name: "Google Developer Program",
                session_label: "Cloud credits",
                weekly_label: "Balance",
                supports_opus: false,
                supports_credits: false,
                default_enabled: false,
                is_primary: false,
                dashboard_url: Some(DASHBOARD_URL),
                status_page_url: None,
                tertiary_label_key: None,
            },
            client,
            base_url: base_url.trim_end_matches('/').to_owned(),
            clock: Utc::now,
        }
    }

    fn client(&self) -> Result<&Client, ProviderError> {
        self.client.as_ref().ok_or_else(|| {
            ProviderError::Other(
                "Could not create a secure Google Developer Program HTTP client.".into(),
            )
        })
    }

    /// A pasted header is the only session tried. Otherwise each browser's
    /// session is tried in turn, moving on only after a rejected session.
    #[doc(hidden)]
    pub async fn fetch_web<S: BrowserCookieStore>(
        &self,
        ctx: &FetchContext,
        store: S,
    ) -> Result<ProviderFetchResult, ProviderError> {
        if let Some(raw) = ctx.manual_cookie_header.as_deref() {
            let cookie = normalize_cookie_header(raw).ok_or_else(missing_session)?;
            return match self.fetch_session(&cookie).await? {
                SessionOutcome::Usage(result) => Ok(*result),
                SessionOutcome::Rejected => Err(session_expired()),
            };
        }
        if ctx.manual_cookie_missing {
            return Err(missing_session());
        }
        let sessions = browser_cookie_request_sessions_from(store, ctx, COOKIE_SCOPE);
        self.fetch_sessions(sessions).await
    }

    async fn fetch_sessions<S: BrowserCookieStore>(
        &self,
        mut sessions: BrowserCookieSessions<S>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let mut rejected = false;
        for header in sessions.by_ref() {
            let Some(cookie) = normalize_cookie_header(&header) else {
                continue;
            };
            match self.fetch_session(&cookie).await? {
                SessionOutcome::Usage(result) => return Ok(*result),
                SessionOutcome::Rejected => rejected = true,
            }
        }
        if rejected {
            return Err(session_expired());
        }
        Err(match sessions.exhaustion_error() {
            ProviderError::NoCookies => missing_session(),
            error => error,
        })
    }

    /// Walks the account indexes of one browser profile. The first account
    /// with unexpired applied Cloud credit wins. An unapplied credit is used
    /// only if no account has an applied one, expired or not. A signed-out
    /// profile is rejected.
    async fn fetch_session(&self, cookie: &str) -> Result<SessionOutcome, ProviderError> {
        let client = self.client()?;
        let mut seen: Vec<String> = Vec::new();
        let mut unapplied_email: Option<String> = None;
        let mut applied_lapsed = false;
        let mut signed_in = false;
        for authuser in 0..MAX_ACCOUNTS {
            let Some((token, email)) = self.account_page(client, cookie, authuser).await? else {
                break;
            };
            if seen.contains(&email) {
                break;
            }
            let rpc = self.benefits_rpc(client, cookie, authuser, &token).await?;
            if matches!(rpc, Rpc::Denied) {
                // A rejected account ends this profile's walk. Accounts already
                // signed in keep their result, as upstream's `break` does.
                break;
            }
            seen.push(email.clone());
            signed_in = true;
            let Rpc::Payload(payload) = rpc else {
                continue;
            };
            match parse_credit(&payload, (self.clock)())? {
                Credit::Applied(credit) => {
                    return Ok(SessionOutcome::Usage(Box::new(applied_result(
                        &credit, &email,
                    ))));
                }
                Credit::Lapsed => applied_lapsed = true,
                Credit::Unapplied => {
                    if unapplied_email.is_none() {
                        unapplied_email = Some(email);
                    }
                }
                Credit::Absent => {}
            }
        }
        if let Some(email) = unapplied_email.filter(|_| !applied_lapsed) {
            return Ok(SessionOutcome::Usage(Box::new(unapplied_result(&email))));
        }
        if signed_in {
            return Err(ProviderError::Other(NO_CREDIT.into()));
        }
        Ok(SessionOutcome::Rejected)
    }

    /// The page's XSRF token and signed-in email, or `None` when the account
    /// index is signed out or the session was rejected.
    async fn account_page(
        &self,
        client: &Client,
        cookie: &str,
        authuser: u32,
    ) -> Result<Option<(String, String)>, ProviderError> {
        let response = client
            .get(format!(
                "{}{BENEFITS_PATH}?authuser={authuser}",
                self.base_url
            ))
            .header(ACCEPT, "text/html")
            .header(COOKIE, cookie)
            .send()
            .await?;
        if !accepted(response.status())? {
            return Ok(None);
        }
        let html = read_text(response).await?;
        let token = page_value(&html, TOKEN_KEY)?;
        let email = page_value(&html, EMAIL_KEY)?;
        Ok(token.zip(email))
    }

    async fn benefits_rpc(
        &self,
        client: &Client,
        cookie: &str,
        authuser: u32,
        token: &str,
    ) -> Result<Rpc, ProviderError> {
        let url = format!(
            "{}/_/GoogleDeveloperProfile/data/batchexecute?rpcids={RPC_ID}&source-path=%2Fbenefits&hl=en&authuser={authuser}&rt=c",
            self.base_url
        );
        let request = json!([[[RPC_ID, "[]", null, "generic"]]]).to_string();
        let form = Url::parse_with_params(
            "https://form.invalid/",
            [("f.req", request.as_str()), ("at", token)],
        )
        .map_err(|_| parse_failed())?;
        let response = client
            .post(url)
            .header(ORIGIN, BASE_URL)
            .header(REFERER, DASHBOARD_URL)
            .header(COOKIE, cookie)
            .header(
                CONTENT_TYPE,
                "application/x-www-form-urlencoded;charset=UTF-8",
            )
            .body(form.query().unwrap_or_default().to_owned())
            .send()
            .await?;
        if !accepted(response.status())? {
            return Ok(Rpc::Denied);
        }
        let text = read_text(response).await?;
        Ok(match rpc_payload(&text)? {
            Some(payload) => Rpc::Payload(payload),
            None => Rpc::Failed,
        })
    }
}

impl Default for GoogleDeveloperProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for GoogleDeveloperProvider {
    fn id(&self) -> ProviderId {
        ProviderId::GoogleDeveloper
    }

    fn metadata(&self) -> &ProviderMetadata {
        &self.metadata
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_web(ctx, SystemCookieStore).await,
            // The shell maps an Off cookie source to Cli for web-only
            // providers; upstream reports that cookies are disabled.
            SourceMode::Cli => Err(ProviderError::Other(COOKIES_OFF.into())),
            SourceMode::OAuth => Err(ProviderError::UnsupportedSource(SourceMode::OAuth)),
        }
    }

    fn menu_bar_primary_label(&self) -> Option<&'static str> {
        Some("Cloud credits")
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    fn supports_web(&self) -> bool {
        true
    }

    /// Manual mode sends only the pasted header, so an empty manual source
    /// must not fall back to a browser session.
    fn manual_empty_cookie_policy(&self) -> ManualEmptyCookiePolicy {
        ManualEmptyCookiePolicy::FailClosedWeb
    }

    /// The provider walks browsers itself so a rejected session can move on
    /// to the next browser.
    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    fn cookie_request_scope(&self) -> Option<CookieRequestScope> {
        Some(COOKIE_SCOPE)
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

fn missing_session() -> ProviderError {
    ProviderError::BrowserSignInRequired {
        message: MISSING_SESSION.into(),
        sign_in_url: SIGN_IN_URL.into(),
    }
}

fn session_expired() -> ProviderError {
    ProviderError::Other(SESSION_EXPIRED.into())
}

fn parse_failed() -> ProviderError {
    ProviderError::Parse(PARSE_FAILED.into())
}

/// `Ok(true)` for 200, `Ok(false)` when the session was rejected (3xx,
/// 401, 403), and an error for every other status.
fn accepted(status: StatusCode) -> Result<bool, ProviderError> {
    match status {
        StatusCode::OK => Ok(true),
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Ok(false),
        StatusCode::TOO_MANY_REQUESTS => Err(ProviderError::Other(RATE_LIMITED.into())),
        status if status.is_redirection() => Ok(false),
        _ => Err(ProviderError::Other(UNAVAILABLE.into())),
    }
}

async fn read_text(response: reqwest::Response) -> Result<String, ProviderError> {
    let body = read_bounded_response(response, MAX_RESPONSE_BYTES)
        .await
        .map_err(|error| match error {
            BoundedBodyError::Read(error) => ProviderError::Network(error),
            BoundedBodyError::TooLarge => parse_failed(),
        })?;
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// A JSON string stored as "key":"..." in the benefits page, decoded. A missing
/// marker is Ok(None). A matched literal that does not decode is a parse
/// failure, as upstream's json() treats it.
fn page_value(html: &str, key: &str) -> Result<Option<String>, ProviderError> {
    let marker = format!("\"{key}\":\"");
    let Some(found) = html.find(&marker) else {
        return Ok(None);
    };
    let start = found + marker.len() - 1;
    let bytes = html.as_bytes();
    let mut end = start + 1;
    let mut escaped = false;
    while end < bytes.len() {
        match bytes[end] {
            _ if escaped => escaped = false,
            b'\\' => escaped = true,
            b'"' => break,
            _ => {}
        }
        end += 1;
    }
    // An unclosed literal matches nothing upstream's pattern, so it is absent.
    if end >= bytes.len() {
        return Ok(None);
    }
    let literal = html.get(start..=end).ok_or_else(parse_failed)?;
    let value = serde_json::from_str::<String>(literal).map_err(|_| parse_failed())?;
    let value = value.trim();
    Ok((!value.is_empty()).then(|| value.to_owned()))
}

/// The RPC entry's payload string. `Ok(None)` when the entry carries an error
/// (no string payload). Any chunk that is not JSON, or no entry at all, fails.
fn rpc_payload(body: &str) -> Result<Option<String>, ProviderError> {
    for line in body.lines() {
        let line = line.trim();
        if !line.starts_with('[') {
            continue;
        }
        let chunk: Value = serde_json::from_str(line).map_err(|_| parse_failed())?;
        let entries = chunk.as_array().ok_or_else(parse_failed)?;
        for entry in entries {
            let is_rpc = entry.get(0).and_then(Value::as_str) == Some("wrb.fr")
                && entry.get(1).and_then(Value::as_str) == Some(RPC_ID);
            if is_rpc {
                return Ok(entry.get(2).and_then(Value::as_str).map(str::to_owned));
            }
        }
    }
    Err(parse_failed())
}

fn parse_credit(payload: &str, now: DateTime<Utc>) -> Result<Credit, ProviderError> {
    let value: Value = serde_json::from_str(payload).map_err(|_| parse_failed())?;
    let top = value.as_array().ok_or_else(parse_failed)?;
    // A missing or null benefit list is an empty one, as upstream reads it.
    let benefits = match top.first() {
        None | Some(Value::Null) => return Ok(Credit::Absent),
        Some(list) => list.as_array().ok_or_else(parse_failed)?,
    };
    // Upstream maps every benefit entry through array(), so a non-array entry
    // is drift, not a row to skip.
    if benefits.iter().any(|benefit| !benefit.is_array()) {
        return Err(parse_failed());
    }
    let grants: Vec<&Value> = benefits
        .iter()
        .filter(|benefit| benefit.get(0).and_then(Value::as_i64) == Some(CREDIT_BENEFIT_TYPE))
        .collect();
    if grants.is_empty() {
        return Ok(Credit::Absent);
    }
    // Google lists one monthly grant per month, oldest first, and a used-up
    // grant reads as zero. Every applied, unexpired grant is summed so that a
    // renewal keeps the spendable balance and its next expiry.
    let mut currency: Option<String> = None;
    let mut granted_total: i128 = 0;
    let mut left_total: i128 = 0;
    let mut expires: Option<DateTime<Utc>> = None;
    let mut granted_at: Option<DateTime<Utc>> = None;
    let mut billing_ids: Vec<String> = Vec::new();
    let mut applied = false;
    for benefit in grants {
        // A non-array offer is drift; upstream reads it through array() too.
        let offer = match benefit.get(9) {
            None | Some(Value::Null) => None,
            Some(offer) if offer.is_array() => Some(offer),
            Some(_) => return Err(parse_failed()),
        };
        let Some(billing) = offer
            .and_then(|offer| offer.get(6))
            .filter(|billing| !billing.is_null())
        else {
            continue;
        };
        let parts = billing.as_array().ok_or_else(parse_failed)?;
        // Unclaimed grants either omit billing details or have no remaining
        // amount yet; upstream skips both without counting them as applied.
        if parts.get(1).is_none_or(Value::is_null) {
            continue;
        }
        applied = true;
        let expiry = timestamp(offer.and_then(|offer| offer.get(1)));
        // An expired grant is no longer spendable, so its amounts are not read.
        if expiry.is_some_and(|expiry| expiry <= now) {
            continue;
        }
        let granted = parse_money(parts.first().ok_or_else(parse_failed)?)?;
        let remaining = parse_money(parts.get(1).ok_or_else(parse_failed)?)?;
        if granted.nanos <= 0 || remaining.currency != granted.currency {
            return Err(parse_failed());
        }
        if currency
            .as_deref()
            .is_some_and(|seen| seen != granted.currency)
        {
            return Err(parse_failed());
        }
        let balance = remaining.nanos.max(0);
        currency = Some(granted.currency.clone());
        granted_total += granted.nanos;
        left_total += balance;
        // The soonest expiry among grants that still hold a balance.
        if balance > 0
            && let Some(expiry) = expiry
        {
            expires = Some(expires.map_or(expiry, |soonest| soonest.min(expiry)));
        }
        if let Some(issued) = timestamp(offer.and_then(|offer| offer.get(16))) {
            granted_at = Some(granted_at.map_or(issued, |latest| latest.max(issued)));
        }
        // Billing identifiers are display-only; each account is listed once.
        if let Some(id) = parts.get(2).and_then(Value::as_str) {
            let id = id.strip_prefix("billingAccounts/").unwrap_or(id);
            if !billing_ids.iter().any(|seen| seen == id) {
                billing_ids.push(id.to_owned());
            }
        }
    }
    let Some(currency) = currency else {
        // Every applied grant has expired, or none is applied at all.
        return Ok(if applied {
            Credit::Lapsed
        } else {
            Credit::Unapplied
        });
    };
    Ok(Credit::Applied(Box::new(AppliedCredit {
        granted: Money {
            currency: currency.clone(),
            nanos: granted_total,
        },
        remaining: Money {
            currency,
            nanos: left_total,
        },
        billing_ids,
        expires,
        granted_at,
    })))
}

/// `[currency, units, nanos]`: the currency is three uppercase letters and
/// missing units or nanos count as zero.
fn parse_money(value: &Value) -> Result<Money, ProviderError> {
    let parts = value.as_array().ok_or_else(parse_failed)?;
    let currency = parts
        .first()
        .and_then(Value::as_str)
        .filter(|code| code.len() == 3 && code.bytes().all(|byte| byte.is_ascii_uppercase()))
        .ok_or_else(parse_failed)?;
    let units = optional_integer(parts.get(1))?;
    let nanos = optional_integer(parts.get(2))?;
    Ok(Money {
        currency: currency.to_owned(),
        nanos: i128::from(units) * NANOS_PER_UNIT + i128::from(nanos),
    })
}

fn optional_integer(value: Option<&Value>) -> Result<i64, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(0),
        Some(value) => value
            .as_i64()
            .filter(|integer| integer.unsigned_abs() <= MAX_SAFE_INTEGER)
            .ok_or_else(parse_failed),
    }
}

/// `[seconds, nanos]`; a non-positive or malformed time is unknown.
fn timestamp(value: Option<&Value>) -> Option<DateTime<Utc>> {
    let parts = value?.as_array()?;
    let seconds = parts.first()?.as_i64().filter(|seconds| *seconds > 0)?;
    let nanos = parts.get(1).and_then(Value::as_i64).unwrap_or(0);
    DateTime::from_timestamp(seconds, u32::try_from(nanos).ok()?)
}

/// Whole currency units from nano-units.
fn major_units(nanos: i128) -> f64 {
    #[expect(
        clippy::cast_precision_loss,
        reason = "nano amounts are display values, not exact accounting"
    )]
    let nanos = nanos as f64;
    nanos / NANOS_PER_UNIT_F64
}

/// Percent of the grant already used, clamped to 0..=100.
fn percent_used(granted: &Money, remaining: &Money) -> f64 {
    let left = remaining.nanos.max(0);
    let used = granted.nanos - left;
    (major_units(used) / major_units(granted.nanos) * 100.0).clamp(0.0, 100.0)
}

fn money(amount: f64, currency: &str) -> String {
    if currency == "USD" {
        format::usd(amount)
    } else {
        crate::core::format_currency(amount, currency)
    }
}

fn day(at: DateTime<Utc>) -> String {
    at.with_timezone(&Local).format("%Y-%m-%d").to_string()
}

fn applied_result(credit: &AppliedCredit, email: &str) -> ProviderFetchResult {
    let currency = credit.granted.currency.as_str();
    let left = credit.remaining.nanos.max(0);
    let left_amount = major_units(left);
    let amounts = format!(
        "{} of {} left",
        money(left_amount, currency),
        money(major_units(credit.granted.nanos), currency)
    );
    // The expiry is a detail line, not a reset: the credit does not reset.
    let description = match credit.expires {
        Some(expires) => format!("{amounts} · Expires {}", day(expires)),
        None => amounts,
    };
    let primary = RateWindow::with_details(
        percent_used(&credit.granted, &credit.remaining),
        None,
        None,
        Some(description),
    )
    .with_description_as_detail();
    let usage = UsageSnapshot::new(primary)
        .with_login_method("Browser session")
        .with_email(email);

    let mut rows = Vec::new();
    if !credit.billing_ids.is_empty() {
        rows.push(
            ProviderDisplayDetail::new(
                "billing-account",
                "Billing account",
                bounded_billing_ids(&credit.billing_ids),
            )
            .and_then(|row| row.with_section_title(BILLING_SECTION)),
        );
    }
    if let Some(granted_at) = credit.granted_at {
        rows.push(
            ProviderDisplayDetail::new("granted", "Granted", day(granted_at))
                .and_then(|row| row.with_section_title(BILLING_SECTION)),
        );
    }
    // Windows labels `used` as spend ("Used" in Settings, "Cost" in the CLI), so
    // it carries the consumed part of the grant; the remaining part is the balance.
    // Upstream puts the remaining amount in both.
    let used_amount = major_units((credit.granted.nanos - left).max(0));
    ProviderFetchResult::new(usage, "web")
        .with_cost(
            CostSnapshot::new(used_amount, currency.to_owned(), "Monthly credits")
                .with_balance(left_amount)
                .with_card_title(LocaleKey::CreditsTitle),
        )
        .with_display_details(rows.into_iter().flatten())
}

/// A credit that exists but is not applied to a billing account: no spend
/// lane and no cost, only a status row.
fn unapplied_result(email: &str) -> ProviderFetchResult {
    let primary = RateWindow::informational("Not applied")
        .hidden_on_card()
        .placeholder()
        .with_description_as_detail();
    let usage = UsageSnapshot::new(primary)
        .with_login_method("Browser session")
        .with_email(email);
    let status = ProviderDisplayDetail::new("status", "Status", "Not applied")
        .and_then(|row| row.with_section_title(CLOUD_CREDITS_SECTION))
        .and_then(|row| row.with_secondary_value(BENEFITS_HINT));
    ProviderFetchResult::new(usage, "web").with_display_details(status)
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;
    use proptest::test_runner::TestCaseError;

    /// The fixed clock every generated payload is read against:
    /// 2026-01-15T12:00:00Z.
    const NOW_SECS: i64 = 1_768_478_400;

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(NOW_SECS, 0).expect("fixed now is a valid timestamp")
    }

    /// One `[seconds, nanos]` pair as offer fields carry it.
    type Timestamp = (i64, u32);

    /// A credit benefit's offer row (benefit index 9).
    #[derive(Debug)]
    struct OfferSpec {
        /// offer[1]: the grant expiry.
        expiry: Option<Timestamp>,
        /// offer[6]: the billing parts; `None` renders as null.
        billing: Option<BillingSpec>,
        /// offer[16]: the grant issue time.
        issued: Option<Timestamp>,
    }

    /// The billing triple at offer[6]: granted money, remaining money, and an
    /// optional account id.
    #[derive(Debug)]
    struct BillingSpec {
        granted_units: i64,
        granted_nanos: i64,
        /// parts[1]; `None` renders as null, which marks the grant unclaimed.
        remaining: Option<(i64, i64)>,
        /// parts[2].
        id: Option<String>,
    }

    /// One row of the benefits list. `Other` rows carry a non-credit type id.
    #[derive(Debug)]
    enum BenefitSpec {
        Credit(Option<OfferSpec>),
        Other(i64),
    }

    fn timestamp_json(stamp: Timestamp) -> Value {
        json!([stamp.0, stamp.1])
    }

    fn money_json(units: i64, nanos: i64) -> Value {
        json!(["USD", units, nanos])
    }

    fn billing_json(billing: &BillingSpec) -> Value {
        let remaining = billing
            .remaining
            .map_or(Value::Null, |(units, nanos)| money_json(units, nanos));
        let id = billing.id.as_ref().map_or(Value::Null, |id| json!(id));
        json!([
            money_json(billing.granted_units, billing.granted_nanos),
            remaining,
            id
        ])
    }

    fn offer_json(offer: &OfferSpec) -> Value {
        let mut row = vec![Value::Null; 17];
        if let Some(expiry) = offer.expiry {
            row[1] = timestamp_json(expiry);
        }
        if let Some(billing) = &offer.billing {
            row[6] = billing_json(billing);
        }
        if let Some(issued) = offer.issued {
            row[16] = timestamp_json(issued);
        }
        Value::Array(row)
    }

    fn benefit_json(benefit: &BenefitSpec) -> Value {
        match benefit {
            BenefitSpec::Credit(offer) => {
                let mut row = vec![Value::Null; 10];
                row[0] = json!(CREDIT_BENEFIT_TYPE);
                if let Some(offer) = offer {
                    row[9] = offer_json(offer);
                }
                Value::Array(row)
            }
            BenefitSpec::Other(kind) => json!([kind]),
        }
    }

    fn payload_json(benefits: &[BenefitSpec]) -> String {
        let rows: Vec<Value> = benefits.iter().map(benefit_json).collect();
        json!([rows]).to_string()
    }

    /// What `parse_credit` must produce for `benefits` under the fixed rules:
    /// every applied, unexpired grant is summed, the soonest expiry among
    /// grants that still hold a balance is kept, and grants that are expired,
    /// unclaimed or missing an offer never count.
    enum ExpectedCredit {
        Absent,
        Unapplied,
        Lapsed,
        Applied {
            granted_nanos: i128,
            left_nanos: i128,
            expires: Option<DateTime<Utc>>,
            granted_at: Option<DateTime<Utc>>,
            billing_ids: Vec<String>,
        },
    }

    impl ExpectedCredit {
        fn kind(&self) -> &'static str {
            match self {
                Self::Absent => "absent",
                Self::Unapplied => "unapplied",
                Self::Lapsed => "lapsed",
                Self::Applied { .. } => "applied",
            }
        }
    }

    fn credit_kind(credit: &Credit) -> &'static str {
        match credit {
            Credit::Applied(_) => "applied",
            Credit::Lapsed => "lapsed",
            Credit::Unapplied => "unapplied",
            Credit::Absent => "absent",
        }
    }

    fn timestamp_of(stamp: Timestamp) -> Option<DateTime<Utc>> {
        DateTime::from_timestamp(stamp.0, stamp.1)
    }

    fn expected_credit(benefits: &[BenefitSpec], now: DateTime<Utc>) -> ExpectedCredit {
        let mut credit_seen = false;
        let mut applied = false;
        let mut counted = false;
        let mut granted_total: i128 = 0;
        let mut left_total: i128 = 0;
        let mut expires: Option<DateTime<Utc>> = None;
        let mut granted_at: Option<DateTime<Utc>> = None;
        let mut billing_ids: Vec<String> = Vec::new();
        for benefit in benefits {
            let BenefitSpec::Credit(offer) = benefit else {
                continue;
            };
            credit_seen = true;
            let Some(offer) = offer else {
                continue;
            };
            let Some(billing) = &offer.billing else {
                continue;
            };
            let Some((remaining_units, remaining_nanos)) = billing.remaining else {
                continue;
            };
            applied = true;
            let expiry = offer.expiry.and_then(timestamp_of);
            if expiry.is_some_and(|expiry| expiry <= now) {
                continue;
            }
            counted = true;
            granted_total += i128::from(billing.granted_units) * NANOS_PER_UNIT
                + i128::from(billing.granted_nanos);
            let balance =
                (i128::from(remaining_units) * NANOS_PER_UNIT + i128::from(remaining_nanos)).max(0);
            left_total += balance;
            if balance > 0
                && let Some(expiry) = expiry
            {
                expires = Some(expires.map_or(expiry, |soonest| soonest.min(expiry)));
            }
            if let Some(issued) = offer.issued.and_then(timestamp_of) {
                granted_at = Some(granted_at.map_or(issued, |latest| latest.max(issued)));
            }
            if let Some(id) = &billing.id {
                let id = id.strip_prefix("billingAccounts/").unwrap_or(id);
                if !billing_ids.iter().any(|seen| seen == id) {
                    billing_ids.push(id.to_owned());
                }
            }
        }
        if !credit_seen {
            return ExpectedCredit::Absent;
        }
        if !counted {
            return if applied {
                ExpectedCredit::Lapsed
            } else {
                ExpectedCredit::Unapplied
            };
        }
        ExpectedCredit::Applied {
            granted_nanos: granted_total,
            left_nanos: left_total,
            expires,
            granted_at,
            billing_ids,
        }
    }

    fn assert_credit(
        result: Result<Credit, ProviderError>,
        expected: &ExpectedCredit,
    ) -> Result<(), TestCaseError> {
        let Ok(credit) = result else {
            return Err(TestCaseError::fail("parse_credit returned an error"));
        };
        match (credit, expected) {
            (Credit::Absent, ExpectedCredit::Absent)
            | (Credit::Unapplied, ExpectedCredit::Unapplied)
            | (Credit::Lapsed, ExpectedCredit::Lapsed) => Ok(()),
            (Credit::Applied(credit), ExpectedCredit::Applied { .. }) => {
                let ExpectedCredit::Applied {
                    granted_nanos,
                    left_nanos,
                    expires,
                    granted_at,
                    billing_ids,
                } = expected
                else {
                    unreachable!("matched arm guarantees Applied")
                };
                prop_assert_eq!(credit.granted.nanos, *granted_nanos, "granted total");
                prop_assert_eq!(credit.remaining.nanos, *left_nanos, "remaining total");
                prop_assert_eq!(credit.expires, *expires, "expires");
                prop_assert_eq!(credit.granted_at, *granted_at, "granted_at");
                prop_assert_eq!(&credit.billing_ids, billing_ids, "billing ids");
                Ok(())
            }
            (credit, expected) => Err(TestCaseError::fail(format!(
                "expected {}, got {}",
                expected.kind(),
                credit_kind(&credit)
            ))),
        }
    }

    /// A non-credit benefit type id; 19 is reserved for credit rows.
    fn other_kind_strategy() -> impl Strategy<Value = i64> {
        (0u8..30).prop_map(|kind| {
            let kind = i64::from(kind);
            if kind == CREDIT_BENEFIT_TYPE {
                kind + 1
            } else {
                kind
            }
        })
    }

    fn billing_id_strategy() -> impl Strategy<Value = String> {
        (
            any::<bool>(),
            string_regex("[a-z0-9][a-z0-9-]{0,15}").expect("billing id regex"),
        )
            .prop_map(|(prefixed, id)| {
                if prefixed {
                    format!("billingAccounts/{id}")
                } else {
                    id
                }
            })
    }

    /// `remaining` is the parts[1] money pair; `None` leaves it null.
    fn billing_strategy(
        remaining: impl Strategy<Value = Option<(i64, i64)>>,
    ) -> impl Strategy<Value = BillingSpec> {
        (
            1i64..=50,
            0i64..=999_999_999,
            remaining,
            prop::option::of(billing_id_strategy()),
        )
            .prop_map(
                |(granted_units, granted_nanos, remaining, id)| BillingSpec {
                    granted_units,
                    granted_nanos,
                    remaining,
                    id,
                },
            )
    }

    fn offer_strategy(
        expiry: impl Strategy<Value = Option<Timestamp>>,
        billing: impl Strategy<Value = Option<BillingSpec>>,
        issued: impl Strategy<Value = Option<Timestamp>>,
    ) -> impl Strategy<Value = OfferSpec> {
        (expiry, billing, issued).prop_map(|(expiry, billing, issued)| OfferSpec {
            expiry,
            billing,
            issued,
        })
    }

    /// Every generated grant here is applied and unexpired, so the result is
    /// always the plain sum over all of them.
    fn applied_offer_strategy() -> impl Strategy<Value = OfferSpec> {
        offer_strategy(
            (NOW_SECS + 1..=NOW_SECS + 30 * 86_400, 0u32..1_000_000_000).prop_map(Some),
            billing_strategy((0i64..=50, -1_000_000_000i64..=1_000_000_000).prop_map(Some))
                .prop_map(Some),
            (
                NOW_SECS - 60 * 86_400..=NOW_SECS + 86_400,
                0u32..1_000_000_000,
            )
                .prop_map(Some),
        )
    }

    fn applied_benefit_strategy() -> impl Strategy<Value = BenefitSpec> {
        prop_oneof![
            4 => applied_offer_strategy().prop_map(|offer| BenefitSpec::Credit(Some(offer))),
            1 => other_kind_strategy().prop_map(BenefitSpec::Other),
        ]
    }

    /// Offers and billings may be missing, unclaimed, expired or undated.
    fn edge_offer_strategy() -> impl Strategy<Value = OfferSpec> {
        offer_strategy(
            prop::option::of((
                NOW_SECS - 30 * 86_400..=NOW_SECS + 30 * 86_400,
                0u32..1_000_000_000,
            )),
            prop::option::of(billing_strategy(prop::option::of((
                0i64..=50,
                -1_000_000_000i64..=1_000_000_000,
            )))),
            prop::option::of((
                NOW_SECS - 60 * 86_400..=NOW_SECS + 86_400,
                0u32..1_000_000_000,
            )),
        )
    }

    fn edge_benefit_strategy() -> impl Strategy<Value = BenefitSpec> {
        prop_oneof![
            3 => prop::option::of(edge_offer_strategy()).prop_map(BenefitSpec::Credit),
            1 => other_kind_strategy().prop_map(BenefitSpec::Other),
        ]
    }

    proptest! {
        /// B010 (0.87.0): Google Developer Program sums every applied monthly
        /// credit grant and keeps the earliest expiry, so the granted and
        /// remaining totals equal the sums over all unexpired applied grants
        /// and the expiry is the soonest of theirs.
        #[test]
        fn credit_grants_are_summed_and_earliest_expiry_kept(
            benefits in prop::collection::vec(applied_benefit_strategy(), 1..=6)
        ) {
            let payload = payload_json(&benefits);
            let expected = expected_credit(&benefits, now());
            assert_credit(parse_credit(&payload, now()), &expected)?
        }

        /// B010 (0.87.0): Google Developer Program sums every applied monthly
        /// credit grant and keeps the earliest expiry; expired, unclaimed,
        /// offer-less and non-credit rows must not leak into the totals, and a
        /// payload with no counted grant reports lapsed or unapplied.
        #[test]
        fn credit_grant_edge_cases_match_the_window_rules(
            benefits in prop::collection::vec(edge_benefit_strategy(), 0..=6)
        ) {
            let payload = payload_json(&benefits);
            let expected = expected_credit(&benefits, now());
            assert_credit(parse_credit(&payload, now()), &expected)?
        }
    }
}
