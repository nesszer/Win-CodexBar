//! Token Plan lane through the real fetch against a local server.

use super::*;
use mockito::Matcher;

const TOKEN_PLAN_BODY: &str = r#"{"object":"token_plan","plan_code":"lite",
    "period":{"start_at":"2026-11-11 00:00:00","end_at":"2026-12-11 00:00:00"},
    "quota":{"total_credits":4100,"used_credits":1400,"remaining_credits":2700}}"#;
const BALANCE_BODY: &str = r#"{"code":0,"data":{"balance":"12.34","currency":"CNY"}}"#;
const SESSION_COOKIE: &str = "api-platform_serviceToken=fixture; userId=1";

fn context(source_mode: SourceMode, api_key: Option<&str>) -> FetchContext {
    FetchContext {
        source_mode,
        api_key: api_key.map(str::to_owned),
        api_region: Some("sgp".into()),
        manual_cookie_header: Some(SESSION_COOKIE.into()),
        ..FetchContext::default()
    }
}

/// True when no key resolves from the keyring or MIMO_API_KEY, so the
/// cookie-lane test never sees a real credential.
fn no_api_key_resolvable() -> bool {
    crate::providers::resolve_api_key(
        None,
        token_plan::CREDENTIAL_TARGET,
        &[token_plan::API_KEY_ENV],
    )
    .is_err()
}

#[tokio::test]
async fn api_source_gets_the_token_plan_with_bearer_auth_and_no_cookie() {
    let mut server = mockito::Server::new_async().await;
    let token_plan = server
        .mock("GET", "/v1/platform/token_plan")
        .match_header("authorization", "Bearer tp-fixture")
        .match_header("cookie", Matcher::Missing)
        .with_status(200)
        .with_body(TOKEN_PLAN_BODY)
        .expect(1)
        .create_async()
        .await;
    let console = server
        .mock("GET", Matcher::Regex("^/api/".into()))
        .expect(0)
        .create_async()
        .await;

    let result = MiMoProvider::with_origin(&server.url())
        .fetch_usage(&context(SourceMode::OAuth, Some(" tp-fixture ")))
        .await
        .unwrap();

    token_plan.assert_async().await;
    console.assert_async().await;
    assert_eq!(result.source_label, "api");
    assert_eq!(result.usage.primary.quota_limit, Some(4100.0));
    assert_eq!(result.usage.login_method.as_deref(), Some("Lite"));
}

#[tokio::test]
async fn token_plan_statuses_map_to_upstream_errors_and_states() {
    for (status, message, expired) in [
        (401, token_plan::KEY_REJECTED, true),
        (403, token_plan::KEY_REJECTED, true),
        (
            429,
            "MiMo is rate limiting requests. Try again later.",
            false,
        ),
        (500, "MiMo request failed. Try refreshing later.", false),
    ] {
        let mut server = mockito::Server::new_async().await;
        let _token_plan = server
            .mock("GET", "/v1/platform/token_plan")
            .with_status(status)
            .create_async()
            .await;
        let provider = MiMoProvider::with_origin(&server.url());

        let err = provider
            .fetch_usage(&context(SourceMode::OAuth, Some("tp-fixture")))
            .await
            .expect_err("non-200 must fail");

        assert_eq!(err.to_string(), message, "{status}");
        assert_eq!(
            provider.error_state_kind(&err) == ProviderStateKind::ExpiredSession,
            expired,
            "{status}"
        );
    }
}

#[tokio::test]
async fn auto_with_a_key_never_falls_back_to_cookies() {
    let mut server = mockito::Server::new_async().await;
    let token_plan = server
        .mock("GET", "/v1/platform/token_plan")
        .with_status(500)
        .expect(1)
        .create_async()
        .await;
    let console = server
        .mock("GET", Matcher::Regex("^/api/".into()))
        .expect(0)
        .create_async()
        .await;

    let err = MiMoProvider::with_origin(&server.url())
        .fetch_usage(&context(SourceMode::Auto, Some("tp-fixture")))
        .await
        .expect_err("the key lane error stays visible");

    token_plan.assert_async().await;
    console.assert_async().await;
    assert_eq!(
        err.to_string(),
        "MiMo request failed. Try refreshing later."
    );
}

#[tokio::test]
async fn auto_without_a_key_takes_the_cookie_lane() {
    if !no_api_key_resolvable() {
        return;
    }
    let mut server = mockito::Server::new_async().await;
    let token_plan = server
        .mock("GET", "/v1/platform/token_plan")
        .expect(0)
        .create_async()
        .await;
    let balance = server
        .mock("GET", "/api/v1/balance")
        .match_header(
            "cookie",
            Matcher::Regex("api-platform_serviceToken=fixture".into()),
        )
        .with_status(200)
        .with_body(BALANCE_BODY)
        .expect(1)
        .create_async()
        .await;

    let result = MiMoProvider::with_origin(&server.url())
        .fetch_usage(&context(SourceMode::Auto, None))
        .await
        .unwrap();

    token_plan.assert_async().await;
    balance.assert_async().await;
    assert_eq!(result.source_label, "web");
}
