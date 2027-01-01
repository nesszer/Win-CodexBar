//! Auto's order for an empty Manual cookie source: OAuth, Claude Code, a
//! configured Admin API key, then an env-var session key, and never the browser.

use std::os::unix::fs::PermissionsExt;

use mockito::{Matcher, Server};

use super::*;

const ADMIN_KEY: (&str, &str) = ("ANTHROPIC_ADMIN_KEY", "sk-ant-admin-fixture");
const SESSION_KEY: (&str, &str) = ("CLAUDE_AI_SESSION_KEY", "sk-ant-session-fixture");
const REJECTED_SESSION_KEY: (&str, &str) = ("CLAUDE_AI_SESSION_KEY", "sk-ant-rejected");
const CREDENTIALS_OFF: &str = "OAuth error: Reading Claude Code's credentials is off. Enable \"Allow reading Claude Code's credentials\" in Settings → Providers → Claude to use OAuth, or rely on Auto/CLI usage.";
const SIGNED_OUT_CLI: &str = "#!/bin/sh\n\
    if [ \"$1\" = auth ]; then echo '{\"loggedIn\":false}'; exit 1; fi\n\
    echo 'Not logged in. Please run /login'\n";
const WORKING_CLI: &str = "#!/bin/sh\n\
    if [ \"$1\" = auth ]; then echo '{\"loggedIn\":true}'; exit 0; fi\n\
    printf 'Current session\\n17%% used\\nResets 12pm (America/Bogota)\\n'\n";

/// Runs `check` in a child test process with an empty home folder, `claude_cli`
/// as the only `claude` it can find, and only the given variables set. Requests
/// that miss the mock servers go to a closed proxy port. A cached claude.ai
/// cookie is saved, which [`fetch_with_mocks`] would see used.
fn in_empty_home(claude_cli: Option<&str>, vars: &[(&str, &str)], check: impl AsyncFnOnce()) {
    const CHILD_MARKER: &str = "CODEXBAR_CLAUDE_AUTO_ORDER_TEST";
    const CHILD_DONE: &str = "auto order check done";
    if std::env::var_os(CHILD_MARKER).is_some() {
        crate::settings::apply_config_path_env().expect("config path is set");
        crate::browser::cookie_cache::CookieHeaderCache::store(
            crate::core::ProviderId::Claude,
            "sessionKey=sk-ant-cached",
            "fixture",
        )
        .expect("store a cached cookie");
        tokio::runtime::Runtime::new().unwrap().block_on(check());
        println!("{CHILD_DONE}");
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join("bin");
    std::fs::create_dir(&bin).unwrap();
    if let Some(script) = claude_cli {
        let path = bin.join("claude");
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            std::thread::current().name().unwrap(),
            "--nocapture",
        ])
        .env_clear()
        .env(CHILD_MARKER, "1")
        .env("HOME", home.path())
        .env("PATH", &bin)
        .env(
            crate::settings::CONFIG_PATH_ENV,
            home.path().join("settings.json"),
        )
        .env("HTTPS_PROXY", "http://127.0.0.1:9")
        .envs(vars.iter().copied())
        .output()
        .expect("spawn child test");
    assert!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains(CHILD_DONE),
        "child test failed\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Fetches Auto with an empty Manual cookie source.
async fn fetch_auto(
    web_calls: usize,
    admin_status: usize,
    admin_calls: usize,
) -> Result<ProviderFetchResult, ProviderError> {
    let ctx = FetchContext {
        manual_cookie_missing: true,
        ..Default::default()
    };
    fetch_with_mocks(&ctx, web_calls, admin_status, admin_calls).await
}

/// Fetches with mock servers behind OAuth, Web and the Admin API. Web accepts
/// [`SESSION_KEY`] and rejects every other session, `web_calls` times in all;
/// the Admin API answers `admin_status`.
async fn fetch_with_mocks(
    ctx: &FetchContext,
    web_calls: usize,
    admin_status: usize,
    admin_calls: usize,
) -> Result<ProviderFetchResult, ProviderError> {
    let mut web = Server::new_async().await;
    let web_mock = web
        .mock("GET", Matcher::Any)
        .with_status(401)
        .expect(web_calls)
        .create_async()
        .await;
    web.mock("GET", Matcher::Any)
        .match_header("cookie", "sessionKey=sk-ant-session-fixture")
        .with_body_from_request(|request| match request.path() {
            "/organizations" => r#"[{"uuid":"org","name":"Fixture"}]"#.into(),
            _ => r#"{"five_hour":{"utilization":12}}"#.into(),
        })
        .create_async()
        .await;
    let mut api = Server::new_async().await;
    let _oauth = api
        .mock("GET", "/api/oauth/usage")
        .match_query(Matcher::Any)
        .with_body(r#"{"five_hour":{"utilization":12}}"#)
        .create_async()
        .await;
    let admin = api
        .mock("GET", Matcher::Regex("^/v1/organizations/".to_string()))
        .match_header("x-api-key", ADMIN_KEY.1)
        .with_status(admin_status)
        .with_body(r#"{"data":[]}"#)
        .expect(admin_calls)
        .create_async()
        .await;
    let provider = ClaudeProvider {
        web_fetcher: ClaudeWebApiFetcher::new().with_base_url(web.url()),
        oauth_fetcher: ClaudeOAuthFetcher::for_test_server(api.url()),
        admin_fetcher: ClaudeAdminApiFetcher::for_test_server(api.url()),
    };
    let result = provider.fetch_usage(ctx).await;
    web_mock.assert_async().await;
    admin.assert_async().await;
    result
}

#[test]
fn admin_key_is_used_without_claude_code() {
    in_empty_home(None, &[ADMIN_KEY, REJECTED_SESSION_KEY], async || {
        assert_eq!(
            fetch_auto(0, 200, 2).await.unwrap().source_label,
            "admin-api"
        );
    });
}

#[test]
fn admin_key_is_used_when_claude_code_is_signed_out() {
    in_empty_home(
        Some(SIGNED_OUT_CLI),
        &[ADMIN_KEY, REJECTED_SESSION_KEY],
        async || {
            assert_eq!(
                fetch_auto(0, 200, 2).await.unwrap().source_label,
                "admin-api"
            );
        },
    );
}

#[test]
fn working_oauth_leaves_the_keys_alone() {
    let token = ("CODEXBAR_CLAUDE_OAUTH_TOKEN", "synthetic-token");
    in_empty_home(
        None,
        &[ADMIN_KEY, REJECTED_SESSION_KEY, token],
        async || {
            assert_eq!(fetch_auto(0, 200, 0).await.unwrap().source_label, "oauth");
        },
    );
}

#[test]
fn working_claude_code_leaves_the_keys_alone() {
    in_empty_home(
        Some(WORKING_CLI),
        &[ADMIN_KEY, REJECTED_SESSION_KEY],
        async || {
            let result = fetch_auto(0, 200, 0).await.unwrap();
            assert_eq!(result.source_label, "cli (reduced fidelity)");
        },
    );
}

#[test]
fn rejected_admin_key_error_names_every_source() {
    in_empty_home(Some(SIGNED_OUT_CLI), &[ADMIN_KEY], async || {
        assert_eq!(
            fetch_auto(0, 401, 1).await.unwrap_err().to_string(),
            format!(
                "Claude usage failed from all configured sources. OAuth: {CREDENTIALS_OFF}; CLI: {CLAUDE_SIGNED_OUT_MESSAGE}; Admin API: Authentication required"
            )
        );
    });
}

#[test]
fn session_key_is_used_when_claude_code_is_signed_out() {
    in_empty_home(Some(SIGNED_OUT_CLI), &[SESSION_KEY], async || {
        assert_eq!(fetch_auto(0, 200, 0).await.unwrap().source_label, "web");
    });
}

#[test]
fn session_key_is_used_after_a_rejected_admin_key() {
    in_empty_home(None, &[ADMIN_KEY, SESSION_KEY], async || {
        assert_eq!(fetch_auto(0, 401, 1).await.unwrap().source_label, "web");
    });
}

#[test]
fn rejected_session_key_error_names_it_and_no_other_session_is_tried() {
    in_empty_home(Some(SIGNED_OUT_CLI), &[REJECTED_SESSION_KEY], async || {
        assert_eq!(
            fetch_auto(1, 200, 0).await.unwrap_err().to_string(),
            format!(
                "Claude usage failed from all configured sources. OAuth: {CREDENTIALS_OFF}; CLI: {CLAUDE_SIGNED_OUT_MESSAGE}; Session key: Authentication required"
            )
        );
    });
}

#[test]
fn without_a_key_a_sign_out_is_the_whole_error() {
    in_empty_home(Some(SIGNED_OUT_CLI), &[], async || {
        let error = fetch_auto(0, 200, 0).await.unwrap_err();
        assert!(
            matches!(&error, ProviderError::SignInRequired(message) if message == CLAUDE_SIGNED_OUT_MESSAGE),
            "{error:?}"
        );
    });
}

#[test]
fn pasted_cookie_keeps_the_admin_key_first() {
    in_empty_home(None, &[ADMIN_KEY], async || {
        let ctx = FetchContext {
            manual_cookie_header: Some("sessionKey=sk-ant-pasted".to_string()),
            ..Default::default()
        };
        let error = fetch_with_mocks(&ctx, 1, 401, 1).await.unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains("sources. Admin API: Authentication required; Web: "),
            "{message}"
        );
        assert_eq!(message.matches("Admin API").count(), 1, "{message}");
    });
}

/// Fetches against mock OAuth and Admin API servers while pinning the exact
/// bearer token OAuth receives and that it never receives the Admin key.
async fn fetch_with_key_mocks(
    ctx: &FetchContext,
    oauth_bearer: Option<&str>,
    oauth_calls: usize,
    admin_calls: usize,
) -> Result<ProviderFetchResult, ProviderError> {
    let mut api = Server::new_async().await;
    let admin_on_oauth = api
        .mock("GET", "/api/oauth/usage")
        .match_query(Matcher::Any)
        .match_header("authorization", "Bearer sk-ant-admin-fixture")
        .with_status(200)
        .with_body(r#"{"five_hour":{"utilization":12}}"#)
        .expect(0)
        .create_async()
        .await;
    let oauth = match oauth_bearer {
        Some(token) => Some(
            api.mock("GET", "/api/oauth/usage")
                .match_query(Matcher::Any)
                .match_header("authorization", Matcher::Exact(format!("Bearer {token}")))
                .with_status(200)
                .with_body(r#"{"five_hour":{"utilization":12}}"#)
                .expect(oauth_calls)
                .create_async()
                .await,
        ),
        None => Some(
            api.mock("GET", "/api/oauth/usage")
                .match_query(Matcher::Any)
                .match_header("authorization", Matcher::Any)
                .with_status(200)
                .with_body(r#"{"five_hour":{"utilization":12}}"#)
                .expect(oauth_calls)
                .create_async()
                .await,
        ),
    };
    let admin = api
        .mock("GET", Matcher::Regex("^/v1/organizations/".to_string()))
        .match_header("x-api-key", "sk-ant-admin-fixture")
        .with_status(200)
        .with_body(r#"{"data":[]}"#)
        .expect(admin_calls)
        .create_async()
        .await;
    let provider = ClaudeProvider {
        web_fetcher: ClaudeWebApiFetcher::new(),
        oauth_fetcher: ClaudeOAuthFetcher::for_test_server(api.url()),
        admin_fetcher: ClaudeAdminApiFetcher::for_test_server(api.url()),
    };
    let result = provider.fetch_usage(ctx).await;
    admin_on_oauth.assert_async().await;
    if let Some(mock) = oauth {
        mock.assert_async().await;
    }
    admin.assert_async().await;
    result
}

#[test]
fn admin_key_in_context_is_not_sent_to_oauth_and_is_used_by_admin_api() {
    in_empty_home(None, &[], async || {
        let ctx = FetchContext {
            manual_cookie_missing: true,
            api_key: Some("sk-ant-admin-fixture".to_string()),
            ..Default::default()
        };
        let result = fetch_with_key_mocks(&ctx, None, 0, 2).await.unwrap();
        assert_eq!(result.source_label, "admin-api");
    });
}

#[test]
fn admin_key_in_context_leaves_oauth_login_to_oauth() {
    let token = ("CODEXBAR_CLAUDE_OAUTH_TOKEN", "normal-oauth-fixture");
    in_empty_home(None, &[token], async || {
        let ctx = FetchContext {
            manual_cookie_missing: true,
            api_key: Some("sk-ant-admin-fixture".to_string()),
            ..Default::default()
        };
        let result = fetch_with_key_mocks(&ctx, Some("normal-oauth-fixture"), 1, 0)
            .await
            .unwrap();
        assert_eq!(result.source_label, "oauth");
    });
}

#[test]
fn explicit_oauth_with_admin_key_never_sends_it() {
    in_empty_home(None, &[], async || {
        let ctx = FetchContext {
            source_mode: SourceMode::OAuth,
            api_key: Some("sk-ant-admin-fixture".to_string()),
            ..Default::default()
        };
        let error = fetch_with_key_mocks(&ctx, None, 0, 0).await.unwrap_err();
        assert!(matches!(error, ProviderError::OAuth(_)), "{error:?}");
    });
}

#[test]
fn explicit_oauth_with_admin_key_uses_the_normal_oauth_login() {
    let token = ("CODEXBAR_CLAUDE_OAUTH_TOKEN", "normal-oauth-fixture");
    in_empty_home(None, &[token], async || {
        let ctx = FetchContext {
            source_mode: SourceMode::OAuth,
            api_key: Some("sk-ant-admin-fixture".to_string()),
            ..Default::default()
        };
        let result = fetch_with_key_mocks(&ctx, Some("normal-oauth-fixture"), 1, 0)
            .await
            .unwrap();
        assert_eq!(result.source_label, "oauth");
    });
}

#[test]
fn explicit_oauth_with_oauth_token_in_context_sends_it() {
    in_empty_home(None, &[], async || {
        let ctx = FetchContext {
            source_mode: SourceMode::OAuth,
            api_key: Some("sk-ant-oat01-fixture".to_string()),
            ..Default::default()
        };
        let result = fetch_with_key_mocks(&ctx, Some("sk-ant-oat01-fixture"), 1, 0)
            .await
            .unwrap();
        assert_eq!(result.source_label, "oauth");
    });
}
