//! Mistral billing budget API, read with an API key.
//!
//! This lane never reads cookies. The key travels only in `x-api-key`, and
//! no error message carries the key or the response body.

use std::time::Duration;

use reqwest::header::ACCEPT;
use reqwest::redirect::Policy;
use reqwest::{Client, StatusCode};

use super::subscription::{self, SubscriptionBudgets};
use super::{MONTHLY_PLAN_LABEL, MistralProvider};
use crate::core::{FetchContext, ProviderError, ProviderFetchResult, UsageSnapshot};
use crate::providers::{BoundedBodyError, read_bounded_response, resolve_api_key};

pub(super) const API_URL: &str = "https://api.mistral.ai/v1/billing/budget";
const CREDENTIAL_TARGET: &str = "codexbar-mistral";
const API_KEY_ENV: &str = "MISTRAL_API_KEY";
const API_TIMEOUT: Duration = Duration::from_secs(4);
const MAX_API_RESPONSE_BYTES: usize = 64 * 1024;
pub(super) const API_KEY_REJECTED: &str =
    "Mistral rejected the API key. Check that it grants see_org_inference_usage.";
pub(super) const COOKIE_ACCOUNT: &str = "Mistral's API source cannot read the selected cookie account. Choose the Auto or Browser cookies source, or remove the account.";
pub(super) const KEY_NOT_ALLOWED: &str =
    "The Mistral API key was not used because the selected account is not known here.";
const API_KEY_MISSING: &str =
    "Add a Mistral API key in CodexBar Settings or set MISTRAL_API_KEY to read allowances.";
const API_KEY_MALFORMED: &str = "The Mistral API key is malformed.";
const API_NETWORK: &str = "Could not reach the Mistral billing API.";
const API_OVERSIZED: &str = "Mistral's billing API returned an oversized response.";

/// Reads the key from the explicit value, the credential store or the env.
pub(super) type KeyLookup = fn(Option<&str>) -> Result<String, ProviderError>;

pub(super) fn default_key_lookup(explicit: Option<&str>) -> Result<String, ProviderError> {
    resolve_api_key(explicit, CREDENTIAL_TARGET, &[API_KEY_ENV])
}

/// `None` when the client cannot be built: a default one would follow
/// redirects and could carry the key to another host.
pub(super) fn api_client() -> Option<Client> {
    crate::core::credentialed_http_client_builder()
        .redirect(Policy::none())
        .timeout(API_TIMEOUT)
        .build()
        .ok()
}

/// The trimmed key from the context or the lookup, if one is configured.
pub(super) fn configured_key(lookup: KeyLookup, ctx: &FetchContext) -> Option<String> {
    lookup(ctx.api_key.as_deref())
        .ok()
        .map(|key| key.trim().to_string())
        .filter(|key| !key.is_empty())
}

pub(super) fn is_rejected_key(error: &ProviderError) -> bool {
    matches!(error, ProviderError::Other(message) if message == API_KEY_REJECTED)
}

/// API-only fetch: a missing key is an error, never a browser read.
pub(super) async fn fetch(
    client: Option<&Client>,
    url: &str,
    lookup: KeyLookup,
    ctx: &FetchContext,
) -> Result<ProviderFetchResult, ProviderError> {
    let key =
        configured_key(lookup, ctx).ok_or_else(|| ProviderError::Other(API_KEY_MISSING.into()))?;
    let client = client.ok_or_else(|| ProviderError::Other(API_NETWORK.into()))?;
    fetch_with_key(client, url, &key).await
}

async fn fetch_with_key(
    client: &Client,
    url: &str,
    key: &str,
) -> Result<ProviderFetchResult, ProviderError> {
    if key.bytes().any(|byte| !(33..=126).contains(&byte)) {
        return Err(ProviderError::Other(API_KEY_MALFORMED.into()));
    }
    let response = client
        .get(url)
        .header("x-api-key", key)
        .header(ACCEPT, "application/json")
        .send()
        .await
        .map_err(|_| ProviderError::Other(API_NETWORK.into()))?;
    match response.status() {
        StatusCode::OK => {}
        StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
            return Err(ProviderError::Other(API_KEY_REJECTED.into()));
        }
        status => {
            return Err(ProviderError::Other(format!(
                "Mistral billing budget request failed (HTTP {}).",
                status.as_u16()
            )));
        }
    }
    let body = read_bounded_response(response, MAX_API_RESPONSE_BYTES)
        .await
        .map_err(|error| match error {
            BoundedBodyError::Read(_) => ProviderError::Other(API_NETWORK.into()),
            BoundedBodyError::TooLarge => ProviderError::Parse(API_OVERSIZED.into()),
        })?;
    let budgets = subscription::parse_api_response(&body).map_err(ProviderError::Parse)?;
    api_result(budgets)
}

/// Allowances only: no cost, spend or token values. A response with only the
/// Vibe plan shows it as the primary window.
fn api_result(budgets: SubscriptionBudgets) -> Result<ProviderFetchResult, ProviderError> {
    let primary = budgets
        .api
        .as_ref()
        .or(budgets.vibe.as_ref())
        .ok_or_else(|| ProviderError::Parse(subscription::NO_ALLOWANCES_ERROR.into()))?;
    let mut usage = UsageSnapshot::new(MistralProvider::budget_window(primary));
    if budgets.api.is_some() {
        MistralProvider::attach_budgets(&mut usage, budgets);
    } else {
        usage.primary_label = Some(MONTHLY_PLAN_LABEL.to_string());
    }
    Ok(ProviderFetchResult::new(usage, "api"))
}

#[cfg(test)]
#[path = "budget_api_tests.rs"]
mod tests;
