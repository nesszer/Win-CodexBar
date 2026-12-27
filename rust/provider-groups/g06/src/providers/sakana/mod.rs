//! Sakana AI provider implementation.
//!
//! Scrapes the billing page with browser/manual cookies, matching upstream
//! v0.38.0's UTC interpretation for reset dates shown in billing HTML. A
//! best-effort second GET adds the pay-as-you-go credit balance (v0.67.0).

mod payg;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use regex_lite::Regex;
use reqwest::{Client, RequestBuilder, StatusCode, Url};
use serde_json::Value;

use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::{
    BoundedBodyError, format, normalize_cookie_pairs, read_bounded_response, resolve_api_key,
    strip_cookie_prefix,
};

pub const BILLING_URL: &str = crate::provider_config::defaults::SAKANA_BILLING_URL;
pub const API_URL: &str = "https://api.sakana.ai/v1/usage";
const PAYG_QUERY: &str = "tab=payAsYouGo";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const CREDENTIAL_TARGET: &str = "codexbar-sakana";
const API_KEY_ENV: &str = "CODEXBAR_SAKANA_API_KEY";
const MAX_API_RESPONSE_BYTES: usize = 64 * 1024;
const MISSING_CREDENTIAL: &str = "Add a Sakana API key in CodexBar Settings, set CODEXBAR_SAKANA_API_KEY, or add a Cookie header.";
const API_KEY_REJECTED: &str =
    "Replace the Sakana API key in CodexBar Settings or update CODEXBAR_SAKANA_API_KEY.";
const API_RATE_LIMITED: &str = "Sakana usage API rate limit reached.";
const API_INVALID_JSON: &str = "Sakana usage API returned invalid JSON.";
const API_NON_OBJECT: &str = "Sakana usage API returned a non-object response.";

pub struct SakanaProvider {
    client: Client,
    api_client: Client,
    billing_url: Url,
    api_url: Url,
}

impl SakanaProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| Client::new()),
            api_client: crate::core::credentialed_http_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(std::time::Duration::from_secs(15))
                .build()
                .unwrap_or_else(|_| Client::new()),
            billing_url: Url::parse(BILLING_URL).expect("billing URL is valid"),
            api_url: Url::parse(API_URL).expect("API URL is valid"),
        }
    }

    async fn fetch_api(
        &self,
        ctx: &FetchContext,
        key: &str,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let response = self
            .api_client
            .get(self.api_url.clone())
            .bearer_auth(key)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;
        let status = response.status();
        if status != StatusCode::OK {
            return Err(api_status_error(status));
        }
        let body = read_bounded_response(response, MAX_API_RESPONSE_BYTES)
            .await
            .map_err(|error| match error {
                BoundedBodyError::Read(error) => ProviderError::Network(error),
                BoundedBodyError::TooLarge => ProviderError::Parse(API_INVALID_JSON.into()),
            })?;
        parse_api_usage(&body, ctx.include_credits)
    }

    async fn fetch_web_cookie_lane(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let cookie = match ctx
            .manual_cookie_header
            .as_deref()
            .filter(|cookie| !cookie.trim().is_empty())
        {
            Some(cookie) => cookie.to_string(),
            None if ctx.manual_cookie_missing => return Err(missing_credential()),
            None => crate::providers::browser_cookie_header(&["console.sakana.ai"])?,
        };
        self.fetch_web(&cookie, ctx).await
    }

    async fn fetch_web(
        &self,
        cookie_header: &str,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let cookie = normalize_cookie_header(cookie_header).ok_or(ProviderError::NoCookies)?;
        // The optional lookup runs alongside the required request. Dropping
        // the handle on any early return cancels it.
        let payg = ctx.include_credits.then(|| {
            let mut payg_url = self.billing_url.clone();
            payg_url.set_query(Some(PAYG_QUERY));
            payg::PaygLookup::spawn(
                self.client.clone(),
                payg_url,
                cookie.clone(),
                self.billing_url.clone(),
            )
        });
        let response = billing_request(&self.client, self.billing_url.clone(), &cookie)
            .send()
            .await?;
        let status = response.status();
        // Cross-origin redirects are stopped by the client policy and surface
        // as a redirect status; same-origin ones are followed, so the final
        // URL must also stay on the billing origin.
        if status == reqwest::StatusCode::UNAUTHORIZED
            || status == reqwest::StatusCode::FORBIDDEN
            || status.is_redirection()
            || !crate::core::is_same_origin(response.url(), &self.billing_url)
        {
            return Err(ProviderError::AuthRequired);
        }
        if status != reqwest::StatusCode::OK {
            return Err(ProviderError::Other(format!(
                "Sakana billing returned status {status}"
            )));
        }
        let text = response.text().await?;
        if looks_signed_out(&text) {
            return Err(ProviderError::AuthRequired);
        }
        let mut result = ProviderFetchResult::new(snapshot_from_html(&text)?, "web");
        if let Some(payg) = payg
            && let Some(balance) = payg.join(ctx.requires_optional_usage_completeness).await
        {
            for row in balance.display_details() {
                result = result.with_display_detail(Some(row));
            }
        }
        Ok(result)
    }

    #[cfg(test)]
    fn with_billing_url(mut self, client: Client, billing_url: Url) -> Self {
        self.client = client;
        self.billing_url = billing_url;
        self
    }

    #[cfg(test)]
    fn with_api_url(mut self, client: Client, api_url: Url) -> Self {
        self.api_client = client;
        self.api_url = api_url;
        self
    }
}

fn billing_request(client: &Client, url: Url, cookie: &str) -> RequestBuilder {
    client
        .get(url)
        .header("Cookie", cookie)
        .header(
            "Accept",
            "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        )
        .header("User-Agent", USER_AGENT)
}

impl Default for SakanaProvider {
    fn default() -> Self {
        Self::new()
    }
}

fn normalize_cookie_header(raw: &str) -> Option<String> {
    normalize_cookie_pairs(strip_cookie_prefix(raw.trim()))
}

fn missing_credential() -> ProviderError {
    ProviderError::NotInstalled(MISSING_CREDENTIAL.into())
}

/// Resolve the CodexBar Sakana key, never the `SAKANA_API_KEY` used by Sakana
/// Code custom providers. A leading `Bearer ` is stripped case-insensitively.
fn resolve_sakana_key(ctx: &FetchContext) -> Option<String> {
    let key = resolve_api_key(ctx.api_key.as_deref(), CREDENTIAL_TARGET, &[API_KEY_ENV]).ok()?;
    let key = key.trim();
    let key = if key
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("bearer "))
    {
        key[7..].trim()
    } else {
        key
    };
    (!key.is_empty()).then(|| key.to_string())
}

fn api_status_error(status: StatusCode) -> ProviderError {
    match status.as_u16() {
        401 | 403 => ProviderError::Other(API_KEY_REJECTED.into()),
        429 => ProviderError::Other(API_RATE_LIMITED.into()),
        code if code >= 500 => {
            ProviderError::Other(format!("Sakana usage API is unavailable (HTTP {code})."))
        }
        code => ProviderError::Other(format!("Sakana usage API failed (HTTP {code}).")),
    }
}

fn parse_api_usage(
    body: &[u8],
    include_credits: bool,
) -> Result<ProviderFetchResult, ProviderError> {
    let value: Value =
        serde_json::from_slice(body).map_err(|_| ProviderError::Parse(API_INVALID_JSON.into()))?;
    let quota = value
        .as_object()
        .ok_or_else(|| ProviderError::Parse(API_NON_OBJECT.into()))?;
    let billing_mode = quota.get("billing_mode").and_then(Value::as_str);
    let plan = match billing_mode {
        Some("subscription") => Some("Subscription"),
        Some("subscription_then_payasyougo") => Some("Subscription, then pay-as-you-go"),
        Some("payasyougo") => Some("Pay-as-you-go"),
        Some("postpaid_invoice") => Some("Postpaid invoice"),
        _ => None,
    };
    let subscribed = matches!(
        billing_mode,
        Some("subscription" | "subscription_then_payasyougo")
    );
    let primary_window = if subscribed {
        parse_api_window(quota.get("window_usage"), 300, "5-hour")?
    } else {
        None
    };
    let weekly_window = if subscribed {
        parse_api_window(quota.get("weekly_usage"), 10080, "weekly")?
    } else {
        None
    };

    let mut balance_text = None;
    let mut details = Vec::new();
    if include_credits
        && let Some(payg) = quota.get("pay_as_you_go").filter(|value| !value.is_null())
    {
        let payg = payg.as_object().ok_or_else(|| {
            ProviderError::Parse("Sakana pay-as-you-go balance must be an object.".into())
        })?;
        let micro_usd = payg
            .get("available_amount_micro_usd")
            .and_then(parse_safe_integer)
            .ok_or_else(|| {
                ProviderError::Parse("Sakana pay-as-you-go balance is invalid.".into())
            })?;
        let text = format::usd_plain(micro_usd as f64 / 1_000_000.0);
        let row = ProviderDisplayDetail::new("payg-balance", "Balance", text.clone())
            .and_then(|row| row.with_section_title("Extra usage"));
        details.extend(row);
        balance_text = Some(text);
    }

    let mut snapshot = if let Some(primary) = primary_window {
        let mut snapshot = UsageSnapshot::new(primary);
        if let Some(weekly) = weekly_window {
            snapshot = snapshot.with_secondary(weekly);
        }
        snapshot
    } else {
        let (text, has_balance) = match &balance_text {
            Some(balance) => (balance.clone(), true),
            None => ("No usage windows".to_string(), false),
        };
        let mut snapshot = UsageSnapshot::new(
            RateWindow::informational(text)
                .hidden_on_card()
                .with_description_as_detail(),
        );
        if has_balance {
            snapshot = snapshot.with_primary_label("Balance");
        }
        if let Some(weekly) = weekly_window {
            snapshot = snapshot.with_secondary(weekly);
        }
        snapshot
    };
    if let Some(plan) = plan {
        snapshot = snapshot.with_login_method(plan);
    }
    let mut result = ProviderFetchResult::new(snapshot, "api");
    for row in details {
        result = result.with_display_detail(Some(row));
    }
    Ok(result)
}

fn parse_api_window(
    value: Option<&Value>,
    window_minutes: u32,
    label: &str,
) -> Result<Option<RateWindow>, ProviderError> {
    let Some(value) = value.filter(|value| !value.is_null()) else {
        return Ok(None);
    };
    let object = value
        .as_object()
        .ok_or_else(|| ProviderError::Parse(format!("Sakana {label} usage must be an object.")))?;
    let used_percent = object
        .get("usage_percent")
        .and_then(Value::as_f64)
        .filter(|percent| percent.is_finite() && *percent >= 0.0)
        .ok_or_else(|| {
            ProviderError::Parse(format!("Sakana {label} usage percentage is invalid."))
        })?;
    let resets_at = object
        .get("reset_at")
        .and_then(Value::as_str)
        .and_then(|raw| DateTime::parse_from_rfc3339(raw).ok())
        .map(|date| date.with_timezone(&Utc));
    Ok(Some(RateWindow::with_details(
        used_percent,
        Some(window_minutes),
        resets_at,
        None,
    )))
}

#[allow(
    clippy::cast_possible_truncation,
    reason = "the float is checked to be a whole number in 0..=2^53-1"
)]
fn parse_safe_integer(value: &Value) -> Option<u64> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    if let Some(number) = value.as_u64() {
        return (number <= MAX_SAFE_INTEGER).then_some(number);
    }
    if let Some(number) = value.as_i64() {
        return u64::try_from(number)
            .ok()
            .filter(|n| *n <= MAX_SAFE_INTEGER);
    }
    let number = value.as_f64()?;
    if number.is_finite()
        && number.fract() == 0.0
        && (0.0..=MAX_SAFE_INTEGER as f64).contains(&number)
    {
        Some(number as u64)
    } else {
        None
    }
}

fn looks_signed_out(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("sign in") || lower.contains("log in") || lower.contains("/auth/")
}

fn snapshot_from_html(text: &str) -> Result<UsageSnapshot, ProviderError> {
    let primary = extract_window(text, &["5-hour", "5 hour", "five-hour", "session"])
        .ok_or_else(|| ProviderError::Parse("Missing Sakana 5-hour quota".into()))?;
    let mut snapshot = UsageSnapshot::new(primary).with_login_method("Sakana Console");
    if let Some(weekly) = extract_window(text, &["weekly", "week"]) {
        snapshot = snapshot.with_secondary(weekly);
    }
    Ok(snapshot)
}

fn extract_window(text: &str, labels: &[&str]) -> Option<RateWindow> {
    let lower = text.to_ascii_lowercase();
    let anchor = labels
        .iter()
        .find_map(|label| lower.find(label).map(|idx| (idx, *label)))?;
    let end = text.floor_char_boundary(anchor.0 + 1400);
    let segment = &text[anchor.0..end];
    let percent = extract_percent(segment)?;
    let reset = extract_reset(segment);
    let mut window = RateWindow::with_details(
        percent,
        if anchor.1.contains("week") {
            Some(7 * 24 * 60)
        } else {
            Some(5 * 60)
        },
        reset,
        None,
    );
    if let Some(reset_text) = extract_reset_text(segment) {
        window.reset_description = Some(reset_text);
    }
    Some(window)
}

fn extract_percent(segment: &str) -> Option<f64> {
    // The flag marks JSON fields, which may hold a 0..=1 fraction; a value
    // written with a percent sign is already a percent.
    let patterns = [
        (r#"(?i)([0-9]+(?:\.[0-9]+)?)\s*%\s*(?:used|usage)?"#, false),
        (
            r#"(?i)(?:used|usage)[^0-9]{0,40}([0-9]+(?:\.[0-9]+)?)\s*%"#,
            false,
        ),
        (
            r#"(?i)"(?:usedPercent|used_percent|percent)"\s*:\s*([0-9]+(?:\.[0-9]+)?)"#,
            true,
        ),
    ];
    patterns.iter().find_map(|(pattern, may_be_fraction)| {
        Regex::new(pattern)
            .ok()?
            .captures(segment)?
            .get(1)?
            .as_str()
            .parse::<f64>()
            .ok()
            .map(|value| {
                if *may_be_fraction && value <= 1.0 {
                    value * 100.0
                } else {
                    value
                }
            })
    })
}

fn extract_reset(segment: &str) -> Option<DateTime<Utc>> {
    extract_reset_text(segment).and_then(parse_reset_date_utc)
}

fn extract_reset_text(segment: &str) -> Option<String> {
    let patterns = [
        r#"(?i)([A-Z][a-z]+ \d{1,2}, \d{4} at \d{1,2}:\d{2} [AP]M)"#,
        r#"(?i)(?:reset|renews?)[^A-Z]{0,80}([A-Z][a-z]+ \d{1,2}, \d{4} at \d{1,2}:\d{2} [AP]M)"#,
    ];
    patterns.iter().find_map(|pattern| {
        Regex::new(pattern)
            .ok()?
            .captures(segment)?
            .get(1)
            .map(|m| m.as_str().to_string())
    })
}

fn parse_reset_date_utc(raw: String) -> Option<DateTime<Utc>> {
    let formats = ["%B %e, %Y at %I:%M %p", "%B %-d, %Y at %-I:%M %p"];
    formats.iter().find_map(|format| {
        NaiveDateTime::parse_from_str(&raw, format)
            .ok()
            .map(|dt| Utc.from_utc_datetime(&dt))
    })
}

#[async_trait]
impl Provider for SakanaProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Sakana
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            // A saved manual Cookie keeps the console session in Auto; without
            // one the API key wins, then the browser session. API errors are
            // final so a rejected key never switches accounts.
            SourceMode::Auto => {
                if ctx
                    .manual_cookie_header
                    .as_deref()
                    .is_some_and(|cookie| !cookie.trim().is_empty())
                {
                    return self.fetch_web_cookie_lane(ctx).await;
                }
                if let Some(key) = resolve_sakana_key(ctx) {
                    return self.fetch_api(ctx, &key).await;
                }
                if !ctx.manual_cookie_missing {
                    return self.fetch_web_cookie_lane(ctx).await;
                }
                Err(missing_credential())
            }
            // The explicit API source uses only the key and never reads cookies.
            SourceMode::OAuth => {
                let key = resolve_sakana_key(ctx).ok_or_else(missing_credential)?;
                self.fetch_api(ctx, &key).await
            }
            SourceMode::Web => self.fetch_web_cookie_lane(ctx).await,
            SourceMode::Cli => Err(ProviderError::UnsupportedSource(ctx.source_mode)),
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth, SourceMode::Web]
    }

    fn owns_credential_lane_routing(&self) -> bool {
        true
    }
}

#[cfg(test)]
mod tests;
