//! Meshy API credits balance.
//!
//! Ported from upstream CodexBar (`Resources/Plugins/meshy.ts`,
//! `Providers/Meshy/MeshyProviderDescriptor.swift`, upstream #5473). One
//! non-billable `GET https://api.meshy.ai/openapi/v2/balance` per refresh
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

const API_BASE: &str = "https://api.meshy.ai";
#[doc(hidden)]
pub const BALANCE_PATH: &str = "/openapi/v2/balance";
const CREDENTIAL_TARGET: &str = "codexbar-meshy";
pub const API_KEY_ENV: &str = "MESHY_API_KEY";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION: &str = "Credits";
const USER_AGENT: &str = concat!("CodexBar/", env!("CARGO_PKG_VERSION"));

const MISSING_KEY: &str = "Add a Meshy API key in Settings or set MESHY_API_KEY.";
const CHECK_KEY: &str = "Check your API key in Settings.";
const RATE_LIMITED: &str = "Meshy is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "Meshy request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "Meshy returned an unrecognized response. Update CodexBar and try again.";
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

pub struct MeshyProvider {
    client: Client,
    base_url: String,
}

impl MeshyProvider {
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
        let balance = parse_balance(&body)?;
        Ok(build_result(balance))
    }
}

impl Default for MeshyProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for MeshyProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Meshy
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
    ProviderError::NotInstalled(MISSING_KEY.into())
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

/// `{"balance":<credits>}`. `balance` must be a safe non-negative integer,
/// including integral floats such as `1500.0`, which `Number.isSafeInteger`
/// accepts. A missing or malformed balance fails closed instead of defaulting
/// to zero.
fn parse_balance(body: &[u8]) -> Result<f64, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let object = value.as_object().ok_or_else(unrecognized)?;
    object
        .get("balance")
        .and_then(Value::as_f64)
        .filter(|balance| {
            balance.is_finite()
                && *balance >= 0.0
                && balance.fract() == 0.0
                && *balance <= MAX_SAFE_INTEGER
        })
        .ok_or_else(unrecognized)
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(balance: f64) -> ProviderFetchResult {
    let value = format::number(balance, 0);
    // Upstream declares no primary meter, but the snapshot needs one. The
    // balance is the informational headline value (hidden on the card, shown
    // as the CLI brief line); no reset or percentage is inferred.
    let usage = UsageSnapshot::new(
        RateWindow::informational(value.clone())
            .hidden_on_card()
            .with_description_as_detail(),
    )
    .with_primary_label("Balance");
    let rows = [row("balance", "Balance", value)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>();
    ProviderFetchResult::new(usage, "api").with_display_details(rows)
}
