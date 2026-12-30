//! Token Plan lane through the real fetch against a local server.

use super::*;
use crate::browser::detection::BrowserType;
use crate::browser::session_scan::test_support::FakeCookieStore;
use mockito::Matcher;

const TOKEN_PLAN_BODY: &str = r#"{"object":"token_plan","plan_code":"lite",
    "period":{"start_at":"2026-11-11 00:00:00","end_at":"2026-12-11 00:00:00"},
    "quota":{"total_credits":4100,"used_credits":1400,"remaining_credits":2700}}"#;
const BALANCE_BODY: &str = r#"{"code":0,"data":{"balance":"12.34","currency":"CNY"}}"#;
const SESSION_COOKIE: &str = "mimo-mi-st_serviceToken=fixture; userId=1";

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
async fn old_console_cookie_asks_for_a_replacement() {
    let provider = MiMoProvider::with_origin("http://127.0.0.1:9");
    let fetch = |header: &str| {
        let ctx = FetchContext {
            manual_cookie_header: Some(header.into()),
            ..context(SourceMode::Web, None)
        };
        let provider = &provider;
        async move { provider.fetch_usage(&ctx).await.expect_err("no session") }
    };

    for header in [
        "api-platform_serviceToken=old; userId=1",
        "Cookie: api-platform_serviceToken=old; userId=1",
    ] {
        let old = fetch(header).await;
        assert_eq!(old.to_string(), OLD_CONSOLE_COOKIE);
        // This variant is what hooks and `diagnose` report as an auth failure.
        assert!(matches!(old, ProviderError::BrowserSignInRequired { .. }));
        assert_eq!(
            provider.error_state_kind(&old),
            ProviderStateKind::ExpiredSession
        );
    }
    assert_eq!(
        normalize_cookie_header("Cookie: mimo-mi-st_serviceToken=t; userId=1").as_deref(),
        Some("mimo-mi-st_serviceToken=t; userId=1")
    );

    let unrelated = fetch("userId=1").await;
    assert!(matches!(unrelated, ProviderError::NoCookies));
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
            Matcher::Regex("mimo-mi-st_serviceToken=fixture".into()),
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

/// One Chrome browser with two profiles. Profile A holds a session the console
/// rejects; profile B holds a live one. Each profile is read on its own.
struct TwoProfileSessions;

impl TwoProfileSessions {
    fn profile(name: &str) -> crate::browser::detection::BrowserProfile {
        crate::browser::detection::BrowserProfile {
            name: name.into(),
            path: std::path::PathBuf::from(format!("fake/{name}")),
            is_default: name == "A",
        }
    }
}

fn session_cookie(name: &str, value: &str, domain: &str, expires: i64) -> Cookie {
    Cookie {
        name: name.into(),
        value: value.into(),
        domain: domain.into(),
        path: "/".into(),
        expires: Some(expires),
        is_secure: true,
        is_http_only: true,
    }
}

impl crate::browser::session_scan::BrowserCookieStore for TwoProfileSessions {
    fn detect_browsers(&self) -> Vec<crate::browser::detection::DetectedBrowser> {
        vec![crate::browser::detection::DetectedBrowser {
            browser_type: crate::browser::detection::BrowserType::Chrome,
            user_data_dir: std::path::PathBuf::from("fake"),
            profiles: vec![Self::profile("A"), Self::profile("B")],
        }]
    }

    fn read_cookies(
        &self,
        browser: &crate::browser::detection::DetectedBrowser,
        _domain: &str,
    ) -> Result<Vec<Cookie>, crate::browser::cookies::CookieError> {
        let mut cookies = Vec::new();
        for profile in &browser.profiles {
            match profile.name.as_str() {
                "A" => {
                    cookies.push(session_cookie("userId", "user-a", ".mi.com", 1));
                    cookies.push(session_cookie(
                        "mimo-mi-st_serviceToken",
                        "token-a",
                        "mimo.mi.com",
                        9,
                    ));
                }
                "B" => {
                    cookies.push(session_cookie("userId", "user-b", ".mi.com", 9));
                    cookies.push(session_cookie(
                        "mimo-mi-st_serviceToken",
                        "token-b",
                        "mimo.mi.com",
                        1,
                    ));
                }
                _ => {}
            }
        }
        Ok(cookies)
    }
}

#[tokio::test]
async fn cookie_lane_skips_a_rejected_profile_and_uses_the_next_one() {
    let mut server = mockito::Server::new_async().await;
    let rejected = server
        .mock("GET", "/api/v1/balance")
        .match_header("cookie", "mimo-mi-st_serviceToken=token-a; userId=user-a")
        .with_status(401)
        .expect(1)
        .create_async()
        .await;
    let accepted = server
        .mock("GET", "/api/v1/balance")
        .match_header("cookie", "mimo-mi-st_serviceToken=token-b; userId=user-b")
        .with_status(200)
        .with_body(BALANCE_BODY)
        .expect(1)
        .create_async()
        .await;

    let result = MiMoProvider::with_origin(&server.url())
        .fetch_cookie_lane(&FetchContext::default(), TwoProfileSessions)
        .await
        .unwrap();

    rejected.assert_async().await;
    accepted.assert_async().await;
    assert_eq!(result.source_label, "web");
}

#[tokio::test]
async fn cookie_lane_treats_a_login_page_as_signed_out_and_uses_the_next_profile() {
    let profile_a_cookie = "mimo-mi-st_serviceToken=token-a; userId=user-a";
    let profile_b_cookie = "mimo-mi-st_serviceToken=token-b; userId=user-b";
    for (status, content_type, body) in [
        (302, "application/json", ""),
        (200, "text/html; charset=utf-8", "Sign in"),
        (200, "application/json", "\u{FEFF}  <form>Login</form>"),
    ] {
        let mut server = mockito::Server::new_async().await;
        let rejected = server
            .mock("GET", "/api/v1/balance")
            .match_header("cookie", profile_a_cookie)
            .with_status(status)
            .with_header("content-type", content_type)
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let accepted = server
            .mock("GET", "/api/v1/balance")
            .match_header("cookie", profile_b_cookie)
            .with_status(200)
            .with_body(BALANCE_BODY)
            .expect(1)
            .create_async()
            .await;

        let result = MiMoProvider::with_origin(&server.url())
            .fetch_cookie_lane(&FetchContext::default(), TwoProfileSessions)
            .await
            .unwrap();

        rejected.assert_async().await;
        accepted.assert_async().await;
        assert_eq!(result.source_label, "web", "{status} {content_type}");
    }
}

const PLAN_DETAIL_BODY: &str =
    r#"{"code":0,"data":{"planCode":"pro","currentPeriodEnd":"2026-11-01 00:00:00"}}"#;
const PLAN_USAGE_BODY: &str =
    r#"{"code":0,"data":{"monthUsage":{"items":[{"used":37,"limit":100,"percent":0.37}]}}}"#;
const EMPTY_BODY: &str = r#"{"code":0,"data":null}"#;
const SIGNED_OUT_BODY: &str = r#"{"code":401,"message":"signed out"}"#;

async fn mock_console(
    server: &mut mockito::ServerGuard,
    token: &str,
    detail: (usize, &str),
    usage: (usize, &str),
) {
    for (path, (status, body)) in [
        ("balance", (200, BALANCE_BODY)),
        ("tokenPlan/detail", detail),
        ("tokenPlan/usage", usage),
    ] {
        server
            .mock("GET", format!("/api/v1/{path}").as_str())
            .match_header("cookie", Matcher::Regex(token.into()))
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .create_async()
            .await;
    }
}

#[tokio::test]
async fn failed_token_plan_calls_are_unknown_usage_and_keep_the_balance() {
    const DETAIL: (usize, &str) = (200, PLAN_DETAIL_BODY);
    const USAGE: (usize, &str) = (200, PLAN_USAGE_BODY);
    const EMPTY: (usize, &str) = (200, EMPTY_BODY);
    const FAILED: (usize, &str) = (500, "");
    const ERROR_CODE: (usize, &str) = (200, r#"{"code":500}"#);
    for (name, detail, usage, known, percent, text, plan) in [
        (
            "usage failed",
            DETAIL,
            FAILED,
            false,
            0.0,
            "Usage unavailable",
            Some("Pro"),
        ),
        (
            "usage error code",
            DETAIL,
            ERROR_CODE,
            false,
            0.0,
            "Usage unavailable",
            Some("Pro"),
        ),
        (
            "both failed",
            FAILED,
            FAILED,
            false,
            0.0,
            "Usage unavailable",
            None,
        ),
        (
            "detail failed, usage empty",
            FAILED,
            EMPTY,
            false,
            0.0,
            "Usage unavailable",
            None,
        ),
        (
            "detail failed, usage good",
            FAILED,
            USAGE,
            true,
            37.0,
            "37 / 100 Credits",
            None,
        ),
        (
            "no plan",
            EMPTY,
            EMPTY,
            true,
            0.0,
            "No token-plan usage",
            None,
        ),
    ] {
        let mut server = mockito::Server::new_async().await;
        mock_console(&mut server, "token-a", detail, usage).await;

        let result = MiMoProvider::with_origin(&server.url())
            .fetch_cookie_lane(&FetchContext::default(), TwoProfileSessions)
            .await
            .unwrap();

        let primary = &result.usage.primary;
        assert_eq!(primary.usage_known, known, "{name}");
        assert_eq!(primary.used_percent, percent, "{name}");
        assert_eq!(primary.reset_description.as_deref(), Some(text), "{name}");
        assert_eq!(result.usage.login_method.as_deref(), plan, "{name}");
        assert_eq!(result.display_details()[0].value(), "CN¥12.34", "{name}");
    }
}

#[tokio::test]
async fn token_plan_auth_failure_stays_an_auth_failure() {
    let good_detail = (200, PLAN_DETAIL_BODY);
    let good_usage = (200, PLAN_USAGE_BODY);
    for (detail, usage) in [
        (good_detail, (401, "")),
        (good_detail, (403, "")),
        (good_detail, (200, SIGNED_OUT_BODY)),
        ((401, ""), good_usage),
        ((200, SIGNED_OUT_BODY), good_usage),
    ] {
        let mut server = mockito::Server::new_async().await;
        let provider = MiMoProvider::with_origin(&server.url());
        mock_console(&mut server, "token-a", detail, usage).await;
        mock_console(&mut server, "token-b", detail, usage).await;

        let err = provider
            .fetch_cookie_lane(&FetchContext::default(), TwoProfileSessions)
            .await
            .expect_err("both profiles are signed out");

        assert!(
            matches!(err, ProviderError::AuthRequired),
            "{detail:?} {usage:?}: {err}"
        );
    }
}

#[tokio::test]
async fn token_plan_auth_failure_tries_the_next_profile() {
    let mut server = mockito::Server::new_async().await;
    mock_console(&mut server, "token-a", (401, ""), (401, "")).await;
    mock_console(
        &mut server,
        "token-b",
        (200, PLAN_DETAIL_BODY),
        (200, PLAN_USAGE_BODY),
    )
    .await;

    let result = MiMoProvider::with_origin(&server.url())
        .fetch_cookie_lane(&FetchContext::default(), TwoProfileSessions)
        .await
        .unwrap();

    assert_eq!(result.usage.primary.used_percent, 37.0);
    assert_eq!(result.usage.login_method.as_deref(), Some("Pro"));
}

#[tokio::test]
async fn invalid_json_balance_body_is_a_parse_error() {
    let mut server = mockito::Server::new_async().await;
    let balance = server
        .mock("GET", "/api/v1/balance")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body("{bad-json")
        .expect(1)
        .create_async()
        .await;

    let err = MiMoProvider::with_origin(&server.url())
        .fetch_usage(&context(SourceMode::Web, None))
        .await
        .expect_err("bad json must fail");

    balance.assert_async().await;
    match &err {
        ProviderError::Parse(message) => {
            assert_eq!(message, "Failed to parse MiMo response");
        }
        other => panic!("expected a parse error, got {other:?}"),
    }
}

#[test]
fn console_requests_and_cookie_scope_use_mimo_mi_com() {
    assert_eq!(MiMoProvider::new().web_base, "https://mimo.mi.com/api/v1");
    assert_eq!(COOKIE_SCOPE.scan_domain, "mi.com");
    assert_eq!(COOKIE_SCOPE.host, "mimo.mi.com");
}

#[tokio::test]
async fn cookie_lane_sends_only_console_host_cookies_with_console_headers() {
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "mi.com",
        &[
            ("store.mi.com", "mimo-mi-st_serviceToken", "token-store"),
            (".mi.com", "userId", "user-live"),
            ("mimo.mi.com", "mimo-mi-st_serviceToken", "token-live"),
        ],
    );
    let mut server = mockito::Server::new_async().await;
    let balance = server
        .mock("GET", "/api/v1/balance")
        .match_header(
            "cookie",
            "mimo-mi-st_serviceToken=token-live; userId=user-live",
        )
        .match_header("origin", "https://mimo.mi.com")
        .match_header("referer", "https://mimo.mi.com/platform/console/balance")
        .with_status(200)
        .with_body(BALANCE_BODY)
        .expect(1)
        .create_async()
        .await;

    let result = MiMoProvider::with_origin(&server.url())
        .fetch_cookie_lane(&FetchContext::default(), &store)
        .await
        .unwrap();

    balance.assert_async().await;
    assert_eq!(result.source_label, "web");
}
