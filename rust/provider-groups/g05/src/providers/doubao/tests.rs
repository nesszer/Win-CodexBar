use super::*;

#[test]
fn selected_ark_account_requires_its_projected_key() {
    let isolated = FetchContext {
        token_account_isolated: true,
        token_account_kind: Some(crate::core::TokenAccountKind::ApiKey),
        ..FetchContext::default()
    };
    assert!(matches!(
        selected_ark_api_key(&isolated),
        Err(ProviderError::AuthRequired)
    ));

    let selected = FetchContext {
        api_key: Some(" selected-key ".into()),
        ..isolated
    };
    assert_eq!(selected_ark_api_key(&selected).unwrap(), "selected-key");
}
use reqwest::header::{HeaderMap, HeaderValue};

/// Probe result for `status` with `(remaining, limit)` rate-limit headers.
fn probe_with(
    status: reqwest::StatusCode,
    remaining: Option<&'static str>,
    limit: Option<&'static str>,
) -> DoubaoProbeResult {
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("x-ratelimit-remaining-requests", remaining),
        ("x-ratelimit-limit-requests", limit),
    ] {
        if let Some(value) = value {
            headers.insert(name, HeaderValue::from_static(value));
        }
    }
    probe_result_from_response(status, &headers, &json!({}))
}

#[test]
fn doubao_snapshot_uses_rate_limit_headers() {
    let snapshot = probe_with(reqwest::StatusCode::OK, Some("25"), Some("100")).snapshot;
    assert_eq!(snapshot.primary.used_percent, 75.0);
}

#[test]
fn doubao_repeated_successful_zero_remaining_falls_back_to_active() {
    let result = probe_with(reqwest::StatusCode::OK, Some("0"), Some("1000"));
    assert!(result.has_ambiguous_zero_remaining());

    let snapshot = snapshot_from_parts(
        result.remaining,
        result.limit,
        result.resets_at,
        result.total_tokens,
        false,
    );
    assert_eq!(snapshot.primary.used_percent, 0.0);
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("Active - check dashboard for details")
    );
}

#[test]
fn doubao_rate_limit_with_limit_header_reports_exhausted() {
    let snapshot = probe_with(reqwest::StatusCode::TOO_MANY_REQUESTS, None, Some("1000")).snapshot;

    assert_eq!(snapshot.primary.used_percent, 100.0);
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("1000/1000 requests")
    );
}

#[test]
fn doubao_bare_rate_limit_uses_active_fallback() {
    let snapshot = probe_with(reqwest::StatusCode::TOO_MANY_REQUESTS, None, None).snapshot;

    assert_eq!(snapshot.primary.used_percent, 0.0);
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("Active - check dashboard for details")
    );
}

#[test]
fn doubao_parses_coding_plan_usage() {
    let body = br#"{
            "Result": {
                "Status": "active",
                "UpdateTimestamp": 1783036800,
                "QuotaUsage": [
                    {"Level": "session", "Percent": 12.5, "ResetTimestamp": 1783040400},
                    {"Level": "weekly", "Percent": 50.0, "ResetTimestamp": 1783641600},
                    {"Level": "monthly", "Percent": 75.0, "ResetTimestamp": 1785628800}
                ]
            }
        }"#;
    let snapshot = coding_plan_snapshot(decode_coding_plan_usage(body).unwrap());
    assert_eq!(snapshot.primary.used_percent, 12.5);
    assert_eq!(snapshot.secondary.unwrap().used_percent, 50.0);
    let monthly = snapshot.tertiary.expect("monthly");
    assert_eq!(monthly.used_percent, 75.0);
    // ResetTimestamp 1785628800 = 2026-08-02 → prior month is 31 days.
    assert_eq!(monthly.window_minutes, Some(31 * 24 * 60));
    assert_eq!(snapshot.login_method.as_deref(), Some("active"));
}

#[test]
fn doubao_parses_coding_plan_credentials() {
    let creds = DoubaoCodingPlanCredentials::parse("ak-test|sk-test|cn-shanghai").expect("creds");
    assert_eq!(creds.access_key_id, "ak-test");
    assert_eq!(creds.secret_access_key, "sk-test");
    assert_eq!(creds.region, "cn-shanghai");

    let json = r#"{"accessKeyId":"ak-json","secretAccessKey":"sk-json","region":"cn-beijing"}"#;
    let creds = DoubaoCodingPlanCredentials::parse(json).expect("json creds");
    assert_eq!(creds.access_key_id, "ak-json");
    assert_eq!(creds.secret_access_key, "sk-json");
}

fn credentials_from(vars: &[(&str, &str)]) -> Option<DoubaoCodingPlanCredentials> {
    DoubaoCodingPlanCredentials::from_env_with(|name| {
        vars.iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value.to_string())
    })
}

#[test]
fn doubao_environment_credentials_lose_their_wrapping_quotes() {
    let credentials = credentials_from(&[
        ("VOLCENGINE_ACCESS_KEY_ID", "\"ak\""),
        ("VOLCENGINE_SECRET_ACCESS_KEY", "'sk'"),
        ("VOLCENGINE_REGION", " \"cn-shanghai\" "),
    ])
    .unwrap();
    assert_eq!(credentials.access_key_id, "ak");
    assert_eq!(credentials.secret_access_key, "sk");
    assert_eq!(credentials.region, "cn-shanghai");
}

#[test]
fn doubao_environment_credentials_skip_blank_aliases_and_default_the_region() {
    for blank in ["", "  ", "\"\""] {
        let credentials = credentials_from(&[
            ("VOLCENGINE_ACCESS_KEY_ID", blank),
            ("DOUBAO_ACCESS_KEY_ID", "ak"),
            ("VOLCENGINE_SECRET_ACCESS_KEY", blank),
            ("DOUBAO_SECRET_ACCESS_KEY", "sk"),
        ])
        .unwrap();
        assert_eq!(credentials.access_key_id, "ak", "{blank:?}");
        assert_eq!(credentials.secret_access_key, "sk", "{blank:?}");
        assert_eq!(credentials.region, "cn-beijing", "{blank:?}");
    }
}

#[test]
fn doubao_environment_credentials_need_a_secret() {
    let id = ("VOLCENGINE_ACCESS_KEY_ID", "ak");
    assert!(credentials_from(&[id]).is_none());
    assert!(credentials_from(&[id, ("VOLCENGINE_SECRET_ACCESS_KEY", "\"\"")]).is_none());
}

#[test]
fn a_saved_ark_key_wins_over_signed_credentials_from_the_environment() {
    let pick = |saved: Option<&str>| {
        DoubaoProvider::coding_plan_credentials_or(saved, || {
            DoubaoCodingPlanCredentials::parse("ak-env|sk-env")
        })
        .map(|creds| creds.access_key_id)
    };
    assert_eq!(pick(Some("ark-saved-key")), None);
    assert_eq!(pick(Some("ak-saved|sk-saved")).as_deref(), Some("ak-saved"));
    assert_eq!(pick(None).as_deref(), Some("ak-env"));
    assert_eq!(pick(Some("  ")).as_deref(), Some("ak-env"));
}

#[test]
fn doubao_signer_sets_required_volcengine_headers() {
    let creds = DoubaoCodingPlanCredentials {
        access_key_id: "AKID".into(),
        secret_access_key: "SECRET".into(),
        region: "cn-beijing".into(),
    };
    let signed = sign_volcengine_request(
        &creds,
        b"",
        Utc.with_ymd_and_hms(2026, 7, 3, 0, 0, 0).unwrap(),
    )
    .unwrap();
    assert_eq!(signed.host, "open.volcengineapi.com");
    assert_eq!(signed.timestamp, "20260703T000000Z");
    assert_eq!(signed.payload_hash, sha256_hex(b""));
    assert!(
        signed
            .authorization
            .starts_with("HMAC-SHA256 Credential=AKID/20260703/cn-beijing/ark/request")
    );
}

#[test]
fn arkcli_usage_parses_coding_and_agent_plans() {
    let raw = br#"{
          "viewer": { "auth_method": "oauth" },
          "items": [
            {
              "product": "coding-plan",
              "subscribed": true,
              "updated_at": 1720000000,
              "periods": [
                { "label": "session", "percent": 12.5, "reset_at": "2026-07-21T10:00:00Z" },
                { "label": "weekly", "percent": 40.0, "reset_at": "2026-07-28T00:00:00Z" }
              ]
            },
            {
              "product": "agent-plan",
              "subscribed": true,
              "periods": [
                { "label": "session", "percent": 5.0 },
                { "label": "weekly", "percent": 15.0 }
              ]
            }
          ]
        }"#;
    let usage = decode_arkcli_usage(raw).expect("arkcli json");
    let snap = coding_plan_snapshot(usage);
    assert!((snap.primary.used_percent - 12.5).abs() < 0.01);
    assert!((snap.secondary.as_ref().unwrap().used_percent - 40.0).abs() < 0.01);
    assert!(
        snap.extra_rate_windows
            .iter()
            .any(|w| w.id == "doubao-agent-session")
    );
    assert!(
        snap.extra_rate_windows
            .iter()
            .any(|w| (w.window.used_percent - 5.0).abs() < 0.01)
    );
}

#[test]
fn arkcli_auth_none_is_auth_required() {
    let raw = br#"{ "viewer": { "auth_method": "none" }, "items": [] }"#;
    let err = decode_arkcli_usage(raw).unwrap_err();
    assert!(matches!(err, ProviderError::AuthRequired));
}

#[test]
fn arkcli_presence_maps_to_local_runtime_offline_but_api_key_stays_default() {
    assert_eq!(
        DoubaoProvider::new().error_state_kind(&ProviderError::NotInstalled(
            "arkcli was not found. Install arkcli, run 'arkcli auth login', or configure \
                 Doubao API credentials."
                .into(),
        )),
        crate::core::ProviderStateKind::LocalRuntimeOffline
    );
    // The shared API-key producer keeps the default mapping.
    assert_eq!(
        DoubaoProvider::new().error_state_kind(&ProviderError::NotInstalled(
            "API key not found. Set ARK_API_KEY in Preferences or environment.".into(),
        )),
        crate::core::ProviderStateKind::NeedsAuthentication
    );
}

#[tokio::test]
async fn doubao_api_key_probe_uses_coding_plan_alias_only() {
    let mut server = mockito::Server::new_async().await;
    let alias = server
        .mock("POST", "/chat/completions")
        .match_body(mockito::Matcher::PartialJsonString(
            r#"{"model":"ark-code-latest"}"#.into(),
        ))
        .with_status(200)
        .with_header("x-ratelimit-limit-requests", "1000")
        .with_header("x-ratelimit-remaining-requests", "750")
        .with_body("{}")
        .expect(1)
        .create_async()
        .await;
    let provider = DoubaoProvider::with_api_url(&format!("{}/chat/completions", server.url()));

    let usage = provider
        .fetch_api("fixture-key")
        .await
        .expect("the Coding Plan alias probe should succeed without retired model IDs");

    alias.assert_async().await;
    assert_eq!(usage.primary.used_percent, 25.0);
}

#[test]
fn doubao_reset_header_parses_milliseconds_fractions_and_bare_seconds() {
    let now = Utc.with_ymd_and_hms(2026, 7, 3, 0, 0, 0).unwrap();
    let cases = [
        ("500ms", Some(TimeDelta::milliseconds(500))),
        ("1m30.5s", Some(TimeDelta::milliseconds(90_500))),
        ("1h2m500ms", Some(TimeDelta::milliseconds(3_720_500))),
        ("30", Some(TimeDelta::seconds(30))),
        ("junk", None),
    ];
    for (header, offset) in cases {
        let expected = offset.map(|offset| now + offset);
        assert_eq!(parse_reset_time(header, now), expected, "header {header:?}");
    }
}

#[test]
fn doubao_reset_header_keeps_epoch_and_rejects_zero_or_negative() {
    let now = Utc.with_ymd_and_hms(2026, 7, 3, 0, 0, 0).unwrap();
    assert_eq!(
        parse_reset_time("1783040400", now),
        Utc.timestamp_opt(1_783_040_400, 0).single()
    );
    assert_eq!(parse_reset_time("0", now), None);
    assert_eq!(parse_reset_time("-30", now), None);
    assert_eq!(parse_reset_time("-30s", now), None);
    assert_eq!(parse_reset_time(" -1m30s", now), None);
    assert_eq!(parse_reset_time("1m-90s", now), None);
    assert_eq!(
        parse_reset_time("1m30s", now),
        Some(now + TimeDelta::seconds(90))
    );
    assert_eq!(parse_reset_time("1m 30s", now), None);
    assert_eq!(parse_reset_time("", now), None);
}

#[test]
fn env_auth_modes_doubao_needs_key_or_access_pair() {
    let provider = DoubaoProvider::new();
    let config = EnvAuthConfig {
        api_region: None,
        cookie_source: "auto",
    };
    let pair = std::collections::HashMap::from([
        (
            "VOLCENGINE_ACCESS_KEY_ID".to_string(),
            "fixture".to_string(),
        ),
        (
            "VOLCENGINE_SECRET_ACCESS_KEY".to_string(),
            "fixture".to_string(),
        ),
    ]);
    assert_eq!(provider.env_auth_modes(&pair, config), vec!["api_key"]);

    let access_id_only = std::collections::HashMap::from([(
        "VOLCENGINE_ACCESS_KEY_ID".to_string(),
        "fixture".to_string(),
    )]);
    assert!(provider.env_auth_modes(&access_id_only, config).is_empty());
}

#[test]
fn doubao_saved_access_key_id_is_not_usable() {
    let provider = DoubaoProvider::new();
    assert!(!provider.saved_key_is_usable("AKLT-fixture"));
    assert!(provider.saved_key_is_usable("fixture"));
    assert!(!provider.saved_key_is_usable("   "));
}

#[test]
fn doubao_coding_plan_status_error_only_treats_401_as_sign_in() {
    assert!(matches!(
        coding_plan_status_error(reqwest::StatusCode::UNAUTHORIZED, "denied"),
        Some(ProviderError::AuthRequired)
    ));
    match coding_plan_status_error(reqwest::StatusCode::FORBIDDEN, "denied") {
        Some(ProviderError::Other(message)) => {
            assert!(message.contains("403"));
            assert!(message.contains("denied"));
        }
        other => panic!("expected Other for 403, got {other:?}"),
    }
    assert!(coding_plan_status_error(reqwest::StatusCode::OK, "").is_none());
}

#[tokio::test]
async fn doubao_incomplete_saved_key_pair_is_refused_in_auto_mode() {
    let provider = DoubaoProvider::new();
    for key in ["AKLT-fixture", "AKLT-fixture|", "|sk", "{\"ak\":\"x\"}"] {
        let ctx = FetchContext {
            source_mode: SourceMode::Auto,
            api_key: Some(key.to_string()),
            ..FetchContext::default()
        };
        let error = provider.fetch_usage(&ctx).await.unwrap_err();
        assert!(
            matches!(
                error,
                ProviderError::Other(ref message)
                    if message
                        == "Save both Volcengine keys in Doubao settings, or clear both and set the pair in the environment."
            ),
            "unexpected error for {key:?}: {error:?}"
        );
        assert!(!provider.saved_key_is_usable(key), "{key:?}");
    }
    assert!(provider.saved_key_is_usable("fixture"));
}
