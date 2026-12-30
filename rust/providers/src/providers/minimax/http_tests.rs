//! Wire-level pins for the MiniMax console and remains GET requests.

use super::*;
use crate::browser::detection::BrowserType;
use crate::browser::session_scan::test_support::{FakeCookieStore, FakeRead};
use chrono::TimeZone;

pub(super) const JSON_ACCEPT: &str = "application/json, text/plain, */*";

/// Console GET with the cookie, JSON accept, XHR and browser headers.
pub(super) fn console_mock(server: &mut mockito::Server, path: &str) -> mockito::Mock {
    browser_mock(server, path, JSON_ACCEPT, "XMLHttpRequest".into())
}

/// Console GET with the cookie, `accept`, `xhr` marker and browser headers.
fn browser_mock(
    server: &mut mockito::Server,
    path: &str,
    accept: &str,
    xhr: mockito::Matcher,
) -> mockito::Mock {
    let base = MiniMaxRegion::Global.base_url();
    server
        .mock("GET", path)
        .match_header("cookie", "session=fixture")
        .match_header("accept", accept)
        .match_header("x-requested-with", xhr)
        .match_header("user-agent", MiniMaxProvider::WEB_USER_AGENT)
        .match_header("accept-language", "en-US,en;q=0.9")
        .match_header("origin", base)
        .match_header(
            "referer",
            format!("{base}/user-center/payment/coding-plan").as_str(),
        )
}

#[tokio::test]
async fn cookie_remains_request_maps_statuses() {
    let cases: [(usize, Option<&str>); 6] = [
        (401, None),
        (403, None),
        // Upstream #4832: a redirect (to sign-in) moves on to the next endpoint.
        (302, Some("Parse:MiniMax remains returned status 302 Found")),
        (
            404,
            Some("Parse:MiniMax remains returned status 404 Not Found"),
        ),
        (
            405,
            Some("Parse:MiniMax remains returned status 405 Method Not Allowed"),
        ),
        (
            500,
            Some("Other:MiniMax remains returned status 500 Internal Server Error"),
        ),
    ];
    for (status, expected) in cases {
        let mut server = mockito::Server::new_async().await;
        let mock = console_mock(&mut server, "/remains")
            .with_status(status)
            .expect(1)
            .create_async()
            .await;
        let result = MiniMaxProvider::new()
            .fetch_remains_once(
                "session=fixture",
                &format!("{}/remains", server.url()),
                &MiniMaxRegion::Global.legacy_endpoints(),
                Utc::now(),
            )
            .await;
        mock.assert_async().await;
        assert_status_error(result.map(|_| ()), expected, status);
    }
}

#[tokio::test]
async fn cookie_remains_request_parses_a_json_body() {
    let mut server = mockito::Server::new_async().await;
    let mock = console_mock(&mut server, "/remains")
        .with_header("content-type", "application/json")
        .with_body(r#"{"base_resp":{"status_code":2062,"status_msg":"no plan"}}"#)
        .expect(1)
        .create_async()
        .await;
    let result = MiniMaxProvider::new()
        .fetch_remains_once(
            "session=fixture",
            &format!("{}/remains", server.url()),
            &MiniMaxRegion::Global.legacy_endpoints(),
            Utc::now(),
        )
        .await;
    mock.assert_async().await;
    match result {
        Err(ProviderError::Other(message)) => assert_eq!(message, "no plan"),
        other => panic!("expected Other(\"no plan\"), got {other:?}"),
    }
}

#[tokio::test]
async fn cookie_remains_sign_in_redirect_reads_as_auth_required() {
    let mut server = mockito::Server::new_async().await;
    let mock = console_mock(&mut server, "/remains")
        .with_status(302)
        .with_header("location", "https://account.minimax.cn/login")
        .expect(1)
        .create_async()
        .await;
    let result = MiniMaxProvider::new()
        .fetch_remains_once(
            "session=fixture",
            &format!("{}/remains", server.url()),
            &MiniMaxRegion::Global.legacy_endpoints(),
            Utc::now(),
        )
        .await;
    mock.assert_async().await;
    assert_status_error(result.map(|_| ()), None, 302);
}

#[tokio::test]
async fn cookie_remains_lookalike_redirect_stays_a_plain_302() {
    let mut server = mockito::Server::new_async().await;
    let mock = console_mock(&mut server, "/remains")
        .with_status(302)
        .with_header("location", "https://account.minimax.io.example.org/login")
        .expect(1)
        .create_async()
        .await;
    let result = MiniMaxProvider::new()
        .fetch_remains_once(
            "session=fixture",
            &format!("{}/remains", server.url()),
            &MiniMaxRegion::Global.legacy_endpoints(),
            Utc::now(),
        )
        .await;
    mock.assert_async().await;
    assert_status_error(
        result.map(|_| ()),
        Some("Parse:MiniMax remains returned status 302 Found"),
        302,
    );
}

#[tokio::test]
async fn coding_plan_page_request_sends_html_accept_without_the_xhr_marker() {
    let mut server = mockito::Server::new_async().await;
    let mock = browser_mock(
        &mut server,
        "/coding-plan",
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
        mockito::Matcher::Missing,
    )
    .expect(1)
    .create_async()
    .await;
    let client = http_client().expect("client");
    let response = console_get(
        &client,
        &format!("{}/coding-plan", server.url()),
        "session=fixture",
        &MiniMaxRegion::Global.legacy_endpoints(),
        HTML_ACCEPT,
        false,
    )
    .send()
    .await
    .expect("send");
    mock.assert_async().await;
    assert_eq!(response.status(), reqwest::StatusCode::OK);
}

/// `None` expects AuthRequired; otherwise `"<Variant>:<message>"`.
pub(super) fn assert_status_error(
    result: Result<(), ProviderError>,
    expected: Option<&str>,
    status: usize,
) {
    let actual = match result {
        Err(ProviderError::AuthRequired) => None,
        Err(ProviderError::Parse(message)) => Some(format!("Parse:{message}")),
        Err(ProviderError::Other(message)) => Some(format!("Other:{message}")),
        other => panic!("status {status}: unexpected {other:?}"),
    };
    assert_eq!(actual.as_deref(), expected, "status {status}");
}

/// One five-hour row at 8% used, in the current China console's schema.
const REMAINS_OK: &str = r#"{"base_resp":{"status_code":0},"model_remains":[{"model_name":"general","current_interval_used_percent":"8%","current_interval_total_percent":"100%"}]}"#;

/// The current China console's answer to a session it does not know.
const INVALID_API_KEY: &str =
    r#"{"base_resp":{"status_code":1016,"status_msg":"invalid api key"}}"#;

/// Endpoints on the mock server: the page at `{prefix}/page`, then each
/// remains path. Billing and the Token Plan fallback stay off.
fn mock_endpoints(
    base: &str,
    region: MiniMaxRegion,
    prefix: &str,
    remains: &[&str],
) -> WebEndpoints {
    WebEndpoints {
        region,
        coding_plan_url: format!("{base}{prefix}/page"),
        remains_urls: remains
            .iter()
            .map(|path| format!("{base}{prefix}{path}"))
            .collect(),
        referer: "https://referer.test/page".to_string(),
        legacy_extras: false,
        request_timeout: None,
        invalid_key_is_stale_session: false,
        page_follows_redirects: true,
    }
}

fn json_mock(server: &mut mockito::Server, path: &str, cookie: &str, body: &str) -> mockito::Mock {
    server
        .mock("GET", path)
        .match_header("cookie", cookie)
        .with_header("content-type", "application/json")
        .with_body(body)
}

#[tokio::test]
async fn an_unavailable_page_moves_on_to_the_quota_api_in_both_regions() {
    // Upstream #4832: a redirected (sign-in) or missing page is not fatal.
    for region in [MiniMaxRegion::Global, MiniMaxRegion::ChinaMainland] {
        for status in [302, 404, 405] {
            let mut server = mockito::Server::new_async().await;
            let page = server
                .mock("GET", "/page")
                .with_status(status)
                .expect(1)
                .create_async()
                .await;
            let remains = json_mock(&mut server, "/remains", "session=fixture", REMAINS_OK)
                .expect(1)
                .create_async()
                .await;
            let endpoints = mock_endpoints(&server.url(), region, "", &["/remains"]);
            let usage = MiniMaxProvider::new()
                .fetch_coding_plan_with_cookie("session=fixture", &endpoints)
                .await
                .unwrap_or_else(|error| panic!("{region:?} {status}: {error}"));
            page.assert_async().await;
            remains.assert_async().await;
            assert!((usage.primary.used_percent - 8.0).abs() < 1e-9);
        }
    }
}

#[tokio::test]
async fn a_rejected_session_on_the_first_quota_url_stops_the_chain() {
    let mut server = mockito::Server::new_async().await;
    let first = server
        .mock("GET", "/first")
        .with_status(401)
        .expect(1)
        .create_async()
        .await;
    let second = server.mock("GET", "/second").expect(0).create_async().await;
    let endpoints = mock_endpoints(
        &server.url(),
        MiniMaxRegion::ChinaMainland,
        "",
        &["/first", "/second"],
    );
    let result = MiniMaxProvider::new()
        .fetch_coding_plan_remains_fallback("session=fixture", &endpoints, Utc::now())
        .await;
    first.assert_async().await;
    second.assert_async().await;
    assert!(
        matches!(result, Err(ProviderError::AuthRequired)),
        "{result:?}"
    );
}

#[tokio::test]
async fn china_requests_carry_their_consoles_referer() {
    let cn = MiniMaxRegion::ChinaMainland;
    for (endpoints, referer) in [
        (
            cn.legacy_endpoints(),
            "https://platform.minimaxi.com/user-center/payment/coding-plan",
        ),
        (
            cn.browser_cookie_endpoints("minimax.cn"),
            "https://platform.minimax.cn/console/usage",
        ),
    ] {
        let mut server = mockito::Server::new_async().await;
        // A mock URL is on neither console, so it gets the region's platform origin.
        let mock = server
            .mock("GET", "/remains")
            .match_header("cookie", "session=fixture")
            .match_header("accept", JSON_ACCEPT)
            .match_header("x-requested-with", "XMLHttpRequest")
            .match_header("origin", "https://platform.minimaxi.com")
            .match_header("referer", referer)
            .expect(1)
            .create_async()
            .await;
        let client = http_client().expect("client");
        console_get(
            &client,
            &format!("{}/remains", server.url()),
            "session=fixture",
            &endpoints,
            JSON_ACCEPT,
            true,
        )
        .send()
        .await
        .expect("send");
        mock.assert_async().await;
    }
}

/// Routes `minimax.cn` cookies to `/cn` and every other cookie to `/legacy`.
fn routed_endpoints(base: &str) -> impl Fn(&str) -> WebEndpoints + '_ {
    move |domain| {
        let prefix = if domain == "minimax.cn" {
            "/cn"
        } else {
            "/legacy"
        };
        mock_endpoints(base, MiniMaxRegion::ChinaMainland, prefix, &["/remains"])
    }
}

#[tokio::test]
async fn a_stale_china_console_session_does_not_hide_a_legacy_session() {
    let mut server = mockito::Server::new_async().await;
    let cn_page = server
        .mock("GET", "/cn/page")
        .match_header("cookie", "s=stale")
        .with_status(302)
        .expect(1)
        .create_async()
        .await;
    let cn_remains = json_mock(&mut server, "/cn/remains", "s=stale", INVALID_API_KEY)
        .expect(1)
        .create_async()
        .await;
    let legacy_page = server
        .mock("GET", "/legacy/page")
        .match_header("cookie", "s=legacy")
        .with_status(404)
        .expect(1)
        .create_async()
        .await;
    let legacy_remains = json_mock(&mut server, "/legacy/remains", "s=legacy", REMAINS_OK)
        .expect(1)
        .create_async()
        .await;
    let store = FakeCookieStore::default()
        .with(
            BrowserType::Chrome,
            "minimax.cn",
            FakeRead::Cookies(vec![("s", "stale")]),
        )
        .with(
            BrowserType::Chrome,
            "minimaxi.com",
            FakeRead::Cookies(vec![("s", "legacy")]),
        );

    let base = server.url();
    let result = MiniMaxProvider::new()
        .fetch_with_browser_cookies(
            &FetchContext::default(),
            &store,
            MiniMaxRegion::ChinaMainland,
            routed_endpoints(&base),
        )
        .await
        .expect("legacy session");

    for mock in [cn_page, cn_remains, legacy_page, legacy_remains] {
        mock.assert_async().await;
    }
    assert!((result.usage.primary.used_percent - 8.0).abs() < 1e-9);
}

#[tokio::test]
async fn a_legacy_only_session_never_reaches_the_china_console() {
    let mut server = mockito::Server::new_async().await;
    // A cookieless probe of the current endpoint answers 1016 "invalid api key".
    let cn = json_mock(
        &mut server,
        "/cn/remains",
        "s=legacy",
        r#"{"base_resp":{"status_code":1016,"status_msg":"invalid api key"}}"#,
    )
    .expect(0)
    .create_async()
    .await;
    let legacy_page = server
        .mock("GET", "/legacy/page")
        .with_status(302)
        .expect(1)
        .create_async()
        .await;
    let legacy_remains = json_mock(&mut server, "/legacy/remains", "s=legacy", REMAINS_OK)
        .expect(1)
        .create_async()
        .await;
    let store = FakeCookieStore::default().with(
        BrowserType::Chrome,
        "minimaxi.com",
        FakeRead::Cookies(vec![("s", "legacy")]),
    );

    let base = server.url();
    let result = MiniMaxProvider::new()
        .fetch_with_browser_cookies(
            &FetchContext::default(),
            &store,
            MiniMaxRegion::ChinaMainland,
            routed_endpoints(&base),
        )
        .await;

    cn.assert_async().await;
    legacy_page.assert_async().await;
    legacy_remains.assert_async().await;
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn a_cookie_source_without_browser_import_reads_no_browser() {
    let store = FakeCookieStore::default().with(
        BrowserType::Chrome,
        "minimax.cn",
        FakeRead::Cookies(vec![("s", "x")]),
    );
    let ctx = FetchContext {
        manual_cookie_missing: true,
        ..FetchContext::default()
    };
    let result = MiniMaxProvider::new()
        .fetch_with_browser_cookies(&ctx, &store, MiniMaxRegion::ChinaMainland, |_| {
            panic!("no endpoint is needed")
        })
        .await;
    assert!(
        matches!(result, Err(ProviderError::NoCookies)),
        "{result:?}"
    );
    assert!(store.read_log.borrow().is_empty());
}

#[tokio::test]
async fn a_rejected_session_outranks_other_browser_failures() {
    let mut server = mockito::Server::new_async().await;
    let mut mocks = Vec::new();
    for prefix in ["/cn", "/legacy"] {
        mocks.push(
            server
                .mock("GET", format!("{prefix}/page").as_str())
                .with_status(404)
                .expect(1)
                .create_async()
                .await,
        );
    }
    mocks.push(
        server
            .mock("GET", "/cn/remains")
            .with_status(401)
            .expect(1)
            .create_async()
            .await,
    );
    mocks.push(
        json_mock(&mut server, "/legacy/remains", "s=legacy", INVALID_API_KEY)
            .expect(1)
            .create_async()
            .await,
    );
    let store = FakeCookieStore::default()
        .with(
            BrowserType::Chrome,
            "minimax.cn",
            FakeRead::Cookies(vec![("s", "stale")]),
        )
        .with(
            BrowserType::Chrome,
            "minimaxi.com",
            FakeRead::Cookies(vec![("s", "legacy")]),
        );

    let base = server.url();
    let result = MiniMaxProvider::new()
        .fetch_with_browser_cookies(
            &FetchContext::default(),
            &store,
            MiniMaxRegion::ChinaMainland,
            routed_endpoints(&base),
        )
        .await;

    for mock in mocks {
        mock.assert_async().await;
    }
    assert!(
        matches!(result, Err(ProviderError::AuthRequired)),
        "{result:?}"
    );
}

/// A saved header through the `/cn` console, then the `/legacy` one, each
/// with its page unavailable and quota at `{prefix}/remains`.
async fn saved_header_through_both_consoles(
    server: &mut mockito::Server,
) -> Result<ProviderFetchResult, ProviderError> {
    let base = server.url();
    let legs = ["/cn", "/legacy"]
        .map(|prefix| mock_endpoints(&base, MiniMaxRegion::ChinaMainland, prefix, &["/remains"]));
    let ctx = FetchContext {
        manual_cookie_header: Some("session=fixture".into()),
        ..FetchContext::default()
    };
    MiniMaxProvider::new()
        .fetch_with_web_session(
            &ctx,
            &FakeCookieStore::default(),
            MiniMaxRegion::ChinaMainland,
            &legs,
            |_| panic!("a saved header reads no browser"),
        )
        .await
}

async fn unavailable_pages(server: &mut mockito::Server) -> Vec<mockito::Mock> {
    let mut pages = Vec::new();
    for path in ["/cn/page", "/legacy/page"] {
        pages.push(
            server
                .mock("GET", path)
                .with_status(404)
                .expect(1)
                .create_async()
                .await,
        );
    }
    pages
}

#[tokio::test]
async fn a_saved_header_reaches_the_legacy_console_after_any_china_failure() {
    for (status, body) in [(401, ""), (200, INVALID_API_KEY), (500, "")] {
        let mut server = mockito::Server::new_async().await;
        let pages = unavailable_pages(&mut server).await;
        let cn = server
            .mock("GET", "/cn/remains")
            .match_header("cookie", "session=fixture")
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let legacy = json_mock(
            &mut server,
            "/legacy/remains",
            "session=fixture",
            REMAINS_OK,
        )
        .expect(1)
        .create_async()
        .await;

        let result = saved_header_through_both_consoles(&mut server).await;

        for mock in pages.into_iter().chain([cn, legacy]) {
            mock.assert_async().await;
        }
        let result = result.unwrap_or_else(|error| panic!("{status}: {error}"));
        assert!((result.usage.primary.used_percent - 8.0).abs() < 1e-9);
    }
}

#[tokio::test]
async fn the_legacy_console_decides_a_saved_header() {
    let mut server = mockito::Server::new_async().await;
    let pages = unavailable_pages(&mut server).await;
    let cn = server
        .mock("GET", "/cn/remains")
        .with_status(500)
        .expect(1)
        .create_async()
        .await;
    let legacy = server
        .mock("GET", "/legacy/remains")
        .match_header("cookie", "session=fixture")
        .with_status(401)
        .expect(1)
        .create_async()
        .await;

    let result = saved_header_through_both_consoles(&mut server).await;

    for mock in pages.into_iter().chain([cn, legacy]) {
        mock.assert_async().await;
    }
    assert!(
        matches!(result, Err(ProviderError::AuthRequired)),
        "{result:?}"
    );
}

#[tokio::test]
async fn invalid_api_key_on_a_legacy_quota_url_still_stops_the_chain() {
    let mut server = mockito::Server::new_async().await;
    let page = server
        .mock("GET", "/page")
        .with_status(404)
        .expect(1)
        .create_async()
        .await;
    let first = json_mock(&mut server, "/first", "session=fixture", INVALID_API_KEY)
        .expect(1)
        .create_async()
        .await;
    let second = json_mock(&mut server, "/second", "session=fixture", REMAINS_OK)
        .expect(0)
        .create_async()
        .await;
    let base = server.url();
    let endpoints = mock_endpoints(
        &base,
        MiniMaxRegion::ChinaMainland,
        "",
        &["/first", "/second"],
    );

    let result = MiniMaxProvider::new()
        .fetch_coding_plan_with_cookie("session=fixture", &endpoints)
        .await;

    for mock in [page, first, second] {
        mock.assert_async().await;
    }
    assert!(
        matches!(&result, Err(ProviderError::Other(message)) if message == "invalid api key"),
        "{result:?}"
    );
}

/// A browser holding a China console session, behind endpoints that answer
/// nothing useful, so only `read_log` tells whether the scan ran.
fn browser_session_store() -> FakeCookieStore {
    FakeCookieStore::default().with(
        BrowserType::Chrome,
        "minimax.cn",
        FakeRead::Cookies(vec![("s", "browser")]),
    )
}

#[tokio::test]
async fn a_failed_saved_header_never_falls_back_to_browsers() {
    let mut server = mockito::Server::new_async().await;
    let page = server
        .mock("GET", "/page")
        .match_header("cookie", "session=fixture")
        .with_status(401)
        .expect(1)
        .create_async()
        .await;
    let base = server.url();
    let store = browser_session_store();
    let ctx = FetchContext {
        manual_cookie_header: Some("session=fixture".into()),
        ..FetchContext::default()
    };

    let result = MiniMaxProvider::new()
        .fetch_with_web_session(
            &ctx,
            &store,
            MiniMaxRegion::ChinaMainland,
            &[mock_endpoints(
                &base,
                MiniMaxRegion::ChinaMainland,
                "",
                &["/remains"],
            )],
            routed_endpoints(&base),
        )
        .await;

    page.assert_async().await;
    assert!(
        matches!(result, Err(ProviderError::AuthRequired)),
        "{result:?}"
    );
    assert!(store.read_log.borrow().is_empty());
}

#[tokio::test]
async fn a_token_account_context_never_scans_browsers() {
    let server = mockito::Server::new_async().await;
    let base = server.url();
    for (kind, isolated) in [
        (Some(crate::core::TokenAccountKind::ApiKey), false),
        (Some(crate::core::TokenAccountKind::Cookie), false),
        (None, true),
    ] {
        let store = browser_session_store();
        let ctx = FetchContext {
            token_account_kind: kind,
            token_account_isolated: isolated,
            ..FetchContext::default()
        };

        let result = MiniMaxProvider::new()
            .fetch_with_web_session(
                &ctx,
                &store,
                MiniMaxRegion::ChinaMainland,
                &[mock_endpoints(
                    &base,
                    MiniMaxRegion::ChinaMainland,
                    "",
                    &["/remains"],
                )],
                routed_endpoints(&base),
            )
            .await;

        assert!(
            matches!(result, Err(ProviderError::NoCookies)),
            "{kind:?} {isolated}: {result:?}"
        );
        assert!(store.read_log.borrow().is_empty(), "{kind:?} {isolated}");
    }
}

#[tokio::test]
async fn the_china_consoles_invalid_key_reads_as_a_stale_session() {
    for (stale_rule, expect_auth) in [(true, true), (false, false)] {
        let mut server = mockito::Server::new_async().await;
        let _page = server
            .mock("GET", "/page")
            .with_status(404)
            .create_async()
            .await;
        let remains = json_mock(&mut server, "/remains", "session=fixture", INVALID_API_KEY)
            .expect(1)
            .create_async()
            .await;
        let mut endpoints = mock_endpoints(
            &server.url(),
            MiniMaxRegion::ChinaMainland,
            "",
            &["/remains"],
        );
        endpoints.invalid_key_is_stale_session = stale_rule;

        let result = MiniMaxProvider::new()
            .fetch_coding_plan_with_cookie("session=fixture", &endpoints)
            .await;

        remains.assert_async().await;
        if expect_auth {
            assert!(
                matches!(result, Err(ProviderError::AuthRequired)),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(&result, Err(ProviderError::Other(message)) if message == "invalid api key"),
                "{result:?}"
            );
        }
    }
}

#[tokio::test]
async fn a_hanging_china_console_leaves_time_for_the_legacy_console() {
    let mut slow = mockito::Server::new_async().await;
    let mut hanging = Vec::new();
    for path in ["/cn/page", "/cn/remains"] {
        hanging.push(
            slow.mock("GET", path)
                .with_chunked_body(|body| {
                    std::thread::sleep(std::time::Duration::from_secs(3));
                    body.write_all(b"{}")
                })
                .expect_at_most(1)
                .create_async()
                .await,
        );
    }
    let mut fast = mockito::Server::new_async().await;
    let _legacy_page = fast
        .mock("GET", "/legacy/page")
        .with_status(404)
        .create_async()
        .await;
    let legacy = json_mock(&mut fast, "/legacy/remains", "session=fixture", REMAINS_OK)
        .expect(1)
        .create_async()
        .await;
    let mut cn = mock_endpoints(
        &slow.url(),
        MiniMaxRegion::ChinaMainland,
        "/cn",
        &["/remains"],
    );
    cn.request_timeout = Some(std::time::Duration::from_millis(300));
    let legs = [
        cn,
        mock_endpoints(
            &fast.url(),
            MiniMaxRegion::ChinaMainland,
            "/legacy",
            &["/remains"],
        ),
    ];
    let ctx = FetchContext {
        manual_cookie_header: Some("session=fixture".into()),
        ..FetchContext::default()
    };

    let started = std::time::Instant::now();
    let result = MiniMaxProvider::new()
        .fetch_with_web_session(
            &ctx,
            &FakeCookieStore::default(),
            MiniMaxRegion::ChinaMainland,
            &legs,
            |_| panic!("a saved header reads no browser"),
        )
        .await;
    let elapsed = started.elapsed();

    legacy.assert_async().await;
    let result = result.expect("legacy quota");
    assert!((result.usage.primary.used_percent - 8.0).abs() < 1e-9);
    assert!(
        elapsed < std::time::Duration::from_millis(2500),
        "{elapsed:?}"
    );
    drop(hanging);
}

#[tokio::test]
async fn a_sign_in_redirect_on_the_china_console_page_still_tries_the_quota_api() {
    for status in [301, 302, 307] {
        let mut server = mockito::Server::new_async().await;
        let page = server
            .mock("GET", "/page")
            .with_status(status)
            .with_header("location", &format!("{}/login", server.url()))
            .expect(1)
            .create_async()
            .await;
        let login = server
            .mock("GET", "/login")
            .with_status(401)
            .expect(0)
            .create_async()
            .await;
        let remains = json_mock(&mut server, "/remains", "session=fixture", REMAINS_OK)
            .expect(1)
            .create_async()
            .await;
        let mut endpoints = mock_endpoints(
            &server.url(),
            MiniMaxRegion::ChinaMainland,
            "",
            &["/remains"],
        );
        endpoints.page_follows_redirects = false;

        let result = MiniMaxProvider::new()
            .fetch_coding_plan_with_cookie("session=fixture", &endpoints)
            .await;

        for mock in [page, login, remains] {
            mock.assert_async().await;
        }
        let usage = result.unwrap_or_else(|error| panic!("{status}: {error}"));
        assert!((usage.primary.used_percent - 8.0).abs() < 1e-9);
    }
}

#[tokio::test]
async fn a_legacy_page_still_follows_a_same_origin_redirect() {
    for region in [MiniMaxRegion::Global, MiniMaxRegion::ChinaMainland] {
        let mut server = mockito::Server::new_async().await;
        let page = server
            .mock("GET", "/page")
            .with_status(301)
            .with_header("location", &format!("{}/usage", server.url()))
            .expect(1)
            .create_async()
            .await;
        let usage_page = server
            .mock("GET", "/usage")
            .with_header("content-type", "application/json")
            .with_body(REMAINS_OK)
            .expect(1)
            .create_async()
            .await;
        let remains = server
            .mock("GET", "/remains")
            .expect(0)
            .create_async()
            .await;
        let endpoints = mock_endpoints(&server.url(), region, "", &["/remains"]);

        let result = MiniMaxProvider::new()
            .fetch_coding_plan_with_cookie("session=fixture", &endpoints)
            .await;

        for mock in [page, usage_page, remains] {
            mock.assert_async().await;
        }
        let usage = result.unwrap_or_else(|error| panic!("{region:?}: {error}"));
        assert!((usage.primary.used_percent - 8.0).abs() < 1e-9);
    }
}

#[tokio::test]
async fn the_china_consoles_invalid_key_page_reads_as_a_stale_session() {
    for (stale_rule, expect_auth) in [(true, true), (false, false)] {
        let mut server = mockito::Server::new_async().await;
        let page = json_mock(&mut server, "/page", "session=fixture", INVALID_API_KEY)
            .expect(1)
            .create_async()
            .await;
        let mut endpoints = mock_endpoints(
            &server.url(),
            MiniMaxRegion::ChinaMainland,
            "",
            &["/remains"],
        );
        endpoints.invalid_key_is_stale_session = stale_rule;

        let result = MiniMaxProvider::new()
            .fetch_coding_plan_with_cookie("session=fixture", &endpoints)
            .await;

        page.assert_async().await;
        if expect_auth {
            assert!(
                matches!(result, Err(ProviderError::AuthRequired)),
                "{result:?}"
            );
        } else {
            assert!(
                matches!(&result, Err(ProviderError::Other(message)) if message == "invalid api key"),
                "{result:?}"
            );
        }
    }
}

#[tokio::test]
async fn one_header_on_both_domains_still_reaches_the_legacy_console() {
    let mut server = mockito::Server::new_async().await;
    let mut mocks = Vec::new();
    for prefix in ["/cn", "/legacy"] {
        mocks.push(
            server
                .mock("GET", format!("{prefix}/page").as_str())
                .with_status(404)
                .expect(1)
                .create_async()
                .await,
        );
    }
    mocks.push(
        server
            .mock("GET", "/cn/remains")
            .with_status(401)
            .expect(1)
            .create_async()
            .await,
    );
    mocks.push(
        json_mock(&mut server, "/legacy/remains", "s=shared", REMAINS_OK)
            .expect(1)
            .create_async()
            .await,
    );
    let store = FakeCookieStore::default()
        .with(
            BrowserType::Chrome,
            "minimax.cn",
            FakeRead::Cookies(vec![("s", "shared")]),
        )
        .with(
            BrowserType::Chrome,
            "minimaxi.com",
            FakeRead::Cookies(vec![("s", "shared")]),
        );

    let base = server.url();
    let result = MiniMaxProvider::new()
        .fetch_with_browser_cookies(
            &FetchContext::default(),
            &store,
            MiniMaxRegion::ChinaMainland,
            routed_endpoints(&base),
        )
        .await;

    for mock in mocks {
        mock.assert_async().await;
    }
    let result = result.expect("legacy session");
    assert!((result.usage.primary.used_percent - 8.0).abs() < 1e-9);
}

fn billing_page_body(records: &[serde_json::Value], total_cnt: Option<i64>) -> String {
    let mut body = serde_json::json!({
        "charge_records": records,
        "base_resp": {"status_code": 0}
    });
    if let Some(total) = total_cnt {
        body["total_cnt"] = serde_json::json!(total);
    }
    body.to_string()
}

fn billing_record(ymd: &str, tokens: i64) -> serde_json::Value {
    serde_json::json!({"consume_token": tokens, "ymd": ymd})
}

async fn billing_page_mock(
    server: &mut mockito::Server,
    page: usize,
    body: &str,
    expect: usize,
) -> mockito::Mock {
    server
        .mock("GET", "/billing")
        .match_query(mockito::Matcher::AllOf(vec![
            mockito::Matcher::UrlEncoded("page".into(), page.to_string()),
            mockito::Matcher::UrlEncoded("limit".into(), "100".into()),
            mockito::Matcher::UrlEncoded("aggregate".into(), "false".into()),
        ]))
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(expect)
        .create_async()
        .await
}

#[tokio::test]
async fn billing_history_stops_after_a_page_that_reaches_before_the_window() {
    let mut server = mockito::Server::new_async().await;
    let recent = billing_page_body(
        &[
            billing_record("2026-05-17", 1),
            billing_record("2026-05-16", 1),
        ],
        None,
    );
    let old = billing_page_body(
        &[
            billing_record("2026-04-17", 1),
            billing_record("2026-04-17", 1),
        ],
        None,
    );
    let mocks = [
        billing_page_mock(&mut server, 1, &recent, 1).await,
        billing_page_mock(&mut server, 2, &recent, 1).await,
        billing_page_mock(&mut server, 3, &old, 1).await,
        billing_page_mock(&mut server, 4, &recent, 0).await,
    ];
    let client = http_client().expect("client");
    let now = Utc.with_ymd_and_hms(2026, 5, 17, 12, 0, 0).unwrap();
    let summary = fetch_billing_history(
        &client,
        &format!("{}/billing", server.url()),
        "session=fixture",
        now,
    )
    .await
    .expect("summary");
    for mock in mocks {
        mock.assert_async().await;
    }
    assert_eq!(summary.last_30_days_tokens, 4);
}

#[tokio::test]
async fn billing_history_stops_when_it_has_the_total_count() {
    let mut server = mockito::Server::new_async().await;
    let body = billing_page_body(
        &[
            billing_record("2026-05-17", 1),
            billing_record("2026-05-16", 1),
        ],
        Some(4),
    );
    let mocks = [
        billing_page_mock(&mut server, 1, &body, 1).await,
        billing_page_mock(&mut server, 2, &body, 1).await,
        billing_page_mock(&mut server, 3, &body, 0).await,
    ];
    let client = http_client().expect("client");
    let now = Utc.with_ymd_and_hms(2026, 5, 17, 12, 0, 0).unwrap();
    let summary = fetch_billing_history(
        &client,
        &format!("{}/billing", server.url()),
        "session=fixture",
        now,
    )
    .await
    .expect("summary");
    for mock in mocks {
        mock.assert_async().await;
    }
    assert_eq!(summary.last_30_days_tokens, 4);
}

#[tokio::test]
async fn billing_history_refuses_a_partial_summary_after_two_hundred_pages() {
    let mut server = mockito::Server::new_async().await;
    let records: Vec<_> = (0..100).map(|_| billing_record("2026-05-17", 1)).collect();
    let body = billing_page_body(&records, Some(20100));
    let mut mocks = Vec::new();
    for page in 1..=200 {
        mocks.push(billing_page_mock(&mut server, page, &body, 1).await);
    }
    let client = http_client().expect("client");
    let now = Utc.with_ymd_and_hms(2026, 5, 17, 12, 0, 0).unwrap();
    let result = fetch_billing_history(
        &client,
        &format!("{}/billing", server.url()),
        "session=fixture",
        now,
    )
    .await;
    for mock in mocks {
        mock.assert_async().await;
    }
    match result {
        Err(ProviderError::Other(message)) => assert_eq!(message, "Incomplete billing history"),
        other => panic!("expected Other(\"Incomplete billing history\"), got {other:?}"),
    }
}

#[tokio::test]
async fn billing_history_ignores_a_zero_created_at_and_reads_consume_time() {
    let mut server = mockito::Server::new_async().await;
    let body = billing_page_body(
        &[
            serde_json::json!({
                "consume_token": 750,
                "created_at": 0,
                "ymd": "2026-05-17"
            }),
            serde_json::json!({
                "consume_token": 200,
                "ymd": "  ",
                "consume_time": "2026-05-16 09:00:00"
            }),
        ],
        Some(2),
    );
    let mock = billing_page_mock(&mut server, 1, &body, 1).await;
    let client = http_client().expect("client");
    let now = Utc.with_ymd_and_hms(2026, 5, 17, 12, 0, 0).unwrap();
    let summary = fetch_billing_history(
        &client,
        &format!("{}/billing", server.url()),
        "session=fixture",
        now,
    )
    .await
    .expect("summary");
    mock.assert_async().await;
    assert_eq!(summary.today_tokens, 750);
    assert_eq!(summary.last_30_days_tokens, 950);
}
