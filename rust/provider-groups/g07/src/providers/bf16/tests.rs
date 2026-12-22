//! Fixture tests for the bf16.ai `/v1/me` balance and limits endpoint.
//! Fetches use an injected API key and a local mock server, so no test reads
//! the keyring, the environment, or the live bf16.ai API.

use super::*;
use mockito::{Matcher, Server};

const KEY: &str = "sk-bf16-v1-fixture";
const PRIVATE_MARKER: &str = "private-response-marker";
const CONTRACT: &str = r#"{
  "object": "account",
  "balance": { "available_usd": 24.5, "reserved_usd": 0.15 },
  "tier": {
    "id": "L1",
    "name": "Tier L1",
    "max_concurrent_requests": 10,
    "max_input_tokens": 1048576,
    "requests_per_minute": 60
  },
  "concurrency": { "limit": 10, "in_use": 2 },
  "next_tier": {
    "id": "L2",
    "name": "Tier L2",
    "max_concurrent_requests": 25,
    "top_up_needed_usd": 40
  },
  "email": "hidden@example.com"
}"#;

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
        .match_header("accept", "application/json")
        .match_header("cookie", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = Bf16Provider::with_base_url(&server.url())
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    mock.assert_async().await;
    result
}

async fn fetch(body: &str) -> ProviderFetchResult {
    fetch_with(200, body).await.expect("fixture fetch succeeds")
}

fn error_of(result: Result<ProviderFetchResult, ProviderError>) -> ProviderError {
    match result {
        Ok(_) => panic!("expected the fetch to fail"),
        Err(error) => error,
    }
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
fn metadata_matches_provider_spec() {
    let provider = Bf16Provider::new();
    assert_eq!(provider.id(), ProviderId::Bf16);
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "bf16.ai");
    assert_eq!(metadata.session_label, "Balance");
    assert_eq!(metadata.weekly_label, "Balance");
    assert_eq!(
        metadata.dashboard_url,
        Some("https://bf16.ai/dashboard/credits")
    );
    assert_eq!(metadata.status_page_url, None);
    assert_eq!(ProviderId::Bf16.cookie_domain(), None);
    assert_eq!(ProviderId::from_cli_name("bf16"), Some(ProviderId::Bf16));
    assert_eq!(ProviderId::from_cli_name("bf16.ai"), Some(ProviderId::Bf16));
    assert!(ProviderId::Bf16.is_balance_only());
    assert_eq!(ProviderId::Bf16.balance_display_detail_ids(), &["balance"]);
}

#[tokio::test]
async fn contract_response_maps_balance_and_limits_without_identity() {
    let result = fetch(CONTRACT).await;
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert!(result.usage.primary.description_is_detail);
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some("$24.50")
    );
    assert_eq!(result.usage.primary.resets_at, None);
    assert!(result.usage.secondary.is_none());
    assert!(result.cost.is_none());
    assert_eq!(result.usage.login_method.as_deref(), Some(LOGIN_METHOD));
    assert_eq!(detail(&result, "Balance").as_deref(), Some("$24.50"));
    assert_eq!(detail(&result, "Reserved").as_deref(), Some("$0.15"));
    assert_eq!(detail(&result, "Tier").as_deref(), Some("Tier L1"));
    assert_eq!(detail(&result, "Concurrency").as_deref(), Some("2 / 10"));
    assert_eq!(detail(&result, "Rate limit").as_deref(), Some("60 RPM"));
    for row in result.display_details() {
        assert!(!row.value().contains("hidden@example.com"));
    }
}

#[tokio::test]
async fn minimal_and_zero_balance_responses_render_cleanly() {
    let minimal = fetch(r#"{"balance":{"available_usd":0}}"#).await;
    assert_eq!(detail(&minimal, "Balance").as_deref(), Some("$0.00"));
    assert_eq!(detail(&minimal, "Reserved"), None);
    assert_eq!(detail(&minimal, "Tier"), None);
    assert_eq!(detail(&minimal, "Concurrency"), None);
    assert_eq!(detail(&minimal, "Rate limit"), None);

    let negative =
        fetch(r#"{"object":"account","balance":{"available_usd":-1.5,"reserved_usd":0}}"#).await;
    assert_eq!(detail(&negative, "Balance").as_deref(), Some("-$1.50"));
    assert_eq!(detail(&negative, "Reserved").as_deref(), Some("$0.00"));
}

#[tokio::test]
async fn malformed_success_bodies_fail_closed_without_echoing_the_body() {
    let long_tier = "T".repeat(MAX_TIER_NAME_LEN + 1);
    let bodies = [
        "not-json".to_string(),
        "[]".to_string(),
        "{}".to_string(),
        r#"{"object":"model","balance":{"available_usd":1}}"#.to_string(),
        r#"{"object":123,"balance":{"available_usd":1}}"#.to_string(),
        r#"{"balance":[]}"#.to_string(),
        r#"{"balance":{}}"#.to_string(),
        r#"{"balance":{"available_usd":"24.50"}}"#.to_string(),
        r#"{"balance":{"available_usd":null}}"#.to_string(),
        r#"{"balance":{"available_usd":1e309}}"#.to_string(),
        r#"{"balance":{"available_usd":1,"reserved_usd":-0.01}}"#.to_string(),
        format!(r#"{{"balance":{{"available_usd":1,"reserved_usd":"{PRIVATE_MARKER}"}}}}"#),
        r#"{"balance":{"available_usd":1},"tier":[]}"#.to_string(),
        r#"{"balance":{"available_usd":1},"tier":{"name":"   "}}"#.to_string(),
        format!(r#"{{"balance":{{"available_usd":1}},"tier":{{"name":"{long_tier}"}}}}"#),
        r#"{"balance":{"available_usd":1},"tier":{"name":"Tier\nInjected"}}"#.to_string(),
        r#"{"balance":{"available_usd":1},"tier":{"requests_per_minute":-1}}"#.to_string(),
        r#"{"balance":{"available_usd":1},"tier":{"requests_per_minute":1.5}}"#.to_string(),
        r#"{"balance":{"available_usd":1},"concurrency":{"in_use":1}}"#.to_string(),
        r#"{"balance":{"available_usd":1},"concurrency":{"in_use":-1,"limit":10}}"#.to_string(),
        r#"{"balance":{"available_usd":1},"concurrency":{"in_use":1,"limit":1.5}}"#.to_string(),
    ];
    for body in bodies {
        let error = error_of(fetch_with(200, &body).await);
        assert!(
            matches!(error, ProviderError::Parse(_)),
            "{body}: {error:?}"
        );
        assert!(!error.to_string().contains(PRIVATE_MARKER));
    }
}

#[tokio::test]
async fn http_errors_map_to_fixed_messages_without_echoing_the_body() {
    for (status, expected) in [
        (401, CHECK_KEY),
        (403, CHECK_KEY),
        (429, RATE_LIMITED),
        (500, REQUEST_FAILED),
        (404, REQUEST_FAILED),
    ] {
        match error_of(fetch_with(status, PRIVATE_MARKER).await) {
            ProviderError::Other(message) => {
                assert_eq!(message, expected, "status {status}");
                assert!(!message.contains(PRIVATE_MARKER), "status {status}");
            }
            other => panic!("status {status}: {other:?}"),
        }
    }
}

#[tokio::test]
async fn rejected_key_is_an_expired_session_and_rate_limits_stay_unknown() {
    let provider = Bf16Provider::new();
    let rejected = error_of(fetch_with(401, PRIVATE_MARKER).await);
    assert_eq!(
        provider.error_state_kind(&rejected),
        ProviderStateKind::ExpiredSession
    );
    let forbidden = error_of(fetch_with(403, PRIVATE_MARKER).await);
    assert_eq!(
        provider.error_state_kind(&forbidden),
        ProviderStateKind::ExpiredSession
    );
    let limited = error_of(fetch_with(429, PRIVATE_MARKER).await);
    assert_eq!(
        provider.error_state_kind(&limited),
        ProviderStateKind::Unknown
    );
    assert_eq!(
        provider.error_state_kind(&ProviderError::NotInstalled(CHECK_KEY.into())),
        ProviderStateKind::NeedsAuthentication
    );
}

#[tokio::test]
async fn web_and_cli_sources_are_unsupported() {
    let provider = Bf16Provider::with_base_url("http://127.0.0.1:9");
    for mode in [SourceMode::Web, SourceMode::Cli] {
        assert!(matches!(
            error_of(provider.fetch_usage(&context(mode)).await),
            ProviderError::UnsupportedSource(_)
        ));
    }
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::OAuth]
    );
}

#[tokio::test]
async fn balance_row_is_the_declared_tray_balance_detail() {
    let result = fetch(CONTRACT).await;
    let tray_balance = ProviderId::Bf16
        .balance_display_detail_ids()
        .iter()
        .find_map(|id| {
            result
                .display_details()
                .iter()
                .find(|detail| detail.id() == *id)
        })
        .map(|detail| detail.value());
    assert_eq!(tray_balance, Some("$24.50"));
}

#[test]
fn api_key_settings_expose_the_bf16_key_field() {
    let info = crate::settings::get_api_key_providers()
        .into_iter()
        .find(|info| info.id == ProviderId::Bf16)
        .expect("bf16 api key metadata");
    assert_eq!(info.name, "bf16.ai");
    assert_eq!(info.api_key_env_var, Some(API_KEY_ENV));
    assert_eq!(info.dashboard_url, Some("https://bf16.ai/dashboard/keys"));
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
    let result = Bf16Provider::with_base_url(&base)
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    first.assert_async().await;
    redirected.assert_async().await;
    assert!(matches!(result, Err(ProviderError::Other(ref message)) if message == REQUEST_FAILED));
}
