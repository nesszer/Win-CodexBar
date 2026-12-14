//! Nous Portal subscription provider.
//!
//! Nous Portal issues short-lived access tokens through the Hermes Agent
//! device-code login. The Windows port reads those credentials without
//! refreshing or writing them, then projects the account endpoint into the
//! monthly subscription-credit display used by the rest of the app.

use std::collections::HashSet;

use async_trait::async_trait;
use chrono::{DateTime, Datelike, Utc};
use futures::StreamExt;
use reqwest::{Client, StatusCode};
use serde_json::{Map, Value};
use tokio::time::{Duration, timeout};

use crate::core::{
    FetchContext, NamedRateWindow, Provider, ProviderDisplayDetail, ProviderError,
    ProviderFetchResult, ProviderId, RateWindow, SourceMode, SubscriptionMetadata, UsageSnapshot,
};

const PORTAL_ACCOUNT_PATH: &str = "api/oauth/account";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);

mod credentials;

pub struct NousProvider {
    client: Client,
}

impl NousProvider {
    pub fn new() -> Self {
        Self {
            client: crate::core::credentialed_http_client_builder()
                .timeout(REQUEST_TIMEOUT)
                .build()
                .unwrap_or_else(|_| Client::new()),
        }
    }

    async fn fetch_api(
        &self,
        explicit_token: Option<&str>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let credential = credentials::resolve_credential(explicit_token)?;
        let endpoint = credential
            .portal_url
            .join(PORTAL_ACCOUNT_PATH)
            .map_err(|_| ProviderError::Parse("Nous Portal URL is invalid.".to_string()))?;
        let response = timeout(
            REQUEST_TIMEOUT,
            self.client
                .get(endpoint)
                .bearer_auth(&credential.token)
                .header("Accept", "application/json")
                .header("User-Agent", "CodexBar")
                .send(),
        )
        .await
        .map_err(|_| ProviderError::Timeout)??;

        let status = response.status();
        if status != StatusCode::OK {
            return Err(status_error(status));
        }
        if response
            .content_length()
            .is_some_and(|length| length > MAX_RESPONSE_BYTES as u64)
        {
            return Err(ProviderError::Parse(
                "Nous Portal returned an oversized response.".to_string(),
            ));
        }

        let body = read_bounded_body(response).await?;
        parse_response(&body)
    }
}

impl Default for NousProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for NousProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Nous
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => self.fetch_api(ctx.api_key.as_deref()).await,
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }

    fn supports_oauth(&self) -> bool {
        true
    }
}

fn status_error(status: StatusCode) -> ProviderError {
    match status {
        StatusCode::UNAUTHORIZED => ProviderError::OAuthExpired(
            "Nous Portal rejected the access token. Run hermes to refresh the Hermes login."
                .to_string(),
        ),
        StatusCode::FORBIDDEN => {
            ProviderError::Other("Nous Portal denied account access.".to_string())
        }
        StatusCode::TOO_MANY_REQUESTS => {
            ProviderError::Other("Nous Portal account requests are rate limited.".to_string())
        }
        status if status.is_server_error() => ProviderError::Other(format!(
            "Nous Portal API is unavailable (HTTP {}).",
            status.as_u16()
        )),
        status => ProviderError::Other(format!(
            "Nous Portal account API returned HTTP {}.",
            status.as_u16()
        )),
    }
}

async fn read_bounded_body(response: reqwest::Response) -> Result<Vec<u8>, ProviderError> {
    let mut stream = response.bytes_stream();
    let mut body = Vec::new();
    while let Some(chunk) = stream.next().await {
        append_bounded_body(&mut body, &chunk?)?;
    }
    Ok(body)
}

fn append_bounded_body(body: &mut Vec<u8>, chunk: &[u8]) -> Result<(), ProviderError> {
    if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(body.len()) {
        return Err(ProviderError::Parse(
            "Nous Portal returned an oversized response.".to_string(),
        ));
    }
    body.extend_from_slice(chunk);
    Ok(())
}

fn parse_response(body: &[u8]) -> Result<ProviderFetchResult, ProviderError> {
    let decoded: Value = serde_json::from_slice(body).map_err(|_| {
        ProviderError::Parse("Invalid Nous Portal account response: expected JSON.".to_string())
    })?;
    let root = decoded.as_object().ok_or_else(|| {
        ProviderError::Parse(
            "Invalid Nous Portal account response: expected an object.".to_string(),
        )
    })?;
    if root.get("error").is_some_and(reports_error) {
        return Err(ProviderError::Other(
            "Nous Portal account endpoint reported an error.".to_string(),
        ));
    }
    let subscription = optional_object(root.get("subscription"), "subscription")?;
    let access = optional_object(root.get("paid_service_access"), "paid_service_access")?;
    let user = optional_object(root.get("user"), "user")?;
    let organization = optional_object(root.get("organisation"), "organisation")?;

    let monthly = field_number(subscription, "monthly_credits")?;
    if monthly.is_some_and(|value| value < 0.0) {
        return Err(parse_failure("monthly_credits"));
    }
    let remaining = first_number(
        &[subscription, access],
        &["credits_remaining", "subscription_credits_remaining"],
    )?;
    let rollover = field_number(subscription, "rollover_credits")?;
    let purchased = first_number(&[Some(root), access], &["purchased_credits_remaining"])?;
    let total = field_number(access, "total_usable_credits")?;
    let windows = parse_usage_windows(root.get("usage_window"), Utc::now());
    let has_windows = windows.is_some();
    if !has_windows
        && [monthly, remaining, rollover, purchased, total]
            .iter()
            .all(Option::is_none)
    {
        return Err(parse_failure("no credit amounts"));
    }
    // Plans billed by usage windows report a zero legacy credit grant, and
    // "$0.00 left" would misread as exhausted, so the legacy rows are shown
    // only without windows or when the grant is positive.
    let shows_legacy_credits = !has_windows || monthly.is_some_and(|value| value > 0.0);
    let legacy_monthly = monthly.filter(|_| shows_legacy_credits);
    let legacy_remaining = remaining.filter(|_| shows_legacy_credits);
    let UsageWindows {
        day,
        week,
        month,
        extra,
    } = windows.unwrap_or_default();

    let renewal = optional_date(
        field(subscription, "current_period_end"),
        "current_period_end",
    )?;
    let legacy_primary = if let (Some(monthly), Some(remaining)) =
        (monthly.filter(|value| *value > 0.0), remaining)
    {
        let used = (monthly - remaining.max(0.0)).clamp(0.0, monthly);
        RateWindow::with_details(
            used / monthly * 100.0,
            RateWindow::monthly_window_minutes(renewal),
            renewal,
            None,
        )
    } else {
        RateWindow::informational(
            legacy_monthly
                .map(|value| format!("{} monthly grant", format_usd(value)))
                .or_else(|| total.map(|value| format!("{} total usable", format_usd(value))))
                .unwrap_or_else(|| "Nous Portal credits".to_string()),
        )
    };

    let plan = text(field(subscription, "plan"), "subscription.plan")?;
    let active_subscription = access
        .and_then(|value| value.get("has_active_subscription"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let login_method = plan.or_else(|| active_subscription.then(|| "Subscription".to_string()));
    let email = text(field(user, "email"), "user.email")?;
    let organization_name = text(field(organization, "name"), "organisation.name")?;

    // The day gauge is the Daily meter and takes the spec's "Daily" label. The
    // legacy primary is a monthly credit meter (or an informational grant row),
    // so it carries its own label. Upstream takes the primary from the day
    // gauge whenever usage windows exist, so with windows but no day gauge the
    // legacy row stays off the card.
    let mut usage = match day {
        Some(day) => UsageSnapshot::new(day),
        None if has_windows => UsageSnapshot::new(legacy_primary.hidden_on_card())
            .with_primary_label("Monthly credits"),
        None => UsageSnapshot::new(legacy_primary).with_primary_label("Monthly credits"),
    };
    if let Some(week) = week {
        usage = usage.with_secondary(week);
    }
    if let Some(month) = month {
        usage = usage.with_tertiary(month);
    }
    usage.extra_rate_windows = extra;
    if let Some(plan) = login_method {
        usage = usage.with_login_method(plan);
    }
    if let Some(email) = email {
        usage = usage.with_email(email);
    }
    if let Some(organization) = organization_name {
        usage = usage.with_organization(organization);
    }
    if renewal.is_some() {
        usage = usage.with_subscription(Some(SubscriptionMetadata::new(None, None, renewal)));
    }

    let mut result = ProviderFetchResult::new(usage, "api");
    if let Some(remaining) = legacy_remaining {
        let remaining = remaining.max(0.0);
        let detail = ProviderDisplayDetail::new(
            "subscription-credits",
            "Subscription credits",
            monthly
                .filter(|value| *value > 0.0)
                .map(|monthly| format!("{} of {} left", format_usd(remaining), format_usd(monthly)))
                .unwrap_or_else(|| format!("{} left", format_usd(remaining))),
        );
        let detail = if let Some(monthly) = monthly.filter(|value| *value > 0.0) {
            let used = (monthly - remaining).clamp(0.0, monthly);
            detail.and_then(|row| row.with_progress(used, monthly))
        } else {
            detail
        };
        result = result.with_display_detail(detail);
    } else if let Some(monthly) = legacy_monthly {
        result = result.with_display_detail(ProviderDisplayDetail::new(
            "monthly-grant",
            "Monthly grant",
            format_usd(monthly),
        ));
    }
    if let Some(rollover) = rollover.filter(|value| *value > 0.0) {
        result = result.with_display_detail(ProviderDisplayDetail::new(
            "rollover-credits",
            "Rollover credits",
            format_usd(rollover),
        ));
    }
    if let Some(renewal) = renewal {
        result = result.with_display_detail(ProviderDisplayDetail::new(
            "renewal",
            "Renews",
            format_month_day(renewal),
        ));
    }
    if let Some(purchased) = purchased {
        result = result.with_display_detail(ProviderDisplayDetail::new(
            "top-up-credits",
            "Top-up credits",
            format_usd(purchased),
        ));
    }
    if let Some(total) = total {
        result = result.with_display_detail(ProviderDisplayDetail::new(
            "total-usable",
            "Total usable",
            format_usd(total),
        ));
    }
    Ok(result)
}

/// Subscription allowance gauges from `usage_window.gauges`. The rules follow
/// Hermes Agent (agent/usage_gauges.py): `used_bp` is an integer from 0 to
/// 10000 (basis points), `scope` is `all` or `top_tier`, and an entry with an
/// unknown scope, a repeated id or a bad percent is dropped rather than failing
/// the whole account.
#[derive(Default)]
struct UsageWindows {
    day: Option<RateWindow>,
    week: Option<RateWindow>,
    month: Option<RateWindow>,
    extra: Vec<NamedRateWindow>,
}

/// Largest reset lead accepted from a gauge: one year plus a day.
const MAX_GAUGE_RESET_LEAD_MS: i64 = 366 * 86_400_000;

/// Longest gauge id kept, so `nous-{id}` fits the 64-character window id.
const MAX_GAUGE_ID_CHARS: usize = 64 - "nous-".len();

fn parse_usage_windows(value: Option<&Value>, now: DateTime<Utc>) -> Option<UsageWindows> {
    let gauges = value?.as_object()?.get("gauges")?.as_array()?;
    let latest_reset_ms = now.timestamp_millis() + MAX_GAUGE_RESET_LEAD_MS;
    let mut windows = UsageWindows::default();
    let mut seen = HashSet::new();
    for item in gauges {
        let Some(gauge) = item.as_object() else {
            continue;
        };
        let Some(id) = gauge
            .get("id")
            .and_then(Value::as_str)
            .map(str::trim)
            // The id doubles as the row title and, prefixed, as a 64-char window
            // id: control characters would reach the terminal, and a longer id
            // would be cut into another gauge's identity.
            .filter(|id| {
                !id.is_empty()
                    && id.chars().count() <= MAX_GAUGE_ID_CHARS
                    && !id.chars().any(char::is_control)
            })
        else {
            continue;
        };
        let scope = gauge.get("scope").and_then(Value::as_str);
        if seen.contains(id) || !matches!(scope, Some("all" | "top_tier")) {
            continue;
        }
        let Some(used_bp) = gauge
            .get("used_bp")
            .and_then(integer_value)
            .filter(|bp| (0..=10_000_i64).contains(bp))
        else {
            continue;
        };
        seen.insert(id.to_string());
        let resets_at = gauge
            .get("resets_at_ms")
            .and_then(integer_value)
            .filter(|ms| *ms > 0 && *ms <= latest_reset_ms)
            .and_then(DateTime::<Utc>::from_timestamp_millis);
        let window_minutes = match id {
            "day" => Some(1_440),
            "week" => Some(10_080),
            "month" => Some(43_200),
            _ => None,
        };
        let window =
            RateWindow::with_details(used_bp as f64 / 100.0, window_minutes, resets_at, None);
        match (scope, id) {
            (Some("all"), "day") => windows.day = Some(window),
            (Some("all"), "week") => windows.week = Some(window),
            (Some("all"), "month") => windows.month = Some(window),
            _ => {
                let title = if id == "top_tier" {
                    "Large models (monthly)".to_string()
                } else {
                    gauge
                        .get("label")
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|label| {
                            !label.is_empty()
                                && label.chars().count() <= 256
                                && !label.chars().any(char::is_control)
                        })
                        .unwrap_or(id)
                        .to_string()
                };
                let window_id = format!("nous-{id}");
                windows
                    .extra
                    .push(NamedRateWindow::new(window_id, title, window));
            }
        }
    }
    let usable = windows.day.is_some()
        || windows.week.is_some()
        || windows.month.is_some()
        || !windows.extra.is_empty();
    usable.then_some(windows)
}

/// JSON number as an integer, matching JavaScript's `Number.isInteger`.
#[allow(
    clippy::cast_possible_truncation,
    reason = "the value is finite, integral and within ±2^53, so the cast is exact"
)]
fn integer_value(value: &Value) -> Option<i64> {
    let number = value.as_f64()?;
    (number.is_finite() && number.fract() == 0.0 && number.abs() <= 9_007_199_254_740_991.0)
        .then_some(number as i64)
}

/// Numeric value of one field on an optional object; the name appears once.
fn field_number(
    object: Option<&Map<String, Value>>,
    name: &str,
) -> Result<Option<f64>, ProviderError> {
    number(object.and_then(|object| object.get(name)), name)
}

/// Read one field from an optional object; the name appears once per call.
fn field<'a>(object: Option<&'a Map<String, Value>>, name: &str) -> Option<&'a Value> {
    object.and_then(|object| object.get(name))
}

/// First numeric value found for any of `names`, scanned across the
/// response dialects in `sources` order. `sources` names the dialect
/// objects; `names` the per-dialect field names — a rename between
/// dialects stays explicit here.
fn first_number(
    sources: &[Option<&Map<String, Value>>],
    names: &[&str],
) -> Result<Option<f64>, ProviderError> {
    for source in sources.iter().flatten() {
        for name in names {
            if let Some(value) = source.get(*name) {
                return number(Some(value), name);
            }
        }
    }
    Ok(None)
}

fn optional_object<'a>(
    value: Option<&'a Value>,
    field: &str,
) -> Result<Option<&'a Map<String, Value>>, ProviderError> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(value) => value
            .as_object()
            .map(Some)
            .ok_or_else(|| parse_failure(field)),
    }
}

fn number(value: Option<&Value>, field: &str) -> Result<Option<f64>, ProviderError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let parsed = match value {
        Value::Number(value) => value.as_f64(),
        Value::String(value) => value.trim().parse::<f64>().ok(),
        _ => None,
    };
    parsed
        .filter(|value| value.is_finite())
        .map(Some)
        .ok_or_else(|| parse_failure(field))
}

fn optional_date(
    value: Option<&Value>,
    field: &str,
) -> Result<Option<DateTime<Utc>>, ProviderError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let raw = value.as_str().ok_or_else(|| parse_failure(field))?;
    credentials::parse_iso(raw)
        .map(Some)
        .ok_or_else(|| parse_failure(field))
}

fn text(value: Option<&Value>, field: &str) -> Result<Option<String>, ProviderError> {
    let Some(value) = value else {
        return Ok(None);
    };
    if value.is_null() {
        return Ok(None);
    }
    let Some(value) = value
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };
    if value.chars().count() > 256 || value.chars().any(char::is_control) {
        return Err(parse_failure(field));
    }
    Ok(Some(value.to_string()))
}

/// Pinned error-field policy, matching the upstream Hermes plugin's
/// JavaScript `if (root.error)` check (Plugins/nous.js in the 0.61.0 port):
/// an error is reported exactly when the field is a non-empty object/array
/// or a non-empty string. Booleans, numbers (including 0), empty strings,
/// and empty arrays are treated as "no error" — the portal never reports
/// errors through numeric or boolean fields, so treating them as truthy
/// here would only manufacture failures the API does not send.
fn reports_error(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) | Value::Number(_) => false,
        Value::String(value) => !value.is_empty(),
        Value::Array(value) => !value.is_empty(),
        Value::Object(value) => !value.is_empty(),
    }
}

fn format_usd(value: f64) -> String {
    let value = value.max(0.0);
    let prefix = "$";
    if value.abs() < 100.0 {
        format!("{prefix}{value:.2}")
    } else {
        format!("{prefix}{value:.0}")
    }
}

fn format_month_day(value: DateTime<Utc>) -> String {
    format!("{} {}", value.format("%b"), value.day())
}

fn parse_failure(field: impl Into<String>) -> ProviderError {
    ProviderError::Parse(format!(
        "Invalid Nous Portal account response: {}",
        field.into()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::fs;
    use std::path::Path;
    use tempfile::tempdir;

    use credentials::{
        ACCESS_TOKEN_ENV, HERMES_HOME_ENV, PORTAL_URL_ENVS, parse_auth_file,
        resolve_credential_from, resolve_portal_url,
    };

    fn environment(entries: &[(&str, &str)]) -> HashMap<String, String> {
        entries
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect()
    }

    fn success_payload() -> Value {
        serde_json::json!({
            "subscription": {
                "monthly_credits": 70,
                "credits_remaining": 61.5,
                "rollover_credits": 2,
                "current_period_end": "2026-10-18T12:00:00Z",
                "plan": "Pro"
            },
            "paid_service_access": {
                "subscription_credits_remaining": 61.5,
                "purchased_credits_remaining": 4.25,
                "total_usable_credits": 67.75,
                "has_active_subscription": true
            },
            "purchased_credits_remaining": 4.25,
            "user": {"email": "user@example.com"},
            "organisation": {"name": "Nous Research"},
            "secret": "must never appear in display data"
        })
    }

    #[test]
    fn success_payload_maps_monthly_credits_identity_and_details() {
        let result = parse_response(&serde_json::to_vec(&success_payload()).unwrap()).unwrap();
        assert_eq!(result.source_label, "api");
        assert!((result.usage.primary.used_percent - 12.142857).abs() < 0.001);
        assert_eq!(
            result
                .usage
                .primary
                .resets_at
                .map(|value| value.to_rfc3339()),
            Some("2026-10-18T12:00:00+00:00".to_string())
        );
        assert_eq!(
            result.usage.account_email.as_deref(),
            Some("user@example.com")
        );
        assert_eq!(
            result.usage.account_organization.as_deref(),
            Some("Nous Research")
        );
        assert_eq!(result.usage.login_method.as_deref(), Some("Pro"));
        assert_eq!(
            result
                .usage
                .subscription
                .as_ref()
                .and_then(|value| value.renews_at),
            result.usage.primary.resets_at
        );
        let details: Vec<_> = result.display_details().iter().collect();
        assert!(details.iter().any(|detail| {
            detail.id() == "subscription-credits"
                && detail.value().contains("$61.50")
                && detail.value().contains("$70.00")
        }));
        assert!(details.iter().any(|detail| detail.id() == "top-up-credits"));
        assert!(details.iter().any(|detail| detail.id() == "total-usable"));
        assert!(
            details
                .iter()
                .all(|detail| !detail.value().contains("must never appear"))
        );
    }

    #[test]
    fn fallback_credit_locations_and_informational_primary_are_supported() {
        let payload = serde_json::json!({
            "subscription": {"monthly_credits": 0},
            "paid_service_access": {
                "subscription_credits_remaining": 0,
                "purchased_credits_remaining": 3,
                "total_usable_credits": 3
            }
        });
        let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert!(result.usage.primary.is_informational);
        assert!(
            result
                .display_details()
                .iter()
                .any(|detail| detail.id() == "top-up-credits")
        );
    }

    #[test]
    fn balance_rows_match_the_declared_balance_detail_ids() {
        // Credits-only account from upstream #4314: no monthly meter, and the
        // reported total usable balance is the tooltip balance.
        let credits_only = serde_json::json!({
            "subscription": null,
            "purchased_credits_remaining": 6.76,
            "paid_service_access": {
                "has_active_subscription": false,
                "total_usable_credits": 6.76
            }
        });
        let result = parse_response(&serde_json::to_vec(&credits_only).unwrap()).unwrap();
        assert!(result.usage.primary.is_informational);
        let total = result
            .display_details()
            .iter()
            .find(|detail| detail.id() == "total-usable")
            .expect("total usable row");
        assert_eq!((total.id(), total.value()), ("total-usable", "$6.76"));

        // Top-up credits without a total still carries the balance row the
        // tooltip falls back to.
        let top_up_only = serde_json::json!({
            "subscription": null,
            "purchased_credits_remaining": 6.76
        });
        let result = parse_response(&serde_json::to_vec(&top_up_only).unwrap()).unwrap();
        assert!(result.usage.primary.is_informational);
        let top_up = result
            .display_details()
            .iter()
            .find(|detail| detail.id() == "top-up-credits")
            .expect("top-up row");
        assert_eq!(top_up.value(), "$6.76");
    }

    #[test]
    fn malformed_credit_fields_fail_closed_without_echoing_payload() {
        for payload in [
            serde_json::json!({"subscription": {"monthly_credits": "nope"}}),
            serde_json::json!({"subscription": {"monthly_credits": -1}}),
            serde_json::json!({"subscription": {"current_period_end": 42}, "purchased_credits_remaining": 1}),
            serde_json::json!({"subscription": {}, "paid_service_access": {}}),
        ] {
            let error = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap_err();
            assert!(matches!(error, ProviderError::Parse(_)));
            assert!(!error.to_string().contains("nope"));
        }
    }

    /// Gauge resets are relative to now, so the reset assertions stay meaningful.
    fn windows_account() -> Value {
        let now = Utc::now().timestamp_millis();
        serde_json::json!({
            "subscription": {
                "plan": "Ultra", "tier": 9, "monthly_credits": 0, "credits_remaining": 0,
                "rollover_credits": 0, "current_period_end": "2026-12-31T23:57:39.000Z"
            },
            "purchased_credits_remaining": 2.5,
            "paid_service_access": {"has_active_subscription": true, "total_usable_credits": 2.5},
            "usage_window": {
                "gauges": [
                    {"id": "day", "scope": "all", "label": "Today", "used_bp": 8, "resets_at_ms": now + 6 * 3_600_000},
                    {"id": "week", "scope": "all", "label": "This week", "used_bp": 3915, "resets_at_ms": now + 3 * 86_400_000},
                    {"id": "month", "scope": "all", "label": "This month", "used_bp": 4041, "resets_at_ms": now + 20 * 86_400_000}
                ],
                "day_used_bp": 8, "week_used_bp": 3915, "month_used_bp": 4041
            }
        })
    }

    #[test]
    fn gauge_ids_with_control_characters_or_over_the_window_id_budget_are_dropped() {
        let now = Utc::now();
        let long_a = format!("{}x", "a".repeat(59));
        let long_b = format!("{}y", "a".repeat(59));
        let fits = "b".repeat(59);
        let value = serde_json::json!({"gauges": [
            {"id": "bad\u{1b}[2Jname", "scope": "top_tier", "used_bp": 10},
            {"id": long_a, "scope": "top_tier", "used_bp": 20},
            {"id": long_b, "scope": "top_tier", "used_bp": 30},
            {"id": fits, "scope": "top_tier", "used_bp": 40}
        ]});
        let windows = parse_usage_windows(Some(&value), now).expect("one usable gauge");
        let ids: Vec<&str> = windows
            .extra
            .iter()
            .map(|named| named.id.as_str())
            .collect();
        assert_eq!(ids, vec![format!("nous-{fits}").as_str()]);
        assert_eq!(windows.extra[0].title, fits);
    }

    #[test]
    fn gauge_reset_more_than_a_year_ahead_is_dropped() {
        let now = Utc::now();
        let too_far = now.timestamp_millis() + MAX_GAUGE_RESET_LEAD_MS + 60_000;
        let value = serde_json::json!({"gauges": [
            {"id": "day", "scope": "all", "used_bp": 8, "resets_at_ms": too_far}
        ]});
        let windows = parse_usage_windows(Some(&value), now).expect("day gauge");
        assert!(windows.day.expect("day gauge").resets_at.is_none());
    }

    #[test]
    fn legacy_primary_keeps_its_monthly_label_without_a_day_gauge() {
        let mut payload = windows_account();
        payload["subscription"]["monthly_credits"] = serde_json::json!(20);
        payload["subscription"]["credits_remaining"] = serde_json::json!(5);
        payload["usage_window"]["gauges"] = serde_json::json!([
            {"id": "week", "scope": "all", "used_bp": 3915, "resets_at_ms": Utc::now().timestamp_millis() + 86_400_000}
        ]);
        let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert!((result.usage.primary.used_percent - 75.0).abs() < 0.001);
        assert_eq!(
            result.usage.primary_label.as_deref(),
            Some("Monthly credits")
        );
        // Upstream takes the primary from the day gauge once windows exist.
        assert!(result.usage.primary.hidden_on_card);
    }

    #[test]
    fn zero_grant_with_week_only_gauge_keeps_the_legacy_row_off_the_card() {
        let mut payload = windows_account();
        payload["usage_window"]["gauges"] = serde_json::json!([
            {"id": "week", "scope": "all", "used_bp": 3915, "resets_at_ms": Utc::now().timestamp_millis() + 86_400_000}
        ]);
        let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert!(result.usage.primary.hidden_on_card);
        assert!(result.usage.secondary.is_some());
    }

    #[test]
    fn legacy_primary_stays_on_the_card_without_usage_windows() {
        let mut payload = windows_account();
        payload["subscription"]["monthly_credits"] = serde_json::json!(20);
        payload["subscription"]["credits_remaining"] = serde_json::json!(5);
        payload["usage_window"] = serde_json::Value::Null;
        let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert!(!result.usage.primary.hidden_on_card);
    }

    #[test]
    fn usage_windows_map_to_daily_weekly_and_monthly_meters() {
        let result = parse_response(&serde_json::to_vec(&windows_account()).unwrap()).unwrap();
        let usage = &result.usage;
        assert!((usage.primary.used_percent - 0.08).abs() < 0.001);
        assert_eq!(usage.primary.window_minutes, Some(1_440));
        let day_reset_ms = usage
            .primary
            .resets_at
            .expect("day reset")
            .timestamp_millis();
        assert!(day_reset_ms > Utc::now().timestamp_millis());
        assert!(day_reset_ms <= Utc::now().timestamp_millis() + 6 * 3_600_000);
        // The day gauge is the Daily meter, so the spec's Daily label applies.
        let meta = ProviderId::Nous.metadata();
        assert_eq!(meta.session_label, "Daily");
        assert_eq!(meta.weekly_label, "Weekly");
        assert_eq!(meta.tertiary_label_key, Some("ProviderLabelMonthly"));
        assert!(usage.primary_label.is_none());
        let week = usage.secondary.as_ref().expect("weekly meter");
        assert!((week.used_percent - 39.15).abs() < 0.001);
        assert_eq!(week.window_minutes, Some(10_080));
        let month = usage.tertiary.as_ref().expect("monthly meter");
        assert!((month.used_percent - 40.41).abs() < 0.001);
        assert_eq!(month.window_minutes, Some(43_200));
        assert!(usage.extra_rate_windows.is_empty());
        assert_eq!(usage.login_method.as_deref(), Some("Ultra"));
        let details: Vec<_> = result.display_details().iter().collect();
        // The zero legacy grant is not shown as "$0.00 left"; top-up credits stay.
        assert!(
            !details
                .iter()
                .any(|detail| detail.id() == "subscription-credits"
                    || detail.id() == "monthly-grant")
        );
        assert!(
            details
                .iter()
                .any(|detail| detail.id() == "top-up-credits" && detail.value() == "$2.50")
        );
        assert!(details.iter().any(|detail| detail.id() == "renewal"));
    }

    #[test]
    fn usage_window_gauges_follow_hermes_parsing_rules() {
        let payload = serde_json::json!({
            "subscription": {"plan": "Plus", "monthly_credits": 0, "credits_remaining": 0},
            "usage_window": {"gauges": [
                {"id": "day", "scope": "all", "used_bp": 10000},
                {"id": "day", "scope": "all", "used_bp": 5},
                {"id": "week", "scope": "all", "used_bp": 12.5},
                {"id": "month", "scope": "workspace", "used_bp": 10},
                {"id": "month", "scope": "all", "used_bp": 10001},
                {"id": "top_tier", "scope": "top_tier", "label": "Large models", "used_bp": 2500, "resets_at_ms": 1798761459000_i64},
                "bad"
            ]}
        });
        let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
        let usage = &result.usage;
        assert_eq!(usage.primary.used_percent, 100.0);
        assert!(usage.primary.resets_at.is_none());
        assert!(usage.secondary.is_none());
        assert!(usage.tertiary.is_none());
        let lanes: Vec<_> = usage
            .extra_rate_windows
            .iter()
            .map(|lane| {
                (
                    lane.id.as_str(),
                    lane.title.as_str(),
                    lane.window.used_percent,
                )
            })
            .collect();
        assert_eq!(
            lanes,
            vec![("nous-top_tier", "Large models (monthly)", 25.0)]
        );
        let details: Vec<_> = result.display_details().iter().collect();
        assert!(details.is_empty());
    }

    #[test]
    fn unusable_usage_windows_fall_back_to_legacy_credits() {
        for usage_window in [
            serde_json::json!(null),
            serde_json::json!({"gauges": []}),
            serde_json::json!({"gauges": [{"id": "day", "scope": "other", "used_bp": 5}]}),
        ] {
            let mut payload = success_payload();
            payload["usage_window"] = usage_window;
            let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
            assert!((result.usage.primary.used_percent - 12.142857).abs() < 0.001);
            assert!(result.usage.secondary.is_none());
            assert!(result.usage.extra_rate_windows.is_empty());
            assert!(
                result
                    .display_details()
                    .iter()
                    .any(|detail| detail.id() == "subscription-credits")
            );
        }
    }

    #[test]
    fn error_field_is_reported_only_for_meaningful_shapes() {
        // Reported: non-empty string, non-empty array, non-empty object.
        for payload in [
            serde_json::json!({"error": "invalid token"}),
            serde_json::json!({"error": ["details"]}),
            serde_json::json!({"error": {"code": 7}}),
        ] {
            let error = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap_err();
            assert!(
                error.to_string().contains("reported an error"),
                "shape {:?} must report an error",
                payload
            );
        }
        // Not reported: null, false, empty string, empty array, empty
        // object, zero. The portal reports errors via a truthy `error` field
        // (upstream Hermes plugin `if (root.error)`), so these shapes mean
        // "no error here".
        for payload in [
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": null}),
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": false}),
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": true}),
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": ""}),
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": []}),
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": {}}),
            serde_json::json!({"subscription": {"monthly_credits": 1}, "error": 0}),
        ] {
            let result = parse_response(&serde_json::to_vec(&payload).unwrap()).unwrap();
            assert_eq!(result.source_label, "api");
        }
    }

    #[test]
    fn endpoint_errors_are_classified_without_response_body() {
        assert!(matches!(
            status_error(StatusCode::UNAUTHORIZED),
            ProviderError::OAuthExpired(_)
        ));
        assert!(
            status_error(StatusCode::FORBIDDEN)
                .to_string()
                .contains("denied")
        );
        assert!(
            status_error(StatusCode::TOO_MANY_REQUESTS)
                .to_string()
                .contains("rate limited")
        );
        assert!(
            status_error(StatusCode::INTERNAL_SERVER_ERROR)
                .to_string()
                .contains("unavailable")
        );
        assert!(
            status_error(StatusCode::BAD_REQUEST)
                .to_string()
                .contains("HTTP 400")
        );
    }

    #[test]
    fn streaming_response_cap_rejects_oversized_chunk_without_content_length() {
        let mut body = vec![0_u8; MAX_RESPONSE_BYTES];
        assert!(append_bounded_body(&mut body, &[0]).is_err());
    }

    #[test]
    fn auth_file_supports_hermes_provider_state_and_custom_home() {
        let dir = tempdir().unwrap();
        let auth = dir.path().join("auth.json");
        fs::write(
            &auth,
            r#"{"providers":{"nous":{"access_token":"token-value","portal_base_url":"https://api.nousresearch.com","expires_at":"2099-01-01T00:00:00Z"}}}"#,
        )
        .unwrap();
        let env = environment(&[(HERMES_HOME_ENV, dir.path().to_str().unwrap())]);
        let credential =
            resolve_credential_from(None, &env, Path::new("C:\\unused"), Utc::now()).unwrap();
        assert_eq!(credential.token, "token-value");
        assert_eq!(
            credential.portal_url.host_str(),
            Some("api.nousresearch.com")
        );
    }

    #[test]
    fn credential_pool_uses_agent_expiry_then_access_expiry_then_priority() {
        let payload = serde_json::json!({
            "credential_pool": {
                "nous": [
                    {"access_token": "first", "agent_key_expires_at": "2026-10-01T00:00:00Z", "expires_at": "2026-12-01T00:00:00Z", "priority": 0},
                    {"access_token": "second", "agent_key_expires_at": "2026-11-01T00:00:00Z", "expires_at": "2026-10-01T00:00:00Z", "priority": 10},
                    {"access_token": "third", "agent_key_expires_at": "2026-11-01T00:00:00Z", "expires_at": "2026-10-01T00:00:00Z", "priority": 1}
                ]
            }
        });
        let stored = parse_auth_file(&serde_json::to_vec(&payload).unwrap()).unwrap();
        assert_eq!(stored.token, "third");
    }

    #[test]
    fn explicit_hermes_home_is_exclusive_and_expired_tokens_fail_closed() {
        let fallback = tempdir().unwrap();
        let custom = tempdir().unwrap();
        fs::create_dir_all(fallback.path().join(".hermes")).unwrap();
        fs::write(
            fallback.path().join(".hermes").join("auth.json"),
            r#"{"access_token":"fallback"}"#,
        )
        .unwrap();
        fs::write(
            custom.path().join("auth.json"),
            r#"{"access_token":"expired","expires_at":"2020-01-01T00:00:00Z"}"#,
        )
        .unwrap();
        let env = environment(&[
            (HERMES_HOME_ENV, custom.path().to_str().unwrap()),
            ("HOME", fallback.path().to_str().unwrap()),
        ]);
        assert!(matches!(
            resolve_credential_from(None, &env, fallback.path(), Utc::now()),
            Err(ProviderError::OAuthExpired(_))
        ));
    }

    #[test]
    fn portal_origin_requires_https_and_trusts_only_nousresearch_stored_hosts() {
        let empty = HashMap::new();
        let trusted = resolve_portal_url(&empty, Some("https://api.nousresearch.com/"));
        assert_eq!(trusted.host_str(), Some("api.nousresearch.com"));
        let untrusted = resolve_portal_url(&empty, Some("https://evil.example"));
        assert_eq!(untrusted.host_str(), Some("portal.nousresearch.com"));
        let invalid_env = environment(&[(PORTAL_URL_ENVS[0], "http://localhost:1234")]);
        let defaulted = resolve_portal_url(&invalid_env, None);
        assert_eq!(defaulted.host_str(), Some("portal.nousresearch.com"));
        let env = environment(&[(PORTAL_URL_ENVS[0], "https://localhost:1234")]);
        let overridden = resolve_portal_url(&env, None);
        assert_eq!(overridden.host_str(), Some("localhost"));
    }

    #[test]
    fn jwt_expiry_is_read_only_and_environment_override_wins() {
        use base64::Engine;

        let header = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"alg":"none"}"#);
        let payload =
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(br#"{"exp":1893456000}"#);
        let token = format!("{header}.{payload}.signature");
        let env = environment(&[(ACCESS_TOKEN_ENV, &token)]);
        let credential =
            resolve_credential_from(None, &env, Path::new("C:\\unused"), Utc::now()).unwrap();
        assert_eq!(credential.token, token);
    }
}
