//! Vercel AI Gateway provider.
//!
//! Default (team credits): `GET https://ai-gateway.vercel.sh/v1/credits` with a
//! bearer AI Gateway key returns the team's remaining balance and lifetime
//! spend as decimal strings (upstream CodexBar 0.66.0,
//! `Resources/Plugins/vercel.js`). The endpoint reports no quota or billing
//! period, so the primary window is informational and no percentage is invented.
//!
//! Opt-in (personal budget, upstream 0.79 #4623/#4650): when a Vercel access
//! token is configured, the card shows the token user's AI Gateway budget
//! instead. The access token is sent only to `api.vercel.com`; see `budget.rs`.

mod budget;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, NaiveDate, Utc};
use reqwest::{Client, StatusCode, redirect::Policy};
use serde::Deserialize;
use serde_json::Value;
use std::time::Duration;

use crate::core::{
    CostSnapshot, FetchContext, Provider, ProviderDisplayDetail, ProviderError,
    ProviderFetchResult, ProviderId, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, format, read_bounded_response};

const CREDITS_URL: &str = "https://ai-gateway.vercel.sh/v1/credits";
const API_BASE_URL: &str = "https://api.vercel.com";
const CREDENTIAL_TARGET: &str = "codexbar-vercel";
const ENV_KEYS: &[&str] = &["AI_GATEWAY_API_KEY"];
const ACCESS_TOKEN_ENV: &str = "VERCEL_ACCESS_TOKEN";
const TEAM_ENV: &str = "VERCEL_TEAM_ID";
const MAX_RESPONSE_BYTES: usize = 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION_LABEL: &str = "Team credits";
const TOKEN_PASS_SECTION: &str = "Token Pass";

/// Source of the optional personal-budget access token. A plain function
/// pointer so tests can pin it without reading the user's settings.
type AccessTokenLookup = fn() -> Option<String>;

pub struct VercelProvider {
    client: Client,
    credits_url: String,
    api_base_url: String,
    access_token_lookup: AccessTokenLookup,
}

impl VercelProvider {
    pub fn new() -> Self {
        let client = crate::core::credentialed_http_client_builder()
            .redirect(Policy::none())
            .timeout(REQUEST_TIMEOUT)
            .build()
            .unwrap_or_else(|_| Client::new());
        let mut provider = Self::with_client(CREDITS_URL, client);
        provider.access_token_lookup = configured_access_token;
        provider
    }

    fn with_client(credits_url: impl Into<String>, client: Client) -> Self {
        Self {
            client,
            credits_url: credits_url.into(),
            api_base_url: API_BASE_URL.to_owned(),
            access_token_lookup: || None,
        }
    }

    #[cfg(test)]
    fn with_api_base_url(mut self, api_base_url: impl Into<String>) -> Self {
        self.api_base_url = api_base_url.into().trim_end_matches('/').to_owned();
        self
    }

    #[cfg(test)]
    fn with_access_token_lookup(mut self, lookup: AccessTokenLookup) -> Self {
        self.access_token_lookup = lookup;
        self
    }

    async fn fetch_credits(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let api_key =
            crate::providers::resolve_api_key(ctx.api_key.as_deref(), CREDENTIAL_TARGET, ENV_KEYS)?;
        let response = self
            .client
            .get(&self.credits_url)
            .bearer_auth(api_key.trim())
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status();
        if status != StatusCode::OK {
            return Err(status_error(status));
        }
        let body = read_bounded_response(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|error| match error {
                BoundedBodyError::Read(error) => ProviderError::Network(error),
                BoundedBodyError::TooLarge => parse_failure(),
            })?;
        Ok(build_result(parse_credits(&body)?))
    }
}

impl Default for VercelProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for VercelProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Vercel
    }

    fn extra_fetch_inputs(&self, settings: &crate::settings::Settings) -> Vec<String> {
        vec![
            settings
                .management_api_token(ProviderId::Vercel)
                .unwrap_or_default()
                .to_string(),
        ]
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => match (self.access_token_lookup)() {
                Some(token) => self.fetch_personal_budget(ctx, &token, Utc::now()).await,
                None => self.fetch_credits(ctx).await,
            },
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }
}

/// The personal-budget token: the provider's stored secret (DPAPI-protected
/// settings, same slot as OpenRouter's management key), else the environment.
fn configured_access_token() -> Option<String> {
    let stored = crate::settings::Settings::load()
        .management_api_token(ProviderId::Vercel)
        .map(str::to_owned);
    let env = std::env::var(ACCESS_TOKEN_ENV).ok();
    budget::pick_access_token(stored.as_deref(), env.as_deref())
}

/// Wire shape at upstream v0.66.0: both amounts are decimal strings.
#[derive(Debug, Deserialize)]
struct CreditsResponse {
    balance: String,
    total_used: String,
    #[serde(default)]
    token_pass: Option<Value>,
}

#[derive(Debug, Clone, PartialEq)]
struct Credits {
    balance: f64,
    total_used: f64,
    token_pass: Option<TokenPass>,
}

#[derive(Debug, Clone, PartialEq)]
struct TokenPass {
    granted: Option<f64>,
    remaining: Option<f64>,
    resets_at: DateTime<Utc>,
    window: Option<TokenPassWindow>,
}

#[derive(Debug, Clone, PartialEq)]
struct TokenPassWindow {
    limit: f64,
    used: f64,
    resets_at: Option<DateTime<Utc>>,
}

/// Status mapping keeps the code but never the response body.
fn status_error(status: StatusCode) -> ProviderError {
    let code = status.as_u16();
    match status {
        StatusCode::UNAUTHORIZED => ProviderError::AuthRequired,
        StatusCode::FORBIDDEN => ProviderError::Other(format!(
            "Vercel AI Gateway returned HTTP {code}. Use a team AI Gateway API key to read credits and Token Pass usage."
        )),
        StatusCode::TOO_MANY_REQUESTS => ProviderError::Other(format!(
            "Vercel AI Gateway rate limit reached (HTTP {code})."
        )),
        status if status.is_server_error() => {
            ProviderError::Other(format!("Vercel AI Gateway is unavailable (HTTP {code})."))
        }
        _ => ProviderError::Other(format!("Vercel AI Gateway returned HTTP {code}.")),
    }
}

/// Fixed message: response data (and serde's value-echoing errors) never
/// reach the user-facing error.
fn parse_failure() -> ProviderError {
    ProviderError::Parse("Vercel AI Gateway returned an unrecognized credits response.".into())
}

fn parse_credits(body: &[u8]) -> Result<Credits, ProviderError> {
    let response: CreditsResponse = serde_json::from_slice(body).map_err(|_| parse_failure())?;
    let balance = parse_amount(&response.balance).ok_or_else(parse_failure)?;
    let total_used = parse_credit(&response.total_used)?;
    let token_pass = match response.token_pass {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_token_pass(&value)?),
    };
    Ok(Credits {
        balance,
        total_used,
        token_pass,
    })
}

fn parse_credit(value: &str) -> Result<f64, ProviderError> {
    let amount = parse_amount(value).ok_or_else(parse_failure)?;
    if amount < 0.0 {
        return Err(parse_failure());
    }
    Ok(amount)
}

fn parse_token_pass(value: &Value) -> Result<TokenPass, ProviderError> {
    let object = value.as_object().ok_or_else(parse_failure)?;
    let resets_at = object
        .get("resets_at")
        .and_then(Value::as_str)
        .and_then(parse_timestamp)
        .ok_or_else(parse_failure)?;
    let remaining = match object.get("remaining") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(parse_credit(text)?),
        Some(_) => return Err(parse_failure()),
    };
    // Undocumented field: an unknown format only leaves out the monthly usage.
    let granted = object
        .get("granted")
        .and_then(Value::as_str)
        .filter(|text| !text.starts_with('-'))
        .and_then(parse_amount)
        .filter(|amount| *amount > 0.0);
    let window = match object.get("window") {
        None | Some(Value::Null) => None,
        Some(value) => Some(parse_token_pass_window(value)?),
    };
    Ok(TokenPass {
        granted,
        remaining,
        resets_at,
        window,
    })
}

fn parse_token_pass_window(value: &Value) -> Result<TokenPassWindow, ProviderError> {
    let object = value.as_object().ok_or_else(parse_failure)?;
    let required_credit = |key: &str| {
        object
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(parse_failure)
            .and_then(parse_credit)
    };
    let limit = required_credit("limit")?;
    let used = required_credit("used")?;
    if let Some(started_at) = object.get("started_at")
        && !started_at.is_null()
    {
        started_at
            .as_str()
            .and_then(parse_timestamp)
            .ok_or_else(parse_failure)?;
    }
    let resets_at = match object.get("resets_at") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_str()
                .and_then(parse_timestamp)
                .ok_or_else(parse_failure)?,
        ),
    };
    Ok(TokenPassWindow {
        limit,
        used,
        resets_at,
    })
}

/// Upstream `timestamp`: strict RFC 3339 shape plus a real calendar day.
fn parse_timestamp(value: &str) -> Option<DateTime<Utc>> {
    let bytes = value.as_bytes();
    if bytes.len() < 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let all_digits = |part: &[u8]| part.iter().all(u8::is_ascii_digit);
    if !all_digits(&bytes[0..4])
        || !all_digits(&bytes[5..7])
        || !all_digits(&bytes[8..10])
        || !all_digits(&bytes[11..13])
        || !all_digits(&bytes[14..16])
        || !all_digits(&bytes[17..19])
    {
        return None;
    }
    let year = value[0..4].parse::<i32>().ok()?;
    let month = value[5..7].parse::<u32>().ok()?;
    let day = value[8..10].parse::<u32>().ok()?;
    let hour = value[11..13].parse::<u32>().ok()?;
    let minute = value[14..16].parse::<u32>().ok()?;
    let second = value[17..19].parse::<u32>().ok()?;
    if hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    NaiveDate::from_ymd_opt(year, month, day)?;
    let mut rest = &bytes[19..];
    if rest.first() == Some(&b'.') {
        rest = &rest[1..];
        let digits = rest.iter().take_while(|byte| byte.is_ascii_digit()).count();
        if digits == 0 {
            return None;
        }
        rest = &rest[digits..];
    }
    let valid_offset = match rest {
        [b'Z'] => true,
        [sign, h1, h2, b':', m1, m2] => {
            (*sign == b'+' || *sign == b'-')
                && [h1, h2, m1, m2].iter().all(|byte| byte.is_ascii_digit())
        }
        _ => false,
    };
    if !valid_offset {
        return None;
    }
    DateTime::parse_from_rfc3339(value)
        .ok()
        .map(|parsed| parsed.with_timezone(&Utc))
}

/// Upstream `ctx.format.monthDay`: the English month and day, as in "Dec 1".
fn format_month_day(value: DateTime<Utc>) -> String {
    format!("{} {}", value.format("%b"), value.day())
}

fn token_pass_row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value)
        .and_then(|row| row.with_section_title(TOKEN_PASS_SECTION))
}

/// Accept only `^-?\d+(?:\.\d+)?$` that converts to a finite number.
fn parse_amount(value: &str) -> Option<f64> {
    let digits = value.strip_prefix('-').unwrap_or(value);
    let (integer, fraction) = match digits.split_once('.') {
        Some((integer, fraction)) => (integer, Some(fraction)),
        None => (digits, None),
    };
    let all_digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    if !all_digits(integer) || fraction.is_some_and(|part| !all_digits(part)) {
        return None;
    }
    value
        .parse::<f64>()
        .ok()
        .filter(|amount| amount.is_finite())
}

fn build_result(credits: Credits) -> ProviderFetchResult {
    let Credits {
        balance,
        total_used,
        token_pass,
    } = credits;
    let mut usage =
        UsageSnapshot::new(RateWindow::informational(SECTION_LABEL)).with_login_method("API");
    let mut token_rows: Vec<Option<ProviderDisplayDetail>> = Vec::new();
    let mut monthly_window: Option<RateWindow> = None;
    if let Some(pass) = token_pass {
        token_rows.push(token_pass_row(
            "vercel-token-pass-remaining",
            "Remaining credit",
            pass.remaining
                .map_or_else(|| "Unavailable".to_owned(), format::usd),
        ));
        if let (Some(granted), Some(remaining)) = (pass.granted, pass.remaining) {
            let used = (granted - remaining).max(0.0);
            let amounts = format!("{} / {}", format::usd(used), format::usd(granted));
            token_rows.push(token_pass_row(
                "vercel-token-pass-monthly-usage",
                "Monthly usage",
                amounts.clone(),
            ));
            monthly_window = Some(
                RateWindow::with_details(
                    (100.0 * used / granted).clamp(0.0, 100.0),
                    None,
                    Some(pass.resets_at),
                    Some(amounts),
                )
                .with_description_as_detail(),
            );
        }
        token_rows.push(token_pass_row(
            "vercel-token-pass-monthly-reset",
            "Monthly reset",
            format_month_day(pass.resets_at),
        ));
        if let Some(window) = pass.window {
            let amounts = format!(
                "{} / {}",
                format::usd(window.used),
                format::usd(window.limit)
            );
            token_rows.push(token_pass_row(
                "vercel-token-pass-window",
                "5-hour window",
                amounts.clone(),
            ));
            if window.limit > 0.0 {
                let monthly_limited = pass.remaining.is_some_and(|remaining| {
                    remaining < window.limit && remaining <= (window.limit - window.used).max(0.0)
                });
                let used = if monthly_limited {
                    pass.remaining
                        .map_or(window.used, |remaining| window.limit - remaining)
                } else {
                    window.used
                };
                let used_percent = (100.0 * used / window.limit).clamp(0.0, 100.0);
                let resets_at = if monthly_limited {
                    Some(pass.resets_at)
                } else {
                    window.resets_at
                };
                let has_reset_description = !monthly_limited && window.resets_at.is_some();
                let reset_description = has_reset_description.then(|| amounts.clone());
                let mut primary =
                    RateWindow::with_details(used_percent, Some(300), resets_at, reset_description);
                if has_reset_description {
                    primary = primary.with_description_as_detail();
                }
                usage = UsageSnapshot::new(primary)
                    .with_primary_label("Token Pass 5-hour")
                    .with_login_method("API");
            }
        }
    }
    if let Some(window) = monthly_window {
        usage = usage.with_extra_rate_window("token-pass-monthly", "Token Pass monthly", window);
    }
    // `with_balance` clamps to >= 0, so a negative balance is left untyped and
    // stays visible only through the signed display row below.
    let mut cost = CostSnapshot::new(total_used, "USD", SECTION_LABEL);
    if balance >= 0.0 {
        cost = cost.with_balance(balance);
    }
    ProviderFetchResult::new(usage, "api")
        .with_cost(cost)
        .with_display_detail(ProviderDisplayDetail::new(
            "vercel-balance",
            "Available balance",
            format::usd_signed(balance),
        ))
        .with_display_detail(ProviderDisplayDetail::new(
            "vercel-lifetime-spend",
            "Lifetime spend",
            format::usd_signed(total_used),
        ))
        .with_display_details(token_rows.into_iter().flatten())
}

#[cfg(test)]
mod tests;
