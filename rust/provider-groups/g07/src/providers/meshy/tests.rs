//! Fixture tests for the Meshy balance endpoint, adapted from upstream
//! `Resources/Plugins/meshy.ts` and `MeshyProviderTests.swift`. Fetches use an
//! injected API key and a local mock server, so no test reads the keyring, the
//! environment, or the real Meshy API.

use super::*;
use mockito::{Matcher, Server};

const KEY: &str = "meshy_fixture";
const CONTRACT: &str = r#"{"balance":1500,"extra":1}"#;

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
        .mock("GET", BALANCE_PATH)
        .match_header("authorization", format!("Bearer {KEY}").as_str())
        .match_header("user-agent", USER_AGENT)
        .match_header("cookie", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = MeshyProvider::with_base_url(&server.url())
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
    let provider = MeshyProvider::new();
    assert_eq!(provider.id(), ProviderId::Meshy);
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "Meshy");
    assert_eq!(metadata.session_label, "Credits");
    assert_eq!(metadata.weekly_label, "Credits");
    assert_eq!(
        metadata.dashboard_url,
        Some("https://www.meshy.ai/developers/keys")
    );
    assert!(!metadata.default_enabled);
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::OAuth]
    );
    assert_eq!(ProviderId::Meshy.cookie_domain(), None);
    assert_eq!(ProviderId::from_cli_name("meshy"), Some(ProviderId::Meshy));
}

#[tokio::test]
async fn contract_response_yields_a_single_balance_row_without_a_meter() {
    let result = fetch(CONTRACT).await;
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert!(result.usage.primary.description_is_detail);
    assert_eq!(result.usage.primary_label.as_deref(), Some("Balance"));
    assert_eq!(result.usage.primary.resets_at, None);
    assert!(result.usage.secondary.is_none());
    assert!(result.cost.is_none());
    assert_eq!(result.source_label, "api");
    assert_eq!(detail(&result, "Balance").as_deref(), Some("1,500"));
    assert_eq!(result.display_details().len(), 1);
}

#[tokio::test]
async fn zero_balance_renders_as_plain_zero() {
    let result = fetch(r#"{"balance":0}"#).await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("0"));
}

#[tokio::test]
async fn safe_integer_boundaries_and_integral_floats_are_accepted() {
    for (body, expected) in [
        (r#"{"balance":9007199254740991}"#, "9,007,199,254,740,991"),
        (r#"{"balance":1500.0}"#, "1,500"),
    ] {
        let result = fetch(body).await;
        assert_eq!(
            detail(&result, "Balance").as_deref(),
            Some(expected),
            "{body}"
        );
    }
}

#[tokio::test]
async fn malformed_bodies_fail_closed_without_defaulting_to_zero() {
    for body in [
        "not-json",
        "[]",
        "{}",
        r#"{"balance":-1}"#,
        r#"{"balance":null}"#,
        r#"{"balance":"1500"}"#,
        r#"{"balance":true}"#,
        r#"{"balance":1500.5}"#,
        r#"{"balance":9007199254740992}"#,
        r#"{"balance":1e309}"#,
    ] {
        let error = fetch_with(200, body).await.expect_err(body);
        assert!(
            matches!(error, ProviderError::Parse(_)),
            "{body}: {error:?}"
        );
        assert!(!error.to_string().contains("balance"));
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
async fn web_and_cli_sources_are_unsupported() {
    let provider = MeshyProvider::with_base_url("http://127.0.0.1:9");
    for mode in [SourceMode::Web, SourceMode::Cli] {
        assert!(matches!(
            provider.fetch_usage(&context(mode)).await,
            Err(ProviderError::UnsupportedSource(_))
        ));
    }
}

#[test]
fn missing_key_maps_to_the_settings_guidance() {
    assert!(matches!(
        missing_key(()),
        ProviderError::NotInstalled(message) if message == MISSING_KEY
    ));
}

#[tokio::test]
async fn balance_row_is_the_declared_tray_balance_detail() {
    let result = fetch(CONTRACT).await;
    let tray_balance = ProviderId::Meshy
        .balance_display_detail_ids()
        .iter()
        .find_map(|id| {
            result
                .display_details()
                .iter()
                .find(|detail| detail.id() == *id)
        })
        .map(|detail| detail.value());
    assert_eq!(tray_balance, Some("1,500"));
}

#[test]
fn api_key_settings_expose_the_meshy_key_field() {
    let info = crate::settings::get_api_key_providers()
        .into_iter()
        .find(|info| info.id == ProviderId::Meshy)
        .expect("Meshy api key metadata");
    assert_eq!(info.name, "Meshy");
    assert_eq!(info.api_key_env_var, Some(API_KEY_ENV));
    assert_eq!(
        info.api_key_help,
        Some("API key from meshy.ai developer settings. Or set MESHY_API_KEY.")
    );
    assert_eq!(
        info.dashboard_url,
        Some("https://www.meshy.ai/developers/keys")
    );
}

#[tokio::test]
async fn redirects_are_not_followed_with_the_api_key() {
    let mut server = Server::new_async().await;
    let base = server.url();
    let redirected = server
        .mock("GET", "/redirected")
        .expect(0)
        .create_async()
        .await;
    let location = format!("{base}/redirected");
    let first = server
        .mock("GET", BALANCE_PATH)
        .match_header("authorization", format!("Bearer {KEY}").as_str())
        .with_status(302)
        .with_header("location", location.as_str())
        .expect(1)
        .create_async()
        .await;
    let result = MeshyProvider::with_base_url(&base)
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    first.assert_async().await;
    redirected.assert_async().await;
    assert!(matches!(result, Err(ProviderError::Other(ref message)) if message == REQUEST_FAILED));
}
