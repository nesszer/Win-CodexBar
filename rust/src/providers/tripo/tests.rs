//! Fixture tests for the Tripo balance endpoint, adapted from upstream
//! `TestsPlugin/TripoPluginTests.swift`. Fetches use an injected API key and a
//! local mock server, so no test reads the keyring, the environment, or the
//! real Tripo API.

use super::*;
use mockito::{Matcher, Server};

const KEY: &str = "tripo_fixture";
const CONTRACT: &str = r#"{"code":0,"data":{"balance":125.75,"frozen":20.25}}"#;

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
        .match_header("cookie", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = TripoProvider::with_base_url(&server.url())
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
    let provider = TripoProvider::new();
    assert_eq!(provider.id(), ProviderId::Tripo);
    assert_eq!(API_BASE, "https://openapi.tripo3d.ai");
    assert_eq!(BALANCE_PATH, "/v3/account/balance");
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "Tripo");
    assert_eq!(metadata.session_label, "Credits");
    assert_eq!(metadata.weekly_label, "Credits");
    assert_eq!(
        metadata.dashboard_url,
        Some("https://developers.tripo3d.ai/en/billing")
    );
    assert_eq!(
        metadata.status_page_url,
        Some("https://tripo3d.statuspage.io")
    );
    assert!(!metadata.default_enabled);
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::OAuth]
    );
    assert_eq!(ProviderId::Tripo.cookie_domain(), None);
    assert_eq!(ProviderId::from_cli_name("tripo"), Some(ProviderId::Tripo));
}

#[tokio::test]
async fn contract_response_yields_available_and_reserved_credits_without_a_meter() {
    let result = fetch(CONTRACT).await;
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert_eq!(result.usage.primary.resets_at, None);
    assert!(result.usage.secondary.is_none());
    assert!(result.cost.is_none());
    assert_eq!(detail(&result, "Balance").as_deref(), Some("125.75"));
    assert_eq!(detail(&result, "Reserved").as_deref(), Some("20.25"));
}

#[tokio::test]
async fn zero_balances_render_as_plain_zero() {
    let result = fetch(r#"{"code":0,"data":{"balance":0,"frozen":0}}"#).await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("0"));
    assert_eq!(detail(&result, "Reserved").as_deref(), Some("0"));
}

#[tokio::test]
async fn malformed_bodies_fail_closed_without_disclosing_the_response() {
    for body in [
        "not-json",
        "[]",
        "{}",
        r#"{"code":0,"data":[]}"#,
        r#"{"code":false,"data":{"balance":1,"frozen":0}}"#,
        r#"{"code":0,"data":{"frozen":0}}"#,
        r#"{"code":0,"data":{"balance":null,"frozen":0}}"#,
        r#"{"code":0,"data":{"balance":1,"frozen":"private-response-marker"}}"#,
        r#"{"code":0,"data":{"balance":1}}"#,
        r#"{"code":0,"data":{"balance":"100","frozen":0}}"#,
        r#"{"code":0,"data":{"balance":true,"frozen":0}}"#,
        r#"{"code":0,"data":{"balance":-1,"frozen":0}}"#,
        r#"{"code":0,"data":{"balance":1,"frozen":-1}}"#,
        r#"{"code":0,"data":{"balance":1e309,"frozen":0}}"#,
    ] {
        let error = fetch_with(200, body).await.expect_err(body);
        assert!(
            matches!(error, ProviderError::Parse(_)),
            "{body}: {error:?}"
        );
        assert!(!error.to_string().contains("private-response-marker"));
    }
}

#[tokio::test]
async fn non_zero_envelope_code_is_a_request_failure_without_the_message() {
    let error = fetch_with(200, r#"{"code":1,"message":"private-response-marker"}"#)
        .await
        .expect_err("envelope error");
    assert!(matches!(error, ProviderError::Other(_)), "{error:?}");
    let message = error.to_string();
    assert!(message.contains(REQUEST_FAILED), "{message}");
    assert!(!message.contains("private-response-marker"));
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
    let provider = TripoProvider::with_base_url("http://127.0.0.1:9");
    for mode in [SourceMode::Web, SourceMode::Cli] {
        assert!(matches!(
            provider.fetch_usage(&context(mode)).await,
            Err(ProviderError::UnsupportedSource(_))
        ));
    }
}

#[tokio::test]
async fn integral_float_envelope_code_counts_as_an_integer() {
    let result = fetch(r#"{"code":0.0,"data":{"balance":125.75,"frozen":20.25}}"#).await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("125.75"));
    assert_eq!(detail(&result, "Reserved").as_deref(), Some("20.25"));
    let failed = fetch_with(200, r#"{"code":1.0,"message":"private-response-marker"}"#).await;
    assert!(matches!(failed, Err(ProviderError::Other(ref message)) if message == REQUEST_FAILED));
}

#[test]
fn missing_key_maps_to_the_settings_guidance() {
    assert!(matches!(
        missing_key(()),
        ProviderError::NotInstalled(message) if message == CHECK_KEY
    ));
}

#[tokio::test]
async fn balance_row_is_the_declared_tray_balance_detail() {
    let result = fetch(CONTRACT).await;
    let tray_balance = ProviderId::Tripo
        .balance_display_detail_ids()
        .iter()
        .find_map(|id| {
            result
                .display_details()
                .iter()
                .find(|detail| detail.id() == *id)
        })
        .map(|detail| detail.value());
    assert_eq!(tray_balance, Some("125.75"));
}

#[test]
fn api_key_settings_expose_the_tripo_key_field() {
    let info = crate::settings::get_api_key_providers()
        .into_iter()
        .find(|info| info.id == ProviderId::Tripo)
        .expect("Tripo api key metadata");
    assert_eq!(info.name, "Tripo");
    assert_eq!(info.api_key_env_var, Some(API_KEY_ENV));
    assert_eq!(
        info.dashboard_url,
        Some("https://developers.tripo3d.ai/en/keys")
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
    let result = TripoProvider::with_base_url(&base)
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    first.assert_async().await;
    redirected.assert_async().await;
    assert!(matches!(result, Err(ProviderError::Other(ref message)) if message == REQUEST_FAILED));
}

#[tokio::test]
async fn brief_line_shows_the_balance_as_the_headline_value() {
    let result = fetch(CONTRACT).await;
    let line = crate::cli::usage::render_brief_text(ProviderId::Tripo, &result);
    assert!(line.contains("Balance 125.75"), "{line}");
    assert!(!line.contains("unavailable"), "{line}");
}

#[tokio::test]
async fn full_text_output_does_not_echo_the_credits_label() {
    let result = fetch(CONTRACT).await;
    let text =
        crate::cli::usage::render_text_with_status(ProviderId::Tripo, &result, None, false, None);
    assert!(!text.contains("Credits: Credits"), "{text}");
    assert!(text.contains("Balance: 125.75"), "{text}");
}
