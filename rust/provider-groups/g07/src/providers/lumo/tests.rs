//! Fixture tests for the Proton Lumo credit balance endpoint, adapted from
//! upstream `Resources/Plugins/lumo.ts` and `LumoSession.swift`. Fetches use
//! synthetic file logins or cookies against a local mock server, so no test
//! reads the real environment, the user's home, or the Proton API.

use std::collections::HashMap;
use std::fs;
use std::path::Path;

use chrono::{DateTime, Utc};
use mockito::{Matcher, Mock, Server};
use tempfile::tempdir;

use super::*;
use crate::browser::cookies::Cookie;
use crate::core::ProviderStateKind;

const UID: &str = "fixture-user";
const TOKEN: &str = "fixture-token";
const COOKIE_HEADER: &str = "AUTH-fixture-user=fixture-token";
const CREDENTIALS: &str = r#"{"tokens":{"uid":"fixture-user","access_token":"fixture-token","refresh_token":"private-refresh"},"master_key":"private-master","api_key":{"key":"private-key"}}"#;

fn context(cookie: Option<&str>) -> FetchContext {
    FetchContext {
        source_mode: SourceMode::Auto,
        manual_cookie_header: cookie.map(str::to_owned),
        ..FetchContext::default()
    }
}

fn write_login(home: &Path, client_id: &str) {
    let lumo = home.join(".lumo");
    fs::create_dir_all(&lumo).unwrap();
    let account = format!(
        r#"{{"store":"file","api_url":"https://lumo.proton.me/api","client_id":"{client_id}"}}"#
    );
    fs::write(lumo.join("account.json"), account).unwrap();
    fs::write(lumo.join("credentials.json"), CREDENTIALS).unwrap();
}

fn file_provider(base_url: &str, client_id: &str) -> (tempfile::TempDir, LumoProvider) {
    let home = tempdir().unwrap();
    write_login(home.path(), client_id);
    let provider =
        LumoProvider::with_fixture(base_url, HashMap::new(), Some(home.path().to_path_buf()));
    (home, provider)
}

fn cookie_provider(base_url: &str) -> LumoProvider {
    LumoProvider::with_fixture(base_url, HashMap::new(), None)
}

async fn expect_balance(
    server: &mut Server,
    expected_appversion: &str,
    expected_auth: Option<&str>,
    expected_cookie: Option<&str>,
    body: &str,
) -> Mock {
    let mut mock = server
        .mock("GET", BALANCE_PATH)
        .match_header("accept", "application/vnd.protonmail.v1+json")
        .match_header("x-pm-uid", UID)
        .match_header("user-agent", USER_AGENT)
        .match_header("x-pm-appversion", expected_appversion);
    mock = match expected_auth {
        Some(value) => mock.match_header("authorization", value),
        None => mock.match_header("authorization", Matcher::Missing),
    };
    mock = match expected_cookie {
        Some(value) => mock.match_header("cookie", value),
        None => mock.match_header("cookie", Matcher::Missing),
    };
    mock.with_status(200)
        .with_header("content-type", "application/json")
        .with_body(body)
        .expect(1)
        .create_async()
        .await
}

#[tokio::test]
async fn both_sessions_return_the_precise_api_balance_without_a_quota() {
    let mut server = Server::new_async().await;
    let mock = expect_balance(
        &mut server,
        "windows-lumo-cli@0.6.8",
        Some("Bearer fixture-token"),
        None,
        r#"{"Code":1000,"Balance":"4.123456700","AutoTopUp":{"SpendingLimit":100,"Spent":75}}"#,
    )
    .await;
    let (_home, provider) = file_provider(&server.url(), "windows-lumo-cli");
    let result = provider.fetch_usage(&context(None)).await.unwrap();
    mock.assert_async().await;
    assert_eq!(result.source_label, "Lumo Code");
    assert!(result.usage.primary.is_informational);
    assert!(result.usage.primary.hidden_on_card);
    assert!(result.usage.primary.description_is_detail);
    assert_eq!(result.usage.primary_label.as_deref(), Some("Balance"));
    assert!(result.usage.secondary.is_none());
    assert!(result.cost.is_none());
    let details = result.display_details();
    assert_eq!(details.len(), 1);
    assert_eq!(details[0].id(), "balance");
    assert_eq!(details[0].title(), "Balance");
    assert_eq!(details[0].section_title(), Some("API balance"));
    assert_eq!(details[0].value(), "4.1234567 credits");

    for (balance, expected) in [
        ("15.0000000000", "15 credits"),
        ("0.00", "0 credits"),
        ("1", "1 credit"),
    ] {
        let mut server = Server::new_async().await;
        let body = format!(r#"{{"Code":1000,"Balance":"{balance}"}}"#);
        let mock = expect_balance(
            &mut server,
            "web-lumo@2.1.2.4",
            None,
            Some(COOKIE_HEADER),
            &body,
        )
        .await;
        let provider = cookie_provider(&server.url());
        let result = provider
            .fetch_usage(&context(Some(COOKIE_HEADER)))
            .await
            .unwrap();
        mock.assert_async().await;
        assert_eq!(result.source_label, "cookie", "{balance}");
        assert!(result.usage.secondary.is_none(), "{balance}");
        assert_eq!(result.display_details().len(), 1, "{balance}");
        assert_eq!(result.display_details()[0].value(), expected, "{balance}");
    }
}

#[tokio::test]
async fn malformed_balances_fail_without_displaying_a_body() {
    for body in [
        r#"{"Code":1000}"#,
        r#"{"Code":1001,"Balance":"100"}"#,
        r#"{"Code":1000,"Balance":true}"#,
        r#"{"Code":1000,"Balance":5}"#,
        r#"{"Code":1000,"Balance":"NaN"}"#,
        r#"{"Code":1000,"Balance":"0 private-marker"}"#,
        "{broken",
        "",
    ] {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let provider = cookie_provider(&server.url());
        let error = provider
            .fetch_usage(&context(Some(COOKIE_HEADER)))
            .await
            .expect_err(body);
        mock.assert_async().await;
        assert!(
            matches!(error, ProviderError::Parse(_)),
            "{body}: {error:?}"
        );
        let message = error.to_string();
        assert!(
            message.contains("invalid credit balance"),
            "{body}: {message}"
        );
        assert!(!message.contains("private-marker"), "{body}: {message}");
    }
}

#[tokio::test]
async fn long_waits_prevent_early_retries() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", BALANCE_PATH)
        .with_status(429)
        .with_header("retry-after", "90")
        .expect(1)
        .create_async()
        .await;
    let provider = cookie_provider(&server.url());
    let error = provider
        .fetch_usage(&context(Some(COOKIE_HEADER)))
        .await
        .expect_err("rate limited");
    mock.assert_async().await;
    let message = error.to_string();
    assert!(message.contains("90 seconds"), "{message}");
    assert!(!message.contains("later"), "{message}");

    let epoch = DateTime::<Utc>::from_timestamp(0, 0).unwrap();
    assert_eq!(
        parse_retry_after("Thu, 01 Jan 1970 00:00:05 GMT", epoch),
        Some(5)
    );
    assert_eq!(
        parse_retry_after("Thu, 01 Jan 1970 00:00:00 GMT", epoch),
        None
    );
    assert_eq!(parse_retry_after("0", epoch), None);
    assert_eq!(parse_retry_after("", epoch), None);
}

#[tokio::test]
async fn a_short_wait_retries_once() {
    let mut server = Server::new_async().await;
    let mock = server
        .mock("GET", BALANCE_PATH)
        .with_status(429)
        .with_header("retry-after", "1")
        .expect(2)
        .create_async()
        .await;
    let provider = cookie_provider(&server.url());
    let error = provider
        .fetch_usage(&context(Some(COOKIE_HEADER)))
        .await
        .expect_err("rate limited");
    mock.assert_async().await;
    let message = error.to_string();
    assert!(message.contains("1 second."), "{message}");
}

#[tokio::test]
async fn old_clients_and_expired_logins_give_different_recovery_steps() {
    let cases: [(usize, &str, bool, &str); 6] = [
        (
            422,
            r#"{"Code":5003,"Error":"private-marker"}"#,
            false,
            "Update CodexBar",
        ),
        (505, "private-marker", false, "Update CodexBar"),
        (401, "private-marker", false, "lumo login"),
        (302, "private-marker", true, "AUTH cookie"),
        (403, "private-marker", false, "account"),
        (429, "private-marker", false, "later"),
    ];
    for (status, body, cookie, expected) in cases {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .with_status(status)
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let (provider, ctx, _home) = if cookie {
            (
                cookie_provider(&server.url()),
                context(Some(COOKIE_HEADER)),
                None,
            )
        } else {
            let (home, provider) = file_provider(&server.url(), "windows-lumo-cli");
            (provider, context(None), Some(home))
        };
        let error = provider.fetch_usage(&ctx).await.expect_err("fixture error");
        mock.assert_async().await;
        let message = error.to_string();
        assert!(message.contains(expected), "{status}: {message}");
        for forbidden in ["private-marker", TOKEN, UID] {
            assert!(!message.contains(forbidden), "{status}: {message}");
        }
        let kind = provider.error_state_kind(&error);
        if status == 401 || status == 302 {
            assert_eq!(kind, ProviderStateKind::ExpiredSession, "{status}");
        } else {
            assert_eq!(kind, ProviderStateKind::Unknown, "{status}");
        }
    }
}

#[tokio::test]
async fn a_redirect_never_carries_the_credential_elsewhere() {
    let mut second = Server::new_async().await;
    let redirected = second
        .mock("GET", BALANCE_PATH)
        .expect(0)
        .create_async()
        .await;
    let mut first = Server::new_async().await;
    let location = format!("{}{BALANCE_PATH}", second.url());
    let original = first
        .mock("GET", BALANCE_PATH)
        .match_header("cookie", COOKIE_HEADER)
        .with_status(302)
        .with_header("location", location.as_str())
        .expect(1)
        .create_async()
        .await;
    let provider = cookie_provider(&first.url());
    let error = provider
        .fetch_usage(&context(Some(COOKIE_HEADER)))
        .await
        .expect_err("redirect is an expired session");
    original.assert_async().await;
    redirected.assert_async().await;
    assert!(matches!(error, ProviderError::Other(ref message) if message == COOKIE_EXPIRED));
}

#[tokio::test]
async fn missing_login_reports_setup_guidance() {
    let home = tempdir().unwrap();
    let provider = LumoProvider::with_fixture(
        "http://127.0.0.1:9",
        HashMap::new(),
        Some(home.path().to_path_buf()),
    );
    let error = provider
        .fetch_usage(&context(None))
        .await
        .expect_err("missing login");
    assert!(matches!(
        error,
        ProviderError::NotInstalled(ref message) if message == MISSING_LOGIN
    ));

    let (_home, provider) = file_provider("http://127.0.0.1:9", "windows-lumo-cli");
    let error = provider
        .fetch_usage(&context(Some("sk-example")))
        .await
        .expect_err("malformed cookie never falls back");
    assert!(matches!(
        error,
        ProviderError::NotInstalled(ref message) if message == MISSING_LOGIN
    ));
}

#[test]
fn descriptor_is_an_opt_in_balance_only_provider() {
    let provider = LumoProvider::new();
    assert_eq!(provider.id(), ProviderId::Lumo);
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "Proton Lumo");
    assert_eq!(metadata.session_label, "Balance");
    assert_eq!(metadata.weekly_label, "Balance");
    assert!(!metadata.default_enabled);
    assert_eq!(
        metadata.dashboard_url,
        Some("https://lumo.proton.me/docs/api#api-usage")
    );
    assert_eq!(
        provider.available_sources(),
        vec![SourceMode::Auto, SourceMode::Web]
    );
    assert!(provider.supports_web());
    assert!(provider.owns_browser_cookie_resolution());
    assert_eq!(ProviderId::Lumo.cookie_domain(), Some("lumo.proton.me"));
    assert_eq!(ProviderId::Lumo.balance_display_detail_ids(), &["balance"]);
    assert_eq!(ProviderId::from_cli_name("lumo"), Some(ProviderId::Lumo));
    assert_eq!(
        ProviderId::from_cli_name("proton-lumo"),
        Some(ProviderId::Lumo)
    );
    assert_eq!(
        ProviderId::from_cli_name("lumo-code"),
        Some(ProviderId::Lumo)
    );
}

#[test]
fn browser_import_takes_only_one_auth_cookie() {
    fn cookie(name: &str, value: &str, domain: &str) -> Cookie {
        Cookie {
            name: name.to_owned(),
            value: value.to_owned(),
            domain: domain.to_owned(),
            path: "/".to_owned(),
            expires: None,
            is_secure: true,
            is_http_only: true,
        }
    }

    let provider = LumoProvider::new();
    assert_eq!(
        provider.cookie_request_scope(),
        Some(CookieRequestScope {
            scan_domain: "lumo.proton.me",
            host: "lumo.proton.me",
        })
    );
    let header = provider.profile_cookie_header().expect("profile header");

    let cookies = vec![
        cookie("AUTH-fixture-user", "fixture-token", ".lumo.proton.me"),
        cookie("REFRESH-fixture-user", "private-refresh", ".lumo.proton.me"),
        cookie("session", "other-value", ".lumo.proton.me"),
    ];
    assert_eq!(
        header(&cookies).as_deref(),
        Some("AUTH-fixture-user=fixture-token")
    );
    assert_eq!(
        auth_cookie_header(&cookies).as_deref(),
        Some("AUTH-fixture-user=fixture-token")
    );

    let two_uids = vec![
        cookie("AUTH-user-one", "token-one", ".lumo.proton.me"),
        cookie("AUTH-user-two", "token-two", "lumo.proton.me"),
    ];
    assert_eq!(header(&two_uids), None);
    assert_eq!(auth_cookie_header(&two_uids), None);

    let parent_domain = vec![cookie("AUTH-fixture-user", "fixture-token", ".proton.me")];
    assert_eq!(header(&parent_domain), None);
    assert_eq!(auth_cookie_header(&parent_domain), None);
}

#[test]
fn balance_wording_keeps_every_digit() {
    for (raw, expected) in [
        ("12.500", "12.5 credits"),
        ("1.00", "1 credit"),
        ("-3", "0 credits"),
        ("0", "0 credits"),
        ("1500", "1500 credits"),
    ] {
        assert_eq!(credit_value(raw), expected, "{raw}");
    }
}
