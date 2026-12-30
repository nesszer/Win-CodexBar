use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;

use super::super::{INCLUDED_API_LABEL, MONTHLY_PLAN_WINDOW_ID, MistralProvider};
use super::*;
use crate::browser::session_scan::test_support::FakeCookieStore;
use crate::core::SourceMode;

const SYNTHETIC_KEY: &str = "synthetic-key-123";
const API_PATH: &str = "/v1/billing/budget";
const USAGE_PATH: &str = "/api/billing/v2/usage";
const SECRET_BODY: &str = "secret-body-text";
const BUDGET_BODY: &str = r#"{"api_budget":{"initial_budget":100,"usage_percentage":25.0,"currency":"EUR","reset_at":"2026-01-01T00:00:00Z"},"vibe_budget":{"initial_budget":50,"usage_percentage":10.0,"currency":"EUR","reset_at":"2026-01-01T00:00:00Z"}}"#;

#[derive(Clone)]
struct Route {
    path: &'static str,
    status: u16,
    body: &'static str,
    location: Option<&'static str>,
}

type Recorded = Arc<Mutex<Vec<String>>>;

fn route(path: &'static str, status: u16, body: &'static str) -> Route {
    Route {
        path,
        status,
        body,
        location: None,
    }
}

/// Local HTTP server; records each request head (lowercased) before answering.
fn serve(routes: Vec<Route>) -> (String, Recorded) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind test server");
    let base = format!("http://{}", listener.local_addr().expect("local addr"));
    let recorded: Recorded = Arc::default();
    let seen = Arc::clone(&recorded);
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let routes = routes.clone();
            let seen = Arc::clone(&seen);
            thread::spawn(move || handle(stream, &routes, &seen));
        }
    });
    (base, recorded)
}

fn handle(mut stream: TcpStream, routes: &[Route], seen: &Recorded) {
    let mut head = Vec::new();
    let mut byte = [0_u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read(&mut byte) {
            Ok(1) => head.push(byte[0]),
            _ => return,
        }
    }
    let head = String::from_utf8_lossy(&head).to_ascii_lowercase();
    seen.lock().expect("record lock").push(head.clone());
    let path = head
        .split_whitespace()
        .nth(1)
        .unwrap_or_default()
        .split('?')
        .next()
        .unwrap_or_default();
    let (status, body, location) = match routes.iter().find(|r| r.path == path) {
        Some(r) => (r.status, r.body, r.location),
        None => (404, "", None),
    };
    let location = location
        .map(|value| format!("Location: {value}\r\n"))
        .unwrap_or_default();
    let response = format!(
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nContent-Type: application/json\r\n{location}Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(response.as_bytes())
        .expect("write test response");
}

fn api_requests(recorded: &Recorded) -> Vec<String> {
    let seen = recorded.lock().expect("record lock");
    seen.iter()
        .filter(|head| head.starts_with("get /v1/billing/budget "))
        .cloned()
        .collect()
}

fn usage_requests(recorded: &Recorded) -> Vec<String> {
    let seen = recorded.lock().expect("record lock");
    seen.iter()
        .filter(|head| head.starts_with("get /api/billing/v2/usage"))
        .cloned()
        .collect()
}

fn key_ok(_: Option<&str>) -> Result<String, ProviderError> {
    Ok(format!("  {SYNTHETIC_KEY}\n"))
}

fn key_missing(_: Option<&str>) -> Result<String, ProviderError> {
    Err(ProviderError::Other("no key configured".into()))
}

fn key_must_not_read(_: Option<&str>) -> Result<String, ProviderError> {
    panic!("the API key must not be read on this path")
}

fn ok(result: Result<ProviderFetchResult, ProviderError>) -> ProviderFetchResult {
    match result {
        Ok(value) => value,
        Err(error) => panic!("unexpected error: {error:?}"),
    }
}

fn err(result: Result<ProviderFetchResult, ProviderError>) -> ProviderError {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

fn other(error: &ProviderError) -> &str {
    match error {
        ProviderError::Other(message) => message,
        other => panic!("unexpected error: {other:?}"),
    }
}

fn api_url(base: &str) -> String {
    format!("{base}{API_PATH}")
}

async fn fetch_api(
    base: &str,
    lookup: KeyLookup,
    ctx: &FetchContext,
) -> Result<ProviderFetchResult, ProviderError> {
    fetch(api_client().as_ref(), &api_url(base), lookup, ctx).await
}

async fn fetch_lanes(
    base: &str,
    lookup: KeyLookup,
    ctx: &FetchContext,
) -> Result<ProviderFetchResult, ProviderError> {
    let store = FakeCookieStore::default();
    MistralProvider::with_endpoints(base, &api_url(base), lookup)
        .fetch_lanes(ctx, &store)
        .await
}

fn ctx(mode: SourceMode) -> FetchContext {
    FetchContext {
        source_mode: mode,
        key_lane_allowed: true,
        ..FetchContext::default()
    }
}

fn web_ctx(mode: SourceMode) -> FetchContext {
    FetchContext {
        manual_cookie_header: Some("ory_session_test=synthetic".into()),
        ..ctx(mode)
    }
}

#[tokio::test]
async fn sends_the_key_only_in_x_api_key() {
    let (base, recorded) = serve(vec![route(API_PATH, 200, BUDGET_BODY)]);

    ok(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

    let requests = api_requests(&recorded);
    assert_eq!(requests.len(), 1);
    let head = &requests[0];
    assert!(head.contains(&format!("x-api-key: {SYNTHETIC_KEY}\r\n")));
    assert!(head.contains("accept: application/json\r\n"));
    assert!(!head.contains("authorization:"));
    assert!(!head.contains("cookie:"));
}

#[tokio::test]
async fn allowances_have_no_cost_spend_or_tokens() {
    let (base, _recorded) = serve(vec![route(API_PATH, 200, BUDGET_BODY)]);

    let result = ok(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

    assert!(result.cost.is_none());
    assert_eq!(result.source_label, "api");
    assert_eq!(result.usage.primary.used_percent, 25.0);
    assert_eq!(
        result.usage.primary_label.as_deref(),
        Some(INCLUDED_API_LABEL)
    );
    assert_eq!(result.usage.extra_rate_windows.len(), 1);
    let plan = &result.usage.extra_rate_windows[0];
    assert_eq!(plan.id, MONTHLY_PLAN_WINDOW_ID);
    assert_eq!(plan.window.used_percent, 10.0);
}

#[tokio::test]
async fn a_bad_half_is_dropped_and_the_good_half_kept() {
    let body = r#"{"api_budget":{"initial_budget":100,"currency":"EUR"},"vibe_budget":{"initial_budget":50,"usage_percentage":10.0,"currency":"EUR"}}"#;
    let (base, _recorded) = serve(vec![route(API_PATH, 200, body)]);

    let result = ok(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

    assert_eq!(result.source_label, "api");
    assert_eq!(result.usage.primary.used_percent, 10.0);
    assert_eq!(result.usage.primary_label.as_deref(), Some("Monthly Plan"));
    assert!(result.usage.extra_rate_windows.is_empty());
}

#[tokio::test]
async fn no_usable_allowances_is_a_parse_error() {
    let (base, _recorded) = serve(vec![route(API_PATH, 200, "{}")]);

    let error = err(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

    match error {
        ProviderError::Parse(message) => assert_eq!(
            message,
            "Mistral's billing API did not return usable allowances."
        ),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[tokio::test]
async fn malformed_key_sends_nothing() {
    let (base, recorded) = serve(vec![route(API_PATH, 200, BUDGET_BODY)]);
    fn spaced(_: Option<&str>) -> Result<String, ProviderError> {
        Ok("synthetic key".into())
    }

    let error = err(fetch_api(&base, spaced, &ctx(SourceMode::OAuth)).await);

    assert_eq!(other(&error), API_KEY_MALFORMED);
    assert!(api_requests(&recorded).is_empty());
}

#[tokio::test]
async fn missing_key_sends_nothing() {
    let (base, recorded) = serve(vec![route(API_PATH, 200, BUDGET_BODY)]);

    let error = err(fetch_api(&base, key_missing, &ctx(SourceMode::OAuth)).await);

    assert_eq!(other(&error), API_KEY_MISSING);
    assert!(api_requests(&recorded).is_empty());
}

#[tokio::test]
async fn rejected_and_failed_statuses_carry_no_key_or_body() {
    let cases = [
        (401, API_KEY_REJECTED.to_string()),
        (403, API_KEY_REJECTED.to_string()),
        (
            429,
            "Mistral billing budget request failed (HTTP 429).".to_string(),
        ),
        (
            500,
            "Mistral billing budget request failed (HTTP 500).".to_string(),
        ),
    ];
    for (status, expected) in cases {
        let (base, _recorded) = serve(vec![route(API_PATH, status, SECRET_BODY)]);

        let error = err(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

        let message = other(&error);
        assert_eq!(message, expected);
        assert!(!message.contains(SYNTHETIC_KEY));
        assert!(!message.contains(SECRET_BODY));
    }
}

#[tokio::test]
async fn redirect_is_not_followed() {
    let mut redirect = route(API_PATH, 302, "");
    redirect.location = Some("/elsewhere");
    let (base, recorded) = serve(vec![redirect, route("/elsewhere", 200, BUDGET_BODY)]);

    let error = err(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

    assert_eq!(
        other(&error),
        "Mistral billing budget request failed (HTTP 302)."
    );
    assert_eq!(api_requests(&recorded).len(), 1);
}

#[tokio::test]
async fn network_failure_has_a_fixed_message() {
    let port = TcpListener::bind(("127.0.0.1", 0))
        .expect("bind")
        .local_addr()
        .expect("local addr")
        .port();
    let base = format!("http://127.0.0.1:{port}");

    let error = err(fetch_api(&base, key_ok, &ctx(SourceMode::OAuth)).await);

    assert_eq!(other(&error), API_NETWORK);
}

#[tokio::test]
async fn auto_web_success_makes_no_key_request() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 200, "{}"),
        route(API_PATH, 200, BUDGET_BODY),
    ]);

    ok(fetch_lanes(&base, key_must_not_read, &web_ctx(SourceMode::Auto)).await);

    assert!(api_requests(&recorded).is_empty());
}

#[tokio::test]
async fn auto_web_failure_then_key_success() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 500, ""),
        route(API_PATH, 200, BUDGET_BODY),
    ]);

    let result = ok(fetch_lanes(&base, key_ok, &web_ctx(SourceMode::Auto)).await);

    assert_eq!(result.source_label, "api");
    assert_eq!(api_requests(&recorded).len(), 1);
}

#[tokio::test]
async fn auto_web_and_key_failure_returns_web_error() {
    let (base, recorded) = serve(vec![route(USAGE_PATH, 500, ""), route(API_PATH, 500, "")]);

    let both = err(fetch_lanes(&base, key_ok, &web_ctx(SourceMode::Auto)).await);
    let web_only = err(fetch_lanes(&base, key_missing, &web_ctx(SourceMode::Auto)).await);

    assert_eq!(format!("{both:?}"), format!("{web_only:?}"));
    assert_eq!(api_requests(&recorded).len(), 1);
}

#[tokio::test]
async fn auto_web_failure_then_rejected_key_returns_key_error() {
    let (base, _recorded) = serve(vec![route(USAGE_PATH, 500, ""), route(API_PATH, 401, "")]);

    let error = err(fetch_lanes(&base, key_ok, &web_ctx(SourceMode::Auto)).await);

    assert_eq!(other(&error), API_KEY_REJECTED);
}

#[tokio::test]
async fn auto_web_failure_without_key_returns_web_error() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 500, ""),
        route(API_PATH, 200, BUDGET_BODY),
    ]);

    let error = err(fetch_lanes(&base, key_missing, &web_ctx(SourceMode::Auto)).await);

    assert_ne!(other_or_debug(&error), API_KEY_MISSING);
    assert!(api_requests(&recorded).is_empty());
}

fn other_or_debug(error: &ProviderError) -> String {
    match error {
        ProviderError::Other(message) => message.clone(),
        other => format!("{other:?}"),
    }
}

#[tokio::test]
async fn auto_cookies_off_uses_key_and_reads_no_browser() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 200, "{}"),
        route(API_PATH, 200, BUDGET_BODY),
    ]);
    let context = FetchContext {
        manual_cookie_missing: true,
        ..ctx(SourceMode::Auto)
    };

    let result = ok(fetch_lanes(&base, key_ok, &context).await);

    assert_eq!(result.source_label, "api");
    assert_eq!(api_requests(&recorded).len(), 1);
    assert!(usage_requests(&recorded).is_empty());
}

#[tokio::test]
async fn oauth_uses_key_and_never_cookies() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 200, "{}"),
        route(API_PATH, 200, BUDGET_BODY),
    ]);

    let result = ok(fetch_lanes(&base, key_ok, &web_ctx(SourceMode::OAuth)).await);

    assert_eq!(result.source_label, "api");
    assert!(usage_requests(&recorded).is_empty());
    let requests = api_requests(&recorded);
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].contains("cookie:"));
}

#[tokio::test]
async fn web_never_uses_key() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 200, "{}"),
        route(API_PATH, 200, BUDGET_BODY),
    ]);

    let result = ok(fetch_lanes(&base, key_must_not_read, &web_ctx(SourceMode::Web)).await);

    assert_ne!(result.source_label, "api");
    assert!(api_requests(&recorded).is_empty());
}

#[tokio::test]
async fn a_selected_cookie_account_never_falls_back_to_the_key() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 500, ""),
        route(API_PATH, 200, BUDGET_BODY),
    ]);
    let account = FetchContext {
        token_account_kind: Some(crate::core::TokenAccountKind::Cookie),
        ..web_ctx(SourceMode::Auto)
    };
    err(fetch_lanes(&base, key_must_not_read, &account).await);
    assert_eq!(usage_requests(&recorded).len(), 1);

    let account_off = FetchContext {
        manual_cookie_header: None,
        manual_cookie_missing: true,
        ..account
    };
    let error = err(fetch_lanes(&base, key_must_not_read, &account_off).await);
    assert!(matches!(error, ProviderError::NoCookies));

    // The CLI isolates a selected account; the apps only name its kind.
    for (isolated, kind) in [
        (true, None),
        (false, Some(crate::core::TokenAccountKind::Cookie)),
    ] {
        let api_row = FetchContext {
            token_account_isolated: isolated,
            token_account_kind: kind,
            ..web_ctx(SourceMode::OAuth)
        };
        let error = err(fetch_lanes(&base, key_must_not_read, &api_row).await);
        assert_eq!(other(&error), COOKIE_ACCOUNT);
    }
    assert!(api_requests(&recorded).is_empty());
}

#[tokio::test]
async fn a_context_without_checked_account_rules_never_reads_the_key() {
    let (base, recorded) = serve(vec![
        route(USAGE_PATH, 500, ""),
        route(API_PATH, 200, BUDGET_BODY),
    ]);
    let unchecked = |context: FetchContext| FetchContext {
        key_lane_allowed: false,
        ..context
    };

    let auto = unchecked(web_ctx(SourceMode::Auto));
    err(fetch_lanes(&base, key_must_not_read, &auto).await);
    assert_eq!(usage_requests(&recorded).len(), 1);

    let auto_off = FetchContext {
        manual_cookie_missing: true,
        ..unchecked(ctx(SourceMode::Auto))
    };
    let error = err(fetch_lanes(&base, key_must_not_read, &auto_off).await);
    assert!(matches!(error, ProviderError::NoCookies));

    let api = unchecked(ctx(SourceMode::OAuth));
    let error = err(fetch_lanes(&base, key_must_not_read, &api).await);
    assert_eq!(other(&error), KEY_NOT_ALLOWED);
    assert!(api_requests(&recorded).is_empty());
}

#[tokio::test]
async fn web_with_cookies_off_sends_nothing() {
    let (base, recorded) = serve(vec![route(USAGE_PATH, 200, "{}")]);
    let context = FetchContext {
        manual_cookie_missing: true,
        ..ctx(SourceMode::Web)
    };

    let error = err(fetch_lanes(&base, key_must_not_read, &context).await);

    assert!(matches!(error, ProviderError::NoCookies));
    assert!(recorded.lock().expect("record lock").is_empty());
}
