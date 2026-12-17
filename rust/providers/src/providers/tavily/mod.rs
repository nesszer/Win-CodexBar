//! Tavily API usage provider.
//!
//! Fetches account plan, API key, and pay-as-you-go credit usage from
//! `GET https://api.tavily.com/usage` with bearer authentication.
//!
//! Ported from upstream CodexBar v0.74.1 (`Resources/Plugins/tavily.js`).

use async_trait::async_trait;
use reqwest::Client;
use serde_json::Value;

use super::format;
use crate::core::{
    FetchContext, Provider, ProviderDisplayDetail, ProviderError, ProviderFetchResult, ProviderId,
    ProviderMetadata, ProviderStateKind, RateWindow, SourceMode, UsageSnapshot,
};
use crate::providers::read_bounded_response;

const USAGE_URL: &str = "https://api.tavily.com/usage";
const CREDENTIAL_TARGET: &str = "codexbar-tavily";
pub const API_KEY_ENV: &str = crate::provider_config::defaults::TAVILY_API_KEY_ENV;
const MAX_RESPONSE_BYTES: usize = 256 * 1024;
const REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);

pub struct TavilyProvider {
    metadata: ProviderMetadata,
    client: Option<Client>,
    usage_url: String,
}

impl TavilyProvider {
    pub fn new() -> Self {
        Self::with_usage_url(USAGE_URL)
    }

    fn with_usage_url(usage_url: &str) -> Self {
        Self {
            usage_url: usage_url.to_owned(),
            metadata: ProviderMetadata {
                id: ProviderId::Tavily,
                display_name: "Tavily",
                session_label: "Plan credits",
                weekly_label: "API key",
                supports_opus: false,
                supports_credits: false,
                default_enabled: false,
                is_primary: false,
                dashboard_url: Some("https://app.tavily.com"),
                status_page_url: None,
                tertiary_label_key: None,
            },
            client: crate::core::credentialed_http_client_builder()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(REQUEST_TIMEOUT)
                .build()
                .ok(),
        }
    }

    async fn fetch_usage_impl(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let client = self.client.as_ref().ok_or_else(|| {
            ProviderError::Other("Could not create a secure Tavily HTTP client.".into())
        })?;
        let key = crate::providers::resolve_api_key(
            ctx.api_key.as_deref(),
            CREDENTIAL_TARGET,
            &[API_KEY_ENV],
        )?;

        let response = client
            .get(&self.usage_url)
            .bearer_auth(&key)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await?;

        check_status(response.status().as_u16())?;

        let body = read_bounded_response(response, MAX_RESPONSE_BYTES)
            .await
            .map_err(|_| ProviderError::Parse("Failed to read Tavily response.".into()))?;

        let data: Value = serde_json::from_slice(&body).map_err(|_| unrecognized())?;

        let parsed = parse_usage(&data)?;
        let usage = parsed.usage;
        let mut result = ProviderFetchResult::new(usage, "api");
        for detail in parsed.details {
            result = result.with_display_detail(Some(detail));
        }
        Ok(result)
    }
}

impl Default for TavilyProvider {
    fn default() -> Self {
        Self::new()
    }
}

#[async_trait]
impl Provider for TavilyProvider {
    fn id(&self) -> ProviderId {
        ProviderId::Tavily
    }

    fn metadata(&self) -> &ProviderMetadata {
        &self.metadata
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::OAuth => self.fetch_usage_impl(ctx).await,
            SourceMode::Web | SourceMode::Cli => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::OAuth]
    }

    fn error_state_kind(&self, error: &ProviderError) -> ProviderStateKind {
        match error {
            ProviderError::Other(message) if *message == status_message(401) => {
                ProviderStateKind::ExpiredSession
            }
            _ => error.state_kind(),
        }
    }
}

/// Upstream `ctx.fail.*` category for a non-200 `/usage` response.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StatusFailure {
    AuthenticationExpired,
    PermissionDenied,
    RateLimited,
    ProviderUnavailable,
    ApiFailure,
}

fn classify_status(status: u16) -> Option<StatusFailure> {
    match status {
        200 => None,
        401 => Some(StatusFailure::AuthenticationExpired),
        403 => Some(StatusFailure::PermissionDenied),
        429 => Some(StatusFailure::RateLimited),
        500.. => Some(StatusFailure::ProviderUnavailable),
        _ => Some(StatusFailure::ApiFailure),
    }
}

fn status_message(status: u16) -> String {
    format!("Tavily returned HTTP {}.", status)
}

fn check_status(status: u16) -> Result<(), ProviderError> {
    match classify_status(status) {
        None => Ok(()),
        Some(_) => Err(ProviderError::Other(status_message(status))),
    }
}

#[derive(Debug, Clone)]
struct ParsedUsage {
    usage: UsageSnapshot,
    details: Vec<ProviderDisplayDetail>,
}

const UNRECOGNIZED: &str = "Tavily returned an unrecognized credit usage response.";

fn unrecognized() -> ProviderError {
    ProviderError::Other(UNRECOGNIZED.into())
}

/// Upstream `count`: a non-negative safe integer.
fn count(value: Option<&Value>) -> Result<u64, ProviderError> {
    const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;
    let Some(Value::Number(n)) = value else {
        return Err(unrecognized());
    };
    if let Some(v) = n.as_u64() {
        return if v <= MAX_SAFE_INTEGER {
            Ok(v)
        } else {
            Err(unrecognized())
        };
    }
    match n.as_f64() {
        // JSON like `5.0` is still a safe integer to JavaScript.
        Some(f) if f.fract() == 0.0 && (0.0..=MAX_SAFE_INTEGER as f64).contains(&f) => {
            // `+ 0.0` turns -0 into 0.
            format!("{:.0}", f + 0.0)
                .parse()
                .map_err(|_| unrecognized())
        }
        _ => Err(unrecognized()),
    }
}

fn credits(value: u64) -> String {
    format!("{} credits", format::number(value as f64, 0))
}

/// The cap a section reports against.
#[derive(Clone, Copy)]
enum Cap {
    /// A finite cap: Limit and Remaining rows.
    Finite(u64),
    /// A null API-key limit: Limit reads "Unlimited", no Remaining row.
    Unlimited,
    /// A null pay-as-you-go limit: no Limit or Remaining row, only Used.
    Unspecified,
}

/// One titled section: Used, then Limit and Remaining only for a finite cap
/// (or Limit "Unlimited" for an unlimited cap).
fn section(details: &mut Vec<ProviderDisplayDetail>, id: &str, title: &str, usage: u64, cap: Cap) {
    let mut rows = vec![("used", "Used", credits(usage))];
    match cap {
        Cap::Finite(cap) => {
            rows.push(("limit", "Limit", credits(cap)));
            rows.push(("remaining", "Remaining", credits(cap.saturating_sub(usage))));
        }
        Cap::Unlimited => rows.push(("limit", "Limit", "Unlimited".to_string())),
        Cap::Unspecified => {}
    }
    for (suffix, label, value) in rows {
        if let Some(detail) = ProviderDisplayDetail::new(format!("{id}-{suffix}"), label, value)
            .and_then(|d| d.with_section_title(title))
        {
            details.push(detail);
        }
    }
}

fn parse_usage(payload: &Value) -> Result<ParsedUsage, ProviderError> {
    let data = payload.as_object().ok_or_else(unrecognized)?;
    let account = data
        .get("account")
        .and_then(Value::as_object)
        .ok_or_else(unrecognized)?;
    let key = data
        .get("key")
        .and_then(Value::as_object)
        .ok_or_else(unrecognized)?;

    let used = count(account.get("plan_usage"))?;
    let limit = count(account.get("plan_limit"))?;
    let key_used = count(key.get("usage"))?;
    let key_limit = match key.get("limit") {
        Some(Value::Null) => None,
        other => Some(count(other)?),
    };

    let mut details = Vec::new();
    section(
        &mut details,
        "account-plan",
        "Account plan",
        used,
        Cap::Finite(limit),
    );
    section(
        &mut details,
        "api-key",
        "API key",
        key_used,
        key_limit.map_or(Cap::Unlimited, Cap::Finite),
    );
    if account.contains_key("paygo_usage") || account.contains_key("paygo_limit") {
        let paygo_used = count(account.get("paygo_usage"))?;
        let paygo_limit = match account.get("paygo_limit") {
            Some(Value::Null) => None,
            other => Some(count(other)?),
        };
        section(
            &mut details,
            "paygo",
            "Pay as you go",
            paygo_used,
            paygo_limit.map_or(Cap::Unspecified, Cap::Finite),
        );
    }

    // JavaScript `plan.length` counts UTF-16 units of the untrimmed string.
    let login_method = match account.get("current_plan") {
        None => "API key".to_string(),
        Some(Value::String(plan))
            if !plan.trim().is_empty() && plan.encode_utf16().count() <= 120 =>
        {
            plan.trim().to_string()
        }
        Some(_) => return Err(unrecognized()),
    };

    // Upstream omits a window whose limit is zero; the card then draws no bar.
    let primary = if limit > 0 {
        RateWindow::new(percent_of(used as f64, limit as f64))
    } else {
        RateWindow::informational("Account plan").hidden_on_card()
    };
    let mut usage = UsageSnapshot::new(primary).with_login_method(login_method);
    if let Some(key_limit) = key_limit.filter(|limit| *limit > 0) {
        usage = usage
            .with_secondary(RateWindow::new(percent_of(
                key_used as f64,
                key_limit as f64,
            )))
            .with_secondary_label("API key");
    }

    Ok(ParsedUsage { usage, details })
}

fn percent_of(used: f64, limit: f64) -> f64 {
    if limit <= 0.0 {
        0.0
    } else {
        ((used / limit) * 100.0).clamp(0.0, 100.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rows(result: &ParsedUsage) -> Vec<(String, String, String)> {
        result
            .details
            .iter()
            .map(|d| {
                (
                    d.section_title().unwrap_or_default().to_string(),
                    d.title().to_string(),
                    d.value().to_string(),
                )
            })
            .collect()
    }

    fn row(section: &str, label: &str, value: &str) -> (String, String, String) {
        (section.to_string(), label.to_string(), value.to_string())
    }

    fn payload(account: Value, key: Value) -> Value {
        json!({ "account": account, "key": key })
    }

    fn assert_unrecognized(result: Result<ParsedUsage, ProviderError>) {
        match result {
            Err(ProviderError::Other(message)) => assert_eq!(message, UNRECOGNIZED),
            other => panic!("expected unrecognized response, got {other:?}"),
        }
    }

    #[test]
    fn full_payload_matches_upstream_sections() {
        let result = parse_usage(&payload(
            json!({ "plan_usage": 1200, "plan_limit": 4000, "paygo_usage": 10, "paygo_limit": 50, "current_plan": " Pro " }),
            json!({ "usage": 800, "limit": 2000 }),
        ))
        .unwrap();

        assert_eq!(result.usage.primary.used_percent, 30.0);
        assert!(!result.usage.primary.hidden_on_card);
        assert_eq!(
            result.usage.secondary.as_ref().map(|w| w.used_percent),
            Some(40.0)
        );
        assert_eq!(result.usage.secondary_label.as_deref(), Some("API key"));
        assert_eq!(result.usage.login_method.as_deref(), Some("Pro"));
        assert_eq!(
            rows(&result),
            [
                row("Account plan", "Used", "1,200 credits"),
                row("Account plan", "Limit", "4,000 credits"),
                row("Account plan", "Remaining", "2,800 credits"),
                row("API key", "Used", "800 credits"),
                row("API key", "Limit", "2,000 credits"),
                row("API key", "Remaining", "1,200 credits"),
                row("Pay as you go", "Used", "10 credits"),
                row("Pay as you go", "Limit", "50 credits"),
                row("Pay as you go", "Remaining", "40 credits"),
            ]
        );
    }

    #[test]
    fn unlimited_key_has_no_secondary_and_no_remaining_row() {
        let result = parse_usage(&payload(
            json!({ "plan_usage": 5, "plan_limit": 10 }),
            json!({ "usage": 3, "limit": null }),
        ))
        .unwrap();

        assert!(result.usage.secondary.is_none());
        assert_eq!(result.usage.login_method.as_deref(), Some("API key"));
        assert_eq!(
            rows(&result)[3..],
            [
                row("API key", "Used", "3 credits"),
                row("API key", "Limit", "Unlimited")
            ]
        );
    }

    #[test]
    fn zero_limits_keep_the_sections_but_draw_no_bars() {
        let result = parse_usage(&payload(
            json!({ "plan_usage": 7, "plan_limit": 0 }),
            json!({ "usage": 2, "limit": 0 }),
        ))
        .unwrap();

        assert!(result.usage.primary.hidden_on_card);
        assert!(result.usage.primary.is_informational);
        assert!(result.usage.secondary.is_none());
        assert_eq!(
            rows(&result)[2],
            row("Account plan", "Remaining", "0 credits")
        );
    }

    #[test]
    fn rejects_shapes_upstream_rejects() {
        let ok_account = json!({ "plan_usage": 1, "plan_limit": 2 });
        let ok_key = json!({ "usage": 1, "limit": 2 });
        assert_unrecognized(parse_usage(&json!([1, 2])));
        assert_unrecognized(parse_usage(&json!({ "key": ok_key })));
        assert_unrecognized(parse_usage(&json!({ "account": ok_account })));
        assert_unrecognized(parse_usage(&payload(
            json!({ "plan_usage": -1, "plan_limit": 2 }),
            ok_key.clone(),
        )));
        assert_unrecognized(parse_usage(&payload(
            json!({ "plan_usage": 1.5, "plan_limit": 2 }),
            ok_key.clone(),
        )));
        assert_unrecognized(parse_usage(&payload(
            json!({ "plan_usage": "1", "plan_limit": 2 }),
            ok_key.clone(),
        )));
        assert_unrecognized(parse_usage(&payload(
            ok_account.clone(),
            json!({ "usage": 1 }),
        )));
        assert_unrecognized(parse_usage(&payload(
            ok_account.clone(),
            json!({ "usage": 1, "limit": "2" }),
        )));
        assert_unrecognized(parse_usage(&payload(
            json!({ "plan_usage": 1, "plan_limit": 2, "paygo_usage": 1 }),
            ok_key.clone(),
        )));
        assert_unrecognized(parse_usage(&payload(
            json!({ "plan_usage": 1, "plan_limit": 2, "paygo_usage": "1", "paygo_limit": 5 }),
            ok_key.clone(),
        )));
    }

    #[test]
    fn null_paygo_limit_shows_only_the_reported_usage() {
        let result = parse_usage(&payload(
            json!({ "current_plan": "Researcher", "plan_usage": 10, "plan_limit": 1000, "paygo_usage": 0, "paygo_limit": null }),
            json!({ "usage": 3, "limit": null }),
        ))
        .unwrap();

        assert_eq!(result.usage.login_method.as_deref(), Some("Researcher"));
        assert!(result.usage.secondary.is_none());
        assert_eq!(
            rows(&result),
            [
                row("Account plan", "Used", "10 credits"),
                row("Account plan", "Limit", "1,000 credits"),
                row("Account plan", "Remaining", "990 credits"),
                row("API key", "Used", "3 credits"),
                row("API key", "Limit", "Unlimited"),
                row("Pay as you go", "Used", "0 credits"),
            ]
        );
    }

    #[test]
    fn malformed_paygo_limit_still_fails_when_not_null() {
        let ok_key = json!({ "usage": 1, "limit": 2 });
        for bad in [json!("100"), json!(-1), json!(true), json!(1.5)] {
            assert_unrecognized(parse_usage(&payload(
                json!({ "plan_usage": 1, "plan_limit": 2, "paygo_usage": 1, "paygo_limit": bad }),
                ok_key.clone(),
            )));
        }
    }

    #[test]
    fn plan_name_must_be_a_short_non_blank_string_when_present() {
        let key = json!({ "usage": 1, "limit": 2 });
        let with_plan = |plan: Value| {
            parse_usage(&payload(
                json!({ "plan_usage": 1, "plan_limit": 2, "current_plan": plan }),
                key.clone(),
            ))
        };
        assert_unrecognized(with_plan(json!(null)));
        assert_unrecognized(with_plan(json!("   ")));
        assert_unrecognized(with_plan(json!(5)));
        assert_unrecognized(with_plan(json!("x".repeat(121))));
        assert_eq!(
            with_plan(json!("x".repeat(120)))
                .unwrap()
                .usage
                .login_method
                .map(|m| m.len()),
            Some(120)
        );
    }

    #[test]
    fn percent_is_clamped() {
        assert_eq!(percent_of(50.0, 100.0), 50.0);
        assert_eq!(percent_of(150.0, 100.0), 100.0);
        assert_eq!(percent_of(50.0, 0.0), 0.0);
    }

    #[test]
    fn status_classification_matches_upstream() {
        use StatusFailure::*;
        let cases = [
            (200, None),
            (302, Some(ApiFailure)),
            (400, Some(ApiFailure)),
            (401, Some(AuthenticationExpired)),
            (403, Some(PermissionDenied)),
            (429, Some(RateLimited)),
            (503, Some(ProviderUnavailable)),
        ];
        for (status, expected) in cases {
            assert_eq!(classify_status(status), expected, "status {status}");
            match check_status(status) {
                Ok(()) => assert!(expected.is_none()),
                Err(ProviderError::Other(message)) => {
                    assert_eq!(message, format!("Tavily returned HTTP {status}."))
                }
                Err(other) => panic!("unexpected error {other:?}"),
            }
        }
    }

    #[test]
    fn only_http_401_maps_to_expired_session() {
        let provider = TavilyProvider::new();
        let kind = |status| provider.error_state_kind(&check_status(status).unwrap_err());
        assert_eq!(kind(401), ProviderStateKind::ExpiredSession);
        for status in [302, 400, 403, 429, 503] {
            assert_eq!(kind(status), ProviderStateKind::Unknown, "status {status}");
        }
    }

    /// Serves one canned response per connection and records each request's
    /// path and Authorization header.
    async fn serve(
        responses: Vec<(u16, &'static str, &'static str)>,
    ) -> (
        String,
        std::sync::Arc<std::sync::Mutex<Vec<(String, String)>>>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let url = format!(
            "http://127.0.0.1:{}/usage",
            listener.local_addr().unwrap().port()
        );
        let recorded = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let sink = std::sync::Arc::clone(&recorded);
        let task = tokio::spawn(async move {
            for (status, extra_headers, body) in responses {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut chunk = [0u8; 1024];
                while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                    match stream.read(&mut chunk).await {
                        Ok(0) | Err(_) => break,
                        Ok(read) => request.extend_from_slice(&chunk[..read]),
                    }
                }
                let text = String::from_utf8_lossy(&request).to_string();
                let path = text
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let auth = text
                    .lines()
                    .find_map(|line| {
                        let (key, value) = line.split_once(':')?;
                        key.eq_ignore_ascii_case("authorization")
                            .then(|| value.trim().to_string())
                    })
                    .unwrap_or_default();
                sink.lock().unwrap().push((path, auth));
                let response = format!(
                    "HTTP/1.1 {status} X\r\n{extra_headers}content-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                stream
                    .write_all(response.as_bytes())
                    .await
                    .expect("write fixture response");
                stream.shutdown().await.expect("close fixture stream");
            }
        });
        (url, recorded, task)
    }

    fn keyed_context() -> FetchContext {
        FetchContext {
            api_key: Some("tvly-test".into()),
            ..FetchContext::default()
        }
    }

    #[tokio::test]
    async fn a_200_response_is_parsed_with_bearer_auth() {
        let (url, recorded, task) = serve(vec![(
            200,
            "",
            r#"{"account":{"plan_usage":1200,"plan_limit":4000,"current_plan":"Pro"},"key":{"usage":800,"limit":2000}}"#,
        )])
        .await;
        let provider = TavilyProvider::with_usage_url(&url);
        let result = provider.fetch_usage_impl(&keyed_context()).await.unwrap();
        assert_eq!(result.usage.primary.used_percent, 30.0);
        assert_eq!(
            *recorded.lock().unwrap(),
            vec![("/usage".to_string(), "Bearer tvly-test".to_string())]
        );
        task.abort();
    }

    #[tokio::test]
    async fn rate_limits_and_redirects_are_neither_retried_nor_followed() {
        let cases = [
            (429, "", "Tavily returned HTTP 429."),
            (302, "location: /elsewhere\r\n", "Tavily returned HTTP 302."),
        ];
        for (status, headers, expected) in cases {
            let (url, recorded, task) = serve(vec![(status, headers, "{}"), (200, "", "{}")]).await;
            let provider = TavilyProvider::with_usage_url(&url);
            match provider.fetch_usage_impl(&keyed_context()).await {
                Err(ProviderError::Other(message)) => assert_eq!(message, expected),
                other => panic!("status {status}: unexpected {other:?}"),
            }
            assert_eq!(recorded.lock().unwrap().len(), 1, "status {status}");
            task.abort();
        }
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::string::string_regex;
    use serde_json::{Map, Value, json};

    /// The `paygo_limit` wire shapes the refresh must handle.
    #[derive(Debug, Clone)]
    enum PaygoLimit {
        /// The key is absent from `account`.
        Absent,
        /// Explicit JSON null.
        Null,
        /// A value `count` accepts: a safe-integer count.
        Valid(Value),
        /// A non-null value `count` rejects.
        Malformed(Value),
    }

    /// Everything `parse_usage` reads, with `paygo_limit` left to the
    /// generated shape.
    #[derive(Debug, Clone)]
    struct Case {
        plan_usage: u64,
        plan_limit: u64,
        key_usage: u64,
        key_limit: Option<u64>,
        paygo_usage: u64,
        paygo_limit: PaygoLimit,
        current_plan: Option<String>,
    }

    fn small_count() -> impl Strategy<Value = u64> {
        prop_oneof![
            3 => 0u64..=1_000_000,
            1 => 0u64..=9_007_199_254_740_991,
        ]
    }

    /// JSON numbers `count` accepts: u64 integers and integral floats.
    fn count_json() -> impl Strategy<Value = Value> {
        prop_oneof![
            3 => small_count().prop_map(|v| json!(v)),
            1 => small_count().prop_map(|v| json!(v as f64)),
        ]
    }

    /// JSON values `count` rejects: non-numbers, negatives, fractions,
    /// unsafe integers, objects and arrays.
    fn malformed_json() -> impl Strategy<Value = Value> {
        prop_oneof![
            2 => string_regex("[ -~]{0,24}")
                .expect("valid string regex")
                .prop_map(|s| json!(s)),
            2 => (1i64..=1_000_000_000i64).prop_map(|v| json!(-v)),
            2 => (0u64..=1_000_000).prop_map(|v| json!(v as f64 + 0.5)),
            1 => any::<bool>().prop_map(|b| json!(b)),
            1 => prop::collection::vec(0u8..=9, 0..=4).prop_map(|v| json!(v)),
            1 => prop::collection::hash_map(
                string_regex("[a-z]{1,6}").expect("valid key regex"),
                0u8..=9,
                0..=3,
            )
            .prop_map(|map| {
                Value::Object(
                    map.into_iter()
                        .map(|(key, value)| (key, json!(value)))
                        .collect(),
                )
            }),
            1 => (9_007_199_254_740_992u64..=u64::MAX).prop_map(|v| json!(v)),
            1 => (1e19f64..=1e100).prop_map(|v| json!(v)),
        ]
    }

    fn paygo_limit() -> impl Strategy<Value = PaygoLimit> {
        prop_oneof![
            1 => Just(PaygoLimit::Absent),
            2 => Just(PaygoLimit::Null),
            4 => count_json().prop_map(PaygoLimit::Valid),
            5 => malformed_json().prop_map(PaygoLimit::Malformed),
        ]
    }

    fn plan_name() -> impl Strategy<Value = String> {
        // Non-blank and short enough to be a valid `current_plan`.
        string_regex("[A-Za-z0-9][A-Za-z0-9 _-]{0,29}").expect("valid plan regex")
    }

    fn case_strategy() -> impl Strategy<Value = Case> {
        (
            small_count(),
            small_count(),
            small_count(),
            prop::option::of(small_count()),
            small_count(),
            paygo_limit(),
            prop::option::of(plan_name()),
        )
            .prop_map(
                |(
                    plan_usage,
                    plan_limit,
                    key_usage,
                    key_limit,
                    paygo_usage,
                    paygo_limit,
                    current_plan,
                )| Case {
                    plan_usage,
                    plan_limit,
                    key_usage,
                    key_limit,
                    paygo_usage,
                    paygo_limit,
                    current_plan,
                },
            )
    }

    fn payload_json(case: &Case) -> Value {
        let mut account = Map::new();
        account.insert("plan_usage".to_string(), json!(case.plan_usage));
        account.insert("plan_limit".to_string(), json!(case.plan_limit));
        account.insert("paygo_usage".to_string(), json!(case.paygo_usage));
        match &case.paygo_limit {
            PaygoLimit::Absent => {}
            PaygoLimit::Null => {
                account.insert("paygo_limit".to_string(), Value::Null);
            }
            PaygoLimit::Valid(value) | PaygoLimit::Malformed(value) => {
                account.insert("paygo_limit".to_string(), value.clone());
            }
        }
        if let Some(plan) = &case.current_plan {
            account.insert("current_plan".to_string(), json!(plan));
        }

        let key_limit = case.key_limit.map_or(Value::Null, |limit| json!(limit));
        Value::Object(Map::from_iter([
            ("account".to_string(), Value::Object(account)),
            (
                "key".to_string(),
                json!({ "usage": case.key_usage, "limit": key_limit }),
            ),
        ]))
    }

    /// `(title, value)` rows of one display section, in order.
    fn section_rows(details: &[ProviderDisplayDetail], section: &str) -> Vec<(String, String)> {
        details
            .iter()
            .filter(|detail| detail.section_title() == Some(section))
            .map(|detail| (detail.title().to_string(), detail.value().to_string()))
            .collect()
    }

    proptest! {
        /// B101 (0.85.0): "Tavily: a null pay-as-you-go limit no longer fails
        /// the refresh" — a null `paygo_limit` parses and yields only the
        /// Used row, a finite limit yields Used/Limit/Remaining with
        /// Remaining = saturating_sub(limit, used), and any other malformed
        /// non-null value still fails.
        #[test]
        fn paygo_limit_shape_drives_paygo_section(case in case_strategy()) {
            let result = parse_usage(&payload_json(&case));
            match &case.paygo_limit {
                PaygoLimit::Valid(value) => {
                    let parsed = result.expect("a valid paygo_limit should parse");
                    let limit = count(Some(value)).expect("strategy yields counts");
                    prop_assert_eq!(
                        section_rows(&parsed.details, "Pay as you go"),
                        vec![
                            ("Used".to_string(), credits(case.paygo_usage)),
                            ("Limit".to_string(), credits(limit)),
                            (
                                "Remaining".to_string(),
                                credits(limit.saturating_sub(case.paygo_usage))
                            ),
                        ]
                    );
                }
                PaygoLimit::Null => {
                    let parsed = result.expect("a null paygo_limit should parse");
                    prop_assert_eq!(
                        section_rows(&parsed.details, "Pay as you go"),
                        vec![("Used".to_string(), credits(case.paygo_usage))]
                    );
                }
                PaygoLimit::Malformed(_) | PaygoLimit::Absent => {
                    let outcome = result
                        .as_ref()
                        .map(|_| "parsed")
                        .map_err(|error| error.to_string());
                    prop_assert!(
                        matches!(&result, Err(ProviderError::Other(message)) if message == UNRECOGNIZED),
                        "expected unrecognized response, got {:?}",
                        outcome
                    );
                }
            }
        }
    }
}
