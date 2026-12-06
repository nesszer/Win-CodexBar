//! TrustedRouter key limit and spend.
//!
//! Ported from upstream CodexBar (`Resources/Plugins/trustedrouter.ts`,
//! `Providers/TrustedRouter/TrustedRouterProviderDescriptor.swift`, upstream
//! #5119). One non-billable `GET https://api.trustedrouter.com/v1/key` per
//! refresh with the API key as a bearer token. Only the integer
//! `*_microdollars` fields are read. Response bodies are never echoed in
//! errors and the key is never logged.

#[cfg(test)]
mod tests;

use std::time::Duration;

use async_trait::async_trait;
use reqwest::{Client, StatusCode, header::ACCEPT};
use serde_json::{Map, Value};

use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{BoundedBodyError, format, read_bounded_response, resolve_api_key};

const API_BASE: &str = "https://api.trustedrouter.com";
const KEY_PATH: &str = "/v1/key";
const CREDENTIAL_TARGET: &str = "codexbar-trustedrouter";
pub const API_KEY_ENV: &str = "TRUSTEDROUTER_API_KEY";
const MAX_RESPONSE_BYTES: usize = 64 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const SECTION: &str = "Usage";
/// Largest integer a JavaScript number holds exactly (`Number.isSafeInteger`).
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

const CHECK_KEY: &str = "Check your API key in Settings.";
const RATE_LIMITED: &str = "TrustedRouter is rate limiting requests. Try again later.";
const REQUEST_FAILED: &str = "TrustedRouter request failed. Try refreshing later.";
const UNRECOGNIZED: &str =
    "TrustedRouter returned an unrecognized response. Update CodexBar and try again.";

pub struct TrustedRouterProvider {
    client: Client,
    base_url: String,
}

impl TrustedRouterProvider {
    pub fn new() -> Self {
        Self::with_base_url(API_BASE)
    }

    fn with_base_url(base_url: &str) -> Self {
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
            .get(format!("{}{KEY_PATH}", self.base_url))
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
        let key_usage = parse_key(&body)?;
        Ok(build_result(key_usage))
    }
}

impl Default for TrustedRouterProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for TrustedRouterProvider {
    fn id(&self) -> ProviderId {
        ProviderId::TrustedRouter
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
        401 | 403 => ProviderError::Other(CHECK_KEY.into()),
        429 => ProviderError::Other(RATE_LIMITED.into()),
        _ => ProviderError::Other(REQUEST_FAILED.into()),
    }
}

fn unrecognized() -> ProviderError {
    ProviderError::Parse(UNRECOGNIZED.into())
}

/// The key endpoint's money fields, in USD, after dividing the microdollar
/// integers. `limit` and `remaining` are `None` for a key without a limit.
#[derive(Debug, Clone, Copy, PartialEq)]
struct KeyUsage {
    limit: Option<f64>,
    remaining: Option<f64>,
    total: f64,
    daily: f64,
    weekly: f64,
    monthly: f64,
}

/// A JSON number that is a safe integer >= 0 of microdollars, as USD.
fn microdollars(value: &Value) -> Option<f64> {
    let amount = value.as_f64()?;
    (amount.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER).contains(&amount))
        .then_some(amount / 1_000_000.0)
}

/// A required, non-null amount.
fn required(data: &Map<String, Value>, field: &str) -> Result<f64, ProviderError> {
    data.get(field)
        .and_then(microdollars)
        .ok_or_else(unrecognized)
}

/// JSON `null` is "no limit". A missing field is an error, because upstream
/// treats `undefined` differently from `null`.
fn optional(data: &Map<String, Value>, field: &str) -> Result<Option<f64>, ProviderError> {
    match data.get(field) {
        Some(Value::Null) => Ok(None),
        Some(value) => microdollars(value).map(Some).ok_or_else(unrecognized),
        None => Err(unrecognized()),
    }
}

/// `{"data":{...}}` with the `*_microdollars` fields. The float copies are
/// never read, so a float-only body fails closed.
fn parse_key(body: &[u8]) -> Result<KeyUsage, ProviderError> {
    let value: Value = serde_json::from_slice(body).map_err(|_| unrecognized())?;
    let data = value
        .as_object()
        .and_then(|object| object.get("data"))
        .and_then(Value::as_object)
        .ok_or_else(unrecognized)?;
    let limit = optional(data, "limit_microdollars")?;
    let remaining = optional(data, "limit_remaining_microdollars")?;
    if limit.is_some() != remaining.is_some() {
        return Err(unrecognized());
    }
    Ok(KeyUsage {
        limit,
        remaining,
        total: required(data, "usage_microdollars")?,
        daily: required(data, "usage_daily_microdollars")?,
        weekly: required(data, "usage_weekly_microdollars")?,
        monthly: required(data, "usage_monthly_microdollars")?,
    })
}

fn row(id: &str, title: &str, value: String) -> Option<ProviderDisplayDetail> {
    ProviderDisplayDetail::new(id, title, value).and_then(|row| row.with_section_title(SECTION))
}

fn build_result(key: KeyUsage) -> ProviderFetchResult {
    let KeyUsage {
        limit,
        remaining,
        total,
        daily,
        weekly,
        monthly,
    } = key;
    // No reset date or pace is inferred: `limit_reset` is not read, and
    // `remaining` comes straight from the endpoint, not from the spend.
    let (primary, limit_rows, primary_label) = match (limit, remaining) {
        (Some(limit), Some(remaining)) => {
            let spent = (limit - remaining).max(0.0);
            let primary = if limit > 0.0 {
                RateWindow::with_details(
                    (spent / limit * 100.0).clamp(0.0, 100.0),
                    None,
                    None,
                    Some(format!("{} / {}", format::usd(spent), format::usd(limit))),
                )
                .with_description_as_detail()
            } else {
                // Zero limit: the meter is hidden, so the text says what the
                // limit and spend are instead of repeating the total.
                RateWindow::informational(format!(
                    "{} / {}",
                    format::usd(spent),
                    format::usd(limit)
                ))
                .hidden_on_card()
            };
            let rows = [
                row("remaining", "Remaining", format::usd(remaining)),
                row("spending-limit", "Spending limit", format::usd(limit)),
            ];
            (
                primary,
                rows.into_iter().flatten().collect::<Vec<_>>(),
                None,
            )
        }
        // No limit: the card hides this row, but the CLI and tray print it, so
        // it states spend rather than a limit.
        _ => (
            RateWindow::informational(format!("{} spent", format::usd(total)))
                .hidden_on_card()
                .with_description_as_detail(),
            Vec::new(),
            Some("Spend"),
        ),
    };
    let mut usage = UsageSnapshot::new(primary);
    if let Some(label) = primary_label {
        usage = usage.with_primary_label(label);
    }
    let mut rows = limit_rows;
    rows.extend(
        [
            row("today", "Today", format::usd(daily)),
            row("this-week", "This week", format::usd(weekly)),
            row("this-month", "This month", format::usd(monthly)),
            row("total-usage", "Total usage", format::usd(total)),
        ]
        .into_iter()
        .flatten(),
    );
    ProviderFetchResult::new(usage, "api").with_display_details(rows)
}
