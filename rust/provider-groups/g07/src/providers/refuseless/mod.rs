//! Refuseless prepaid balance.
//!
//! One free, non-billable `GET https://api.refuseless.com/v1/credits` per
//! refresh with the inference API key as a bearer token
//! (<https://docs.refuseless.com/api/credits.md>). Response bodies are never
//! echoed in errors and the key is never logged.

#[cfg(test)]
mod tests;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde_json::Value;

use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, format, read_bounded_response, resolve_api_key};

const API_BASE: &str = "https://api.refuseless.com";
#[doc(hidden)]
pub const CREDITS_PATH: &str = "/v1/credits";
const CREDENTIAL_TARGET: &str = "codexbar-refuseless";
pub const API_KEY_ENV: &str = "REFUSELESS_API_KEY";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION: &str = "Credits";
const USER_AGENT: &str = concat!("CodexBar/", env!("CARGO_PKG_VERSION"));

const MISSING_KEY: &str = "Add a Refuseless API key in Settings or set REFUSELESS_API_KEY.";
const CHECK_KEY: &str = "Check your API key in Settings.";
const ACCOUNT_UNUSABLE: &str = "Refuseless reports that this account can't be used.";
const RATE_LIMITED: &str = "Refuseless is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "Refuseless request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "Refuseless returned an unrecognized response. Update CodexBar and try again.";

pub struct RefuselessProvider {
    client: Client,
    base_url: String,
}

impl RefuselessProvider {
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
            .map_err(|_| ProviderError::NotInstalled(MISSING_KEY.into()))?;
        let response = self
            .client
            .get(format!("{}{CREDITS_PATH}", self.base_url))
            .bearer_auth(key.trim())
            .header(ACCEPT, "application/json")
            .header("User-Agent", USER_AGENT)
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
        Ok(build_result(&parse_credits(&body)?))
    }
}

impl Default for RefuselessProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for RefuselessProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Refuseless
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

fn status_error(status: StatusCode) -> ProviderError {
    match status.as_u16() {
        401 => ProviderError::Other(CHECK_KEY.into()),
        403 => ProviderError::Other(ACCOUNT_UNUSABLE.into()),
        429 => ProviderError::Other(RATE_LIMITED.into()),
        _ => ProviderError::Other(REQUEST_FAILED.into()),
    }
}

fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.into())
}

#[derive(Debug, Clone, PartialEq)]
struct Credits {
    available: f64,
    balance: f64,
    reserved: f64,
    key_spent: Option<f64>,
    unit: String,
}

impl Credits {
    fn money(&self, value: f64) -> String {
        if self.unit == "usd" {
            format::usd(value)
        } else {
            format!("{} {}", format::number(value, 2), self.unit.to_uppercase())
        }
    }
}

/// The unit reaches the terminal through the CLI brief, so only a short ASCII
/// word is accepted: no control characters or escape sequences.
fn is_unit(unit: &str) -> bool {
    (1..=16).contains(&unit.len()) && unit.bytes().all(|byte| byte.is_ascii_alphabetic())
}

/// `{"object":"credits","balance":..,"reserved":..,"available":..,
/// "key_spent":..,"unit":"usd",..}`. The three balance counters must be finite
/// JSON numbers; `available` may be negative while reserved spend settles.
/// `key_spent` is optional. A missing `unit` is read as USD, the only unit the
/// API documents.
fn parse_credits(body: &[u8]) -> Result<Credits, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let object = value.as_object().ok_or_else(unrecognized)?;
    let number = |field: &str| {
        object
            .get(field)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite())
    };
    let required = |field: &str| number(field).ok_or_else(unrecognized);
    let unit = match object.get("unit") {
        None | Some(Value::Null) => "usd".to_owned(),
        Some(Value::String(unit)) if is_unit(unit.trim()) => unit.trim().to_lowercase(),
        Some(_) => return Err(unrecognized()),
    };
    Ok(Credits {
        available: required("available")?,
        balance: required("balance")?,
        reserved: required("reserved")?,
        key_spent: number("key_spent"),
        unit,
    })
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(credits: &Credits) -> ProviderFetchResult {
    // A prepaid balance has no quota window: the primary carries no
    // percentage and is hidden on the card. The available amount is its
    // detail line (the CLI brief) and the "available" row the tray reads.
    let usage = UsageSnapshot::new(
        RateWindow::informational(credits.money(credits.available))
            .hidden_on_card()
            .with_description_as_detail(),
    )
    .with_primary_label("Available");
    let rows = [
        row("available", "Available", credits.money(credits.available)),
        row("balance", "Balance", credits.money(credits.balance)),
        row("reserved", "Reserved", credits.money(credits.reserved)),
        credits
            .key_spent
            .and_then(|spent| row("key-spent", "Spent with this key", credits.money(spent))),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    ProviderFetchResult::new(usage, "api").with_display_details(rows)
}
