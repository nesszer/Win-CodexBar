use super::billing::*;
use super::*;
use chrono::TimeZone;

#[test]
fn minimax_region_defaults_to_global_io_urls() {
    let region = MiniMaxRegion::from_settings_value(None);
    assert_eq!(region, MiniMaxRegion::Global);
    assert_eq!(region.settings_value(), "global");
    assert_eq!(region.cookie_domain(), "platform.minimax.io");
    assert_eq!(
        region.coding_plan_url(),
        "https://platform.minimax.io/user-center/payment/coding-plan?cycle_type=3"
    );
    assert_eq!(
        MiniMaxProvider::dashboard_url_for_region(None),
        "https://platform.minimax.io/user-center/payment/coding-plan?cycle_type=3"
    );
}

#[test]
fn minimax_region_accepts_legacy_china_value() {
    for value in ["cn", "china", "china-mainland", "china_mainland"] {
        let region = MiniMaxRegion::from_settings_value(Some(value));
        assert_eq!(region, MiniMaxRegion::ChinaMainland);
        assert_eq!(region.settings_value(), "cn");
        assert_eq!(region.cookie_domain(), "platform.minimaxi.com");
        // Upstream #4832: the current China console.
        assert_eq!(
            region.coding_plan_url(),
            "https://platform.minimax.cn/console/usage"
        );
    }
}

#[test]
fn minimax_region_cookie_search_domains_and_www_base_url() {
    let global = MiniMaxRegion::Global;
    assert_eq!(global.www_base_url(), "https://www.minimax.io");
    assert_eq!(global.cookie_search_domains(), ["minimax.io"]);
    assert_eq!(
        global.coding_plan_remains_url(),
        "https://platform.minimax.io/v1/api/openplatform/coding_plan/remains"
    );
    assert_eq!(
        global.www_remains_url(),
        "https://www.minimax.io/v1/api/openplatform/coding_plan/remains"
    );

    let cn = MiniMaxRegion::ChinaMainland;
    assert_eq!(cn.www_base_url(), "https://www.minimaxi.com");
    // China sessions live on the current minimax.cn and legacy minimaxi.com hosts.
    assert_eq!(cn.cookie_search_domains(), ["minimax.cn", "minimaxi.com"]);
    assert_eq!(
        cn.coding_plan_remains_url(),
        "https://platform.minimaxi.com/v1/api/openplatform/coding_plan/remains"
    );
    assert_eq!(
        cn.www_remains_url(),
        "https://www.minimaxi.com/v1/api/openplatform/coding_plan/remains"
    );
}

#[test]
fn a_browser_cookie_stays_on_the_console_of_its_domain() {
    // Upstream #4832: a minimax.cn session uses the current China console only.
    let cn = MiniMaxRegion::ChinaMainland;
    let console = cn.browser_cookie_endpoints("minimax.cn");
    assert_eq!(
        console.coding_plan_url,
        "https://platform.minimax.cn/console/usage"
    );
    assert_eq!(
        console.remains_urls,
        ["https://www.minimax.cn/backend/account/token_plan/remains_percent"]
    );
    assert_eq!(console.referer, "https://platform.minimax.cn/console/usage");
    assert!(!console.legacy_extras);

    // A minimaxi.com session keeps the legacy console exactly as before.
    let legacy = cn.browser_cookie_endpoints("minimaxi.com");
    assert_eq!(
        legacy.coding_plan_url,
        "https://platform.minimaxi.com/user-center/payment/coding-plan?cycle_type=3"
    );
    assert_eq!(
        legacy.remains_urls,
        [
            "https://platform.minimaxi.com/v1/api/openplatform/coding_plan/remains",
            "https://www.minimaxi.com/v1/api/openplatform/coding_plan/remains",
        ]
    );
    assert_eq!(
        legacy.referer,
        "https://platform.minimaxi.com/user-center/payment/coding-plan"
    );
    assert!(legacy.legacy_extras);

    let global = MiniMaxRegion::Global;
    assert_eq!(
        global.browser_cookie_endpoints("minimax.io"),
        global.legacy_endpoints()
    );
    assert_eq!(
        global.legacy_endpoints().coding_plan_url,
        "https://platform.minimax.io/user-center/payment/coding-plan?cycle_type=3"
    );
}

#[test]
fn a_stored_cookie_tries_the_china_console_then_the_legacy_one() {
    let cn = MiniMaxRegion::ChinaMainland;
    let legs = cn.stored_cookie_legs();
    assert_eq!(
        legs,
        [
            cn.browser_cookie_endpoints("minimax.cn"),
            cn.legacy_endpoints()
        ]
    );
    assert_eq!(
        legs[0].remains_urls,
        ["https://www.minimax.cn/backend/account/token_plan/remains_percent"]
    );
    assert_eq!(
        MiniMaxRegion::Global.stored_cookie_legs(),
        [MiniMaxRegion::Global.legacy_endpoints()]
    );
}

#[test]
fn only_the_current_china_console_gets_the_short_timeout_and_stale_key_rule() {
    let current = MiniMaxRegion::ChinaMainland.browser_cookie_endpoints("minimax.cn");
    assert_eq!(
        current.request_timeout,
        Some(std::time::Duration::from_secs(8))
    );
    assert!(current.invalid_key_is_stale_session);
    assert!(!current.page_follows_redirects);
    for region in [MiniMaxRegion::Global, MiniMaxRegion::ChinaMainland] {
        let legacy = region.legacy_endpoints();
        assert_eq!(legacy.request_timeout, None, "{region:?}");
        assert!(!legacy.invalid_key_is_stale_session, "{region:?}");
        assert!(legacy.page_follows_redirects, "{region:?}");
    }
}

#[test]
fn the_current_china_console_is_its_own_origin() {
    let cn = MiniMaxRegion::ChinaMainland;
    let current = "https://www.minimax.cn/backend/account/token_plan/remains_percent";
    assert_eq!(cn.request_origin(current), "https://platform.minimax.cn");
    assert_eq!(
        cn.request_origin("https://platform.minimax.cn/console/usage"),
        "https://platform.minimax.cn"
    );
    assert_eq!(
        cn.request_origin("https://platform.minimaxi.com/v1/api/openplatform/coding_plan/remains"),
        "https://platform.minimaxi.com"
    );
}

#[test]
fn minimax_resolves_its_own_browser_cookies() {
    // The shell's single-domain pre-read would bypass the per-domain routing.
    assert!(MiniMaxProvider::new().owns_browser_cookie_resolution());
}

#[test]
fn automatic_cookies_reach_minimax_without_a_shell_pre_read() {
    let mut settings = crate::settings::Settings::default();
    settings.set_cookie_source(ProviderId::MiniMax, "auto");
    settings.set_usage_source(ProviderId::MiniMax, "auto");
    let ctx = crate::providers::build_fetch_context(
        ProviderId::MiniMax,
        &settings,
        &crate::settings::ManualCookies::default(),
        &crate::settings::ApiKeys::default(),
        None,
    );
    assert_eq!(ctx.source_mode, SourceMode::Auto);
    assert_eq!(ctx.manual_cookie_header, None);
    assert!(!ctx.manual_cookie_missing);
}

/// A dated billing record with every other field absent.
fn record(ymd: &str, method: &str, model: &str) -> MiniMaxBillingRecord {
    MiniMaxBillingRecord {
        consume_token: None,
        consume_input_token: None,
        consume_output_token: None,
        consume_cash: None,
        consume_cash_after_voucher: None,
        created_at: None,
        ymd: Some(ymd.to_string()),
        consume_time: None,
        method: Some(method.to_string()),
        model: Some(model.to_string()),
        result: None,
        status: None,
    }
}

#[test]
fn aggregates_billing_history_records() {
    let records = vec![
        MiniMaxBillingRecord {
            consume_token: Some(serde_json::json!(1200)),
            consume_cash: Some(serde_json::json!("0.42")),
            result: Some(serde_json::json!("SUCCESS")),
            ..record("2026-12-16", "chat", "abab6.5")
        },
        MiniMaxBillingRecord {
            consume_input_token: Some(serde_json::json!(300)),
            consume_output_token: Some(serde_json::json!(500)),
            consume_cash_after_voucher: Some(serde_json::json!(0.21)),
            ..record("2026-12-15", "completion", "abab6.5")
        },
    ];
    let now = Utc.with_ymd_and_hms(2026, 12, 16, 12, 0, 0).unwrap();
    let summary = aggregate_billing(&records, now);
    assert_eq!(summary.last_30_days_tokens, 2000);
    assert!((summary.last_30_days_cash.unwrap() - 0.63).abs() < 0.001);
    assert_eq!(summary.top_models[0].name, "abab6.5");
    assert_eq!(summary.top_models[0].tokens, 2000);
}

#[test]
fn parses_billing_payload_into_result_extras() {
    let json = serde_json::json!({
        "base_resp": { "status_code": 0 },
        "charge_records": [{
            "consume_token": "2500",
            "consume_cash_after_voucher": "1.25",
            "ymd": Utc::now().format("%Y-%m-%d").to_string(),
            "method": "chat",
            "model": "abab6.5"
        }]
    });
    let summary = parse_billing_summary(&json).unwrap();
    let result = attach_billing_summary(
        ProviderFetchResult::new(UsageSnapshot::new(RateWindow::new(0.0)), "web-billing"),
        summary,
    );
    assert!(result.cost.is_some());
    assert!(
        result
            .usage
            .extra_rate_windows
            .iter()
            .any(|window| window.id == "billing-tokens-30d")
    );
}

#[test]
fn billing_summary_windows_follow_a_fixed_order() {
    let breakdown = |name: &str, tokens: i64, cash: Option<f64>| MiniMaxBillingBreakdown {
        name: name.to_string(),
        tokens,
        cash,
    };
    let summary = MiniMaxBillingSummary {
        today_tokens: 1234,
        last_30_days_tokens: 56789,
        today_cash: Some(0.5),
        last_30_days_cash: Some(12.345),
        top_methods: vec![
            breakdown("chat", 5000, Some(1.0)),
            breakdown("audio", 10, None),
        ],
        top_models: vec![breakdown("abab6.5", 7000, None)],
    };
    let base = || ProviderFetchResult::new(UsageSnapshot::new(RateWindow::new(1.0)), "web");
    let windows = |result: &ProviderFetchResult| -> Vec<(String, String, Option<String>)> {
        result
            .usage
            .extra_rate_windows
            .iter()
            .map(|named| {
                assert_eq!(named.window.used_percent, 0.0);
                assert_eq!(named.window.window_minutes, None);
                assert_eq!(named.window.resets_at, None);
                (
                    named.id.clone(),
                    named.title.clone(),
                    named.window.reset_description.clone(),
                )
            })
            .collect()
    };
    let row = |id: &str, title: &str, detail: &str| {
        (id.to_string(), title.to_string(), Some(detail.to_string()))
    };

    let result = attach_billing_summary(base(), summary.clone());
    assert_eq!(
        windows(&result),
        vec![
            row("billing-tokens-today", "Tokens today", "1,234"),
            row("billing-tokens-30d", "Tokens (30 days)", "56,789"),
            row("billing-cash-today", "Spend today", "$0.50"),
            row("billing-cash-30d", "Spend (30 days)", "$12.35"),
            row("billing-method-0", "Method: chat", "5,000 tokens / $1.00"),
            row("billing-method-1", "Method: audio", "10 tokens"),
            row("billing-model-0", "Model: abab6.5", "7,000 tokens"),
        ]
    );
    let cost = result.cost.expect("30-day spend sets cost");
    assert_eq!(cost.used, 12.345);
    assert_eq!(cost.currency_code, "USD");
    assert_eq!(result.usage.primary.used_percent, 1.0);

    let no_cash = MiniMaxBillingSummary {
        today_cash: None,
        last_30_days_cash: None,
        top_methods: Vec::new(),
        top_models: Vec::new(),
        ..summary
    };
    let result = attach_billing_summary(base(), no_cash);
    assert_eq!(
        windows(&result),
        vec![
            row("billing-tokens-today", "Tokens today", "1,234"),
            row("billing-tokens-30d", "Tokens (30 days)", "56,789"),
        ]
    );
    assert!(result.cost.is_none());
}

#[test]
fn parses_plan_title_from_coding_plan_fields() {
    let provider = MiniMaxProvider::new();
    for (field, expected) in [
        ("plan_name", "MiniMax Star"),
        ("current_plan_title", "Coding Plan Pro"),
        ("current_subscribe_title", "Max"),
        ("combo_title", "Combo Star"),
    ] {
        let snapshot = provider
            .parse_usage_response(&serde_json::json!({
                "base_resp": { "status_code": 0 },
                field: expected,
                "used_amount": 0,
                "total_quota": 100
            }))
            .unwrap();
        assert_eq!(snapshot.login_method.as_deref(), Some(expected));
    }

    let snapshot = provider
        .parse_usage_response(&serde_json::json!({
            "base_resp": { "status_code": 0 },
            "current_combo_card": { "title": "Card Title" },
            "used_amount": 0,
            "total_quota": 100
        }))
        .unwrap();
    assert_eq!(snapshot.login_method.as_deref(), Some("Card Title"));
}

#[test]
fn filters_failed_billing_records() {
    let records = vec![
        MiniMaxBillingRecord {
            consume_token: Some(serde_json::json!(1000)),
            result: Some(serde_json::json!("SUCCESS")),
            ..record("2026-05-17", "chat", "MiniMax-M1")
        },
        MiniMaxBillingRecord {
            consume_token: Some(serde_json::json!(2000)),
            result: Some(serde_json::json!("FAILED")),
            ..record("2026-05-17", "chat", "MiniMax-M1")
        },
        MiniMaxBillingRecord {
            consume_token: Some(serde_json::json!(3000)),
            ..record("2026-05-17", "audio", "speech")
        },
        MiniMaxBillingRecord {
            consume_token: Some(serde_json::json!(4000)),
            status: Some(serde_json::json!(0)),
            ..record("2026-05-17", "video", "video")
        },
    ];
    let now = Utc.with_ymd_and_hms(2026, 5, 17, 12, 0, 0).unwrap();
    let summary = aggregate_billing(&records, now);
    assert_eq!(summary.today_tokens, 4000);
    assert_eq!(summary.last_30_days_tokens, 4000);
    assert_eq!(summary.top_methods.len(), 2);
    assert_eq!(summary.top_methods[0].name, "audio");
    assert_eq!(summary.top_methods[0].tokens, 3000);
    assert_eq!(summary.top_methods[1].name, "chat");
    assert_eq!(summary.top_methods[1].tokens, 1000);
}

#[tokio::test]
async fn a_selected_cookie_account_never_falls_back_to_keys_or_browsers() {
    for mode in [SourceMode::Auto, SourceMode::Web] {
        let ctx = FetchContext {
            source_mode: mode,
            token_account_kind: Some(crate::core::TokenAccountKind::Cookie),
            api_key: Some("sk-cp-fixture".to_string()),
            ..FetchContext::default()
        };
        let result = MiniMaxProvider::new().fetch_usage(&ctx).await;
        assert!(
            matches!(result, Err(ProviderError::NoCookies)),
            "{mode:?}: {result:?}"
        );
    }
}

#[test]
fn a_selected_cookie_account_drops_the_saved_key_and_uses_web() {
    let settings = crate::settings::Settings::default();
    let mut api_keys = crate::settings::ApiKeys::default();
    api_keys.set("minimax", "sk-cp-saved", None);
    let account = crate::core::TokenAccount::new("work", "HERTZ-SESSION=work-cookie");
    let ctx = crate::providers::build_fetch_context(
        ProviderId::MiniMax,
        &settings,
        &crate::settings::ManualCookies::default(),
        &api_keys,
        Some(&account),
    );
    assert_eq!(ctx.source_mode, SourceMode::Web);
    assert_eq!(ctx.api_key, None);
    assert!(
        ctx.manual_cookie_header
            .as_deref()
            .is_some_and(|header| header.contains("work-cookie")),
        "{:?}",
        ctx.manual_cookie_header
    );
}

#[test]
fn automatic_restores_minimax_api_key() {
    let mut settings = crate::settings::Settings::default();
    settings.set_cookie_source(ProviderId::MiniMax, "auto");
    let mut api_keys = crate::settings::ApiKeys::default();
    api_keys.set("minimax", "sk-cp-saved", None);
    let mut data = crate::core::ProviderAccountData::new();
    data.add_account(crate::core::TokenAccount::new(
        "work",
        "HERTZ-SESSION=work-cookie",
    ));
    let selected = settings.selected_token_account(ProviderId::MiniMax, Some(&data));
    assert!(selected.is_none());
    let ctx = crate::providers::build_fetch_context(
        ProviderId::MiniMax,
        &settings,
        &crate::settings::ManualCookies::default(),
        &api_keys,
        selected,
    );
    assert_eq!(ctx.api_key.as_deref(), Some("sk-cp-saved"));
    assert!(ctx.token_account_kind.is_none());
}

#[test]
fn a_saved_key_beats_the_environment_key_on_the_legacy_path() {
    assert_eq!(
        legacy_api_key(Some(" sk-saved "), Some("sk-env".into())).as_deref(),
        Some("sk-saved")
    );
    assert_eq!(
        legacy_api_key(Some("  "), Some("sk-env".into())).as_deref(),
        Some("sk-env")
    );
    assert_eq!(legacy_api_key(None, None), None);
}

fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    move |name: &str| {
        pairs
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| (*value).to_string())
    }
}

#[test]
fn env_cookie_reads_either_name_and_strips_the_cookie_label() {
    let synthetic = Some("HERTZ-SESSION=synthetic; GroupID=12345".to_string());
    assert_eq!(
        env_cookie(env_of(&[(
            "MINIMAX_COOKIE",
            "Cookie: HERTZ-SESSION=synthetic; GroupID=12345"
        )])),
        synthetic
    );
    assert_eq!(
        env_cookie(env_of(&[(
            "MINIMAX_COOKIE_HEADER",
            "Cookie: HERTZ-SESSION=synthetic; GroupID=12345"
        )])),
        synthetic
    );
}

#[test]
fn env_cookie_unquotes_one_matching_pair() {
    assert_eq!(
        env_cookie(env_of(&[("MINIMAX_COOKIE", "\"HERTZ-SESSION=synthetic\"")])).as_deref(),
        Some("HERTZ-SESSION=synthetic")
    );
    assert_eq!(
        env_cookie(env_of(&[(
            "MINIMAX_COOKIE_HEADER",
            "'HERTZ-SESSION=synthetic'"
        )]))
        .as_deref(),
        Some("HERTZ-SESSION=synthetic")
    );
}

#[test]
fn env_cookie_counts_a_lone_quote_as_empty() {
    for raw in ["\"", "'", " \" ", " ' "] {
        assert_eq!(
            env_cookie(env_of(&[
                ("MINIMAX_COOKIE", raw),
                ("MINIMAX_COOKIE_HEADER", "HERTZ-SESSION=second"),
            ]))
            .as_deref(),
            Some("HERTZ-SESSION=second"),
            "{raw:?}"
        );
        assert_eq!(env_cookie(env_of(&[("MINIMAX_COOKIE", raw)])), None);
    }
}

#[test]
fn environment_key_loses_one_quote_pair() {
    for (raw, expected) in [
        ("sk-test", Some("sk-test")),
        ("\"sk-test\"", Some("sk-test")),
        ("'sk-test'", Some("sk-test")),
        ("  'sk-test'  ", Some("sk-test")),
        ("\"'sk-test'\"", Some("'sk-test'")),
        ("\"", None),
        ("'", None),
        ("", None),
    ] {
        let pairs = [("MINIMAX_API_KEY", raw)];
        let key = remains_api::env_minimax_key(env_of(&pairs));
        assert_eq!(key.as_deref(), expected, "{raw:?}");
        let env = pairs
            .map(|(name, value)| (name.to_string(), value.to_string()))
            .into();
        let modes = MiniMaxProvider::new().env_auth_modes(
            &env,
            EnvAuthConfig {
                api_region: None,
                cookie_source: "auto",
            },
        );
        assert_eq!(modes.contains(&"api_key"), expected.is_some(), "{raw:?}");
    }
}

#[test]
fn env_cookie_prefers_the_cookie_name_and_skips_empty_values() {
    assert_eq!(
        env_cookie(env_of(&[
            ("MINIMAX_COOKIE", "HERTZ-SESSION=first"),
            ("MINIMAX_COOKIE_HEADER", "HERTZ-SESSION=second"),
        ]))
        .as_deref(),
        Some("HERTZ-SESSION=first")
    );
    assert_eq!(
        env_cookie(env_of(&[
            ("MINIMAX_COOKIE", "   "),
            ("MINIMAX_COOKIE_HEADER", "Cookie:  "),
        ])),
        None
    );
    assert_eq!(
        env_cookie(env_of(&[
            ("MINIMAX_COOKIE", "  "),
            ("MINIMAX_COOKIE_HEADER", "HERTZ-SESSION=second"),
        ]))
        .as_deref(),
        Some("HERTZ-SESSION=second")
    );
}

#[test]
fn env_session_cookie_applies_only_to_the_auto_source() {
    let ctx = FetchContext::default();
    let env = [("MINIMAX_COOKIE", "HERTZ-SESSION=synthetic")];
    let got = |source: &'static str| env_session_cookie(&ctx, env_of(&env), || source.to_string());
    assert_eq!(got("auto").as_deref(), Some("HERTZ-SESSION=synthetic"));
    assert_eq!(got("manual"), None);
    assert_eq!(got("off"), None);
}

#[test]
fn env_session_cookie_yields_to_any_other_cookie_choice() {
    let env = [("MINIMAX_COOKIE", "HERTZ-SESSION=synthetic")];
    let stored = FetchContext {
        manual_cookie_header: Some("HERTZ-SESSION=stored".to_string()),
        ..FetchContext::default()
    };
    let missing = FetchContext {
        manual_cookie_missing: true,
        ..FetchContext::default()
    };
    let account = FetchContext {
        token_account_kind: Some(crate::core::TokenAccountKind::Cookie),
        ..FetchContext::default()
    };
    let isolated = FetchContext {
        token_account_isolated: true,
        ..FetchContext::default()
    };
    for ctx in [stored, missing, account, isolated] {
        assert_eq!(
            env_session_cookie(&ctx, env_of(&env), || "auto".to_string()),
            None,
            "{ctx:?}"
        );
    }
}

#[test]
fn env_session_cookie_does_not_read_the_source_without_an_env_cookie() {
    let ctx = FetchContext::default();
    let got = env_session_cookie(&ctx, env_of(&[]), || {
        panic!("the cookie source was read with no environment cookie")
    });
    assert_eq!(got, None);
}

#[test]
fn env_auth_modes_minimax_cookie_needs_auto_source() {
    let provider = MiniMaxProvider::new();
    let env =
        std::collections::HashMap::from([("MINIMAX_COOKIE".to_string(), "fixture".to_string())]);
    assert_eq!(
        provider.env_auth_modes(
            &env,
            EnvAuthConfig {
                api_region: None,
                cookie_source: "auto",
            },
        ),
        vec!["manual_cookie"]
    );
    assert!(
        provider
            .env_auth_modes(
                &env,
                EnvAuthConfig {
                    api_region: None,
                    cookie_source: "manual",
                },
            )
            .is_empty()
    );
}
