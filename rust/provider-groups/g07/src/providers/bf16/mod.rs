//! bf16.ai prepaid USD balance and account limits.
//!
//! One non-billable `GET https://api.bf16.ai/v1/me` per refresh with the API
//! key as a bearer token. Response bodies are never echoed in errors and the
//! key is never logged.

#[cfg(test)]
mod tests;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde_json::{Map, Value};

use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    ProviderStateKind, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, format, read_bounded_response, resolve_api_key};

const API_BASE: &str = "https://api.bf16.ai";
#[doc(hidden)]
pub const BALANCE_PATH: &str = "/v1/me";
pub const API_KEY_ENV: &str = "BF16_API_KEY";
const CREDENTIAL_TARGET: &str = "codexbar-bf16";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const LOGIN_METHOD: &str = "API key";
const SECTION: &str = "Balance";
const EXPECTED_OBJECT: &str = "account";
const MAX_TIER_NAME_LEN: usize = 64;

const CHECK_KEY: &str = "Check your API key in Settings.";
const RATE_LIMITED: &str = "bf16.ai is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "bf16.ai request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "bf16.ai returned an unrecognized response. Update CodexBar and try again.";

pub struct Bf16Provider {
    client: Client,
    base_url: String,
}

impl Bf16Provider {
    pub fn new() -> Self {
        Self::with_base_url(API_BASE)
    }

    #[doc(hidden)]
    pub fn with_base_url(base_url: &str) -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| Client::new()),
            base_url: base_url.trim_end_matches('/').to_owned(),
        }
    }

    async fn fetch_api(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        let key = resolve_api_key(ctx.api_key.as_deref(), CREDENTIAL_TARGET, &[API_KEY_ENV])
            .map_err(|_| ProviderError::NotInstalled(CHECK_KEY.into()))?;
        let response = self
            .client
            .get(format!("{}{BALANCE_PATH}", self.base_url))
            .bearer_auth(key.trim())
            .header(ACCEPT, "application/json")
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
                BoundedBodyError::TooLarge => unrecognized(),
            })?;
        let account = parse_account(&body)?;
        Ok(build_result(&account))
    }
}

impl Default for Bf16Provider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for Bf16Provider {
    fn id(&self) -> ProviderId {
        ProviderId::Bf16
    }

    fn error_state_kind(&self, error: &ProviderError) -> ProviderStateKind {
        match error {
            // A rejected key (401 or 403) needs a new key, as an expired session does.
            ProviderError::Other(message) if message == CHECK_KEY => {
                ProviderStateKind::ExpiredSession
            }
            _ => error.state_kind(),
        }
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => self.fetch_api(ctx).await,
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }
}

/// Non-200 statuses decide the error from the status alone; the body is not read.
fn status_error(status: StatusCode) -> ProviderError {
    ProviderError::Other(
        match status.as_u16() {
            401 | 403 => CHECK_KEY,
            429 => RATE_LIMITED,
            _ => REQUEST_FAILED,
        }
        .into(),
    )
}

fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.into())
}

#[derive(Debug, Clone, PartialEq)]
struct Account {
    available_usd: f64,
    reserved_usd: Option<f64>,
    tier_name: Option<String>,
    requests_per_minute: Option<u64>,
    concurrency: Option<(u64, u64)>,
}

/// `{"object":"account","balance":{"available_usd":…,"reserved_usd":…},"tier":{…},"concurrency":{…}}`.
/// Required balance fields must be finite JSON numbers; optional sections, when
/// present, must match their expected types. Anything else fails closed.
fn parse_account(body: &[u8]) -> Result<Account, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let root = value.as_object().ok_or_else(unrecognized)?;
    match root.get("object") {
        None | Some(Value::Null) => {}
        Some(Value::String(kind)) if kind == EXPECTED_OBJECT => {}
        Some(_) => return Err(unrecognized()),
    }
    let balance = root
        .get("balance")
        .and_then(Value::as_object)
        .ok_or_else(unrecognized)?;
    let available_usd = balance
        .get("available_usd")
        .and_then(finite_number)
        .ok_or_else(unrecognized)?;
    let reserved_usd = optional_non_negative_number(balance, "reserved_usd")?;
    let (tier_name, requests_per_minute) = optional_tier(root)?;
    let concurrency = optional_concurrency(root)?;
    Ok(Account {
        available_usd,
        reserved_usd,
        tier_name,
        requests_per_minute,
        concurrency,
    })
}

fn finite_number(value: &Value) -> Option<f64> {
    value.as_f64().filter(|number| number.is_finite())
}

fn optional_non_negative_number(
    object: &Map<String, Value>,
    key: &str,
) -> Result<Option<f64>, ProviderError> {
    match object.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => finite_number(value)
            .filter(|number| *number >= 0.0)
            .map(Some)
            .ok_or_else(unrecognized),
    }
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "the float is finite, non-negative, integral, and within 2^53, so the cast is exact"
)]
fn non_negative_int(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => number.as_u64().or_else(|| {
            number
                .as_f64()
                .filter(|number| {
                    number.is_finite()
                        && *number >= 0.0
                        && number.fract() == 0.0
                        && *number <= 9_007_199_254_740_992.0
                })
                .map(|number| number as u64)
        }),
        _ => None,
    }
}

fn optional_tier(
    root: &Map<String, Value>,
) -> Result<(Option<String>, Option<u64>), ProviderError> {
    let tier = match root.get("tier") {
        None | Some(Value::Null) => return Ok((None, None)),
        Some(value) => value.as_object().ok_or_else(unrecognized)?,
    };
    let name = match tier.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty()
                || trimmed.chars().count() > MAX_TIER_NAME_LEN
                || trimmed.chars().any(char::is_control)
            {
                return Err(unrecognized());
            }
            Some(trimmed.to_owned())
        }
        Some(_) => return Err(unrecognized()),
    };
    let rpm = match tier.get("requests_per_minute") {
        None | Some(Value::Null) => None,
        Some(value) => Some(non_negative_int(value).ok_or_else(unrecognized)?),
    };
    Ok((name, rpm))
}

fn optional_concurrency(root: &Map<String, Value>) -> Result<Option<(u64, u64)>, ProviderError> {
    let concurrency = match root.get("concurrency") {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value.as_object().ok_or_else(unrecognized)?,
    };
    let in_use = concurrency
        .get("in_use")
        .and_then(non_negative_int)
        .ok_or_else(unrecognized)?;
    let limit = concurrency
        .get("limit")
        .and_then(non_negative_int)
        .ok_or_else(unrecognized)?;
    Ok(Some((in_use, limit)))
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(account: &Account) -> ProviderFetchResult {
    // A prepaid balance has no quota window, so the primary carries no
    // percentage and is hidden on the card. The USD amount is the primary's
    // detail line, which the brief CLI prints, and also the "balance" detail
    // row that the tray reads.
    let available = format::usd(account.available_usd);
    let primary = RateWindow::informational(available.clone())
        .hidden_on_card()
        .with_description_as_detail();
    let usage = UsageSnapshot::new(primary).with_login_method(LOGIN_METHOD);
    let mut rows: Vec<ProviderDisplayDetail> = Vec::new();
    rows.extend(row("balance", "Balance", available));
    if let Some(reserved) = account.reserved_usd {
        rows.extend(row("reserved", "Reserved", format::usd(reserved)));
    }
    if let Some(tier) = &account.tier_name {
        rows.extend(row("tier", "Tier", tier.clone()));
    }
    if let Some((in_use, limit)) = account.concurrency {
        rows.extend(row(
            "concurrency",
            "Concurrency",
            format!("{} / {}", format::count(in_use), format::count(limit)),
        ));
    }
    if let Some(rpm) = account.requests_per_minute {
        rows.extend(row(
            "rate-limit",
            "Rate limit",
            format!("{} RPM", format::count(rpm)),
        ));
    }
    ProviderFetchResult::new(usage, "api").with_display_details(rows)
}
