//! Wire-level pins for the MiniMax console and remains GET requests.

use super::*;
use crate::browser::detection::BrowserType;
use crate::browser::session_scan::test_support::{FakeCookieStore, FakeRead};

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
    let cn_remains = server
        .mock("GET", "/cn/remains")
        .match_header("cookie", "s=stale")
        .with_status(401)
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
