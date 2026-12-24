//! Fixture tests for the Higgsfield balance endpoint, adapted from upstream
//! `HiggsfieldProviderTests.swift` and `Resources/Plugins/higgsfield.ts`.
//! Sessions live in a tempdir and fetches go to a local mock server, so no
//! test reads the real home directory, the environment, or the Higgsfield API.

use std::fs;

use mockito::{Matcher, Server};
use tempfile::TempDir;

use super::*;

const WORKSPACE: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
const WORKSPACE_UPPER: &str = "0F8FAD5B-D9CB-469F-A165-70867728950E";
const TOKEN: &str = "higgsfield_fixture";
const FUTURE_EXPIRY: i64 = 4_102_444_800;
const CONTRACT: &str =
    r#"{"credits":125.75,"subscription_plan_type":"  Pro Plan  ","email":"person@example.com"}"#;

fn context(source_mode: SourceMode) -> FetchContext {
    FetchContext {
        source_mode,
        ..FetchContext::default()
    }
}

fn credentials_with(access_token: &str, token_type: &str, expires_at: i64) -> String {
    format!(
        r#"{{"access_token":"{access_token}","token_type":"{token_type}","expires_at":{expires_at},"refresh_token":"private-marker"}}"#
    )
}

fn valid_credentials() -> String {
    credentials_with(TOKEN, "bearer", FUTURE_EXPIRY)
}

fn valid_config() -> String {
    format!(r#"{{"workspace_id":"{WORKSPACE}"}}"#)
}

fn write_session(directory: &TempDir, credentials: &str, config: &str) {
    fs::write(directory.path().join("credentials.json"), credentials).unwrap();
    fs::write(directory.path().join("config.json"), config).unwrap();
}

fn provider(
    base_url: &str,
    directory: &TempDir,
    workspace_env: Option<String>,
) -> HiggsfieldProvider {
    HiggsfieldProvider::with_parts(
        base_url,
        Some(directory.path().to_path_buf()),
        workspace_env,
    )
}

async fn fetch_with(
    directory: &TempDir,
    workspace_env: Option<String>,
    status: usize,
    body: &str,
) -> Result<ProviderFetchResult, ProviderError> {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", BALANCE_PATH)
        .match_header("authorization", format!("Bearer {TOKEN}").as_str())
        .match_header("hf-workspace-id", WORKSPACE)
        .match_header("accept", "application/json")
        .match_header("user-agent", USER_AGENT)
        .match_header("cookie", Matcher::Missing)
        .with_status(status)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await;
    let result = provider(&server.url(), directory, workspace_env)
        .fetch_usage(&context(SourceMode::Auto))
        .await;
    mock.assert_async().await;
    result
}

async fn fetch(directory: &TempDir, body: &str) -> ProviderFetchResult {
    fetch_with(directory, None, 200, body)
        .await
        .expect("fixture fetch succeeds")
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
    let provider = HiggsfieldProvider::new();
    assert_eq!(provider.id(), ProviderId::Higgsfield);
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "Higgsfield");
    assert_eq!(metadata.session_label, "Credits");
    assert_eq!(metadata.weekly_label, "Credits");
    assert_eq!(
        metadata.dashboard_url,
        Some("https://higgsfield.ai/me/settings")
    );
    assert!(!metadata.default_enabled);
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::OAuth]
    );
    assert_eq!(ProviderId::Higgsfield.cookie_domain(), None);
    assert_eq!(
        ProviderId::from_cli_name("higgsfield"),
        Some(ProviderId::Higgsfield)
    );
}

#[tokio::test]
async fn success_sends_session_headers_lowercases_workspace_and_leaves_files_unchanged() {
    let directory = tempdir();
    let credentials = valid_credentials();
    let config = format!(r#"{{"workspace_id":"{WORKSPACE_UPPER}"}}"#);
    write_session(&directory, &credentials, &config);
    let result = fetch(&directory, CONTRACT).await;
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert!(result.usage.primary.description_is_detail);
    assert_eq!(result.usage.primary_label.as_deref(), Some("Balance"));
    assert_eq!(result.usage.primary.resets_at, None);
    assert!(result.usage.secondary.is_none());
    assert!(result.cost.is_none());
    assert_eq!(result.source_label, "oauth");
    assert_eq!(result.usage.login_method.as_deref(), Some("Pro Plan"));
    assert_eq!(detail(&result, "Balance").as_deref(), Some("125.75"));
    assert_eq!(result.display_details().len(), 1);
    assert_eq!(
        fs::read_to_string(directory.path().join("credentials.json")).unwrap(),
        credentials
    );
    assert_eq!(
        fs::read_to_string(directory.path().join("config.json")).unwrap(),
        config
    );
}

#[tokio::test]
async fn missing_session_files_explain_how_to_sign_in_and_select_a_workspace() {
    let directory = tempdir();
    let error = provider("http://127.0.0.1:9", &directory, None)
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("missing files");
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(message.contains("higgsfield auth login"), "{message}");
    assert!(message.contains("higgsfield workspace set"), "{message}");
}

#[tokio::test]
async fn empty_credentials_object_asks_to_sign_in() {
    let directory = tempdir();
    write_session(&directory, "{}", &valid_config());
    let error = provider("http://127.0.0.1:9", &directory, None)
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("empty credentials");
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
}

#[tokio::test]
async fn expired_session_asks_to_sign_in() {
    let directory = tempdir();
    write_session(
        &directory,
        &credentials_with(TOKEN, "bearer", 1),
        &valid_config(),
    );
    let error = provider("http://127.0.0.1:9", &directory, None)
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("expired session");
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
}

#[tokio::test]
async fn non_bearer_token_type_asks_to_sign_in() {
    let directory = tempdir();
    write_session(
        &directory,
        &credentials_with(TOKEN, "basic", FUTURE_EXPIRY),
        &valid_config(),
    );
    let error = provider("http://127.0.0.1:9", &directory, None)
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("basic token type");
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
}

#[tokio::test]
async fn blank_token_asks_to_sign_in() {
    let directory = tempdir();
    write_session(
        &directory,
        &credentials_with("   ", "bearer", FUTURE_EXPIRY),
        &valid_config(),
    );
    let error = provider("http://127.0.0.1:9", &directory, None)
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("blank token");
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
}

#[tokio::test]
async fn invalid_config_workspace_asks_to_sign_in() {
    let directory = tempdir();
    write_session(
        &directory,
        &valid_credentials(),
        r#"{"workspace_id":"invalid"}"#,
    );
    let error = provider("http://127.0.0.1:9", &directory, None)
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("invalid config workspace");
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
}

#[tokio::test]
async fn invalid_environment_workspace_makes_no_request_and_does_not_fall_back() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", BALANCE_PATH)
        .expect(0)
        .create_async()
        .await;
    let error = provider(&server.url(), &directory, Some("invalid".to_string()))
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect_err("invalid environment workspace");
    mock.assert_async().await;
    assert!(
        matches!(error, ProviderError::NotInstalled(ref message) if message == SIGN_IN),
        "{error:?}"
    );
}

#[tokio::test]
async fn environment_workspace_overrides_the_config_file() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    let mut server = Server::new_async().await;
    let other = "11111111-2222-4333-8444-555555555555";
    let mock = server
        .mock("GET", BALANCE_PATH)
        .match_header("hf-workspace-id", other)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(r#"{"credits":3}"#)
        .expect(1)
        .create_async()
        .await;
    let result = provider(&server.url(), &directory, Some(other.to_string()))
        .fetch_usage(&context(SourceMode::Auto))
        .await
        .expect("fixture fetch succeeds");
    mock.assert_async().await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("3"));
}

#[tokio::test]
async fn negative_credits_fail_closed_with_a_parse_error() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    for body in [
        r#"{"credits":-1}"#,
        r#"{"credits":null}"#,
        r#"{"credits":"125"}"#,
        r#"{"credits":true}"#,
        "{}",
        "not-json",
        "[]",
    ] {
        let error = fetch_with(&directory, None, 200, body)
            .await
            .expect_err(body);
        assert!(
            matches!(error, ProviderError::Parse(ref message) if message == UNRECOGNIZED),
            "{body}: {error:?}"
        );
        assert!(!error.to_string().contains("credits"));
    }
}

#[tokio::test]
async fn padded_plan_is_trimmed_and_blank_plan_is_omitted() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    let result = fetch(&directory, CONTRACT).await;
    assert_eq!(result.usage.login_method.as_deref(), Some("Pro Plan"));
    let blank = fetch(
        &directory,
        r#"{"credits":5,"subscription_plan_type":"   ","email":"person@example.com"}"#,
    )
    .await;
    assert_eq!(blank.usage.login_method, None);
    let numeric = fetch(
        &directory,
        r#"{"credits":5,"subscription_plan_type":42,"email":"person@example.com"}"#,
    )
    .await;
    assert_eq!(numeric.usage.login_method, None);
}

#[tokio::test]
async fn unauthorized_asks_to_sign_in_and_never_echoes_the_body() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    let error = fetch_with(&directory, None, 401, "private-response-marker")
        .await
        .expect_err("401");
    assert!(
        matches!(error, ProviderError::Other(ref message) if message == SIGN_IN),
        "{error:?}"
    );
    let message = error.to_string();
    assert!(!message.contains("private-response-marker"));
}

#[tokio::test]
async fn http_errors_use_friendly_guidance_and_never_echo_the_body() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    for (status, expected) in [
        (403, SIGN_IN),
        (429, RATE_LIMITED),
        (500, REQUEST_FAILED),
        (404, REQUEST_FAILED),
    ] {
        let error = fetch_with(&directory, None, status, "private-response-marker")
            .await
            .expect_err("HTTP error");
        let message = error.to_string();
        assert!(message.contains(expected), "{status}: {message}");
        assert!(!message.contains("private-response-marker"));
    }
}

#[tokio::test]
async fn web_and_cli_sources_are_unsupported() {
    let directory = tempdir();
    let provider = provider("http://127.0.0.1:9", &directory, None);
    for mode in [SourceMode::Web, SourceMode::Cli] {
        assert!(matches!(
            provider.fetch_usage(&context(mode)).await,
            Err(ProviderError::UnsupportedSource(_))
        ));
    }
}

#[tokio::test]
async fn balance_row_is_the_declared_tray_balance_detail() {
    let directory = tempdir();
    write_session(&directory, &valid_credentials(), &valid_config());
    let result = fetch(&directory, CONTRACT).await;
    let tray_balance = ProviderId::Higgsfield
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

fn tempdir() -> TempDir {
    tempfile::tempdir().expect("tempdir")
}
