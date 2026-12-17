//! Translations of the upstream `OpenDesignPluginTests` cases, run through the
//! real fetch against a local mock server. Pasted headers and in-memory browser
//! stores stand in for real browsers; no test reads a browser or an account.
//! Fixtures are synthetic, not captured pages.

use super::*;
use crate::browser::detection::BrowserType;
use crate::browser::session_scan::test_support::{FakeCookieStore, FakeRead};
use crate::providers::test_support::mock_status_expect;
use mockito::{Matcher, Mock, Server, ServerGuard};

const SENTINEL: &str = "private-response-sentinel";
const COOKIE_NAME: &str = "__Secure-better-auth.session_token";
const COOKIE: &str = "__Secure-better-auth.session_token=synthetic-session";
const CURRENT_PATH: &str = "/api/v1/workspaces/current";
const USAGE_PATH: &str = "/api/v1/workspaces/workspace-fixture/billing/coding-plan-usage";

const CURRENT_BODY: &str = r#"{"workspaceId":"workspace-fixture","workspaceName":"Synthetic workspace","personalMembershipTier":"free"}"#;
const FIVE_HOUR: &str = r#"{"durationSeconds":18000,"usedCredits":"500","limitCredits":"50000","remainingCredits":"49500","resetsAt":"2026-10-22T04:29:30Z"}"#;
const WEEKLY: &str = r#"{"durationSeconds":604800,"usedCredits":"10451","limitCredits":"150000","remainingCredits":"139549","resetsAt":"2026-10-28T18:29:30Z"}"#;
const MONTHLY_EXTRA: &str =
    r#"{"durationSeconds":2592000,"usedCredits":"1","limitCredits":"9","remainingCredits":"8"}"#;

/// The sign-in prompt a missing or rejected browser session produces: the
/// upstream message and the Open Design login page (Swift descriptor loginURL).
fn is_sign_in_prompt(error: &ProviderError) -> bool {
    matches!(
        error,
        ProviderError::BrowserSignInRequired { message, sign_in_url }
            if message == MISSING_CREDENTIAL && sign_in_url == "https://open-design.ai/cloud/login"
    )
}

fn usage_body(windows: &[&str]) -> String {
    format!(
        r#"{{"workspaceId":"workspace-fixture","eligible":true,"tier":"go","windows":[{}]}}"#,
        windows.join(",")
    )
}

fn provider(server: &ServerGuard) -> OpenDesignProvider {
    OpenDesignProvider::with_base_url(server.url())
}

/// A context whose only session is a pasted header (no browser is read).
fn manual(header: &str) -> FetchContext {
    FetchContext {
        manual_cookie_header: Some(header.to_string()),
        ..FetchContext::default()
    }
}

/// Runs the real fetch routing with an in-memory browser store.
async fn fetch(
    server: &ServerGuard,
    ctx: &FetchContext,
    store: &FakeCookieStore,
) -> Result<ProviderFetchResult, ProviderError> {
    provider(server).fetch_web(ctx, store).await
}

async fn mock_current(
    server: &mut ServerGuard,
    cookie: &str,
    status: usize,
    body: &str,
    hits: usize,
) -> Mock {
    server
        .mock("GET", CURRENT_PATH)
        .match_header("accept", "application/json")
        .match_header("cookie", cookie)
        .match_header("x-vela-workspace-id", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

async fn mock_usage(
    server: &mut ServerGuard,
    cookie: &str,
    status: usize,
    body: &str,
    hits: usize,
) -> Mock {
    server
        .mock("GET", USAGE_PATH)
        .match_header("accept", "application/json")
        .match_header("cookie", cookie)
        .match_header("x-vela-workspace-id", "workspace-fixture")
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

/// Runs one pasted session against a server whose `current` answers 200 and
/// whose usage call answers with `usage_status` and `usage_body`.
async fn run_single_session(
    usage_status: usize,
    usage_body: &str,
) -> Result<ProviderFetchResult, ProviderError> {
    let mut server = Server::new_async().await;
    let _current = mock_current(&mut server, COOKIE, 200, CURRENT_BODY, 1).await;
    let _usage = mock_usage(&mut server, COOKIE, usage_status, usage_body, 1).await;
    fetch(&server, &manual(COOKIE), &FakeCookieStore::default()).await
}

fn cookie_value(
    name: &'static str,
    value: &'static str,
) -> (&'static str, &'static str, &'static str) {
    // A domain cookie (`.open-design.ai`), which a browser sends to the API host.
    (".open-design.ai", name, value)
}

#[test]
fn identity_and_capabilities_match_the_upstream_descriptor() {
    let provider = OpenDesignProvider::new();
    assert_eq!(provider.id(), ProviderId::OpenDesign);
    assert_eq!(ProviderId::OpenDesign.cli_name(), "opendesign");
    assert_eq!(
        ProviderId::OpenDesign.cookie_domain(),
        Some("amr-api.open-design.ai")
    );
    assert_eq!(
        ProviderId::from_cli_name("open-design"),
        Some(ProviderId::OpenDesign)
    );
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::Web]
    );
    assert!(provider.owns_browser_cookie_resolution());
    assert!(provider.cookie_source_scopes_session_only());
    assert_eq!(provider.cookie_request_scope(), Some(COOKIE_SCOPE));
}

#[tokio::test]
async fn windows_are_matched_by_duration_not_array_order() {
    let mut server = Server::new_async().await;
    let _current = mock_current(&mut server, COOKIE, 200, CURRENT_BODY, 1).await;
    let _usage = mock_usage(
        &mut server,
        COOKIE,
        200,
        &usage_body(&[WEEKLY, FIVE_HOUR]),
        1,
    )
    .await;
    let result = fetch(&server, &manual(COOKIE), &FakeCookieStore::default())
        .await
        .expect("usage parses");

    let primary = &result.usage.primary;
    assert_eq!(primary.used_percent, 1.0);
    assert_eq!(primary.window_minutes, Some(300));
    assert_eq!(primary.quota_limit, Some(50000.0));
    assert_eq!(primary.quota_unit.as_deref(), Some("credits"));
    assert_eq!(
        primary.resets_at,
        DateTime::parse_from_rfc3339("2026-10-22T04:29:30Z")
            .ok()
            .map(|d| d.with_timezone(&Utc))
    );
    let secondary = result.usage.secondary.as_ref().expect("weekly window");
    assert!((secondary.used_percent - 6.967_333_333).abs() < 1e-6);
    assert_eq!(secondary.window_minutes, Some(10_080));
    assert_eq!(secondary.quota_limit, Some(150_000.0));
    assert_eq!(
        secondary.resets_at,
        DateTime::parse_from_rfc3339("2026-10-28T18:29:30Z")
            .ok()
            .map(|d| d.with_timezone(&Utc))
    );
    assert_eq!(
        result.usage.account_organization.as_deref(),
        Some("Synthetic workspace")
    );
    assert_eq!(result.usage.login_method.as_deref(), Some("go"));
    assert_eq!(result.account_identity(), Some("workspace-fixture"));
}

#[tokio::test]
async fn weekly_only_usage_uses_a_placeholder_primary_and_keeps_weekly_secondary() {
    let result = run_single_session(200, &usage_body(&[WEEKLY]))
        .await
        .expect("a missing five-hour window is still valid");
    assert!(result.usage.primary.is_placeholder);
    assert!(result.usage.primary.hidden_on_card);
    let weekly = result.usage.secondary.as_ref().expect("weekly secondary");
    assert_eq!(weekly.window_minutes, Some(10_080));
    assert_eq!(weekly.quota_limit, Some(150_000.0));
    assert!(!weekly.is_placeholder);
}

#[tokio::test]
async fn unrecognised_windows_are_ignored_not_fatal() {
    let string_duration = r#"{"durationSeconds":"18000","usedCredits":"1","limitCredits":"1"}"#;
    let null_duration = r#"{"durationSeconds":null,"usedCredits":"invalid","limitCredits":"0"}"#;
    let body = usage_body(&[
        FIVE_HOUR,
        MONTHLY_EXTRA,
        string_duration,
        null_duration,
        "\"junk\"",
    ]);
    let result = run_single_session(200, &body)
        .await
        .expect("unknown durations are skipped");
    assert_eq!(result.usage.primary.window_minutes, Some(300));
    assert_eq!(result.usage.primary.used_percent, 1.0);
    assert!(result.usage.secondary.is_none());
}

#[tokio::test]
async fn a_malformed_or_absent_reset_keeps_usage_and_drops_the_reset() {
    // Upstream keeps the window and drops an unparseable resetsAt (PR #4859).
    let malformed = FIVE_HOUR.replace("2026-10-22T04:29:30Z", "not-a-date");
    let null_reset =
        FIVE_HOUR.replace(r#""resetsAt":"2026-10-22T04:29:30Z""#, r#""resetsAt":null"#);
    let absent = FIVE_HOUR.replace(r#","resetsAt":"2026-10-22T04:29:30Z""#, "");
    for window in [malformed, null_reset, absent] {
        let result = run_single_session(200, &usage_body(&[window.as_str()]))
            .await
            .expect("a bad reset time does not fail the window");
        assert_eq!(result.usage.primary.window_minutes, Some(300));
        assert_eq!(result.usage.primary.used_percent, 1.0);
        assert_eq!(result.usage.primary.resets_at, None);
    }
}

#[tokio::test]
async fn a_measured_zero_stays_zero_and_missing_reset_stays_absent() {
    let zero = r#"{"durationSeconds":18000,"usedCredits":"0","limitCredits":"50000","remainingCredits":"50000","resetsAt":"not-a-date"}"#;
    let result = run_single_session(200, &usage_body(&[zero]))
        .await
        .expect("zero usage is a valid measurement");
    assert_eq!(result.usage.primary.used_percent, 0.0);
    assert_eq!(result.usage.primary.resets_at, None);
    assert!(result.usage.secondary.is_none());
}

#[tokio::test]
async fn malformed_usage_fails_closed_as_a_parse_failure() {
    let other_workspace =
        usage_body(&[FIVE_HOUR]).replace("workspace-fixture", "another-workspace");
    let duplicate = usage_body(&[FIVE_HOUR, FIVE_HOUR]);
    let invalid_window = FIVE_HOUR.replace("\"500\"", "\"invalid\"");
    let invalid_used = usage_body(&[invalid_window.as_str()]);
    let limit_window = FIVE_HOUR.replace("\"50000\"", "\"0\"");
    let zero_limit = usage_body(&[limit_window.as_str()]);
    let null_window = FIVE_HOUR.replace("\"500\"", "null");
    let null_used = usage_body(&[null_window.as_str()]);
    for body in [
        other_workspace,
        duplicate,
        invalid_used,
        zero_limit,
        null_used,
    ] {
        let error = run_single_session(200, &body)
            .await
            .expect_err("malformed usage must not produce a snapshot");
        assert!(
            matches!(&error, ProviderError::Parse(message) if message == FORMAT_CHANGED),
            "unexpected error: {error}"
        );
    }
}

#[tokio::test]
async fn ineligible_or_windowless_usage_reports_unavailable() {
    let ineligible =
        r#"{"workspaceId":"workspace-fixture","eligible":false,"tier":"go","windows":[]}"#;
    let eligible_empty =
        r#"{"workspaceId":"workspace-fixture","eligible":true,"tier":"go","windows":[]}"#;
    // Ineligible usage is reported as unavailable before its windows are read.
    let ineligible_malformed = usage_body(&[FIVE_HOUR])
        .replace("\"eligible\":true", "\"eligible\":false")
        .replace("\"500\"", "\"invalid\"");
    for body in [ineligible, eligible_empty, ineligible_malformed.as_str()] {
        let error = run_single_session(200, body)
            .await
            .expect_err("unavailable usage must fail");
        assert!(
            matches!(&error, ProviderError::Other(message) if message == UNAVAILABLE),
            "unexpected error: {error}"
        );
    }
}

#[tokio::test]
async fn a_rejected_session_moves_on_to_the_next_browser() {
    let first = "__Secure-better-auth.session_token=rejected";
    let second = "__Secure-better-auth.session_token=accepted";
    let mut server = Server::new_async().await;
    let rejected = mock_current(&mut server, first, 401, "", 1).await;
    let current = mock_current(&mut server, second, 200, CURRENT_BODY, 1).await;
    let usage = mock_usage(&mut server, second, 200, &usage_body(&[FIVE_HOUR]), 1).await;
    let store = FakeCookieStore::default()
        .host_cookies(
            BrowserType::Chrome,
            "open-design.ai",
            &[cookie_value(COOKIE_NAME, "rejected")],
        )
        .host_cookies(
            BrowserType::Edge,
            "open-design.ai",
            &[cookie_value(COOKIE_NAME, "accepted")],
        );
    let result = fetch(&server, &FetchContext::default(), &store)
        .await
        .expect("second browser session succeeds");
    rejected.assert_async().await;
    current.assert_async().await;
    usage.assert_async().await;
    assert_eq!(result.usage.primary.used_percent, 1.0);
}

#[tokio::test]
async fn every_rejected_session_reports_an_expired_sign_in() {
    let mut server = Server::new_async().await;
    let first = mock_current(
        &mut server,
        "__Secure-better-auth.session_token=one",
        401,
        "",
        1,
    )
    .await;
    let second = mock_current(
        &mut server,
        "__Secure-better-auth.session_token=two",
        401,
        "",
        1,
    )
    .await;
    let store = FakeCookieStore::default()
        .host_cookies(
            BrowserType::Chrome,
            "open-design.ai",
            &[cookie_value(COOKIE_NAME, "one")],
        )
        .host_cookies(
            BrowserType::Edge,
            "open-design.ai",
            &[cookie_value(COOKIE_NAME, "two")],
        );
    let error = fetch(&server, &FetchContext::default(), &store)
        .await
        .expect_err("all sessions rejected");
    first.assert_async().await;
    second.assert_async().await;
    assert!(is_sign_in_prompt(&error), "unexpected error: {error}");
}

#[tokio::test]
async fn usage_failures_map_to_fixed_messages_and_hide_the_body() {
    let cases: [(usize, &str); 5] = [
        (403, ACCESS_DENIED),
        (429, REQUEST_FAILED),
        (503, REQUEST_FAILED),
        (500, REQUEST_FAILED),
        (200, FORMAT_CHANGED),
    ];
    for (status, expected) in cases {
        let body = format!("<html>{SENTINEL} {COOKIE}</html>");
        let error = run_single_session(status, &body)
            .await
            .expect_err("status must fail");
        let text = error.to_string();
        assert!(!text.contains(SENTINEL), "body leaked for {status}: {text}");
        assert!(
            !text.contains("synthetic-session"),
            "cookie leaked for {status}: {text}"
        );
        assert!(text.contains(expected), "status {status} gave {text}");
    }
    let forbidden = run_single_session(403, SENTINEL).await.expect_err("403");
    assert!(matches!(forbidden, ProviderError::Other(message) if message == ACCESS_DENIED));
    let unauthorized = run_single_session(401, SENTINEL).await.expect_err("401");
    assert!(matches!(unauthorized, ProviderError::AuthRequired));
}

#[tokio::test]
async fn off_or_empty_cookie_source_sends_nothing_and_reads_no_browser() {
    let mut server = Server::new_async().await;
    let none = mock_status_expect(&mut server, "GET", Matcher::Any, 200, 0).await;
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "open-design.ai",
        &[cookie_value(COOKIE_NAME, "stored")],
    );
    let off = FetchContext {
        source_mode: SourceMode::Auto,
        manual_cookie_missing: true,
        ..FetchContext::default()
    };
    let error = fetch(&server, &off, &store)
        .await
        .expect_err("off must fail closed");
    assert!(is_sign_in_prompt(&error), "unexpected error: {error}");
    assert!(store.reads().is_empty(), "off must not read a browser");
    none.assert_async().await;
}

#[tokio::test]
async fn pasted_header_is_the_only_session_and_is_normalized() {
    let mut server = Server::new_async().await;
    let _current = mock_current(&mut server, COOKIE, 200, CURRENT_BODY, 1).await;
    let _usage = mock_usage(&mut server, COOKIE, 200, &usage_body(&[FIVE_HOUR]), 1).await;
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "open-design.ai",
        &[cookie_value(COOKIE_NAME, "other")],
    );
    let prefixed = format!("Cookie: {COOKIE}");
    let result = fetch(&server, &manual(&prefixed), &store)
        .await
        .expect("pasted header succeeds");
    assert_eq!(result.usage.primary.used_percent, 1.0);
    assert!(
        store.reads().is_empty(),
        "a pasted header must not read a browser"
    );
}

#[tokio::test]
async fn invalid_pasted_header_fails_closed_without_a_browser_read() {
    let server = Server::new_async().await;
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "open-design.ai",
        &[cookie_value(COOKIE_NAME, "stored")],
    );
    let error = fetch(&server, &manual("Cookie:"), &store)
        .await
        .expect_err("an empty pasted header is not a session");
    assert!(is_sign_in_prompt(&error), "unexpected error: {error}");
    assert!(store.reads().is_empty());
}

#[tokio::test]
async fn automatic_scan_reads_the_parent_domain_and_keeps_only_api_bound_cookies() {
    let mut server = Server::new_async().await;
    let _current = mock_current(&mut server, COOKIE, 200, CURRENT_BODY, 1).await;
    let _usage = mock_usage(&mut server, COOKIE, 200, &usage_body(&[FIVE_HOUR]), 1).await;
    // The host-only parent cookie is not sent to amr-api; the dotted parent
    // cookie is. Chrome comes first, so a wrong scope would send its value.
    let store = FakeCookieStore::default()
        .host_cookies(
            BrowserType::Chrome,
            "open-design.ai",
            &[("open-design.ai", COOKIE_NAME, "host-only")],
        )
        .host_cookies(
            BrowserType::Edge,
            "open-design.ai",
            &[cookie_value(COOKIE_NAME, "synthetic-session")],
        );
    let result = fetch(&server, &FetchContext::default(), &store)
        .await
        .expect("parent-domain session is sent to the API host");
    assert_eq!(result.usage.primary.used_percent, 1.0);
}

#[tokio::test]
async fn host_only_parent_cookie_alone_is_not_a_session() {
    let server = Server::new_async().await;
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "open-design.ai",
        &[("open-design.ai", COOKIE_NAME, "host-only")],
    );
    let error = fetch(&server, &FetchContext::default(), &store)
        .await
        .expect_err("no session reaches the API host");
    assert!(is_sign_in_prompt(&error), "unexpected error: {error}");
}

#[tokio::test]
async fn browser_read_failures_are_not_reported_as_a_missing_sign_in() {
    let server = Server::new_async().await;
    let store = FakeCookieStore::default().with(
        BrowserType::Chrome,
        "open-design.ai",
        FakeRead::AppBoundEncryption,
    );
    let error = fetch(&server, &FetchContext::default(), &store)
        .await
        .expect_err("an unreadable browser has no session");
    assert!(!is_sign_in_prompt(&error), "unexpected error: {error}");
}

#[tokio::test]
async fn unsupported_sources_are_rejected_without_a_request() {
    let server = Server::new_async().await;
    let provider = provider(&server);
    let ctx = FetchContext {
        source_mode: SourceMode::Cli,
        ..FetchContext::default()
    };
    let error = provider
        .fetch_usage(&ctx)
        .await
        .expect_err("cli is unsupported");
    assert!(matches!(
        error,
        ProviderError::UnsupportedSource(SourceMode::Cli)
    ));
}

fn routed(cookie_source: Option<&str>, cookie: Option<&str>) -> FetchContext {
    let mut settings = crate::settings::Settings::default();
    if let Some(source) = cookie_source {
        settings.set_cookie_source(ProviderId::OpenDesign, source);
    }
    let mut cookies = crate::settings::ManualCookies::default();
    if let Some(cookie) = cookie {
        cookies.set(ProviderId::OpenDesign.cli_name(), cookie);
    }
    crate::providers::build_fetch_context(
        ProviderId::OpenDesign,
        &settings,
        &cookies,
        &crate::settings::ApiKeys::default(),
        None,
    )
}

#[test]
fn session_only_routing_keeps_the_usage_source_and_fails_closed_when_off() {
    let cookie = "__Secure-better-auth.session_token=fixture";
    let auto = routed(None, None);
    assert_eq!(auto.source_mode, SourceMode::Auto);
    assert!(auto.manual_cookie_header.is_none());
    assert!(!auto.manual_cookie_missing);

    let pasted = routed(Some("manual"), Some(cookie));
    assert_eq!(pasted.manual_cookie_header.as_deref(), Some(cookie));
    assert!(!pasted.manual_cookie_missing);

    let empty_manual = routed(Some("manual"), None);
    assert!(empty_manual.manual_cookie_header.is_none());
    assert!(empty_manual.manual_cookie_missing);

    let off = routed(Some("off"), Some(cookie));
    assert_eq!(off.source_mode, SourceMode::Auto);
    assert!(off.manual_cookie_header.is_none());
    assert!(off.manual_cookie_missing);
}

#[test]
fn padded_workspace_id_is_trimmed_before_validation() {
    let body: Value =
        serde_json::from_str(r#"{"workspaceId":"  workspace-fixture  "}"#).expect("json");
    let workspace = parse_workspace(&body).expect("padded id is trimmed, then accepted");
    assert_eq!(workspace.id, "workspace-fixture");
}

#[test]
fn padded_resets_at_is_trimmed_before_parsing() {
    let body: Value = serde_json::from_str(
        r#"{"workspaceId":"workspace-fixture","eligible":true,"windows":[{"durationSeconds":18000,"usedCredits":"5","limitCredits":"50","resetsAt":" 2026-10-22T04:29:30Z "}]}"#,
    )
    .expect("json");
    let usage = parse_usage(&body, "workspace-fixture").expect("usage parses");
    let five_hour = usage.five_hour.expect("five-hour window");
    assert!(five_hour.resets_at.is_some(), "padded resetsAt must parse");
}

#[test]
fn ineligible_usage_without_a_windows_array_is_a_format_change() {
    let body: Value =
        serde_json::from_str(r#"{"workspaceId":"workspace-fixture","eligible":false}"#)
            .expect("json");
    let error = parse_usage(&body, "workspace-fixture").expect_err("malformed usage");
    assert!(
        matches!(error, ProviderError::Parse(_)),
        "unexpected error: {error}"
    );
}

#[test]
fn cookie_source_values_are_auto_manual_off_and_auto_is_the_default() {
    assert_eq!(
        ProviderId::OpenDesign.cookie_source_values(),
        ["auto", "manual", "off"]
    );
    let settings = crate::settings::Settings::default();
    assert_eq!(settings.cookie_source(ProviderId::OpenDesign), "auto");
    // Providers without a declared list keep their existing defaults.
    assert_eq!(settings.cookie_source(ProviderId::Kimi), "auto");
    assert_eq!(settings.cookie_source(ProviderId::Codex), "manual");
}

/// The CLI's populate step must not reach a browser for OpenDesign when the
/// cookie source is Off or Manual with no saved cookie (fail-closed policy).
#[test]
fn cli_off_or_empty_manual_source_never_reaches_a_browser_read() {
    for source in ["off", "manual"] {
        let mut settings = crate::settings::Settings::default();
        settings.set_cookie_source(ProviderId::OpenDesign, source);
        let mut ctx = FetchContext {
            source_mode: SourceMode::Auto,
            ..FetchContext::default()
        };
        crate::cli::fetch_context::populate_saved_cookie(
            ProviderId::OpenDesign,
            &settings,
            crate::settings::ManualCookies::default,
            &mut ctx,
        );
        assert!(ctx.manual_cookie_header.is_none(), "{source}");
        assert!(ctx.manual_cookie_missing, "{source} must fail closed");
    }
}
