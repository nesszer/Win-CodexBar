use super::{
    CONFIG_LOGIN_PROVIDERS, ClaudeCodeCredentialsConsent, ConfigCommand, ConfigFileError,
    ConfigOutputArgs, ConfigSetSourceResult, ConsentAction, CredentialField, apply_consent_action,
    apply_set_cookie, clean_cookie_header, clear_stored_credentials, config_browser_selection,
    config_cookie_provider, config_login_command, config_source_selection, consent_text,
    credential_fields, ensure_provider_accepts_api_key, load_credential_store, provider_statuses,
    read_json_config, sanitize_settings_for_dump, set_browser, set_cookie_source, source_mode_name,
};
use crate::cli::{Cli, Commands};
use crate::core::TokenAccountSupport;
use crate::core::{ProviderId, SourceMode};
#[cfg(windows)]
use crate::secure_file;
use crate::settings::{ManualCookies, Settings};
use clap::Parser;
use serde_json::json;

#[test]
fn preferences_subcommands_parse_a_path() {
    use super::{ConfigArgs, ConfigCommand, PreferencesAction};
    use clap::Parser;

    let export =
        ConfigArgs::try_parse_from(["config", "preferences", "export", "--file", "p.json"])
            .expect("export parses");
    assert!(matches!(
        export.command,
        ConfigCommand::Preferences {
            action: PreferencesAction::Export { file: Some(_) }
        }
    ));
    let stdout = ConfigArgs::try_parse_from(["config", "preferences", "export"])
        .expect("export without --file parses");
    assert!(matches!(
        stdout.command,
        ConfigCommand::Preferences {
            action: PreferencesAction::Export { file: None }
        }
    ));
    let import =
        ConfigArgs::try_parse_from(["config", "preferences", "import", "--file", "p.json"])
            .expect("import parses");
    assert!(matches!(
        import.command,
        ConfigCommand::Preferences {
            action: PreferencesAction::Import { .. }
        }
    ));
    assert!(ConfigArgs::try_parse_from(["config", "preferences", "import"]).is_err());
}

fn parse_config(argv: &[&str]) -> Result<ConfigCommand, clap::Error> {
    let cli = Cli::try_parse_from(["codexbar", "config"].iter().chain(argv.iter()))?;
    match cli.command {
        Some(Commands::Config(args)) => Ok(args.command),
        other => panic!("expected the config command, got {other:?}"),
    }
}

#[test]
fn config_providers_accepts_json_output_flags() {
    let ConfigCommand::Providers { output } = parse_config(&["providers"]).unwrap() else {
        panic!("expected providers");
    };
    assert!(!output.is_json());
    for argv in [
        &["providers", "--json"][..],
        &["providers", "--format", "json"][..],
        &["providers", "-f", "json", "--pretty"][..],
    ] {
        let ConfigCommand::Providers { output } = parse_config(argv).unwrap() else {
            panic!("expected providers for {argv:?}");
        };
        assert!(output.is_json(), "{argv:?}");
    }
    assert!(parse_config(&["providers", "--format", "toml"]).is_err());
}

#[test]
fn provider_status_json_matches_the_upstream_shape() {
    let mut settings = Settings::default();
    settings.enabled_providers.clear();
    settings.enable_provider(ProviderId::Cursor);

    let statuses = provider_statuses(&settings);

    assert_eq!(
        statuses.len(),
        ProviderId::all()
            .iter()
            .filter(|p| !p.is_deprecated())
            .count()
    );
    let cursor = statuses
        .iter()
        .find(|status| status.provider == "cursor")
        .expect("cursor row");
    assert!(cursor.enabled);
    let codex = statuses
        .iter()
        .find(|status| status.provider == "codex")
        .expect("codex row");
    assert!(!codex.enabled);

    let value = serde_json::to_value(codex).unwrap();
    let mut keys: Vec<&str> = value
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    keys.sort_unstable();
    assert_eq!(
        keys,
        [
            "authentication",
            "defaultEnabled",
            "displayName",
            "enabled",
            "provider",
            "setup"
        ]
    );
    assert_eq!(value["displayName"], ProviderId::Codex.display_name());
    assert_eq!(value["enabled"], false);
    assert_eq!(value["defaultEnabled"], codex.default_enabled);
    assert_eq!(value["authentication"]["supportsConfigAPIKey"], false);
}

#[test]
fn provider_status_reports_whether_set_api_key_accepts_the_provider() {
    let statuses = provider_statuses(&Settings::default());
    let flag = |name: &str| {
        statuses
            .iter()
            .find(|status| status.provider == name)
            .unwrap_or_else(|| panic!("{name} row"))
            .authentication
            .supports_config_api_key
    };
    assert!(flag("openrouter"));
    assert!(!flag("codex"));
    let openrouter = statuses
        .iter()
        .find(|s| s.provider == "openrouter")
        .unwrap();
    let value = serde_json::to_value(openrouter).unwrap();
    assert_eq!(value["authentication"]["supportsConfigAPIKey"], true);
}

#[test]
fn deprecated_providers_are_hidden_until_enabled_then_listed() {
    let mut settings = Settings::default();
    settings.enabled_providers.clear();
    let statuses = provider_statuses(&settings);
    for retired in [ProviderId::KimiK2, ProviderId::CrossModel] {
        assert!(retired.is_deprecated());
        assert!(statuses.iter().all(|s| s.provider != retired.cli_name()));
    }

    settings.enable_provider(ProviderId::KimiK2);
    let statuses = provider_statuses(&settings);
    let kimi = statuses
        .iter()
        .find(|s| s.provider == "kimik2")
        .expect("enabled deprecated provider is listed");
    assert!(kimi.enabled);
    assert!(statuses.iter().all(|s| s.provider != "crossmodel"));
}

#[test]
fn provider_status_text_lines_keep_the_existing_format() {
    let mut settings = Settings::default();
    settings.enabled_providers.clear();
    settings.enable_provider(ProviderId::Codex);
    let statuses = provider_statuses(&settings);
    let codex = statuses.iter().find(|s| s.provider == "codex").unwrap();
    let claude = statuses.iter().find(|s| s.provider == "claude").unwrap();

    let marker = |default: bool| if default { " default" } else { "" };
    assert_eq!(
        codex.text_line(),
        format!("codex: enabled{} (Codex)", marker(codex.default_enabled))
    );
    assert_eq!(
        claude.text_line(),
        format!(
            "claude: disabled{} (Claude)",
            marker(claude.default_enabled)
        )
    );
}

#[test]
fn provider_subcommands_accept_the_positional_or_provider_option() {
    for argv in [
        &["enable", "cursor"][..],
        &["enable", "-p", "cursor"][..],
        &["enable", "--provider", "cursor", "--json"][..],
    ] {
        let ConfigCommand::Enable { target, .. } = parse_config(argv).unwrap() else {
            panic!("expected enable for {argv:?}");
        };
        assert_eq!(target.name(), "cursor", "{argv:?}");
    }
    let ConfigCommand::Disable { target, output } =
        parse_config(&["disable", "--provider", "cursor", "--format", "json"]).unwrap()
    else {
        panic!("expected disable");
    };
    assert_eq!(target.name(), "cursor");
    assert!(output.is_json());
    let ConfigCommand::SetApiKey { target, stdin, .. } =
        parse_config(&["set-api-key", "-p", "openrouter", "--stdin"]).unwrap()
    else {
        panic!("expected set-api-key");
    };
    assert_eq!(target.name(), "openrouter");
    assert!(stdin);

    assert!(parse_config(&["enable"]).is_err(), "provider is required");
    assert!(
        parse_config(&["enable", "cursor", "--provider", "codex"]).is_err(),
        "positional and --provider conflict"
    );
}

#[test]
fn set_source_parses_provider_and_source() {
    for argv in [
        &["set-source", "codex", "--source", "cli"][..],
        &[
            "set-source",
            "--provider",
            "codex",
            "--source",
            "cli",
            "--json",
        ][..],
    ] {
        let ConfigCommand::SetSource { target, source, .. } = parse_config(argv).unwrap() else {
            panic!("expected set-source for {argv:?}");
        };
        assert_eq!(target.name(), "codex");
        assert_eq!(source, "cli");
    }
    assert!(
        parse_config(&["set-source", "codex"]).is_err(),
        "--source is required"
    );
    assert!(
        parse_config(&["set-source", "--source", "cli"]).is_err(),
        "provider is required"
    );
}

#[test]
fn set_source_validates_provider_and_supported_source() {
    let (id, mode) = config_source_selection("Codex", "CLI").unwrap();
    assert_eq!(id, ProviderId::Codex);
    assert_eq!(mode, SourceMode::Cli);
    assert_eq!(
        config_source_selection("codex", "auto").unwrap().1,
        SourceMode::Auto
    );

    let unknown_provider = config_source_selection("nosuch", "cli").unwrap_err();
    assert!(unknown_provider.to_string().contains("Unknown provider"));

    let unknown_source = config_source_selection("codex", "api").unwrap_err();
    assert!(
        unknown_source
            .to_string()
            .contains("Use --source auto|web|cli|oauth")
    );

    let unsupported = config_source_selection("codex", "web").unwrap_err();
    assert_eq!(
        unsupported.to_string(),
        "Source web is not supported for codex. Supported sources: auto, cli, oauth."
    );
}

#[test]
fn set_source_persists_without_changing_enablement() {
    let mut settings = Settings::default();
    settings.enabled_providers.clear();
    let (id, mode) = config_source_selection("codex", "oauth").unwrap();
    settings.set_usage_source(id, source_mode_name(mode));

    let json = serde_json::to_string(&settings).unwrap();
    let loaded: Settings = serde_json::from_str(&json).unwrap();
    assert_eq!(loaded.usage_source(ProviderId::Codex), "oauth");
    assert!(!loaded.is_provider_enabled(ProviderId::Codex));

    let mut loaded = loaded;
    loaded.set_usage_source(id, source_mode_name(SourceMode::Auto));
    assert_eq!(loaded.usage_source(ProviderId::Codex), "auto");
}

#[test]
fn set_source_json_matches_the_upstream_shape() {
    let value = serde_json::to_value(ConfigSetSourceResult {
        provider: "codex".to_string(),
        display_name: "Codex".to_string(),
        enabled: true,
        source: "cli".to_string(),
        config_path: Some("settings.json".to_string()),
    })
    .unwrap();
    assert_eq!(
        value,
        json!({
            "provider": "codex",
            "displayName": "Codex",
            "enabled": true,
            "source": "cli",
            "configPath": "settings.json"
        })
    );
}

#[test]
fn claude_code_credentials_parses_each_action() {
    for (word, expected) in [
        ("allow", ConsentAction::Allow),
        ("deny", ConsentAction::Deny),
        ("status", ConsentAction::Status),
    ] {
        let ConfigCommand::ClaudeCodeCredentials { action, output } =
            parse_config(&["claude-code-credentials", word, "--json"]).unwrap()
        else {
            panic!("expected claude-code-credentials for {word}");
        };
        assert_eq!(action, expected);
        assert!(output.is_json());
    }
    assert!(parse_config(&["claude-code-credentials"]).is_err());
    assert!(parse_config(&["claude-code-credentials", "maybe"]).is_err());
}

#[test]
fn consent_actions_toggle_only_the_claude_code_flag() {
    let mut settings = Settings::default();
    assert!(!settings.claude_allow_reading_claude_code_credentials);
    let before = serde_json::to_value(&settings).unwrap();

    assert!(!apply_consent_action(&mut settings, ConsentAction::Status));
    assert!(!apply_consent_action(&mut settings, ConsentAction::Deny));
    assert!(apply_consent_action(&mut settings, ConsentAction::Allow));
    assert!(settings.claude_allow_reading_claude_code_credentials);
    assert!(!apply_consent_action(&mut settings, ConsentAction::Allow));
    assert!(!apply_consent_action(&mut settings, ConsentAction::Status));
    assert!(settings.claude_allow_reading_claude_code_credentials);

    let mut after = serde_json::to_value(&settings).unwrap();
    after["claude_allow_reading_claude_code_credentials"] = json!(false);
    assert_eq!(after, before, "no other setting changes");

    assert!(apply_consent_action(&mut settings, ConsentAction::Deny));
    assert!(!settings.claude_allow_reading_claude_code_credentials);
}

#[test]
fn consent_output_reports_the_choice() {
    let value = serde_json::to_value(ClaudeCodeCredentialsConsent {
        allowed: true,
        config_path: Some("settings.json".to_string()),
    })
    .unwrap();
    assert_eq!(
        value,
        json!({ "allowed": true, "configPath": "settings.json" })
    );
    assert!(consent_text(true).contains("allowed"));
    assert!(consent_text(false).contains("not allowed"));
}

#[cfg(windows)]
#[test]
fn validates_dpapi_protected_manual_cookies_without_plaintext() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let path = dir.path().join("manual_cookies.json");
    let expected = r#"{"cookies":{}}"#;

    secure_file::write_string(&path, expected).expect("write protected cookies");

    let raw = std::fs::read_to_string(&path).expect("read protected wrapper");
    assert!(raw.contains("\"format\": \"codexbar.secure-file\""));
    assert!(!raw.contains(expected));
    assert!(
        read_json_config::<ManualCookies>(&path).is_ok(),
        "valid protected cookies should validate"
    );
}

#[test]
fn rejects_malformed_secure_wrapper_without_echoing_payload() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let path = dir.path().join("manual_cookies.json");
    let payload = "AA==";
    let malformed = format!(
        r#"{{"format":"codexbar.secure-file","version":1,"protection":"unsupported","payload":"{payload}"}}"#
    );
    std::fs::write(&path, malformed).expect("write malformed wrapper");

    let error =
        read_json_config::<ManualCookies>(&path).expect_err("reject malformed protected wrapper");
    let ConfigFileError::Read(error) = error else {
        panic!("malformed protected wrapper must be a read error");
    };
    let message = error.to_string();
    assert!(message.contains("unsupported secure file protection"));
    assert!(!message.contains(payload));
}

#[test]
fn sanitize_settings_for_dump_redacts_secret_fields() {
    let raw = json!({
        "http_proxy_password": "proxy-secret",
        "provider_configs": {
            "claude": {
                "manual_cookie_header": "sessionKey=abc",
                "api_token": "tok-123",
                "management_api_token": "management-secret"
            }
        },
        "api_keys": {
            "keys": {
                "zai": {
                    "api_key": "cb_test_api_key_456",
                    "label": "Work",
                    "saved_at": "2026-01-01"
                }
            }
        },
        "manual_cookies": {
            "cookies": {
                "claude": {
                    "cookie_header": "sessionKey=secret-cookie",
                    "saved_at": "2026-01-01"
                }
            }
        },
        "token_accounts": {
            "factory": {
                "accounts": [{
                    "id": "11111111-1111-1111-1111-111111111111",
                    "label": "Team",
                    "token": "raw-token-value",
                    "added_at": 1
                }]
            }
        },
        "secret_key": "top-secret"
    });

    let redacted = sanitize_settings_for_dump(raw, false);
    let text = serde_json::to_string(&redacted).expect("serialize");

    assert!(text.contains("[REDACTED]"));
    assert!(!text.contains("proxy-secret"));
    assert!(!text.contains("sessionKey=abc"));
    assert!(!text.contains("tok-123"));
    assert!(!text.contains("management-secret"));
    assert!(!text.contains("cb_test_api_key_456"));
    assert!(!text.contains("secret-cookie"));
    assert!(!text.contains("raw-token-value"));
    assert!(!text.contains("top-secret"));
    // Non-secret identity fields stay.
    assert!(text.contains("Work"));
    assert!(text.contains("Team"));
    assert!(text.contains("11111111-1111-1111-1111-111111111111"));
}

#[test]
fn sanitize_settings_for_dump_show_secrets_keeps_raw() {
    let raw = json!({
        "api_key": "keep-me",
        "nested": { "token": "also-keep", "label": "Team" }
    });

    let out = sanitize_settings_for_dump(raw.clone(), true);
    assert_eq!(out, raw);
    assert_eq!(out["api_key"], "keep-me");
    assert_eq!(out["nested"]["token"], "also-keep");
}

#[test]
fn config_login_parses_the_positional_or_provider_option() {
    let ConfigCommand::Login { target, output, .. } =
        parse_config(&["login", "--provider", "copilot", "--json"]).unwrap()
    else {
        panic!("expected login");
    };
    assert_eq!(target.name(), "copilot");
    assert!(output.is_json());

    let ConfigCommand::Login { target, output, .. } =
        parse_config(&["login", "-p", "copilot", "--format", "json", "--pretty"]).unwrap()
    else {
        panic!("expected login");
    };
    assert_eq!(target.name(), "copilot");
    assert!(output.is_json());

    let ConfigCommand::Login { target, output, .. } = parse_config(&["login", "copilot"]).unwrap()
    else {
        panic!("expected login");
    };
    assert_eq!(target.name(), "copilot");
    assert!(!output.is_json());

    assert!(parse_config(&["login"]).is_err(), "provider is required");
}

#[tokio::test]
async fn config_login_rejects_other_providers_before_any_io() {
    let error = super::login("cursor", false, ConfigOutputArgs::default())
        .await
        .expect_err("cursor has no CLI login");
    assert_eq!(
        error.to_string(),
        "Login is supported for copilot, grok, kiro and claudeplatform. Use --provider copilot, grok or kiro, or --provider claudeplatform --stdin."
    );
    assert_eq!(error.exit_code(), crate::cli::exit_codes::USAGE_ERROR);
}

#[test]
fn enable_failure_says_whether_codexbar_saved_the_account() {
    let grok = super::enable_failed(ProviderId::Grok, true, "settings write failed");
    assert_eq!(
        grok.to_string(),
        "Signed in and saved the account, but could not enable Grok: settings write failed"
    );
    assert_eq!(grok.exit_code(), 1);

    let kiro = super::enable_failed(ProviderId::Kiro, false, "settings write failed");
    assert_eq!(
        kiro.to_string(),
        "Signed in, but could not enable Kiro: settings write failed"
    );
}

mod copilot_login_output {
    use std::cell::Cell;
    use std::future::Future;

    use super::super::{
        ConfigLoginError, CopilotApi, CopilotDeviceFlow, TokenAccountStore, run_copilot_login,
    };
    use crate::core::ProviderId;
    use crate::providers::copilot::endpoints::GitHubEndpoints;
    use crate::providers::copilot::login::SavedCopilotAccount;
    use crate::providers::copilot::test_server::{FakeGitHub, Reply, ok};

    const DEVICE_JSON: &str = r#"{"device_code":"device-example","user_code":"ABCD-1234","verification_uri":"https://github.com/login/device","expires_in":900,"interval":0}"#;
    const TOKEN_JSON: &str =
        r#"{"access_token":"gho_example_token","token_type":"bearer","scope":"read:user"}"#;
    const USER_JSON: &str = r#"{"login":"octocat","id":42}"#;
    const USAGE_JSON: &str = r#"{"copilot_plan":"individual","quota_snapshots":{}}"#;

    fn fake(token_replies: Vec<Reply>) -> FakeGitHub {
        FakeGitHub::start(vec![
            ("/login/device/code", vec![ok(DEVICE_JSON)]),
            ("/login/oauth/access_token", token_replies),
            ("/user", vec![ok(USER_JSON)]),
            ("/copilot_internal/user", vec![ok(USAGE_JSON)]),
        ])
    }

    /// One login run. `_dir` must stay alive while the store is read back.
    struct Run {
        result: Result<SavedCopilotAccount, ConfigLoginError>,
        out: String,
        store: TokenAccountStore,
        enable_calls: u32,
        _dir: tempfile::TempDir,
    }

    async fn run(fake: &FakeGitHub, json: bool) -> Run {
        run_with_cancel(fake, json, std::future::pending()).await
    }

    async fn run_with_cancel(
        fake: &FakeGitHub,
        json: bool,
        cancel: impl Future<Output = ()>,
    ) -> Run {
        run_with_options(fake, json, cancel, false).await
    }

    async fn run_with_options(
        fake: &FakeGitHub,
        json: bool,
        cancel: impl Future<Output = ()>,
        enable_fails: bool,
    ) -> Run {
        let endpoints = GitHubEndpoints::with_origin(&fake.origin).expect("loopback origin");
        let flow = CopilotDeviceFlow::with_endpoints(&endpoints);
        let api = CopilotApi::with_endpoints(endpoints);
        let dir = tempfile::tempdir().expect("tempdir");
        let store = TokenAccountStore::with_path(dir.path().join("token-accounts.json"));
        let mut out = Vec::new();
        let enable_calls = Cell::new(0);
        let result = run_copilot_login(&flow, &api, &store, json, &mut out, cancel, || {
            enable_calls.set(enable_calls.get() + 1);
            if enable_fails {
                anyhow::bail!("settings write failed");
            }
            Ok(())
        })
        .await;
        Run {
            result,
            out: String::from_utf8(out).expect("utf8"),
            store,
            enable_calls: enable_calls.get(),
            _dir: dir,
        }
    }

    #[tokio::test]
    async fn text_output_shows_url_and_code_then_connected_and_never_the_token() {
        let fake = fake(vec![ok(TOKEN_JSON)]);
        let Run {
            result,
            out,
            store,
            enable_calls,
            _dir,
        } = run(&fake, false).await;

        let saved = result.expect("login succeeds");
        assert!(saved.enabled, "a saved login enables the provider");
        assert_eq!(enable_calls, 1);
        assert_eq!(
            out,
            "https://github.com/login/device\nABCD-1234\nConnected\n"
        );
        assert!(!out.contains("gho_example_token"));

        let data = store.load_provider(ProviderId::Copilot).expect("load");
        assert_eq!(data.accounts[0].token, "gho_example_token");
    }

    #[tokio::test]
    async fn failed_enable_reports_that_the_account_was_saved() {
        let fake = fake(vec![ok(TOKEN_JSON)]);
        let Run {
            result,
            store,
            enable_calls,
            _dir,
            ..
        } = run_with_options(&fake, false, std::future::pending(), true).await;

        let error = result.expect_err("enable failure fails the login");
        assert_eq!(enable_calls, 1);
        assert_eq!(error.exit_code(), 1);
        assert_eq!(
            error.to_string(),
            "Signed in and saved the account, but could not enable Copilot: settings write failed"
        );
        let data = store.load_provider(ProviderId::Copilot).expect("load");
        assert_eq!(data.accounts.len(), 1, "the account stays saved");
    }

    #[tokio::test]
    async fn json_output_is_upstream_shaped_events_without_the_token() {
        let fake = fake(vec![
            ok(r#"{"error":"authorization_pending"}"#),
            ok(TOKEN_JSON),
        ]);
        let Run {
            result,
            out,
            enable_calls,
            _dir,
            ..
        } = run(&fake, true).await;

        result.expect("login succeeds");
        assert_eq!(enable_calls, 1);
        assert!(!out.contains("gho_example_token"));
        let events: Vec<serde_json::Value> = out
            .lines()
            .map(|line| serde_json::from_str(line).expect("one JSON object per line"))
            .collect();
        assert_eq!(events.len(), 2);
        assert_eq!(events[0]["status"], "authorization_pending");
        assert_eq!(
            events[0]["verificationURI"],
            "https://github.com/login/device"
        );
        assert_eq!(events[0]["userCode"], "ABCD-1234");
        assert_eq!(events[0]["expiresIn"], 900);
        assert!(events[0].get("error").is_none());
        assert_eq!(events[1], serde_json::json!({ "status": "authorized" }));
    }

    #[tokio::test]
    async fn denied_json_reports_a_failed_event_and_returns_the_error() {
        let fake = fake(vec![ok(r#"{"error":"access_denied"}"#)]);
        let Run {
            result,
            out,
            store,
            enable_calls,
            _dir,
        } = run(&fake, true).await;

        let error = result.expect_err("denied");
        assert_eq!(error.exit_code(), 5);
        assert_eq!(
            enable_calls, 0,
            "a denied login does not enable the provider"
        );
        assert_eq!(
            error.to_string(),
            "GitHub device login failed: Access denied by user"
        );
        let failed: serde_json::Value =
            serde_json::from_str(out.lines().last().expect("event")).expect("failed event is JSON");
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["reason"], "denied");
        assert_eq!(
            failed["error"],
            "GitHub device login failed: Access denied by user"
        );
        assert!(!out.contains("gho_example_token"));
        assert!(
            store
                .load_provider(ProviderId::Copilot)
                .expect("load")
                .accounts
                .is_empty()
        );
    }

    #[tokio::test]
    async fn expired_text_login_prints_the_code_and_returns_an_error() {
        let fake = fake(vec![ok(r#"{"error":"expired_token"}"#)]);
        let Run {
            result,
            out,
            enable_calls,
            _dir,
            ..
        } = run(&fake, false).await;

        let error = result.expect_err("expired");
        assert_eq!(error.exit_code(), 6);
        assert_eq!(enable_calls, 0);
        assert_eq!(
            error.to_string(),
            "GitHub device login failed: Device code expired"
        );
        assert_eq!(out, "https://github.com/login/device\nABCD-1234\n");
    }

    #[tokio::test]
    async fn cancelled_before_any_request_saves_nothing_and_reports_cancelled() {
        let fake = fake(vec![ok(TOKEN_JSON)]);
        let Run {
            result,
            out,
            store,
            enable_calls,
            _dir,
        } = run_with_cancel(&fake, true, std::future::ready(())).await;

        let error = result.expect_err("cancelled");
        assert_eq!(error.exit_code(), 7);
        assert_eq!(error.to_string(), "Login cancelled.");
        assert_eq!(out, "{\"status\":\"cancelled\"}\n");
        assert_eq!(enable_calls, 0);
        assert!(fake.requests().is_empty(), "no GitHub request after Ctrl-C");
        assert!(
            store
                .load_provider(ProviderId::Copilot)
                .expect("load")
                .accounts
                .is_empty()
        );
    }

    #[tokio::test]
    async fn network_failure_is_a_general_failure_with_an_error_reason() {
        let fake = FakeGitHub::start(vec![(
            "/login/device/code",
            vec![Reply {
                status: 500,
                body: "{}",
            }],
        )]);
        let Run {
            result,
            out,
            store,
            _dir,
            ..
        } = run(&fake, true).await;

        assert_eq!(result.expect_err("server error").exit_code(), 1);
        let failed: serde_json::Value =
            serde_json::from_str(out.lines().last().expect("event")).expect("failed event is JSON");
        assert_eq!(failed["status"], "failed");
        assert_eq!(failed["reason"], "error");
        assert!(
            store
                .load_provider(ProviderId::Copilot)
                .expect("load")
                .accounts
                .is_empty()
        );
    }
}

#[test]
fn set_cookie_source_parses() {
    let ConfigCommand::SetCookieSource {
        target,
        source,
        output,
    } = parse_config(&["set-cookie-source", "-p", "opencode", "--source", "auto"]).unwrap()
    else {
        panic!("expected set-cookie-source");
    };
    assert_eq!(target.name(), "opencode");
    assert_eq!(source, "auto");
    assert!(!output.is_json());
}

#[test]
fn set_cookie_source_rejects_unknown_value() {
    let error = set_cookie_source("opencode", "chrome", ConfigOutputArgs::default())
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "Unknown cookie source 'chrome'. Use --source auto|manual."
    );
}

#[test]
fn set_cookie_source_json_shape() {
    let value = serde_json::to_value(super::ConfigSetCookieSourceResult {
        provider: "opencode".into(),
        cookie_source: "auto".into(),
        config_path: Some("C:/cfg/settings.json".into()),
    })
    .unwrap();
    assert_eq!(
        value,
        json!({
            "provider": "opencode",
            "cookieSource": "auto",
            "configPath": "C:/cfg/settings.json"
        })
    );
}

#[test]
fn set_browser_parses() {
    let ConfigCommand::SetBrowser {
        target,
        browser,
        output,
    } = parse_config(&["set-browser", "-p", "gemini", "--browser", "brave"]).unwrap()
    else {
        panic!("expected set-browser");
    };
    assert_eq!(target.name(), "gemini");
    assert_eq!(browser, "brave");
    assert!(!output.is_json());
}

#[test]
fn set_browser_accepts_auto_and_known_keys() {
    let (id, browser) = config_browser_selection("gemini", "auto").unwrap();
    assert_eq!(id, ProviderId::Gemini);
    assert_eq!(browser, "");

    let (_, browser) = config_browser_selection("gemini", "chrome-beta").unwrap();
    assert_eq!(browser, "chrome-beta");

    let error = config_browser_selection("gemini", "netscape")
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "Unknown browser 'netscape'. Use auto or one of: chrome, chrome-beta, chrome-dev, chrome-canary, chrome-for-testing, edge, brave, arc, firefox, chromium, opera, opera-gx, opera-neon, aside."
    );

    let error = config_browser_selection("openrouter", "brave")
        .unwrap_err()
        .to_string();
    assert_eq!(error, "openrouter does not support config cookies.");
}

#[test]
fn set_browser_accepts_only_browser_cookie_importers() {
    let (id, browser) = config_browser_selection("perplexity", "brave").unwrap();
    assert_eq!(id, ProviderId::Perplexity);
    assert_eq!(browser, "brave");

    for provider in ["codex", "antigravity", "kiro", "augment", "kimik2", "lumo"] {
        let error = config_browser_selection(provider, "brave")
            .unwrap_err()
            .to_string();
        assert_eq!(
            error,
            format!("{provider} does not import browser cookies automatically.")
        );
    }

    assert_eq!(config_cookie_provider("lumo").unwrap(), ProviderId::Lumo);
}

#[test]
fn set_browser_rejects_unknown_value() {
    let error = set_browser("gemini", "netscape", ConfigOutputArgs::default())
        .unwrap_err()
        .to_string();
    assert!(error.starts_with("Unknown browser 'netscape'. Use auto or one of: chrome, "));
}

#[test]
fn set_browser_json_shape() {
    let value = serde_json::to_value(super::ConfigSetBrowserResult {
        provider: "gemini".into(),
        browser: "brave".into(),
        config_path: Some("C:/cfg/settings.json".into()),
    })
    .unwrap();
    assert_eq!(
        value,
        json!({
            "provider": "gemini",
            "browser": "brave",
            "configPath": "C:/cfg/settings.json"
        })
    );
}

#[test]
fn set_cookie_and_clear_credential_parse_upstream_flags() {
    let ConfigCommand::SetCookie {
        target,
        cookie,
        stdin,
        no_enable,
        output,
    } = parse_config(&[
        "set-cookie",
        "--provider",
        "cursor",
        "--cookie",
        "a=b",
        "--no-enable",
        "--json",
    ])
    .unwrap()
    else {
        panic!("expected set-cookie");
    };
    assert_eq!(target.name(), "cursor");
    assert_eq!(cookie.as_deref(), Some("a=b"));
    assert!(!stdin);
    assert!(no_enable);
    assert!(output.is_json());

    let ConfigCommand::ClearCredential {
        target,
        api_key,
        cookie,
        ..
    } = parse_config(&["clear-credential", "-p", "openrouter", "--api-key"]).unwrap()
    else {
        panic!("expected clear-credential");
    };
    assert_eq!(target.name(), "openrouter");
    assert!(api_key);
    assert!(!cookie);
}

#[test]
fn set_cookie_rejects_providers_without_a_cookie_lane() {
    assert_eq!(
        config_cookie_provider("cursor").unwrap(),
        ProviderId::Cursor
    );
    let error = config_cookie_provider("openrouter")
        .unwrap_err()
        .to_string();
    assert_eq!(error, "openrouter does not support config cookies.");
    assert!(config_cookie_provider("not-a-provider").is_err());
}

#[test]
fn set_cookie_trims_and_rejects_empty_or_multiline_headers() {
    assert_eq!(
        clean_cookie_header(Some("  session=abc; other=1 \n")).unwrap(),
        "session=abc; other=1"
    );
    assert!(clean_cookie_header(None).is_err());
    assert!(clean_cookie_header(Some("   ")).is_err());
    let error = clean_cookie_header(Some("a=1\nb=2"))
        .unwrap_err()
        .to_string();
    assert_eq!(error, "Cookie header must be a single line.");
    let error = clean_cookie_header(Some("a=1\rb=2"))
        .unwrap_err()
        .to_string();
    assert_eq!(error, "Cookie header must be a single line.");
}

#[test]
fn credential_store_load_stops_on_an_unreadable_file_without_quoting_it() {
    let dir = tempfile::tempdir().expect("create temporary directory");
    let path = dir.path().join("manual_cookies.json");

    let missing: ManualCookies =
        load_credential_store(Some(path.clone()), "manual_cookies.json").unwrap();
    assert!(missing.cookies.is_empty());

    std::fs::write(&path, r#"{"cookies":{"cursor":"session=secret-value"}}"#).unwrap();
    let error = load_credential_store::<ManualCookies>(Some(path.clone()), "manual_cookies.json")
        .unwrap_err()
        .to_string();
    assert_eq!(
        error,
        "manual_cookies.json could not be parsed; nothing was changed."
    );
    assert!(!error.contains("secret-value"));

    crate::secure_file::write_string(
        &path,
        r#"{"cookies":{"cursor":{"cookie_header":"a=1","saved_at":"2026-01-01 00:00"}}}"#,
    )
    .unwrap();
    let loaded: ManualCookies = load_credential_store(Some(path), "manual_cookies.json").unwrap();
    assert_eq!(loaded.get("cursor"), Some("a=1"));
}

#[test]
fn set_cookie_selects_manual_and_enables_unless_told_not_to() {
    let mut settings = Settings::default();
    settings.set_cookie_source(ProviderId::Cursor, "auto");
    settings.disable_provider(ProviderId::Cursor);
    let mut cookies = ManualCookies::default();
    apply_set_cookie(
        &mut settings,
        &mut cookies,
        ProviderId::Cursor,
        "session=abc",
        false,
    );
    assert_eq!(cookies.get("cursor"), Some("session=abc"));
    assert_eq!(settings.cookie_source(ProviderId::Cursor), "manual");
    assert!(!settings.is_provider_enabled(ProviderId::Cursor));

    apply_set_cookie(
        &mut settings,
        &mut cookies,
        ProviderId::Cursor,
        "session=new",
        true,
    );
    assert_eq!(cookies.get("cursor"), Some("session=new"));
    assert!(settings.is_provider_enabled(ProviderId::Cursor));
}

#[test]
fn clear_credential_defaults_to_both_fields_and_flags_narrow_it() {
    assert_eq!(
        credential_fields(false, false),
        vec![CredentialField::ApiKey, CredentialField::CookieHeader]
    );
    assert_eq!(
        credential_fields(true, false),
        vec![CredentialField::ApiKey]
    );
    assert_eq!(
        credential_fields(false, true),
        vec![CredentialField::CookieHeader]
    );
    assert_eq!(
        credential_fields(true, true),
        vec![CredentialField::ApiKey, CredentialField::CookieHeader]
    );
}

#[test]
fn clear_credential_removes_only_stored_requested_fields_for_that_provider() {
    let mut keys = crate::settings::ApiKeys::default();
    keys.set("cursor", "key-cursor", None);
    keys.set("openrouter", "key-openrouter", None);
    let mut cookies = ManualCookies::default();
    cookies.set("cursor", "session=cursor");
    cookies.set("codex", "session=codex");

    let cleared = clear_stored_credentials(
        &mut keys,
        &mut cookies,
        ProviderId::Cursor,
        &[CredentialField::CookieHeader],
    );
    assert_eq!(cleared, vec![CredentialField::CookieHeader]);
    assert_eq!(cookies.get("cursor"), None);
    assert_eq!(keys.get("cursor"), Some("key-cursor"));
    assert_eq!(cookies.get("codex"), Some("session=codex"));

    let cleared = clear_stored_credentials(
        &mut keys,
        &mut cookies,
        ProviderId::Cursor,
        &CredentialField::ALL,
    );
    assert_eq!(cleared, vec![CredentialField::ApiKey]);
    assert_eq!(keys.get("cursor"), None);
    assert_eq!(keys.get("openrouter"), Some("key-openrouter"));

    let cleared = clear_stored_credentials(
        &mut keys,
        &mut cookies,
        ProviderId::Cursor,
        &CredentialField::ALL,
    );
    assert!(cleared.is_empty());
}

#[test]
fn credential_results_serialize_with_upstream_field_names_and_no_secrets() {
    let value = serde_json::to_value(super::ConfigClearCredentialResult {
        provider: "cursor".into(),
        cleared: vec![CredentialField::ApiKey, CredentialField::CookieHeader],
        config_path: Some("C:/cfg/settings.json".into()),
    })
    .unwrap();
    assert_eq!(
        value,
        json!({
            "provider": "cursor",
            "cleared": ["apiKey", "cookieHeader"],
            "configPath": "C:/cfg/settings.json"
        })
    );
    let value = serde_json::to_value(super::ConfigSetCookieResult {
        provider: "cursor".into(),
        enabled: true,
        config_path: None,
    })
    .unwrap();
    assert_eq!(
        value,
        json!({"provider": "cursor", "enabled": true, "configPath": null})
    );
}

/// One `config providers` row for `id`, as JSON.
fn inventory_row(settings: &Settings, id: ProviderId) -> serde_json::Value {
    let statuses = provider_statuses(settings);
    let row = statuses
        .iter()
        .find(|status| status.provider == id.cli_name())
        .unwrap_or_else(|| panic!("{} row", id.cli_name()));
    serde_json::to_value(row).unwrap()
}

/// The setup route `route_id` of a row. Panics with the setup object if it is missing.
fn setup_route<'a>(row: &'a serde_json::Value, route_id: &str) -> &'a serde_json::Value {
    row["setup"]["routes"]
        .as_array()
        .and_then(|routes| routes.iter().find(|route| route["id"] == route_id))
        .unwrap_or_else(|| panic!("route {route_id} missing from setup {}", row["setup"]))
}

fn setup_route_ids(row: &serde_json::Value) -> Vec<String> {
    row["setup"]["routes"]
        .as_array()
        .expect("setup.routes array")
        .iter()
        .map(|route| route["id"].as_str().expect("route id").to_string())
        .collect()
}

fn input_env_names(route: &serde_json::Value, input_id: &str) -> Vec<String> {
    route["requiredInputs"]
        .as_array()
        .and_then(|inputs| inputs.iter().find(|input| input["id"] == input_id))
        .unwrap_or_else(|| panic!("input {input_id} missing from {route}"))["environmentVariables"]
        .as_array()
        .expect("environmentVariables array")
        .iter()
        .map(|value| value.as_str().expect("env name").to_string())
        .collect()
}

#[test]
fn setup_declares_copilot_routes() {
    let row = inventory_row(&Settings::default(), ProviderId::Copilot);
    assert_eq!(row["setup"]["status"], "declared");
    assert_eq!(row["setup"]["optionalCapabilities"], json!([]));
    assert_eq!(setup_route_ids(&row), ["device-login", "github-token"]);

    let device = setup_route(&row, "device-login");
    assert_eq!(device["method"], "deviceCode");
    assert_eq!(
        device["command"],
        "codexbar config login --provider copilot"
    );
    assert_eq!(device["requiredInputs"], json!([]));
    assert_eq!(device["platforms"], json!(["windows", "macOS", "linux"]));

    let token = setup_route(&row, "github-token");
    assert_eq!(token["method"], "token");
    assert!(token.get("command").is_none(), "token route has no command");
    let inputs = token["requiredInputs"].as_array().unwrap();
    assert_eq!(inputs.len(), 1);
    assert_eq!(inputs[0]["id"], "github-token");
    assert_eq!(
        inputs[0]["configFields"],
        json!(["api_key", "accounts[].token"])
    );
    // Copilot reads no GITHUB_TOKEN / COPILOT_API_TOKEN from the environment.
    assert_eq!(inputs[0]["environmentVariables"], json!([]));
}

#[test]
fn setup_declares_openai_api_routes() {
    let row = inventory_row(&Settings::default(), ProviderId::OpenAIApi);
    assert_eq!(row["setup"]["status"], "declared");
    assert_eq!(setup_route_ids(&row), ["admin-api-key", "legacy-api-key"]);

    // Admin usage tries every resolved key, so the Admin route lists all four variables
    // in resolver order (openaiapi/mod.rs resolve_api_key and its env list).
    let admin = setup_route(&row, "admin-api-key");
    assert_eq!(admin["method"], "apiKey");
    assert_eq!(
        admin["command"],
        "codexbar config set-api-key --provider openaiapi --stdin"
    );
    assert_eq!(
        admin["requiredInputs"][0]["configFields"],
        json!(["api_key"])
    );
    assert_eq!(
        input_env_names(admin, "admin-api-key"),
        [
            "OPENAI_ADMIN_KEY",
            "OPENAI_ADMIN_API_KEY",
            "OPENAI_API_KEY",
            "OPENAI_PLATFORM_API_KEY"
        ]
    );

    // A stored key counts as an Admin key, but with no project ID it still reaches the
    // legacy balance (allows_legacy_balance_fallback), so the legacy route takes the stored key.
    let legacy = setup_route(&row, "legacy-api-key");
    assert_eq!(legacy["method"], "apiKey");
    assert!(
        legacy.get("command").is_none(),
        "legacy route has no command"
    );
    assert_eq!(
        legacy["requiredInputs"][0]["configFields"],
        json!(["api_key"])
    );
    assert_eq!(
        input_env_names(legacy, "legacy-api-key"),
        ["OPENAI_API_KEY", "OPENAI_PLATFORM_API_KEY"]
    );
}

#[test]
fn setup_declares_azure_openai_deployment_route() {
    let row = inventory_row(&Settings::default(), ProviderId::AzureOpenAI);
    assert_eq!(row["setup"]["status"], "declared");
    assert_eq!(setup_route_ids(&row), ["deployment-api-key"]);
    let route = setup_route(&row, "deployment-api-key");
    assert_eq!(route["method"], "apiKey");
    assert!(route.get("command").is_none(), "azure route has no command");
    let inputs = route["requiredInputs"].as_array().unwrap();
    let ids: Vec<&str> = inputs.iter().map(|i| i["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["api-key", "endpoint", "deployment"]);
    let fields: Vec<&serde_json::Value> = inputs.iter().map(|i| &i["configFields"]).collect();
    assert_eq!(
        fields,
        [
            &json!(["api_key"]),
            &json!(["endpoint"]),
            &json!(["deployment"])
        ]
    );
    assert_eq!(input_env_names(route, "api-key"), ["AZURE_OPENAI_API_KEY"]);
    assert_eq!(
        input_env_names(route, "endpoint"),
        ["AZURE_OPENAI_ENDPOINT"]
    );
    assert_eq!(
        input_env_names(route, "deployment"),
        ["AZURE_OPENAI_DEPLOYMENT", "AZURE_OPENAI_DEPLOYMENT_NAME"]
    );
}

#[test]
fn setup_declares_deepinfra_api_key_route() {
    let row = inventory_row(&Settings::default(), ProviderId::DeepInfra);
    assert_eq!(row["setup"]["status"], "declared");
    assert_eq!(setup_route_ids(&row), ["api-key"]);
    let route = setup_route(&row, "api-key");
    assert_eq!(route["method"], "apiKey");
    assert_eq!(
        route["command"],
        "codexbar config set-api-key --provider deepinfra --stdin"
    );
    assert_eq!(
        route["requiredInputs"][0]["configFields"],
        json!(["api_key", "accounts[].token"])
    );
    assert_eq!(
        input_env_names(route, "api-key"),
        ["DEEPINFRA_API_KEY", "DEEPINFRA_TOKEN"]
    );
    assert!(
        route["hint"]
            .as_str()
            .unwrap()
            .contains("A selected API token account overrides the standalone key.")
    );
}

#[test]
fn setup_declares_elevenlabs_standalone_key_route_only() {
    let row = inventory_row(&Settings::default(), ProviderId::ElevenLabs);
    assert_eq!(row["setup"]["status"], "declared");
    assert_eq!(setup_route_ids(&row), ["api-key"]);
    let route = setup_route(&row, "api-key");
    assert_eq!(route["method"], "apiKey");
    assert_eq!(
        route["command"],
        "codexbar config set-api-key --provider elevenlabs --stdin"
    );
    assert_eq!(
        route["requiredInputs"][0]["configFields"],
        json!(["api_key"])
    );
    assert_eq!(
        input_env_names(route, "api-key"),
        ["ELEVENLABS_API_KEY", "XI_API_KEY"]
    );
    let hint = route["hint"].as_str().unwrap();
    assert!(hint.contains("user_read"), "{hint}");
    assert!(hint.contains("standalone key"), "{hint}");
    // ElevenLabs has no token accounts in this port, so no account wording.
    assert!(!hint.contains("account"), "{hint}");
    assert!(row["authentication"]["tokenAccounts"].is_null());
}

#[test]
fn undeclared_setup_is_unknown_even_with_api_key_support() {
    let row = inventory_row(&Settings::default(), ProviderId::Groq);
    assert_eq!(row["authentication"]["supportsConfigAPIKey"], true);
    assert_eq!(
        row["setup"],
        json!({"status": "unknown", "routes": [], "optionalCapabilities": []})
    );
    assert_eq!(row["authentication"]["environmentVariables"], json!([]));
}

#[test]
fn setup_and_authentication_ignore_stored_secrets_and_enablement() {
    let on = provider_statuses(&settings_with_canary_secrets(true));
    let off = provider_statuses(&settings_with_canary_secrets(false));
    for statuses in [&on, &off] {
        let rendered = serde_json::to_string(statuses).unwrap();
        assert!(
            !rendered.contains(INVENTORY_CANARY),
            "stored secret reached the inventory"
        );
    }
    for id in [
        ProviderId::Copilot,
        ProviderId::OpenAIApi,
        ProviderId::AzureOpenAI,
    ] {
        let base = inventory_row(&Settings::default(), id);
        let on_row = inventory_row(&settings_with_canary_secrets(true), id);
        let off_row = inventory_row(&settings_with_canary_secrets(false), id);
        assert_eq!(on_row["enabled"], true, "{}", id.cli_name());
        assert_eq!(off_row["enabled"], false, "{}", id.cli_name());
        for row in [&on_row, &off_row] {
            assert_eq!(row["setup"], base["setup"], "{}", id.cli_name());
            assert_eq!(
                row["authentication"],
                base["authentication"],
                "{}",
                id.cli_name()
            );
        }
    }
}

#[test]
fn inventory_setup_declares_names_only() {
    // provider_statuses reads no credentials. The canary test below checks that stored secrets stay out.
    let statuses = provider_statuses(&Settings::default());
    let value = serde_json::to_value(&statuses).unwrap();
    for row in value.as_array().unwrap() {
        for env in row["authentication"]["environmentVariables"]
            .as_array()
            .unwrap()
        {
            let name = env.as_str().unwrap();
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_uppercase() || c == '_' || c.is_ascii_digit()),
                "{name} is not an env var name"
            );
        }
    }
}

#[test]
fn authentication_reports_source_modes_cookies_login_and_token_accounts() {
    let copilot = inventory_row(&Settings::default(), ProviderId::Copilot);
    let auth = &copilot["authentication"];
    assert_eq!(auth["supportsConfigCookieHeader"], false);
    assert_eq!(
        auth["loginCommand"],
        "codexbar config login --provider copilot"
    );
    assert_eq!(auth["environmentVariables"], json!([]));
    let mut modes: Vec<&str> = crate::providers::instantiate_provider(ProviderId::Copilot)
        .available_sources()
        .into_iter()
        .map(source_mode_name)
        .collect();
    modes.sort_unstable();
    assert_eq!(auth["sourceModes"], json!(modes));
    let accounts = TokenAccountSupport::for_provider(ProviderId::Copilot).unwrap();
    assert_eq!(auth["tokenAccounts"]["title"], accounts.title);
    assert_eq!(auth["tokenAccounts"]["setupHint"], accounts.subtitle);

    let openai = inventory_row(&Settings::default(), ProviderId::OpenAIApi);
    assert!(openai["authentication"]["tokenAccounts"].is_null());
    assert!(openai["authentication"]["loginCommand"].is_null());
    assert_eq!(
        openai["authentication"]["environmentVariables"],
        json!([
            "OPENAI_ADMIN_API_KEY",
            "OPENAI_ADMIN_KEY",
            "OPENAI_API_KEY",
            "OPENAI_PLATFORM_API_KEY"
        ])
    );

    let azure = inventory_row(&Settings::default(), ProviderId::AzureOpenAI);
    assert_eq!(
        azure["authentication"]["environmentVariables"],
        json!([
            "AZURE_OPENAI_API_KEY",
            "AZURE_OPENAI_DEPLOYMENT",
            "AZURE_OPENAI_DEPLOYMENT_NAME",
            "AZURE_OPENAI_ENDPOINT"
        ])
    );

    let claude = inventory_row(&Settings::default(), ProviderId::Claude);
    assert_eq!(claude["authentication"]["supportsConfigCookieHeader"], true);

    for (id, command) in [
        (ProviderId::Grok, "codexbar config login --provider grok"),
        (ProviderId::Kiro, "codexbar config login --provider kiro"),
    ] {
        let row = inventory_row(&Settings::default(), id);
        assert_eq!(row["authentication"]["loginCommand"], command);
    }
}

#[test]
fn every_setup_command_parses_and_is_accepted() {
    // Retired providers are listed only while enabled, so enable every provider first.
    let mut settings = Settings::default();
    for id in ProviderId::all().iter().copied() {
        settings.enable_provider(id);
    }
    // One inventory for all providers: building it instantiates every provider,
    // so a per-provider `inventory_row` call made this test take 67 s.
    let rows = serde_json::to_value(provider_statuses(&settings)).unwrap();
    let mut checked = 0;
    for id in ProviderId::all().iter().copied() {
        let row = rows
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["provider"] == id.cli_name())
            .unwrap_or_else(|| panic!("{} row", id.cli_name()));
        for route in row["setup"]["routes"].as_array().unwrap() {
            let Some(command) = route["command"].as_str() else {
                continue;
            };
            let argv: Vec<&str> = command.split_whitespace().skip(2).collect();
            let parsed = parse_config(&argv).unwrap_or_else(|err| panic!("{command}: {err}"));
            match parsed {
                ConfigCommand::SetApiKey {
                    target,
                    api_key,
                    stdin,
                    ..
                } => {
                    assert_eq!(target.name(), id.cli_name(), "{command}");
                    assert!(stdin && api_key.is_none(), "{command}");
                    ensure_provider_accepts_api_key(id)
                        .unwrap_or_else(|err| panic!("{command}: {err}"));
                }
                ConfigCommand::Login { target, .. } => {
                    assert_eq!(target.name(), id.cli_name(), "{command}");
                    assert!(config_login_command(id).is_some(), "{command}");
                }
                _ => panic!("setup command is neither set-api-key nor login: {command}"),
            }
            checked += 1;
        }
    }
    assert!(
        checked >= 4,
        "expected declared setup commands, found {checked}"
    );
}

/// A synthetic secret stored in every credential field of `Settings` that the inventory could read.
const INVENTORY_CANARY: &str = "canary-inventory-secret-7f3a91";

fn settings_with_canary_secrets(enabled: bool) -> Settings {
    let mut settings = Settings::default();
    for id in [
        ProviderId::Copilot,
        ProviderId::OpenAIApi,
        ProviderId::AzureOpenAI,
    ] {
        settings.set_api_token(id, INVENTORY_CANARY);
        settings.set_management_api_token(id, Some(INVENTORY_CANARY.to_string()));
        settings.set_manual_cookie_header(id, format!("sessionKey={INVENTORY_CANARY}"));
        // The canary must really be stored, or the leak checks below prove nothing.
        assert_eq!(
            settings.api_token(id),
            INVENTORY_CANARY,
            "{}",
            id.cli_name()
        );
        assert!(
            settings.management_api_token(id).is_some(),
            "{}",
            id.cli_name()
        );
        assert!(
            settings.manual_cookie_header(id).contains(INVENTORY_CANARY),
            "{}",
            id.cli_name()
        );
        if enabled {
            settings.enable_provider(id);
        } else {
            settings.disable_provider(id);
        }
    }
    settings
}

#[test]
fn authentication_omits_login_command_and_token_accounts_when_absent() {
    let openai = inventory_row(&Settings::default(), ProviderId::OpenAIApi);
    let auth = openai["authentication"].as_object().unwrap();
    assert!(!auth.contains_key("loginCommand"), "{auth:?}");
    assert!(!auth.contains_key("tokenAccounts"), "{auth:?}");

    let copilot = inventory_row(&Settings::default(), ProviderId::Copilot);
    assert!(copilot["authentication"]["loginCommand"].is_string());
    assert!(copilot["authentication"]["tokenAccounts"].is_object());
}

#[tokio::test]
async fn login_gate_matches_the_advertised_login_commands() {
    for id in ProviderId::all().iter().copied() {
        let advertised = config_login_command(id).is_some();
        assert_eq!(
            advertised,
            CONFIG_LOGIN_PROVIDERS.contains(&id),
            "{}",
            id.cli_name()
        );
        if advertised {
            continue;
        }
        let error = super::login(id.cli_name(), false, ConfigOutputArgs::default())
            .await
            .expect_err("a provider without a login command must not start a login");
        assert_eq!(
            error.exit_code(),
            crate::cli::exit_codes::USAGE_ERROR,
            "{}",
            id.cli_name()
        );
    }
}

#[test]
fn droid_missing_key_guidance_names_a_parsable_stdin_command() {
    use crate::providers::factory::FACTORY_MISSING_API_KEY_MESSAGE;

    let command = FACTORY_MISSING_API_KEY_MESSAGE
        .split('`')
        .nth(1)
        .expect("the guidance quotes the command in backticks");
    let argv: Vec<&str> = command.split_whitespace().collect();
    assert_eq!(argv[0], "codexbar");
    let cli = Cli::try_parse_from(argv).expect("the guided command parses");
    match cli.command {
        Some(Commands::Config(args)) => match args.command {
            ConfigCommand::SetApiKey {
                target,
                api_key,
                stdin,
                no_enable,
            } => {
                assert_eq!(target.name(), "factory");
                assert!(api_key.is_none());
                assert!(stdin);
                assert!(!no_enable);
            }
            other => panic!("expected set-api-key, got {other:?}"),
        },
        other => panic!("expected the config command, got {other:?}"),
    }
}

#[test]
fn login_parses_stdin_for_claude_platform_aliases() {
    for raw in ["claudeplatform", "claude-platform"] {
        let ConfigCommand::Login {
            target,
            stdin,
            output,
        } = parse_config(&["login", "--provider", raw, "--stdin", "--format", "json"]).unwrap()
        else {
            panic!("expected login for {raw}");
        };
        assert_eq!(target.name(), raw);
        assert!(stdin);
        assert!(output.is_json());
    }
}

#[test]
fn login_stdin_rules_match_each_provider() {
    use super::config_login_provider;

    assert_eq!(
        config_login_provider("claudeplatform", true).unwrap(),
        ProviderId::ClaudePlatform
    );
    assert_eq!(
        config_login_provider("claude-platform", true).unwrap(),
        ProviderId::ClaudePlatform
    );
    assert!(config_login_provider("claudeplatform", false).is_err());
    assert_eq!(
        config_login_provider("copilot", false).unwrap(),
        ProviderId::Copilot
    );
    assert!(config_login_provider("copilot", true).is_err());
    for raw in ["nil", "unknown", "claude"] {
        assert!(config_login_provider(raw, true).is_err(), "{raw}");
    }
}

#[test]
fn login_cookie_must_carry_a_session_key_and_strips_the_label() {
    use super::claude_platform_login_cookie;

    for raw in [
        " ",
        "sessionKey=",
        "other=sentinel",
        "sessionKey=sentinel\nother=value",
    ] {
        assert!(claude_platform_login_cookie(raw).is_err(), "{raw:?}");
    }
    assert_eq!(
        claude_platform_login_cookie(" Cookie: sessionKey=synthetic-candidate\n").unwrap(),
        "sessionKey=synthetic-candidate"
    );
}

const CP_ORG: &str = "22222222-2222-4222-8222-222222222222";
const CP_COOKIE: &str = "sessionKey=sk-ant-sid01-synthetic-candidate";
const CP_OLD_COOKIE: &str = "sessionKey=sk-ant-sid01-synthetic-old";
const CP_ORGS: &str = r#"[{"uuid":"22222222-2222-4222-8222-222222222222","capabilities":["api"]}]"#;
const CP_ZERO_CREDITS: &str = r#"{"amount":0,"currency":"USD"}"#;

/// Paths for one login run. The directory lives as long as the value.
struct CpStores {
    _dir: tempfile::TempDir,
    settings: std::path::PathBuf,
    cookies: std::path::PathBuf,
}

fn cp_stores() -> CpStores {
    let dir = tempfile::tempdir().expect("tempdir");
    let settings = dir.path().join("settings.json");
    let cookies = dir.path().join("manual_cookies.json");
    CpStores {
        _dir: dir,
        settings,
        cookies,
    }
}

/// Saves the previous session that a failed login must leave in place.
fn cp_seed_previous(stores: &CpStores) {
    let mut cookies = ManualCookies::default();
    cookies.set("claudeplatform", CP_OLD_COOKIE);
    cookies.save_to_path(&stores.cookies).expect("seed cookies");
    Settings::default()
        .save_to_path(&stores.settings)
        .expect("seed settings");
}

fn cp_read(path: &std::path::Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

async fn cp_login(
    base: &str,
    stores: &CpStores,
    cookie: &str,
    json: bool,
    cancel: impl std::future::Future<Output = ()>,
) -> (Result<(), super::ConfigLoginError>, String) {
    use super::cli_login::{ClaudePlatformPaths, login_claude_platform};
    use crate::providers::claudeplatform::ClaudePlatformProvider;

    let provider = ClaudePlatformProvider::with_base_url(base);
    let paths = ClaudePlatformPaths {
        settings: &stores.settings,
        cookies: &stores.cookies,
    };
    let mut out = Vec::new();
    let result = login_claude_platform(&provider, cookie, json, &mut out, cancel, paths).await;
    (result, String::from_utf8(out).expect("utf8 output"))
}

#[tokio::test]
async fn claude_platform_login_saves_only_the_validated_candidate() {
    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(CP_ORGS)
        .expect(1)
        .create_async()
        .await;
    let credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(CP_ZERO_CREDITS)
        .expect(1)
        .create_async()
        .await;
    let spend = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/current_spend").as_str(),
        )
        .with_status(401)
        .expect(1)
        .create_async()
        .await;
    let stores = cp_stores();
    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        true,
        std::future::pending(),
    )
    .await;

    result.expect("login succeeds although spend failed");
    assert_eq!(out, "{\"status\":\"authorized\"}\n");
    assert!(!out.contains("sk-ant"), "output must not echo the cookie");
    orgs.assert_async().await;
    credits.assert_async().await;
    spend.assert_async().await;

    let settings = Settings::load_from_path(Some(&stores.settings));
    assert_eq!(settings.cookie_source(ProviderId::ClaudePlatform), "manual");
    assert!(settings.is_provider_enabled(ProviderId::ClaudePlatform));
    let saved: ManualCookies = crate::secure_file::read_string(&stores.cookies)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .expect("cookies saved");
    assert_eq!(saved.get("claudeplatform"), Some(CP_COOKIE));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&stores.cookies)
            .expect("meta")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn claude_platform_login_text_mode_prints_the_upstream_sentence() {
    let mut server = mockito::Server::new_async().await;
    let _orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body(CP_ORGS)
        .create_async()
        .await;
    let _credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .with_status(200)
        .with_body(CP_ZERO_CREDITS)
        .create_async()
        .await;
    let _spend = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/current_spend").as_str(),
        )
        .with_status(200)
        .with_body(r#"{"amount":0}"#)
        .create_async()
        .await;
    let stores = cp_stores();
    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        false,
        std::future::pending(),
    )
    .await;
    result.expect("login succeeds");
    assert_eq!(out, "Claude Platform session validated and saved.\n");
}

#[tokio::test]
async fn claude_platform_rejected_session_saves_nothing() {
    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .with_status(401)
        .with_body(r#"{"error":"upstream-private-response"}"#)
        .expect(1)
        .create_async()
        .await;
    let credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .with_status(200)
        .with_body(CP_ZERO_CREDITS)
        .expect(0)
        .create_async()
        .await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    let before = (cp_read(&stores.settings), cp_read(&stores.cookies));

    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        true,
        std::future::pending(),
    )
    .await;
    let error = result.expect_err("a rejected session must fail");
    let message = error.to_string();
    assert!(!message.contains("synthetic-candidate"), "{message}");
    assert!(!message.contains("upstream-private-response"), "{message}");
    assert!(!out.contains("synthetic-candidate"), "{out:?}");
    assert!(!out.contains("upstream-private-response"), "{out:?}");
    assert!(!out.contains("upstream-private-response"), "{out:?}");
    assert!(!out.contains("authorized"), "{out:?}");
    orgs.assert_async().await;
    credits.assert_async().await;
    assert_eq!(
        (cp_read(&stores.settings), cp_read(&stores.cookies)),
        before
    );
}

#[tokio::test]
async fn claude_platform_login_does_not_overwrite_a_concurrent_edit() {
    let mut server = mockito::Server::new_async().await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    let cookies_path = stores.cookies.clone();
    let _orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body_from_request(move |_| {
            let mut concurrent = ManualCookies::default();
            concurrent.set(
                "claudeplatform",
                "sessionKey=sk-ant-sid01-synthetic-concurrent",
            );
            concurrent
                .save_to_path(&cookies_path)
                .unwrap_or_else(|error| panic!("concurrent write failed: {error:#}"));
            CP_ORGS.as_bytes().to_vec()
        })
        .create_async()
        .await;

    let _credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .with_status(200)
        .with_body(CP_ZERO_CREDITS)
        .create_async()
        .await;
    let _spend = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/current_spend").as_str(),
        )
        .with_status(200)
        .with_body(r#"{"amount":0}"#)
        .create_async()
        .await;

    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        true,
        std::future::pending(),
    )
    .await;
    let error = result.expect_err("a changed config must stop the login");
    assert_eq!(
        error.to_string(),
        "Config changed during login. Please try again."
    );
    assert!(!out.contains("authorized"), "{out:?}");
    let kept: ManualCookies = crate::secure_file::read_string(&stores.cookies)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .expect("cookies stay readable");
    assert_eq!(
        kept.get("claudeplatform"),
        Some("sessionKey=sk-ant-sid01-synthetic-concurrent")
    );
}

#[tokio::test]
async fn claude_platform_cancelled_login_keeps_the_previous_session() {
    let mut server = mockito::Server::new_async().await;
    let _orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body(CP_ORGS)
        .expect(0)
        .create_async()
        .await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    let before = (cp_read(&stores.settings), cp_read(&stores.cookies));

    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        true,
        std::future::ready(()),
    )
    .await;
    assert_eq!(
        result.expect_err("cancelled").to_string(),
        "Login cancelled."
    );
    assert!(!out.contains("authorized"), "{out:?}");
    assert_eq!(
        (cp_read(&stores.settings), cp_read(&stores.cookies)),
        before
    );
}

#[tokio::test]
async fn claude_platform_failed_settings_save_restores_the_previous_cookie() {
    use super::cli_login::{ClaudePlatformPaths, login_claude_platform_with};
    use crate::providers::claudeplatform::ClaudePlatformProvider;

    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body(CP_ORGS)
        .expect(1)
        .create_async()
        .await;
    let credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .with_status(200)
        .with_body(CP_ZERO_CREDITS)
        .expect(1)
        .create_async()
        .await;
    let spend = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/current_spend").as_str(),
        )
        .with_status(200)
        .with_body(r#"{"amount":0}"#)
        .expect(1)
        .create_async()
        .await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    let provider = ClaudePlatformProvider::with_base_url(&server.url());
    let paths = ClaudePlatformPaths {
        settings: &stores.settings,
        cookies: &stores.cookies,
    };
    let mut out = Vec::new();
    let result = login_claude_platform_with(
        &provider,
        CP_COOKIE,
        true,
        &mut out,
        std::future::pending(),
        paths,
        |_, _| anyhow::bail!("settings write failed"),
    )
    .await;
    let out = String::from_utf8(out).expect("utf8 output");

    let error = result.expect_err("a failed settings save must fail the login");
    assert!(!error.to_string().contains("synthetic-candidate"));
    assert!(
        error.to_string().contains("nothing was changed."),
        "{error}"
    );
    assert!(!out.contains("authorized"), "{out:?}");
    assert!(!out.contains("synthetic-candidate"), "{out:?}");
    orgs.assert_async().await;
    credits.assert_async().await;
    spend.assert_async().await;
    let raw = crate::secure_file::read_string(&stores.cookies).expect("cookies stay readable");
    let restored: ManualCookies = serde_json::from_str(&raw).expect("cookies parse");
    assert_eq!(restored.get("claudeplatform"), Some(CP_OLD_COOKIE));
}

#[tokio::test]
async fn claude_platform_unreadable_settings_stops_before_the_console_call() {
    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body(CP_ORGS)
        .expect(0)
        .create_async()
        .await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    std::fs::remove_file(&stores.settings).expect("remove seeded settings file");
    std::fs::create_dir(&stores.settings).expect("settings path as a directory");
    let before_cookies = cp_read(&stores.cookies);

    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        true,
        std::future::pending(),
    )
    .await;
    assert!(result.is_err());
    assert!(!out.contains("authorized"), "{out:?}");
    orgs.assert_async().await;
    assert_eq!(cp_read(&stores.cookies), before_cookies);
}

#[test]
fn claude_platform_oversized_stdin_reports_a_failed_event_in_json_mode() {
    use super::read_claude_platform_stdin;

    let oversized = vec![b'a'; super::MAX_COOKIE_HEADER_LEN + 1];
    let mut json_out = Vec::new();
    let error = read_claude_platform_stdin(oversized.as_slice(), true, &mut json_out)
        .expect_err("an oversized Cookie header must fail");
    assert_eq!(error.to_string(), "The piped Cookie header is too large.");
    let json_out = String::from_utf8(json_out).expect("utf8 output");
    assert_eq!(json_out.lines().count(), 1, "{json_out:?}");
    let event: serde_json::Value = serde_json::from_str(json_out.trim()).expect("json event");
    assert_eq!(event["status"], "failed");
    assert_eq!(event["error"], "The piped Cookie header is too large.");
    assert!(!json_out.contains("aaaa"), "input must not be echoed");

    let mut text_out = Vec::new();
    let _ = read_claude_platform_stdin(oversized.as_slice(), false, &mut text_out)
        .expect_err("an oversized Cookie header must fail in text mode too");
    assert!(text_out.is_empty(), "text mode writes nothing to stdout");
}

#[tokio::test]
async fn claude_platform_shared_settings_and_cookie_file_stops_before_the_console_call() {
    use super::cli_login::{ClaudePlatformPaths, login_claude_platform};
    use crate::providers::claudeplatform::ClaudePlatformProvider;

    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body(CP_ORGS)
        .expect(0)
        .create_async()
        .await;
    let stores = cp_stores();
    let shared = stores.cookies.clone();
    let mut seeded = ManualCookies::default();
    seeded.set("claudeplatform", CP_OLD_COOKIE);
    seeded.save_to_path(&shared).expect("seed the shared file");
    let before = cp_read(&shared);

    let provider = ClaudePlatformProvider::with_base_url(&server.url());
    let paths = ClaudePlatformPaths {
        settings: &shared,
        cookies: &shared,
    };
    let mut out = Vec::new();
    let result = login_claude_platform(
        &provider,
        CP_COOKIE,
        true,
        &mut out,
        std::future::pending(),
        paths,
    )
    .await;
    let out = String::from_utf8(out).expect("utf8 output");

    let error = result.expect_err("a shared settings and cookie file must stop the login");
    let message = error.to_string();
    assert!(message.contains("nothing was changed."), "{message}");
    assert!(!message.contains("synthetic-candidate"), "{message}");
    assert!(out.contains("\"status\":\"failed\""), "{out:?}");
    assert!(!out.contains("synthetic-candidate"), "{out:?}");
    assert!(!out.contains("authorized"), "{out:?}");
    orgs.assert_async().await;
    assert_eq!(cp_read(&shared), before);
}

#[tokio::test]
async fn claude_platform_failed_restore_says_the_new_session_may_remain() {
    use super::cli_login::{ClaudePlatformPaths, login_claude_platform_with};
    use crate::providers::claudeplatform::ClaudePlatformProvider;

    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .with_status(200)
        .with_body(CP_ORGS)
        .expect(1)
        .create_async()
        .await;
    let credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .with_status(200)
        .with_body(CP_ZERO_CREDITS)
        .expect(1)
        .create_async()
        .await;
    let spend = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/current_spend").as_str(),
        )
        .with_status(200)
        .with_body(r#"{"amount":0}"#)
        .expect(1)
        .create_async()
        .await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    let cookies_path = stores.cookies.clone();
    let provider = ClaudePlatformProvider::with_base_url(&server.url());
    let paths = ClaudePlatformPaths {
        settings: &stores.settings,
        cookies: &stores.cookies,
    };
    let mut out = Vec::new();
    let result = login_claude_platform_with(
        &provider,
        CP_COOKIE,
        true,
        &mut out,
        std::future::pending(),
        paths,
        |_, _| {
            // Make the restore fail: the cookie path becomes a directory, so
            // writing the previous store onto it cannot succeed.
            std::fs::remove_file(&cookies_path)?;
            std::fs::create_dir(&cookies_path)?;
            anyhow::bail!("settings write failed")
        },
    )
    .await;
    let out = String::from_utf8(out).expect("utf8 output");

    let error = result.expect_err("a failed settings save must fail the login");
    let message = error.to_string();
    assert!(
        message.contains("may still hold the new session"),
        "{message}"
    );
    assert!(!message.contains("nothing was changed"), "{message}");
    assert!(!message.contains("sk-ant"), "{message}");
    assert!(!message.contains("synthetic-candidate"), "{message}");
    assert!(!out.contains("authorized"), "{out:?}");
    assert!(!out.contains("sk-ant"), "{out:?}");
    orgs.assert_async().await;
    credits.assert_async().await;
    spend.assert_async().await;
}

#[tokio::test]
async fn claude_platform_successful_login_replaces_the_previous_cookie() {
    let mut server = mockito::Server::new_async().await;
    let orgs = server
        .mock("GET", "/api/organizations")
        .match_header("cookie", CP_COOKIE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(CP_ORGS)
        .expect(1)
        .create_async()
        .await;
    let credits = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/prepaid/credits").as_str(),
        )
        .match_header("cookie", CP_COOKIE)
        .with_status(200)
        .with_header("content-type", "application/json")
        .with_body(CP_ZERO_CREDITS)
        .expect(1)
        .create_async()
        .await;
    let spend = server
        .mock(
            "GET",
            format!("/api/organizations/{CP_ORG}/current_spend").as_str(),
        )
        .with_status(200)
        .with_body(r#"{"amount":0}"#)
        .expect(1)
        .create_async()
        .await;
    let stores = cp_stores();
    cp_seed_previous(&stores);
    let (result, out) = cp_login(
        &server.url(),
        &stores,
        CP_COOKIE,
        true,
        std::future::pending(),
    )
    .await;

    result.expect("login succeeds with the candidate cookie");
    assert_eq!(out, "{\"status\":\"authorized\"}\n");
    orgs.assert_async().await;
    credits.assert_async().await;
    spend.assert_async().await;
    let saved: ManualCookies = crate::secure_file::read_string(&stores.cookies)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .expect("cookies saved");
    assert_eq!(saved.get("claudeplatform"), Some(CP_COOKIE));
}
