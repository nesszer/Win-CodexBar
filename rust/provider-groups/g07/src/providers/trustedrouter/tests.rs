//! Fixture tests ported from upstream `TestsPlugin/TrustedRouterPluginTests.swift`.
//! Fetches use an injected API key and a local mock server, so no test reads
//! the keyring, the environment, or the real trustedrouter.com API.

use super::*;
use mockito::{Matcher, Server};

const KEY: &str = "tr_fixture";
const USAGE: &str = r#""usage_microdollars":3250000,"usage_daily_microdollars":400000,"usage_weekly_microdollars":1100000,"usage_monthly_microdollars":3250000"#;
const LIMITED: &str = r#"{"data":{"hash":"<key-hash>","name":"example","label":"sk-tr-v1-a...wxyz","disabled":false,"limit":10,"limit_microdollars":10000000,"limit_remaining":6.6,"limit_remaining_microdollars":6600000,"limit_reset":"monthly","include_byok_in_limit":true,"usage":3.25,"usage_microdollars":3250000,"usage_daily":0.4,"usage_daily_microdollars":400000,"usage_weekly":1.1,"usage_weekly_microdollars":1100000,"usage_monthly":3.25,"usage_monthly_microdollars":3250000,"byok_usage":0.0,"byok_usage_microdollars":0,"reserved_microdollars":150000,"expires_at":null,"management":false}}"#;

/// A `data` object with the required spend fields plus the given limit fields.
fn data(limit_fields: &str) -> String {
    format!(r#"{{"data":{{{limit_fields},{USAGE}}}}}"#)
}

fn context(source_mode: SourceMode) -> FetchContext {
    FetchContext {
        source_mode,
        api_key: Some(KEY.to_string()),
        ..FetchContext::default()
    }
}

async fn fetch_with(status: usize, body: &str) -> Result<ProviderFetchResult, ProviderError> {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", KEY_PATH)
        .match_header("authorization", format!("Bearer {KEY}").as_str())
        .match_header("cookie", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = TrustedRouterProvider::with_base_url(&server.url())
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    mock.assert_async().await;
    result
}

async fn fetch(body: &str) -> ProviderFetchResult {
    fetch_with(200, body).await.expect("fixture fetch succeeds")
}

fn detail(result: &ProviderFetchResult, title: &str) -> Option<String> {
    result
        .display_details()
        .iter()
        .find(|detail| detail.title() == title)
        .map(|detail| {
            assert_eq!(detail.section_title(), Some(SECTION));
            detail.value().to_string()
        })
}

#[test]
fn metadata_matches_the_upstream_descriptor() {
    let provider = TrustedRouterProvider::new();
    assert_eq!(provider.id(), ProviderId::TrustedRouter);
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "TrustedRouter");
    assert_eq!(metadata.session_label, "Limit");
    assert_eq!(metadata.weekly_label, "Usage");
    assert_eq!(
        metadata.dashboard_url,
        Some("https://trustedrouter.com/console")
    );
    assert!(!metadata.default_enabled);
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::OAuth]
    );
    assert_eq!(ProviderId::TrustedRouter.cookie_domain(), None);
    assert_eq!(
        ProviderId::from_cli_name("trustedrouter"),
        Some(ProviderId::TrustedRouter)
    );
}

#[tokio::test]
async fn limited_key_shows_the_limit_meter_and_spend_rows_without_a_reset() {
    let result = fetch(LIMITED).await;
    let primary = &result.usage.primary;
    assert!((primary.used_percent - 34.0).abs() < 0.000001);
    assert_eq!(primary.reset_description.as_deref(), Some("$3.40 / $10.00"));
    assert!(primary.description_is_detail);
    assert_eq!(primary.resets_at, None);
    assert_eq!(primary.window_minutes, None);
    assert!(result.usage.secondary.is_none());
    assert!(result.cost.is_none());
    assert_eq!(result.usage.login_method, None);
    assert_eq!(result.source_label, "api");
    assert_eq!(detail(&result, "Remaining").as_deref(), Some("$6.60"));
    assert_eq!(detail(&result, "Spending limit").as_deref(), Some("$10.00"));
    assert_eq!(detail(&result, "Today").as_deref(), Some("$0.40"));
    assert_eq!(detail(&result, "This week").as_deref(), Some("$1.10"));
    assert_eq!(detail(&result, "This month").as_deref(), Some("$3.25"));
    assert_eq!(detail(&result, "Total usage").as_deref(), Some("$3.25"));
    assert_eq!(detail(&result, "Limit"), None);
}

#[tokio::test]
async fn unlimited_key_shows_spend_only() {
    let result = fetch(&data(
        r#""limit_microdollars":null,"limit_remaining_microdollars":null"#,
    ))
    .await;
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert_eq!(result.usage.primary_label.as_deref(), Some("Spend"));
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some("$3.25 spent")
    );
    assert_eq!(detail(&result, "Remaining"), None);
    assert_eq!(detail(&result, "Spending limit"), None);
    assert_eq!(detail(&result, "Today").as_deref(), Some("$0.40"));
    assert_eq!(detail(&result, "This week").as_deref(), Some("$1.10"));
    assert_eq!(detail(&result, "This month").as_deref(), Some("$3.25"));
    assert_eq!(detail(&result, "Total usage").as_deref(), Some("$3.25"));
}

#[tokio::test]
async fn exhausted_limit_reads_one_hundred_percent() {
    let result = fetch(&data(
        r#""limit_microdollars":10000000,"limit_remaining_microdollars":0"#,
    ))
    .await;
    assert_eq!(result.usage.primary.used_percent, 100.0);
    assert_eq!(detail(&result, "Remaining").as_deref(), Some("$0.00"));
}

#[tokio::test]
async fn zero_limit_hides_the_meter_but_keeps_the_limit_rows() {
    let result = fetch(&data(
        r#""limit_microdollars":0,"limit_remaining_microdollars":0"#,
    ))
    .await;
    assert!(result.usage.primary.hidden_on_card);
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some("$0.00 / $0.00")
    );
    assert_eq!(detail(&result, "Remaining").as_deref(), Some("$0.00"));
    assert_eq!(detail(&result, "Spending limit").as_deref(), Some("$0.00"));
}

#[tokio::test]
async fn malformed_responses_fail_closed_without_disclosing_the_response() {
    let bodies = [
        "not-json".to_string(),
        "[]".to_string(),
        "{}".to_string(),
        r#"{"data":[]}"#.to_string(),
        // Upstream float-only copies are never a fallback.
        r#"{"data":{"usage":3.25,"usage_daily":0.4,"usage_weekly":1.1,"usage_monthly":3.25}}"#
            .to_string(),
        data(r#""limit_microdollars":10000000,"limit_remaining_microdollars":null"#),
        data(r#""limit_microdollars":null,"limit_remaining_microdollars":6600000"#),
        data(r#""limit_remaining_microdollars":6600000"#),
        data(r#""limit_remaining_microdollars":null"#),
        data(r#""limit_microdollars":"10000000","limit_remaining_microdollars":6600000"#),
        data(r#""limit_microdollars":10000000,"limit_remaining_microdollars":-1"#),
        data(r#""limit_microdollars":10000000,"limit_remaining_microdollars":6600000.5"#),
        r#"{"data":{"limit_microdollars":null,"limit_remaining_microdollars":null,"usage_microdollars":"private-response-marker","usage_daily_microdollars":400000,"usage_weekly_microdollars":1100000,"usage_monthly_microdollars":3250000}}"#.to_string(),
        r#"{"data":{"limit_microdollars":null,"limit_remaining_microdollars":null,"usage_microdollars":true,"usage_daily_microdollars":400000,"usage_weekly_microdollars":1100000,"usage_monthly_microdollars":3250000}}"#.to_string(),
        r#"{"data":{"limit_microdollars":null,"limit_remaining_microdollars":null,"usage_microdollars":3250000,"usage_daily_microdollars":null,"usage_weekly_microdollars":1100000,"usage_monthly_microdollars":3250000}}"#.to_string(),
        data(r#""limit_microdollars":1e309,"limit_remaining_microdollars":6600000"#),
    ];
    for body in bodies {
        let error = fetch_with(200, &body).await.expect_err(&body);
        assert!(
            matches!(error, ProviderError::Parse(_)),
            "{body}: {error:?}"
        );
        assert!(!error.to_string().contains("private-response-marker"));
    }
}

#[tokio::test]
async fn http_errors_use_friendly_guidance_and_never_echo_the_body() {
    for (status, expected) in [
        (401, CHECK_KEY),
        (403, CHECK_KEY),
        (429, RATE_LIMITED),
        (500, REQUEST_FAILED),
        (404, REQUEST_FAILED),
    ] {
        let error = fetch_with(status, "private-response-marker")
            .await
            .expect_err("HTTP error");
        let message = error.to_string();
        assert!(message.contains(expected), "{status}: {message}");
        assert!(!message.contains("private-response-marker"));
    }
}

#[tokio::test]
async fn does_not_follow_key_endpoint_redirects() {
    let mut server = Server::new_async().await;
    let redirect = server
        .mock("GET", KEY_PATH)
        .match_header("authorization", format!("Bearer {KEY}").as_str())
        .with_status(302)
        .with_header("location", &format!("{}/redirected", server.url()))
        .expect(1)
        .create_async()
        .await;
    let target = server
        .mock("GET", "/redirected")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(LIMITED)
        .expect(0)
        .create_async()
        .await;

    let error = TrustedRouterProvider::with_base_url(&server.url())
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .unwrap_err();

    redirect.assert_async().await;
    target.assert_async().await;
    assert!(error.to_string().contains(REQUEST_FAILED), "{error}");
}

#[tokio::test]
async fn web_and_cli_sources_are_unsupported() {
    let provider = TrustedRouterProvider::with_base_url("http://127.0.0.1:9");
    for mode in [SourceMode::Web, SourceMode::Cli] {
        assert!(matches!(
            provider.fetch_usage(&context(mode)).await,
            Err(ProviderError::UnsupportedSource(_))
        ));
    }
}
