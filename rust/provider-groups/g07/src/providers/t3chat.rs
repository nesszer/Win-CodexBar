//! T3 Chat provider implementation.
//!
//! Fetches usage from the T3 Chat tRPC customer-data endpoint using browser
//! cookies or a pasted full browser cURL capture.

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use serde::Deserialize;

use crate::browser::cookies::CookieRequestScope;
use crate::browser::session_scan::{BrowserCookieStore, SystemCookieStore};
use crate::core::{
    FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, RateWindow, SourceMode,
    UsageSnapshot,
};
use crate::providers::{browser_cookie_request_sessions_from, split_header, strip_cookie_prefix};

const BASE_URL: &str = "https://t3.chat";
const CUSTOMER_DATA_URL: &str = "https://t3.chat/api/trpc/getCustomerData";
const CUSTOMER_DATA_INPUT: &str =
    r#"{"0":{"json":{"sessionId":null},"meta":{"values":{"sessionId":["undefined"]}}}}"#;
const COOKIE_SCOPE: CookieRequestScope = CookieRequestScope {
    scan_domain: "t3.chat",
    host: "t3.chat",
};

#[derive(Default)]
pub struct T3ChatProvider;

#[derive(Debug, Clone)]
struct T3RequestContext {
    cookie_header: String,
    headers: Vec<(String, String)>,
}

/// Why one request failed: the login it was sent with, or anything else.
#[derive(Debug)]
enum T3FetchError {
    SessionUnusable(ProviderError),
    Failed(ProviderError),
}

impl T3FetchError {
    fn into_inner(self) -> ProviderError {
        match self {
            Self::SessionUnusable(error) | Self::Failed(error) => error,
        }
    }
}

impl From<reqwest::Error> for T3FetchError {
    fn from(error: reqwest::Error) -> Self {
        Self::Failed(error.into())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3CustomerData {
    sub_tier: Option<String>,
    subscription: Option<T3Subscription>,
    usage_band: Option<String>,
    usage_four_hour_percentage: Option<f64>,
    usage_month_percentage: Option<f64>,
    usage_four_hour_next_reset_at: Option<f64>,
    usage_period_percentage: Option<f64>,
    usage_window_next_reset_at: Option<f64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct T3Subscription {
    product_name: Option<String>,
    current_period_end: Option<f64>,
}

impl T3ChatProvider {
    pub fn new() -> Self {
        Self
    }

    async fn fetch_via_web(
        &self,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        self.fetch_from(ctx, SystemCookieStore, CUSTOMER_DATA_URL)
            .await
    }

    /// Automatic tries each browser login first and the saved cookie last.
    /// Every other source, and a saved account, uses the one login it names.
    ///
    /// The usage names no account, so an Automatic result carries the login
    /// that answered as its identity. A change of login is then not mistaken
    /// for a change in one account's usage.
    async fn fetch_from(
        &self,
        ctx: &FetchContext,
        store: impl BrowserCookieStore,
        url: &str,
    ) -> Result<ProviderFetchResult, ProviderError> {
        if !ctx.automatic_cookie_source || Self::is_saved_account(ctx) {
            let request_context = self.resolve_request_context(ctx, store)?;
            return self
                .send(ctx, url, request_context)
                .await
                .map(|usage| ProviderFetchResult::new(usage, "web"))
                .map_err(T3FetchError::into_inner);
        }

        let mut sessions = browser_cookie_request_sessions_from(store, ctx, COOKIE_SCOPE);
        let mut tried = Vec::new();
        let mut rejected = None;
        while let Some((browser, cookie_header)) = sessions.next_with_browser() {
            tried.push(cookie_header.clone());
            let request_context = T3RequestContext {
                cookie_header,
                headers: Vec::new(),
            };
            match self.send(ctx, url, request_context).await {
                Err(T3FetchError::SessionUnusable(error)) => rejected = Some(error),
                result => {
                    return result
                        .map(|usage| {
                            ProviderFetchResult::new(usage, "web")
                                .with_account_identity(format!("login:{}", browser.display_name()))
                        })
                        .map_err(T3FetchError::into_inner);
                }
            }
        }

        // The saved cookie may be an import of the same browser login, so a
        // cookie that was rejected is sent again only with a cURL's headers.
        let saved = ctx
            .manual_cookie_header
            .as_deref()
            .and_then(Self::request_context_from_raw)
            .filter(|saved| !saved.headers.is_empty() || !tried.contains(&saved.cookie_header));
        if let Some(saved) = saved {
            return self
                .send(ctx, url, saved)
                .await
                .map(|usage| {
                    ProviderFetchResult::new(usage, "web").with_account_identity("login:saved")
                })
                .map_err(T3FetchError::into_inner);
        }
        Err(rejected.unwrap_or_else(|| sessions.exhaustion_error()))
    }

    async fn send(
        &self,
        ctx: &FetchContext,
        url: &str,
        request_context: T3RequestContext,
    ) -> Result<UsageSnapshot, T3FetchError> {
        let client = crate::core::credentialed_http_client_builder()
            .timeout(std::time::Duration::from_secs(ctx.web_timeout.max(1)))
            .build()
            .map_err(|e| T3FetchError::Failed(ProviderError::Other(e.to_string())))?;

        let mut request = client
            .get(url)
            .query(&[("batch", "1"), ("input", CUSTOMER_DATA_INPUT)])
            .header("Accept", "*/*")
            .header("Accept-Language", "en-US,en;q=0.9")
            .header("Cache-Control", "no-cache")
            .header("Pragma", "no-cache")
            .header("Origin", BASE_URL)
            .header("Referer", "https://t3.chat/settings/customization")
            .header("Sec-Fetch-Dest", "empty")
            .header("Sec-Fetch-Mode", "cors")
            .header("Sec-Fetch-Site", "same-origin")
            .header("Priority", "u=4")
            .header("trpc-accept", "application/jsonl")
            .header("x-trpc-batch", "true")
            .header("x-trpc-source", "web-client")
            .header(
                "User-Agent",
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/143.0.0.0 Safari/537.36",
            )
            .header("Cookie", request_context.cookie_header);

        for (name, value) in request_context.headers {
            request = request.header(name, value);
        }

        let response = request.send().await?;
        let status = response.status();
        let is_vercel_challenge = response
            .headers()
            .get("x-vercel-mitigated")
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.eq_ignore_ascii_case("challenge"));
        let body = response.bytes().await?;

        if !status.is_success() {
            if status == reqwest::StatusCode::UNAUTHORIZED
                || status == reqwest::StatusCode::FORBIDDEN
            {
                return Err(T3FetchError::SessionUnusable(ProviderError::AuthRequired));
            }
            if status == reqwest::StatusCode::TOO_MANY_REQUESTS && is_vercel_challenge {
                return Err(T3FetchError::SessionUnusable(ProviderError::Other(
                    "T3 Chat returned a Vercel security challenge. Paste the full browser cURL request, not just the Cookie header.".into(),
                )));
            }
            return Err(T3FetchError::Failed(ProviderError::Other(format!(
                "T3 Chat API error: HTTP {status}"
            ))));
        }

        let customer = Self::parse_json_lines(&body)?;
        Ok(Self::usage_from_customer_data(customer))
    }

    /// A selected account may come with only its kind set.
    fn is_saved_account(ctx: &FetchContext) -> bool {
        ctx.token_account_isolated || ctx.token_account_kind.is_some()
    }

    fn resolve_request_context(
        &self,
        ctx: &FetchContext,
        store: impl BrowserCookieStore,
    ) -> Result<T3RequestContext, ProviderError> {
        if let Some(raw) = ctx.manual_cookie_header.as_deref() {
            if let Some(context) = Self::request_context_from_raw(raw) {
                return Ok(context);
            }
            // The browser may be signed in to another account than the capture.
            if crate::core::looks_like_curl_capture(raw) {
                return Err(ProviderError::Other(
                    "The pasted T3 Chat cURL has no cookies. Copy the request again from a signed-in browser.".into(),
                ));
            }
        }
        // A saved account must not be answered with the browser's login.
        if Self::is_saved_account(ctx) {
            return Err(ProviderError::AuthRequired);
        }

        let mut sessions = browser_cookie_request_sessions_from(store, ctx, COOKIE_SCOPE);
        let Some(cookie_header) = sessions.next() else {
            return Err(sessions.exhaustion_error());
        };
        Ok(T3RequestContext {
            cookie_header,
            headers: Vec::new(),
        })
    }

    fn request_context_from_raw(raw: &str) -> Option<T3RequestContext> {
        let args = crate::core::curl_arguments(raw);
        let fields = crate::core::curl_option_values(&args, 'H', "header");
        let cookie_header = crate::providers::curl_cookie_headers(raw)
            .into_iter()
            .find(|header| header.contains('='))
            .or_else(|| {
                (!crate::core::looks_like_curl_capture(raw))
                    .then(|| normalize_cookie_header(raw))
                    .flatten()
            })?;
        let headers = Self::forwarded_headers(&fields);
        Some(T3RequestContext {
            cookie_header,
            headers,
        })
    }

    fn forwarded_headers(fields: &[String]) -> Vec<(String, String)> {
        const FORWARDED: &[(&str, &str)] = &[
            ("accept", "Accept"),
            ("accept-language", "Accept-Language"),
            ("cache-control", "Cache-Control"),
            ("pragma", "Pragma"),
            ("priority", "Priority"),
            ("referer", "Referer"),
            ("sec-fetch-dest", "Sec-Fetch-Dest"),
            ("sec-fetch-mode", "Sec-Fetch-Mode"),
            ("sec-fetch-site", "Sec-Fetch-Site"),
            ("trpc-accept", "trpc-accept"),
            ("user-agent", "User-Agent"),
            ("x-client-context", "x-client-context"),
            ("x-deployment-id", "X-Deployment-Id"),
            ("x-trpc-batch", "x-trpc-batch"),
            ("x-trpc-source", "x-trpc-source"),
        ];
        fields
            .iter()
            .filter_map(|field| {
                let (name, value) = split_header(field)?;
                let canonical = FORWARDED
                    .iter()
                    .find(|(candidate, _)| name.eq_ignore_ascii_case(candidate))
                    .map(|(_, canonical)| *canonical)?;
                (!value.trim().is_empty())
                    .then(|| (canonical.to_string(), value.trim().to_string()))
            })
            .collect()
    }

    fn parse_json_lines(data: &[u8]) -> Result<T3CustomerData, T3FetchError> {
        let text = std::str::from_utf8(data).map_err(|_| {
            T3FetchError::Failed(ProviderError::Parse("T3 Chat response is not UTF-8".into()))
        })?;
        let mut rejected = false;
        for line in text.lines() {
            let Ok(value) = serde_json::from_str::<serde_json::Value>(line) else {
                continue;
            };
            if let Some(customer) = find_customer_data(&value) {
                return serde_json::from_value(customer.clone()).map_err(|e| {
                    T3FetchError::Failed(ProviderError::Parse(format!(
                        "Could not parse T3 Chat customer data: {e}"
                    )))
                });
            }
            rejected |= states_rejection(&value);
        }
        // A streamed answer can stay 200 and state a refused call's status in its body.
        Err(if rejected {
            T3FetchError::SessionUnusable(ProviderError::AuthRequired)
        } else {
            T3FetchError::Failed(ProviderError::Parse(
                "Missing T3 Chat customer data object".into(),
            ))
        })
    }

    fn usage_from_customer_data(customer: T3CustomerData) -> UsageSnapshot {
        let base_reset = date_from_epoch(customer.usage_four_hour_next_reset_at)
            .or_else(|| date_from_epoch(customer.usage_window_next_reset_at));
        let overage_reset = customer
            .subscription
            .as_ref()
            .and_then(|subscription| date_from_epoch(subscription.current_period_end));
        let base_description = match customer.usage_band.as_deref().map(str::trim) {
            Some(band) if !band.is_empty() => format!("Base - {band}"),
            _ => "Base".to_string(),
        };

        let primary = RateWindow::with_details(
            percent(customer.usage_four_hour_percentage),
            Some(4 * 60),
            base_reset,
            Some(base_description),
        );
        let secondary = RateWindow::with_details(
            percent(
                customer
                    .usage_month_percentage
                    .or(customer.usage_period_percentage),
            ),
            None,
            overage_reset,
            Some("Overage".to_string()),
        );

        let mut usage = UsageSnapshot::new(primary).with_secondary(secondary);
        if let Some(plan) = plan_name(&customer) {
            usage = usage.with_login_method(plan);
        }
        usage
    }
}

fn normalize_cookie_header(raw: &str) -> Option<String> {
    let header = strip_cookie_prefix(raw.trim());
    (!header.is_empty() && header.contains('=')).then(|| header.to_string())
}

fn states_rejection(value: &serde_json::Value) -> bool {
    match value {
        serde_json::Value::Object(map) => {
            map.get("httpStatus")
                .and_then(serde_json::Value::as_u64)
                .is_some_and(|status| matches!(status, 401 | 403))
                || map.values().any(states_rejection)
        }
        serde_json::Value::Array(values) => values.iter().any(states_rejection),
        _ => false,
    }
}

fn find_customer_data(value: &serde_json::Value) -> Option<&serde_json::Value> {
    match value {
        serde_json::Value::Object(map) => {
            if map.contains_key("usageFourHourPercentage")
                || map.contains_key("usageMonthPercentage")
                || (map.contains_key("subscription") && map.contains_key("usageBand"))
            {
                return Some(value);
            }
            map.values().find_map(find_customer_data)
        }
        serde_json::Value::Array(values) => values.iter().find_map(find_customer_data),
        _ => None,
    }
}

fn percent(value: Option<f64>) -> f64 {
    value.unwrap_or(0.0).clamp(0.0, 100.0)
}

fn date_from_epoch(value: Option<f64>) -> Option<DateTime<Utc>> {
    let raw = value?;
    if raw <= 0.0 {
        return None;
    }
    let seconds = if raw > 10_000_000_000.0 {
        raw / 1000.0
    } else {
        raw
    };
    // Epoch seconds (normalized above) are far below i64::MAX for real dates.
    #[expect(
        clippy::cast_possible_truncation,
        reason = "normalized epoch seconds fit i64"
    )]
    let secs = seconds as i64;
    Utc.timestamp_opt(secs, 0).single()
}

fn plan_name(customer: &T3CustomerData) -> Option<String> {
    let raw = customer
        .subscription
        .as_ref()
        .and_then(|subscription| subscription.product_name.as_deref())
        .or(customer.sub_tier.as_deref())?
        .trim();
    if raw.is_empty() {
        return None;
    }
    Some(
        raw.split('-')
            .map(|part| {
                let mut chars = part.chars();
                match chars.next() {
                    Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                    None => String::new(),
                }
            })
            .collect::<Vec<_>>()
            .join(" "),
    )
}

#[async_trait]
impl Provider for T3ChatProvider {
    fn id(&self) -> ProviderId {
        ProviderId::T3Chat
    }

    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError> {
        match ctx.source_mode {
            SourceMode::Auto | SourceMode::Web => self.fetch_via_web(ctx).await,
            SourceMode::Cli | SourceMode::OAuth => {
                Err(ProviderError::UnsupportedSource(ctx.source_mode))
            }
        }
    }

    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto, SourceMode::Web]
    }

    fn polls_use_saved_cookie(&self) -> bool {
        true
    }

    fn owns_browser_cookie_resolution(&self) -> bool {
        true
    }

    fn cookie_request_scope(&self) -> Option<CookieRequestScope> {
        Some(COOKIE_SCOPE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::detection::BrowserType;
    use crate::browser::session_scan::test_support::FakeCookieStore;

    const SAMPLE_RESPONSE: &str = concat!(
        r#"{"json":{"0":[[0],[null,0,0]]}}"#,
        "\n",
        r#"{"json":[2,0,[[{"subTier":"pro","subscription":{"productName":"pro","currentPeriodEnd":1780763009000},"usageBand":"max","usageFourHourPercentage":12.5,"usageMonthPercentage":34.25,"usageFourHourNextResetAt":1779366216920,"usagePeriodPercentage":44,"usageWindowNextResetAt":1779366216920}]]]}"#
    );

    #[test]
    fn parses_customer_data_from_json_lines() {
        let customer = T3ChatProvider::parse_json_lines(SAMPLE_RESPONSE.as_bytes()).unwrap();
        assert_eq!(customer.sub_tier.as_deref(), Some("pro"));
        assert_eq!(customer.usage_band.as_deref(), Some("max"));
        assert_eq!(customer.usage_four_hour_percentage, Some(12.5));
    }

    #[test]
    fn maps_customer_data_to_windows() {
        let customer = T3ChatProvider::parse_json_lines(SAMPLE_RESPONSE.as_bytes()).unwrap();
        let usage = T3ChatProvider::usage_from_customer_data(customer);
        assert_eq!(usage.primary.used_percent, 12.5);
        assert_eq!(usage.primary.window_minutes, Some(240));
        assert_eq!(
            usage.primary.reset_description.as_deref(),
            Some("Base - max")
        );
        let secondary = usage.secondary.unwrap();
        assert_eq!(secondary.used_percent, 34.25);
        assert_eq!(secondary.reset_description.as_deref(), Some("Overage"));
        assert_eq!(usage.login_method.as_deref(), Some("Pro"));
    }

    #[test]
    fn extracts_cookie_and_forwarded_headers_from_curl() {
        let curl = r#"curl 'https://t3.chat/api/trpc/getCustomerData' -H 'User-Agent: Browser' --header "X-Deployment-Id: dpl_test" -H 'Cookie: session=abc; cf_clearance=token' "#;
        let context = T3ChatProvider::request_context_from_raw(curl).unwrap();
        assert_eq!(context.cookie_header, "session=abc; cf_clearance=token");
        assert!(
            context
                .headers
                .iter()
                .any(|(name, value)| name == "User-Agent" && value == "Browser")
        );
        assert!(
            context
                .headers
                .iter()
                .any(|(name, value)| name == "X-Deployment-Id" && value == "dpl_test")
        );
    }

    fn cookie_from(raw: &str) -> Option<String> {
        T3ChatProvider::request_context_from_raw(raw).map(|context| context.cookie_header)
    }

    #[test]
    fn reads_the_cookie_option_of_a_curl() {
        for options in [
            "-b 'a=b; c=d'",
            r#"-b "a=b; c=d""#,
            "-b $'a=b; c=d'",
            "--cookie 'a=b; c=d'",
            "--cookie='a=b; c=d'",
            "\\\n  -H 'accept: x' \\\n  -b 'a=b; c=d' \\\n  --compressed",
        ] {
            let curl = format!("curl 'https://t3.chat/api?x=1' {options}");
            assert_eq!(cookie_from(&curl).as_deref(), Some("a=b; c=d"), "{curl}");
        }
    }

    #[test]
    fn repeated_cookie_options_are_joined_in_order() {
        let curl = "curl 'https://t3.chat/api' -b 'a=b' -b jar.txt --cookie 'c=d'";
        assert_eq!(cookie_from(curl).as_deref(), Some("a=b; c=d"));
    }

    #[test]
    fn reads_a_windows_cmd_curl() {
        let curl = concat!(
            "curl ^\"https://t3.chat/api?x=1^&y=2^\" ^\r\n",
            "  -H ^\"user-agent: Browser^\" ^\r\n",
            "  -b ^\"a=b; c=^%^7Bd^%^7D; e=^\\^\"f^\\^\"; g=h^^i^\" ^\r\n",
            "  --data-raw ^\"text -b x=y^\"",
        );
        let context = T3ChatProvider::request_context_from_raw(curl).unwrap();
        assert_eq!(context.cookie_header, "a=b; c=%7Bd%7D; e=\"f\"; g=h^i");
        assert_eq!(
            context.headers,
            [("User-Agent".to_string(), "Browser".to_string())]
        );
        assert_eq!(
            cookie_from("curl ^\"https://t3.chat^\" -H ^\"Cookie: h=1^\"").as_deref(),
            Some("h=1")
        );
    }

    #[test]
    fn carets_in_other_captures_are_kept() {
        for curl in [
            "curl 'https://t3.chat/api' -b 'a=^\"b^\"'",
            "curl https://t3.chat/api -b 'a=^\"b^\"'",
        ] {
            assert_eq!(cookie_from(curl).as_deref(), Some("a=^\"b^\""), "{curl}");
        }
    }

    #[test]
    fn commented_out_cookie_options_are_ignored() {
        for (curl, expected) in [
            (
                "curl 'https://t3.chat/api' -b 'a=b' # -b 'c=d'",
                Some("a=b"),
            ),
            ("curl 'https://t3.chat/api' \\\n# -b 'c=d'\n -b 'a=b'", None),
            (
                "curl https://t3.chat/#x -b 'a= #b' -b c=d#e",
                Some("a= #b; c=d#e"),
            ),
        ] {
            assert_eq!(cookie_from(curl).as_deref(), expected, "{curl}");
        }
    }

    #[test]
    fn a_curl_without_cookies_never_uses_the_browser_login() {
        for token_account_isolated in [false, true] {
            let ctx = FetchContext {
                manual_cookie_header: Some("curl 'https://t3.chat/api?x=1'".to_string()),
                token_account_isolated,
                ..FetchContext::default()
            };
            assert!(matches!(
                T3ChatProvider::new().resolve_request_context(&ctx, &FakeCookieStore::default()),
                Err(ProviderError::Other(message)) if message.contains("no cookies")
            ));
        }
    }

    #[test]
    fn a_saved_account_never_uses_the_browser_login() {
        for manual_cookie_header in [Some("not a cookie".to_string()), None] {
            let ctx = FetchContext {
                manual_cookie_header,
                token_account_isolated: true,
                ..FetchContext::default()
            };
            assert!(matches!(
                T3ChatProvider::new().resolve_request_context(&ctx, &FakeCookieStore::default()),
                Err(ProviderError::AuthRequired)
            ));
        }
    }

    /// Nothing answers here, so a request sent by mistake fails as `Network`.
    const UNUSED_URL: &str = "http://127.0.0.1:9/";

    #[tokio::test]
    async fn only_an_automatic_source_passes_over_a_curl_without_cookies() {
        let cookie_account = Some(crate::core::TokenAccountKind::Cookie);
        for (automatic_cookie_source, token_account_isolated, token_account_kind, browser) in [
            (false, false, None, false),
            (true, false, None, true),
            (true, true, None, false),
            (true, false, cookie_account, false),
        ] {
            let ctx = FetchContext {
                manual_cookie_header: Some("curl 'https://t3.chat/api?x=1'".to_string()),
                automatic_cookie_source,
                token_account_isolated,
                token_account_kind,
                ..FetchContext::default()
            };
            let store = FakeCookieStore::default();
            let error = T3ChatProvider::new()
                .fetch_from(&ctx, &store, UNUSED_URL)
                .await
                .unwrap_err();
            let expected = if browser {
                matches!(error, ProviderError::NoCookies)
            } else {
                matches!(&error, ProviderError::Other(message) if message.contains("no cookies"))
            };
            assert!(expected, "{ctx:?}: {error:?}");
        }
    }

    #[tokio::test]
    async fn a_saved_account_known_only_by_its_kind_never_uses_the_browser_login() {
        let ctx = FetchContext {
            manual_cookie_header: Some("not a cookie".to_string()),
            automatic_cookie_source: true,
            token_account_kind: Some(crate::core::TokenAccountKind::Cookie),
            ..FetchContext::default()
        };
        let store = signed_in(&[(BrowserType::Chrome, "browser")]);
        let result = T3ChatProvider::new()
            .fetch_from(&ctx, &store, UNUSED_URL)
            .await;
        assert!(matches!(result, Err(ProviderError::AuthRequired)));
        assert!(store.reads().is_empty());
    }

    fn signed_in(sessions: &[(BrowserType, &'static str)]) -> FakeCookieStore {
        sessions
            .iter()
            .fold(FakeCookieStore::default(), |store, (browser, value)| {
                store.cookies(*browser, "t3.chat", &[("s", *value)])
            })
    }

    /// What the server answers to one login.
    #[derive(Clone, Copy, Debug)]
    enum Reply {
        Usage,
        Status(usize),
        Challenge,
        NoCustomer,
        BadCustomer,
        StreamError(u16),
        NotSent,
    }

    async fn mock_reply(
        server: &mut mockito::ServerGuard,
        cookie: &str,
        reply: Reply,
    ) -> mockito::Mock {
        let mock = server
            .mock("GET", "/")
            .match_query(mockito::Matcher::Any)
            .match_header("cookie", cookie);
        match reply {
            Reply::Usage | Reply::NotSent => mock.with_body(SAMPLE_RESPONSE),
            Reply::Status(status) => mock.with_status(status),
            Reply::Challenge => mock
                .with_status(429)
                .with_header("x-vercel-mitigated", "challenge"),
            Reply::NoCustomer => mock.with_body(r#"{"json":[2,0,[[null]]]}"#),
            Reply::BadCustomer => mock.with_body(r#"{"usageFourHourPercentage":"x"}"#),
            Reply::StreamError(status) => mock.with_body(
                serde_json::json!({"json": [2, 0, [[{"error": {"json": {"data": {"httpStatus": status}}}}]]]})
                    .to_string(),
            ),
        }
        .expect(usize::from(!matches!(reply, Reply::NotSent)))
        .create_async()
        .await
    }

    async fn fetch(
        server: &mockito::ServerGuard,
        store: &FakeCookieStore,
        automatic_cookie_source: bool,
        saved: Option<&str>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let ctx = FetchContext {
            manual_cookie_header: saved.map(str::to_string),
            automatic_cookie_source,
            web_timeout: 10,
            ..FetchContext::default()
        };
        T3ChatProvider::new()
            .fetch_from(&ctx, store, &format!("{}/", server.url()))
            .await
    }

    #[tokio::test]
    async fn automatic_uses_the_saved_cookie_only_without_a_usable_browser_login() {
        for (browser, saved, error) in [
            (Reply::Usage, Reply::NotSent, None),
            (Reply::Status(401), Reply::Usage, None),
            (Reply::Status(403), Reply::Usage, None),
            (Reply::Challenge, Reply::Usage, None),
            (Reply::StreamError(401), Reply::Usage, None),
            (Reply::StreamError(403), Reply::Usage, None),
            (
                Reply::StreamError(500),
                Reply::NotSent,
                Some("Missing T3 Chat customer data"),
            ),
            (
                Reply::NoCustomer,
                Reply::NotSent,
                Some("Missing T3 Chat customer data"),
            ),
            (Reply::Status(500), Reply::NotSent, Some("500")),
            (Reply::Status(429), Reply::NotSent, Some("429")),
            (Reply::BadCustomer, Reply::NotSent, Some("Could not parse")),
        ] {
            let mut server = mockito::Server::new_async().await;
            let browser_mock = mock_reply(&mut server, "s=browser", browser).await;
            let saved_mock = mock_reply(&mut server, "s=saved", saved).await;
            let store = signed_in(&[(BrowserType::Chrome, "browser")]);

            let result = fetch(&server, &store, true, Some("s=saved")).await;

            match error {
                None => assert!(result.is_ok(), "{browser:?}: {result:?}"),
                Some(text) => {
                    let message = result.unwrap_err().to_string();
                    assert!(message.contains(text), "{browser:?}: {message}");
                }
            }
            browser_mock.assert_async().await;
            saved_mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn a_login_refused_inside_a_streamed_answer_asks_to_sign_in() {
        for automatic in [true, false] {
            let mut server = mockito::Server::new_async().await;
            let mock = mock_reply(&mut server, "s=login", Reply::StreamError(401)).await;
            let (store, saved) = if automatic {
                (signed_in(&[(BrowserType::Chrome, "login")]), None)
            } else {
                (FakeCookieStore::default(), Some("s=login"))
            };

            let result = fetch(&server, &store, automatic, saved).await;

            assert!(
                matches!(result, Err(ProviderError::AuthRequired)),
                "automatic {automatic}: {result:?}"
            );
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn automatic_tries_every_browser_before_the_saved_cookie() {
        let mut server = mockito::Server::new_async().await;
        let first = mock_reply(&mut server, "s=first", Reply::Status(401)).await;
        let second = mock_reply(&mut server, "s=second", Reply::Usage).await;
        let saved = mock_reply(&mut server, "s=saved", Reply::NotSent).await;
        let store = signed_in(&[
            (BrowserType::Chrome, "first"),
            (BrowserType::Edge, "second"),
        ]);

        let result = fetch(&server, &store, true, Some("s=saved")).await;

        assert!(result.is_ok(), "{result:?}");
        for mock in [first, second, saved] {
            mock.assert_async().await;
        }
    }

    /// A cURL's own headers can pass a check that its cookie alone does not.
    #[tokio::test]
    async fn a_rejected_cookie_is_sent_again_only_with_the_headers_of_a_curl() {
        for (saved, requests) in [
            ("s=browser", 1),
            ("curl 'https://t3.chat/api' -b 's=browser'", 1),
            (
                "curl 'https://t3.chat/api' -H 'User-Agent: Browser' -b 's=browser'",
                2,
            ),
        ] {
            let mut server = mockito::Server::new_async().await;
            let mock = server
                .mock("GET", "/")
                .match_query(mockito::Matcher::Any)
                .match_header("cookie", "s=browser")
                .with_status(401)
                .expect(requests)
                .create_async()
                .await;
            let store = signed_in(&[(BrowserType::Chrome, "browser")]);

            let result = fetch(&server, &store, true, Some(saved)).await;

            assert!(
                matches!(result, Err(ProviderError::AuthRequired)),
                "{saved}: {result:?}"
            );
            mock.assert_async().await;
        }
    }

    #[tokio::test]
    async fn a_manual_source_sends_only_the_saved_cookie() {
        let mut server = mockito::Server::new_async().await;
        let browser = mock_reply(&mut server, "s=browser", Reply::NotSent).await;
        let saved = mock_reply(&mut server, "s=saved", Reply::Status(401)).await;
        let store = signed_in(&[(BrowserType::Chrome, "browser")]);

        let result = fetch(&server, &store, false, Some("s=saved")).await;

        assert!(
            matches!(result, Err(ProviderError::AuthRequired)),
            "{result:?}"
        );
        assert!(store.reads().is_empty());
        browser.assert_async().await;
        saved.assert_async().await;
    }

    #[tokio::test]
    async fn rejected_browser_logins_without_a_saved_cookie_ask_to_sign_in() {
        let mut server = mockito::Server::new_async().await;
        let browser = mock_reply(&mut server, "s=browser", Reply::Status(401)).await;
        let store = signed_in(&[(BrowserType::Chrome, "browser")]);

        let result = fetch(&server, &store, true, None).await;

        assert!(
            matches!(result, Err(ProviderError::AuthRequired)),
            "{result:?}"
        );
        browser.assert_async().await;
    }

    #[tokio::test]
    async fn a_curl_with_cookies_is_used_when_no_browser_is_signed_in() {
        let mut server = mockito::Server::new_async().await;
        let saved = mock_reply(&mut server, "a=b", Reply::Usage).await;

        let result = fetch(
            &server,
            &FakeCookieStore::default(),
            true,
            Some("curl 'https://t3.chat/api' -b 'a=b'"),
        )
        .await;

        assert!(result.is_ok(), "{result:?}");
        saved.assert_async().await;
    }

    #[tokio::test]
    async fn an_automatic_result_names_the_login_that_answered() {
        for (first, second, saved, expected) in [
            (
                Reply::Usage,
                Reply::NotSent,
                Reply::NotSent,
                BrowserType::Chrome.display_name(),
            ),
            (
                Reply::Status(401),
                Reply::Usage,
                Reply::NotSent,
                BrowserType::Edge.display_name(),
            ),
            (
                Reply::Status(401),
                Reply::Status(401),
                Reply::Usage,
                "saved",
            ),
        ] {
            let mut server = mockito::Server::new_async().await;
            let _first = mock_reply(&mut server, "s=first", first).await;
            let _second = mock_reply(&mut server, "s=second", second).await;
            let _saved = mock_reply(&mut server, "s=saved", saved).await;
            let store = signed_in(&[
                (BrowserType::Chrome, "first"),
                (BrowserType::Edge, "second"),
            ]);

            let result = fetch(&server, &store, true, Some("s=saved")).await.unwrap();

            assert_eq!(
                result.account_identity(),
                Some(format!("login:{expected}").as_str())
            );
        }
    }

    #[tokio::test]
    async fn cookies_of_other_t3_chat_hosts_are_never_sent() {
        for automatic in [true, false] {
            let mut server = mockito::Server::new_async().await;
            let mock = mock_reply(&mut server, "s=host; d=domain", Reply::Usage).await;
            let store = FakeCookieStore::default()
                .host_cookies(
                    BrowserType::Chrome,
                    "t3.chat",
                    &[("www.t3.chat", "w", "1"), (".api.t3.chat", "a", "1")],
                )
                .host_cookies(
                    BrowserType::Edge,
                    "t3.chat",
                    &[
                        ("www.t3.chat", "w", "2"),
                        ("t3.chat", "s", "host"),
                        (".t3.chat", "d", "domain"),
                    ],
                );

            let result = fetch(&server, &store, automatic, None).await;

            assert!(result.is_ok(), "automatic {automatic}: {result:?}");
            mock.assert_async().await;
        }
    }

    #[test]
    fn the_apps_leave_the_browser_login_to_the_provider() {
        let provider = T3ChatProvider::new();
        assert!(provider.owns_browser_cookie_resolution());
        assert_eq!(provider.cookie_request_scope(), Some(COOKIE_SCOPE));
    }

    #[test]
    fn polls_use_the_saved_cookie() {
        assert!(T3ChatProvider::new().polls_use_saved_cookie());
    }

    #[test]
    fn cookie_header_wins_over_the_cookie_option() {
        let curl = "curl 'https://t3.chat/api' -b 'a=b' -H 'Cookie: h=1'";
        assert_eq!(cookie_from(curl).as_deref(), Some("h=1"));
    }

    #[test]
    fn curl_without_cookies_is_not_a_cookie_header() {
        for options in [
            "-b cookies.txt",
            "--cookie-jar jar=x",
            "-H 'accept: x'",
            "--data-raw 'text -b x=y'",
            r#"--data-raw "text -b x=y""#,
            "--data-raw $'it\\'s -b x=y'",
        ] {
            let curl = format!("curl 'https://t3.chat/api?x=1' {options}");
            assert_eq!(cookie_from(&curl), None, "{curl}");
        }
    }

    #[test]
    fn plain_cookie_text_is_still_accepted() {
        assert_eq!(cookie_from("a=b").as_deref(), Some("a=b"));
        assert_eq!(cookie_from("Cookie: a=b").as_deref(), Some("a=b"));
    }

    #[test]
    fn cookie_option_keeps_forwarded_headers() {
        let curl = "curl 'https://t3.chat/api' -H 'User-Agent: Browser' -b 'a=b; c=d'";
        let context = T3ChatProvider::request_context_from_raw(curl).unwrap();
        assert_eq!(context.cookie_header, "a=b; c=d");
        assert_eq!(
            context.headers,
            [("User-Agent".to_string(), "Browser".to_string())]
        );
    }

    #[test]
    fn cookies_come_only_from_the_first_commands_options() {
        for (curl, expected) in [
            (
                r#"curl 'https://t3.chat/api' -b 'a=b' --data-raw "text -H 'Cookie: x=y'""#,
                Some("a=b"),
            ),
            ("curl 'https://t3.chat/api' -b # -b 'c=d'", None),
            ("curl 'https://t3.chat/api' -b 'a=b", None),
            (
                "curl 'https://t3.chat/api' -H 'Cookie:' -b 'a=b'",
                Some("a=b"),
            ),
            ("curl 'https://t3.chat/api' -H='Cookie: a=b'", Some("a=b")),
            (
                r"curl 'https://t3.chat/api' -b $'a=b\u0021; c=it\'s'",
                Some("a=b!; c=it's"),
            ),
        ] {
            assert_eq!(cookie_from(curl).as_deref(), expected, "{curl}");
        }
        for end in ["\n", "\r\n", ";", " | ", " & "] {
            for option in ["-b 'a=b'", "-H 'Cookie: a=b'"] {
                let curl = format!("curl 'https://t3.chat/api'{end}curl x {option}");
                assert_eq!(cookie_from(&curl), None, "{curl}");
            }
        }
    }

    #[test]
    fn reads_every_form_of_the_cookie_header() {
        for option in [
            "-H 'Cookie: h=1'",
            "-H'Cookie: h=1'",
            "--header 'Cookie: h=1'",
            "--header='Cookie: h=1'",
        ] {
            let curl = format!("curl 'https://t3.chat/api' -b 'a=b' {option}");
            assert_eq!(cookie_from(&curl).as_deref(), Some("h=1"), "{curl}");
        }
    }

    #[test]
    fn quotes_inside_a_windows_capture_are_kept() {
        let older = concat!(
            "curl \"https://t3.chat/api\" ^\n",
            "  -H \"sec-ch-ua: ^\\^\"Chromium^\\^\";v=^\\^\"112^\\^\"\" ^\n",
            "  -H \"cookie: a=b; c=d\" ^\n",
            "  --compressed",
        );
        for (curl, expected) in [
            (
                "curl --url ^\"https://t3.chat/api^\" -b ^\"eva=^\"^\"Sg4=^\"^\"^\"",
                "eva=\"Sg4=\"",
            ),
            (older, "a=b; c=d"),
        ] {
            assert_eq!(cookie_from(curl).as_deref(), Some(expected), "{curl}");
        }
    }

    #[test]
    fn header_lines_without_a_curl_are_still_accepted() {
        let lines = "-H 'accept: x'\n-H 'Cookie: a=b'";
        let context = T3ChatProvider::request_context_from_raw(lines).unwrap();
        assert_eq!(context.cookie_header, "a=b");
        assert_eq!(context.headers, [("Accept".to_string(), "x".to_string())]);
    }
}
