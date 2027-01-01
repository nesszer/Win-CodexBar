//! Fixture tests for the Refuseless credits endpoint. Fetches use an injected
//! API key and a local mock server, so no test reads the keyring, the
//! environment, or the real Refuseless API.

use super::*;
use mockito::{Matcher, Server};

const KEY: &str = "abl_fixture";
/// The documented example response.
const CONTRACT: &str = r#"{"object":"credits","balance":42.5,"reserved":1.2,"available":41.3,"key_limit":null,"key_spent":3.184211,"key_spent_since":null,"unit":"usd","updated_at":1793836800}"#;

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
        .mock("GET", CREDITS_PATH)
        .match_header("authorization", format!("Bearer {KEY}").as_str())
        .match_header("cookie", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = RefuselessProvider::with_base_url(&server.url())
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    mock.assert_async().await;
    result
}

async fn fetch(body: &str) -> ProviderFetchResult {
    fetch_with(200, body).await.expect("fixture fetch succeeds")
}

fn detail(result: &ProviderFetchResult, id: &str) -> Option<String> {
    result
        .display_details()
        .iter()
        .find(|detail| detail.id() == id)
        .map(|detail| detail.value().to_string())
}

#[tokio::test]
async fn contract_response_shows_dollar_balances_without_a_meter() {
    let result = fetch(CONTRACT).await;
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert!(result.usage.secondary.is_none());
    assert_eq!(detail(&result, "available").as_deref(), Some("$41.30"));
    assert_eq!(detail(&result, "balance").as_deref(), Some("$42.50"));
    assert_eq!(detail(&result, "reserved").as_deref(), Some("$1.20"));
    assert_eq!(detail(&result, "key-spent").as_deref(), Some("$3.18"));
    assert_eq!(
        ProviderId::Refuseless.balance_display_detail_ids(),
        &["available"]
    );
}

#[tokio::test]
async fn optional_fields_and_other_units() {
    let result =
        fetch(r#"{"balance":5,"reserved":0,"available":-0.5,"key_spent":null,"unit":"eur"}"#).await;
    assert_eq!(detail(&result, "available").as_deref(), Some("-0.5 EUR"));
    assert_eq!(detail(&result, "key-spent"), None);
    let result = fetch(r#"{"balance":5,"reserved":0,"available":5}"#).await;
    assert_eq!(detail(&result, "available").as_deref(), Some("$5.00"));
}

#[tokio::test]
async fn malformed_bodies_fail_closed_without_disclosing_the_response() {
    for body in [
        "not-json",
        "[]",
        r#"{"balance":1,"reserved":0}"#,
        r#"{"balance":1,"reserved":0,"available":"private-response-marker"}"#,
        r#"{"balance":1,"reserved":0,"available":1,"unit":7}"#,
        r#"{"balance":1,"reserved":0,"available":1,"unit":" "}"#,
        r#"{"balance":1,"reserved":0,"available":1,"unit":"eur\u001b[2J"}"#,
        r#"{"balance":1,"reserved":0,"available":1,"unit":"abcdefghijklmnopq"}"#,
        r#"{"balance":1e309,"reserved":0,"available":1}"#,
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
async fn http_errors_use_friendly_guidance_and_never_echo_the_body() {
    for (status, expected) in [
        (401, CHECK_KEY),
        (403, ACCOUNT_UNUSABLE),
        (429, RATE_LIMITED),
        (503, REQUEST_FAILED),
        (302, REQUEST_FAILED),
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
async fn redirects_are_not_followed() {
    let mut server = Server::new_async().await;
    let redirect = server
        .mock("GET", CREDITS_PATH)
        .with_status(302)
        .with_header("location", "/moved")
        .expect(1)
        .create_async()
        .await;
    let target = server
        .mock("GET", "/moved")
        .with_body(CONTRACT)
        .expect(0)
        .create_async()
        .await;
    let error = RefuselessProvider::with_base_url(&server.url())
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("redirect is refused");
    assert!(error.to_string().contains(REQUEST_FAILED), "{error}");
    redirect.assert_async().await;
    target.assert_async().await;
}

#[tokio::test]
async fn web_and_cli_sources_are_unsupported() {
    let provider = RefuselessProvider::with_base_url("http://127.0.0.1:9");
    for mode in [SourceMode::Web, SourceMode::Cli] {
        assert!(matches!(
            provider.fetch_usage(&context(mode)).await,
            Err(ProviderError::UnsupportedSource(_))
        ));
    }
}

#[test]
fn api_key_settings_expose_the_refuseless_key_field() {
    let info = crate::settings::get_api_key_providers()
        .into_iter()
        .find(|info| info.id == ProviderId::Refuseless)
        .expect("Refuseless api key metadata");
    assert_eq!(info.api_key_env_var, Some(API_KEY_ENV));
}
