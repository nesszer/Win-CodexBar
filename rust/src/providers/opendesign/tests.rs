//! Translations of the upstream `OpenDesignPluginTests` cases, run through the
//! real fetch against a local mock server. Every session is a synthetic
//! cookie; no test reads a browser. Fixtures are synthetic, not captured pages.

use super::*;
use crate::providers::test_support::mock_status_expect;
use mockito::{Matcher, Mock, Server, ServerGuard};

const SENTINEL: &str = "private-response-sentinel";
const COOKIE: &str = "__Secure-better-auth.session_token=synthetic-session";
const CURRENT_PATH: &str = "/api/v1/workspaces/current";
const USAGE_PATH: &str = "/api/v1/workspaces/workspace-fixture/billing/coding-plan-usage";

const CURRENT_BODY: &str = r#"{"workspaceId":"workspace-fixture","workspaceName":"Synthetic workspace","personalMembershipTier":"free"}"#;
const FIVE_HOUR: &str = r#"{"durationSeconds":18000,"usedCredits":"500","limitCredits":"50000","remainingCredits":"49500","resetsAt":"2026-10-22T04:29:30Z"}"#;
const WEEKLY: &str = r#"{"durationSeconds":604800,"usedCredits":"10451","limitCredits":"150000","remainingCredits":"139549","resetsAt":"2026-10-28T18:29:30Z"}"#;

fn usage_body(windows: &[&str]) -> String {
    format!(
        r#"{{"workspaceId":"workspace-fixture","eligible":true,"tier":"go","windows":[{}]}}"#,
        windows.join(",")
    )
}

fn provider(server: &ServerGuard) -> OpenDesignProvider {
    OpenDesignProvider::with_base_url(server.url())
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

/// Runs one session against a server whose `current` answers 200 and whose
/// usage call answers with `usage_status` and `usage_body`.
async fn run_single_session(
    usage_status: usize,
    usage_body: &str,
) -> Result<ProviderFetchResult, ProviderError> {
    let mut server = Server::new_async().await;
    let _current = mock_current(&mut server, COOKIE, 200, CURRENT_BODY, 1).await;
    let _usage = mock_usage(&mut server, COOKIE, usage_status, usage_body, 1).await;
    provider(&server)
        .fetch_with_sessions(|| vec![COOKIE.to_string()].into_iter())
        .await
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
    let result = provider(&server)
        .fetch_with_sessions(|| vec![COOKIE.to_string()].into_iter())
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
    for body in [ineligible, eligible_empty] {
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
async fn a_rejected_session_moves_on_to_the_next_session() {
    let first = "session=rejected";
    let second = "session=accepted";
    let mut server = Server::new_async().await;
    let _rejected = mock_current(&mut server, first, 401, "", 1).await;
    let _current = mock_current(&mut server, second, 200, CURRENT_BODY, 1).await;
    let _usage = mock_usage(&mut server, second, 200, &usage_body(&[FIVE_HOUR]), 1).await;
    let result = provider(&server)
        .fetch_with_sessions(|| vec![first.to_string(), second.to_string()].into_iter())
        .await
        .expect("second session succeeds");
    assert_eq!(result.usage.primary.used_percent, 1.0);
}

#[tokio::test]
async fn every_rejected_session_reports_an_expired_sign_in() {
    let mut server = Server::new_async().await;
    let _first = mock_current(&mut server, "session=one", 401, "", 1).await;
    let _second = mock_current(&mut server, "session=two", 401, "", 1).await;
    let error = provider(&server)
        .fetch_with_sessions(|| {
            vec!["session=one".to_string(), "session=two".to_string()].into_iter()
        })
        .await
        .expect_err("all sessions rejected");
    assert!(
        matches!(error, ProviderError::AuthRequired),
        "unexpected error: {error}"
    );
}

#[tokio::test]
async fn billing_failures_keep_their_class_and_hide_the_body() {
    let cases: [(usize, &str, bool); 5] = [
        (403, ACCESS_DENIED, true),
        (429, REQUEST_FAILED, true),
        (503, REQUEST_FAILED, true),
        (500, REQUEST_FAILED, true),
        (200, FORMAT_CHANGED, false),
    ];
    for (status, expected, _) in cases {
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
async fn off_or_empty_cookie_source_sends_nothing() {
    let mut server = Server::new_async().await;
    let _none = mock_status_expect(&mut server, "GET", Matcher::Any, 200, 0).await;
    let provider = provider(&server);
    let off = FetchContext {
        source_mode: SourceMode::Auto,
        manual_cookie_missing: true,
        ..FetchContext::default()
    };
    let error = provider
        .fetch_usage(&off)
        .await
        .expect_err("off must fail closed");
    assert!(matches!(error, ProviderError::NotInstalled(ref m) if m == MISSING_CREDENTIAL));

    let no_session = provider
        .fetch_with_sessions(std::iter::empty::<String>)
        .await
        .expect_err("no session");
    assert!(matches!(no_session, ProviderError::NotInstalled(ref m) if m == MISSING_CREDENTIAL));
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
