//! Tripo API credits (available and reserved).
//!
//! Ported from upstream CodexBar (`Resources/Plugins/tripo.ts`,
//! `Providers/Tripo/TripoProviderDescriptor.swift`, upstream #4966). One
//! non-billable `GET https://openapi.tripo3d.ai/v3/account/balance` per refresh
//! with the API key as a bearer token. Response bodies are never echoed in
//! errors and the key is never logged.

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

const API_BASE: &str = "https://openapi.tripo3d.ai";
#[doc(hidden)]
pub const BALANCE_PATH: &str = "/v3/account/balance";
const CREDENTIAL_TARGET: &str = "codexbar-tripo";
pub const API_KEY_ENV: &str = "TRIPO_API_KEY";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION: &str = "Credits";

const CHECK_KEY: &str = "Check your API key in Settings.";
const RATE_LIMITED: &str = "Tripo is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "Tripo request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "Tripo returned an unrecognized response. Update CodexBar and try again.";

pub struct TripoProvider {
    client: Client,
    base_url: String,
}

impl TripoProvider {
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
            .map_err(missing_key)?;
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
        let balance = parse_balance(&body)?;
        Ok(build_result(balance))
    }
}

impl Default for TripoProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for TripoProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Tripo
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

fn missing_key<E>(_: E) -> ProviderError {
    ProviderError::NotInstalled(CHECK_KEY.into())
}

fn status_error(status: StatusCode) -> ProviderError {
    match status.as_u16() {
        401 | 403 => ProviderError::Other(CHECK_KEY.into()),
        429 => ProviderError::Other(RATE_LIMITED.into()),
        _ => ProviderError::Other(REQUEST_FAILED.into()),
    }
}

fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.into())
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Balance {
    available: f64,
    reserved: f64,
}

/// `{"code":0,"data":{"balance":<credits>,"frozen":<credits>}}`. `code` must be
/// an integer; a non-zero code is a request failure. Both credit counters must
/// be finite, non-negative JSON numbers; anything else fails closed.
fn parse_balance(body: &[u8]) -> Result<Balance, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let envelope = value.as_object().ok_or_else(unrecognized)?;
    let code = envelope
        .get("code")
        .filter(|value| is_integer(value))
        .ok_or_else(unrecognized)?;
    if code.as_f64() != Some(0.0) {
        return Err(ProviderError::Other(REQUEST_FAILED.into()));
    }
    let data = envelope
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(unrecognized)?;
    let credits = |field: &str| {
        data.get(field)
            .and_then(Value::as_f64)
            .filter(|value| value.is_finite() && *value >= 0.0)
            .ok_or_else(unrecognized)
    };
    Ok(Balance {
        available: credits("balance")?,
        reserved: credits("frozen")?,
    })
}

/// JSON integers, including integral floats such as `0.0`, which upstream's
/// `Number.isInteger` accepts.
fn is_integer(value: &Value) -> bool {
    value.as_i64().is_some()
        || value.as_u64().is_some()
        || value.as_f64().is_some_and(|number| number.fract() == 0.0)
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(balance: Balance) -> ProviderFetchResult {
    let Balance {
        available,
        reserved,
    } = balance;
    // Upstream declares no primary meter, but the snapshot needs one. The
    // balance is the informational headline value (hidden on the card, shown
    // as the CLI brief line); no reset or percentage is inferred, and reserved
    // credits are not subtracted again.
    let usage = UsageSnapshot::new(
        RateWindow::informational(format::number(available, 2))
            .hidden_on_card()
            .with_description_as_detail(),
    )
    .with_primary_label("Balance");
    let rows = [
        row("balance", "Balance", format::number(available, 2)),
        row("reserved", "Reserved", format::number(reserved, 2)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    ProviderFetchResult::new(usage, "api").with_display_details(rows)
}
