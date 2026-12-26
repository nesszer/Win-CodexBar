use super::{
    ClaudeWebApiFetcher, Organization, UsageWindow, classify_web_http_error, cookie_value,
    describe_json_body_shape, is_cookie_authentication_failure, select_organization,
};
use crate::core::{CostSnapshot, ProviderError, UsageSnapshot};
use reqwest::StatusCode;
use reqwest::header;
use std::sync::{Mutex, OnceLock};

fn env_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

#[test]
fn keeps_utilization_in_percent_units() {
    // 1.0 is a 1% session, not a full quota.
    for utilization in [0.23, 1.0, 23.0] {
        let window = UsageWindow {
            utilization: Some(utilization),
            resets_at: None,
        };

        let rate = ClaudeWebApiFetcher::new().to_rate_window(&window, Some(300));

        assert!(
            (rate.used_percent - utilization).abs() < f64::EPSILON,
            "session was {}, expected {utilization}% (not 100%)",
            rate.used_percent
        );
    }
}

#[test]
fn null_five_hour_session_is_informational_placeholder() {
    let placeholder = crate::core::RateWindow::no_active_session();
    assert!(placeholder.is_informational);
    assert_eq!(placeholder.window_minutes, Some(300));
    assert!((placeholder.used_percent - 0.0).abs() < f64::EPSILON);
    assert_eq!(
        placeholder.reset_description.as_deref(),
        Some("No active 5h session")
    );

    // Real idle session (object present at 0%) stays unflagged.
    let idle = ClaudeWebApiFetcher::new().to_rate_window(
        &UsageWindow {
            utilization: Some(0.0),
            resets_at: None,
        },
        Some(300),
    );
    assert!(!idle.is_informational);
}

#[test]
fn labels_max_5x_and_20x_plans() {
    assert_eq!(
        crate::providers::claude::claude_plan_label("default_claude_max_5x").as_deref(),
        Some("Claude Max 5x")
    );
    assert_eq!(
        crate::providers::claude::claude_plan_label("v2_default_claude_max_20x").as_deref(),
        Some("Claude Max 20x")
    );
}

#[test]
fn tier_ids_map_to_branded_plans_and_never_leak_raw() {
    let label = |tier| crate::providers::claude::claude_plan_label(tier);
    assert_eq!(label("default_claude_pro").as_deref(), Some("Claude Pro"));
    assert_eq!(label("pro").as_deref(), Some("Claude Pro"));
    assert_eq!(label("max").as_deref(), Some("Claude Max"));
    assert_eq!(label("default_claude_max").as_deref(), Some("Claude Max"));
    assert_eq!(label("team").as_deref(), Some("Claude Team"));
    assert_eq!(label("enterprise").as_deref(), Some("Claude Enterprise"));
    assert_eq!(label("free").as_deref(), Some("Claude Free"));
    assert_eq!(label("default_claude_ai"), None);
    assert_eq!(label(""), None);
}

#[test]
fn resolves_session_key_from_env_vars() {
    let _guard = env_lock().lock().expect("env lock");
    // (CLAUDE_AI_SESSION_KEY, CLAUDE_WEB_SESSION_KEY, resolved key)
    let rows = [
        (Some("sk-ant-primary"), "sk-ant-secondary", "sk-ant-primary"),
        (
            None,
            "sessionKey=sk-ant-cookie-format",
            "sk-ant-cookie-format",
        ),
    ];
    for (primary, secondary, expected) in rows {
        // SAFETY: env_lock() held for this whole test, so set_var/remove_var
        // cannot race another thread's environment access.
        unsafe {
            std::env::remove_var("CLAUDE_AI_SESSION_KEY");
            std::env::remove_var("CLAUDE_WEB_SESSION_KEY");
            if let Some(primary) = primary {
                std::env::set_var("CLAUDE_AI_SESSION_KEY", primary);
            }
            std::env::set_var("CLAUDE_WEB_SESSION_KEY", secondary);
        }

        let session_key = ClaudeWebApiFetcher::resolve_session_key_from_env();

        assert_eq!(session_key.as_deref(), Some(expected));
    }

    // SAFETY: cleanup while still holding the env_lock() guard.
    unsafe {
        std::env::remove_var("CLAUDE_AI_SESSION_KEY");
        std::env::remove_var("CLAUDE_WEB_SESSION_KEY");
    }
}

#[test]
fn auto_with_an_empty_manual_cookie_source_starts_at_oauth() {
    let _guard = env_lock().lock().expect("env lock");
    let mut server = mockito::Server::new();
    let web = server.mock("GET", mockito::Matcher::Any).expect(0).create();
    let mut provider = crate::providers::claude::ClaudeProvider::new();
    provider.web_fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let ctx = crate::core::FetchContext {
        manual_cookie_missing: true,
        ..Default::default()
    };
    let mut failures = Vec::new();
    // A session key is read before any cached cookie or browser.
    // SAFETY: env_lock() held for this whole test, so set_var/remove_var
    // cannot race another thread's environment access.
    unsafe { std::env::set_var("CLAUDE_AI_SESSION_KEY", "sk-ant-unused") };
    let result = tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(provider.fetch_auto_before_oauth(&ctx, &mut failures));
    // SAFETY: cleanup while still holding the env_lock() guard.
    unsafe { std::env::remove_var("CLAUDE_AI_SESSION_KEY") };

    assert!(matches!(result, Ok(None)));
    assert!(failures.is_empty(), "{failures:?}");
    web.assert();
}

#[test]
fn build_headers_include_required_browser_context() {
    let headers = ClaudeWebApiFetcher::build_headers("sessionKey=sk-ant-cookie-format");

    for (name, value) in [
        (header::COOKIE.as_str(), "sessionKey=sk-ant-cookie-format"),
        (header::ACCEPT.as_str(), "application/json"),
        (header::ORIGIN.as_str(), "https://claude.ai"),
        (header::REFERER.as_str(), "https://claude.ai/settings/usage"),
        ("anthropic-client-platform", "web_claude_ai"),
    ] {
        assert_eq!(
            headers.get(name).and_then(|value| value.to_str().ok()),
            Some(value),
            "{name}"
        );
    }
    assert!(headers.contains_key(header::USER_AGENT));
}

#[test]
fn stale_cookie_recovery_retries_only_after_authentication_failure() {
    assert!(is_cookie_authentication_failure(
        &ProviderError::AuthRequired
    ));
    assert!(!is_cookie_authentication_failure(&ProviderError::Timeout));
    assert!(!is_cookie_authentication_failure(&ProviderError::Other(
        "Failed to get organizations: 503 Service Unavailable".to_string(),
    )));
    assert!(!is_cookie_authentication_failure(&classify_web_http_error(
        "organizations",
        StatusCode::FORBIDDEN,
        &header::HeaderMap::new(),
        b"Just a moment...",
    )));
}

#[test]
fn malformed_response_shape_does_not_echo_body_contents() {
    let shape = describe_json_body_shape(
        "sessionKey=secret-session-token",
        Some("text/html; charset=utf-8"),
    );

    assert_eq!(
        shape,
        "content_type=text/html; charset=utf-8, body_len=31, body_kind=non-json"
    );
    assert!(!shape.contains("secret-session-token"));

    let object_shape =
        describe_json_body_shape(r#"{"z":"secret-value","a":true}"#, Some("application/json"));
    assert_eq!(
        object_shape,
        "content_type=application/json, body_len=29, json_keys=[a, z]"
    );
    assert!(!object_shape.contains("secret-value"));
}

#[test]
fn extracts_last_active_org_from_cookie_header() {
    let org = cookie_value(
        "foo=bar; sessionKey=sk-ant-session; lastActiveOrg=org-123; other=value",
        "lastActiveOrg",
    );

    assert_eq!(org.as_deref(), Some("org-123"));
}

#[test]
fn parses_design_and_routines_aliases_preferring_the_named_key() {
    let rows = [
        (
            r#"{
                    "five_hour": { "utilization": 0.1 },
                    "seven_day_omelette": { "utilization": 26 },
                    "seven_day_cowork": { "utilization": 11 }
                }"#,
            26.0,
            11.0,
        ),
        (
            r#"{
                    "seven_day_design": { "utilization": 31 },
                    "seven_day_omelette": { "utilization": 26 },
                    "seven_day_routines": { "utilization": 19 },
                    "seven_day_cowork": { "utilization": 11 }
                }"#,
            31.0,
            19.0,
        ),
    ];
    let fetcher = ClaudeWebApiFetcher::new();
    for (json, design_percent, routines_percent) in rows {
        let usage: super::UsageResponse = serde_json::from_str(json).unwrap();
        let design = usage
            .seven_day_design
            .as_ref()
            .map(|w| fetcher.to_rate_window(w, Some(10080)))
            .expect("design window");
        let routines = usage
            .seven_day_routines
            .as_ref()
            .map(|w| fetcher.to_rate_window(w, Some(10080)))
            .expect("routines window");

        assert!((design.used_percent - design_percent).abs() < f64::EPSILON);
        assert!((routines.used_percent - routines_percent).abs() < f64::EPSILON);
    }
}

#[test]
fn maps_scoped_weekly_limits_even_when_inactive() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
                "limits": [{
                    "kind": "weekly_scoped",
                    "group": "weekly",
                    "percent": 7,
                    "resets_at": "2026-07-16T10:00:00Z",
                    "scope": {"model": {"id": null, "display_name": "Fable"}},
                    "is_active": false
                }]
            }"#,
    )
    .unwrap();

    let windows = super::super::scoped_weekly::scoped_weekly_windows(&usage.limits);
    assert_eq!(windows.len(), 1);
    assert_eq!(windows[0].id, "claude-weekly-scoped-fable");
    assert_eq!(windows[0].title, "Fable only");
}

#[test]
fn malformed_and_boolean_limit_entries_keep_model_scoped_siblings() {
    // Upstream #4614: a field of the wrong type reads as missing, a JSON Boolean is
    // never a percentage, and a non-object entry is skipped.
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
                "limits": [
                    7,
                    {"kind": "weekly_scoped", "group": "weekly", "percent": false,
                     "scope": {"model": {"id": "bool-percent", "display_name": "Bool"}}},
                    {"kind": "weekly_scoped", "group": "weekly", "percent": 9,
                     "scope": {"model": {"id": ["not", "a", "string"], "display_name": "Odd"}}},
                    {"kind": "weekly_scoped", "group": "weekly", "percent": 21,
                     "resets_at": "2026-07-16T10:00:00Z",
                     "scope": {"model": {"id": "fable", "display_name": "Fable"}}}
                ]
            }"#,
    )
    .unwrap();

    let windows = super::super::scoped_weekly::scoped_weekly_windows(&usage.limits);
    let ids: Vec<&str> = windows.iter().map(|window| window.id.as_str()).collect();
    assert_eq!(
        ids,
        vec!["claude-weekly-scoped-odd", "claude-weekly-scoped-fable"]
    );
    assert_eq!(windows[1].window.used_percent, 21.0);
}

#[test]
fn non_array_limits_value_reads_as_no_limits() {
    let usage: super::UsageResponse =
        serde_json::from_str(r#"{"limits": {"kind": "weekly_scoped"}}"#).unwrap();
    assert!(usage.limits.is_empty());
}

#[test]
fn parses_oauth_apps_window_and_embedded_extra_usage() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
                "five_hour": { "utilization": 0.1 },
                "seven_day_oauth_apps": { "utilization": 42 },
                "extra_usage": {
                    "is_enabled": true,
                    "monthly_credit_limit": 2000,
                    "used_credits": 550,
                    "currency": "USD"
                }
            }"#,
    )
    .unwrap();

    let fetcher = ClaudeWebApiFetcher::new();
    let oauth_apps = usage
        .seven_day_oauth_apps
        .as_ref()
        .map(|w| fetcher.to_rate_window(w, Some(10080)))
        .expect("oauth apps window");
    let extra = usage.extra_usage.expect("extra usage");

    assert!((oauth_apps.used_percent - 42.0).abs() < f64::EPSILON);
    assert_eq!(extra.is_enabled, Some(true));
    assert_eq!(extra.monthly_credit_limit, Some(2000.0));
    assert_eq!(extra.used_credits, Some(550.0));
}

#[test]
fn issue_279_session_limits_win_over_stale_five_hour_after_rollover() {
    // Right after a 5h window rollover the legacy five_hour.utilization
    // can transiently report 1.0 (normalizes to 100%) even though
    // claude.ai shows only 5% for the fresh window. The limits[] entry
    // (kind=="session") carries the true value and must win.
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
                "five_hour": {"utilization": 1.0, "resets_at": "2026-08-13T12:49:59.578826Z"},
                "seven_day": {"utilization": 0.01, "resets_at": "2026-07-26T22:59:59Z"},
                "limits": [
                    {
                        "kind": "session",
                        "group": "session",
                        "percent": 5,
                        "resets_at": "2026-08-13T12:49:59.578826Z"
                    },
                    {
                        "kind": "weekly_all",
                        "group": "weekly",
                        "percent": 1,
                        "resets_at": "2026-07-26T22:59:59Z"
                    }
                ]
            }"#,
    )
    .expect("issue 279 body");

    let fetcher = ClaudeWebApiFetcher::new();
    let (primary, secondary, _) = fetcher.build_rate_windows(&usage);

    // Primary session must be 5%, not the stale 100%.
    assert!(
        (primary.used_percent - 5.0).abs() < f64::EPSILON,
        "primary was {}, expected 5% (not 100%)",
        primary.used_percent
    );
    assert!((primary.used_percent - 100.0).abs() > 1.0);
    assert_eq!(primary.window_minutes, Some(300));
    assert!(primary.resets_at.is_some());

    // Weekly lane is unaffected (still prefers limits weekly_all).
    let weekly = secondary.expect("weekly");
    assert!((weekly.used_percent - 1.0).abs() < f64::EPSILON);
}

#[test]
fn session_falls_back_to_legacy_five_hour_without_limits_entry() {
    // When no limits[] session entry exists, the legacy five_hour field
    // is still the source of truth (backwards compatible).
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
                "five_hour": {"utilization": 10.0, "resets_at": "2026-08-13T12:49:59Z"}
            }"#,
    )
    .expect("legacy-only body");

    let fetcher = ClaudeWebApiFetcher::new();
    let (primary, _, _) = fetcher.build_rate_windows(&usage);

    assert!((primary.used_percent - 10.0).abs() < f64::EPSILON);
    assert_eq!(primary.window_minutes, Some(300));
}

#[test]
fn parse_prepaid_balance_converts_cents_to_dollars() {
    let balance = super::parse_prepaid_balance(r#"{"amount": 2550, "currency": "usd"}"#)
        .expect("prepaid balance");
    assert!((balance.amount_dollars - 25.5).abs() < f64::EPSILON);
    assert_eq!(balance.currency_code, "USD");
}

#[test]
fn parse_prepaid_balance_rejects_negative_or_non_finite() {
    assert!(super::parse_prepaid_balance(r#"{"amount": -1, "currency": "USD"}"#).is_none());
    assert!(super::parse_prepaid_balance(r#"{"amount": 10, "currency": "  "}"#).is_none());
}

#[test]
fn apply_prepaid_balance_attaches_to_same_currency_cost() {
    let existing = crate::core::CostSnapshot::new(1.0, "USD", "Monthly").with_limit(20.0);
    let balance = super::PrepaidBalance {
        amount_dollars: 12.34,
        currency_code: "USD".into(),
    };
    let cost = super::apply_prepaid_balance(balance, Some(existing));
    assert_eq!(cost.balance, Some(12.34));
    assert!((cost.used - 1.0).abs() < f64::EPSILON);
    assert_eq!(cost.limit, Some(20.0));
    assert_eq!(cost.period, "Monthly");
}

#[test]
fn apply_prepaid_balance_creates_extra_usage_when_missing_or_mismatch() {
    let balance = super::PrepaidBalance {
        amount_dollars: 5.0,
        currency_code: "USD".into(),
    };
    let created = super::apply_prepaid_balance(balance.clone(), None);
    assert_eq!(created.balance, Some(5.0));
    assert_eq!(created.period, "Extra usage");
    assert!((created.used - 0.0).abs() < f64::EPSILON);

    let eur = crate::core::CostSnapshot::new(2.0, "EUR", "Monthly");
    let replaced = super::apply_prepaid_balance(balance, Some(eur));
    assert_eq!(replaced.currency_code, "USD");
    assert_eq!(replaced.period, "Extra usage");
    assert_eq!(replaced.balance, Some(5.0));
}

#[test]
fn web_extras_order_oauth_scoped_then_routines() {
    use crate::core::{NamedRateWindow, RateWindow, UsageSnapshot};

    let mut snapshot = UsageSnapshot::new(RateWindow::new(10.0));
    super::append_web_extra_windows(
        &mut snapshot,
        Some(RateWindow::new(1.0)),
        vec![NamedRateWindow::new(
            "claude-weekly-scoped-fable",
            "Fable only",
            RateWindow::new(2.0),
        )],
        Some(RateWindow::new(3.0)),
    );

    let ids: Vec<&str> = snapshot
        .extra_rate_windows
        .iter()
        .map(|w| w.id.as_str())
        .collect();
    assert_eq!(
        ids,
        vec![
            "claude-oauth-apps",
            "claude-weekly-scoped-fable",
            "claude-routines"
        ]
    );
}

#[test]
fn web_cloud_credits_block_becomes_display_row_and_leaves_windows_alone() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
            "five_hour": { "utilization": 10.0 },
            "iguana_necktie": {
                "limit_dollars": 20.0,
                "used_dollars": 8.0,
                "remaining_dollars": 12.0,
                "resets_at": "2099-01-01T00:00:00Z"
            }
        }"#,
    )
    .unwrap();

    let row = super::cloud_credits_row(&usage, chrono::Utc::now()).expect("cloud credits row");
    assert_eq!(row.title(), "Cloud credits");
    assert_eq!(row.value(), "$12.00 of $20.00 remaining");
    assert_eq!(row.secondary_value(), Some("Expires 2099-01-01"));
    assert!(usage.extra_usage.is_none());
    assert!(usage.seven_day.is_none());
}

#[test]
fn web_response_without_valid_cloud_credits_yields_no_row() {
    let absent: super::UsageResponse =
        serde_json::from_str(r#"{"five_hour": {"utilization": 1.0}}"#).unwrap();
    assert!(super::cloud_credits_row(&absent, chrono::Utc::now()).is_none());

    let malformed: super::UsageResponse =
        serde_json::from_str(r#"{"iguana_necktie": {"remaining_dollars": 5.0}}"#).unwrap();
    assert!(super::cloud_credits_row(&malformed, chrono::Utc::now()).is_none());
}

#[test]
fn web_weekly_product_shares_ride_beside_the_weekly_window_only() {
    let fetcher = ClaudeWebApiFetcher::new();
    let breakdown = r#""seven_day_breakdown": {"rows": [
        {"key": "claude_code", "display_name": "Claude Code", "percent": 96},
        {"key": "chat", "display_name": "Chats", "percent": 4}
    ]}"#;

    let with_weekly: super::UsageResponse = serde_json::from_str(&format!(
        r#"{{"five_hour": {{"utilization": 7.0}}, "seven_day": {{"utilization": 71.0}}, {breakdown}}}"#
    ))
    .unwrap();
    let (snapshot, _) = fetcher.build_usage_and_cost(&with_weekly, None);
    assert!(snapshot.secondary.is_some());
    let rows = super::weekly_breakdown_rows(&with_weekly, &snapshot);
    assert_eq!(
        rows.iter().map(|row| row.value()).collect::<Vec<_>>(),
        ["96%", "4%"]
    );

    let without_weekly: super::UsageResponse = serde_json::from_str(&format!(
        r#"{{"five_hour": {{"utilization": 7.0}}, {breakdown}}}"#
    ))
    .unwrap();
    let (snapshot, _) = fetcher.build_usage_and_cost(&without_weekly, None);
    assert!(snapshot.secondary.is_none());
    assert!(super::weekly_breakdown_rows(&without_weekly, &snapshot).is_empty());
}

/// Upstream #4914: a weekly-only web answer shows only its weekly rows.
#[test]
fn weekly_only_web_response_hides_the_missing_session_row() {
    let fetcher = ClaudeWebApiFetcher::new();
    for json in [
        r#"{"five_hour": null, "seven_day": {"utilization": 30}}"#,
        r#"{"five_hour": null, "seven_day_oauth_apps": {"utilization": 30}}"#,
        r#"{"five_hour": null, "seven_day_opus": {"utilization": 30}}"#,
        r#"{"five_hour": null, "limits": [{"kind": "weekly_scoped", "group": "weekly",
            "percent": 30, "scope": {"model": {"id": "fable", "display_name": "Fable"}}}]}"#,
    ] {
        let usage: super::UsageResponse = serde_json::from_str(json).unwrap();
        let (snapshot, _) = fetcher.build_usage_and_cost(&usage, None);
        assert!(snapshot.primary.is_informational, "{json}");
        assert!(snapshot.primary.hidden_on_card, "{json}");
    }

    let routines_only: super::UsageResponse =
        serde_json::from_str(r#"{"seven_day_routines": {"utilization": 30}}"#).unwrap();
    let (snapshot, _) = fetcher.build_usage_and_cost(&routines_only, None);
    assert!(snapshot.primary.is_informational);
    assert!(!snapshot.primary.hidden_on_card);
}

/// A weekly lane without `utilization` converts to 0% but reports nothing, so
/// it does not stand in for the missing session; an explicit 0 does.
#[test]
fn unreported_weekly_utilization_keeps_the_session_row() {
    let fetcher = ClaudeWebApiFetcher::new();
    for (json, hidden) in [
        (r#"{"five_hour": null, "seven_day": {}}"#, false),
        (
            r#"{"five_hour": null, "seven_day": {"utilization": 0}}"#,
            true,
        ),
        (r#"{"five_hour": null, "seven_day_opus": {}}"#, false),
        (
            r#"{"five_hour": null, "seven_day_opus": {"utilization": 0}}"#,
            true,
        ),
        (r#"{"five_hour": null, "seven_day_oauth_apps": {}}"#, false),
        (
            r#"{"five_hour": null, "seven_day_oauth_apps": {"utilization": 0}}"#,
            true,
        ),
        (
            r#"{"five_hour": null, "seven_day": {}, "seven_day_opus": {"utilization": 0}}"#,
            true,
        ),
    ] {
        let usage: super::UsageResponse = serde_json::from_str(json).unwrap();
        let (snapshot, _) = fetcher.build_usage_and_cost(&usage, None);
        assert!(snapshot.primary.is_informational, "{json}");
        assert_eq!(snapshot.primary.hidden_on_card, hidden, "{json}");
        // Other consumers still see the converted lanes as before.
        if let Some(secondary) = snapshot.secondary.as_ref() {
            assert!(secondary.usage_known(), "{json}");
        }
    }
}

#[test]
fn spend_only_web_response_projects_capped_spend_into_one_meter() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
            "extra_usage": {
                "is_enabled": true,
                "monthly_credit_limit": 5000,
                "used_credits": 1234,
                "currency": "USD"
            }
        }"#,
    )
    .unwrap();

    let fetcher = ClaudeWebApiFetcher::new();
    let (snapshot, cost) = fetcher.build_usage_and_cost(&usage, usage.extra_usage.clone());
    let cost = cost.expect("capped spend cost");

    assert!(!snapshot.primary.is_informational);
    assert!((snapshot.primary.used_percent - 24.68).abs() < 0.01);
    assert_eq!(snapshot.primary_label.as_deref(), Some("Monthly"));
    assert!(snapshot.secondary.is_none());
    assert!(snapshot.extra_rate_windows.is_empty());
    assert!(cost.folded_into_primary);
    assert_eq!(cost.limit, Some(50.0));
    assert!((cost.used - 12.34).abs() < f64::EPSILON);
}

/// Upstream #4989: a Daily Routines lane does not keep a capped spend-only
/// account off the monthly meter.
#[test]
fn spend_only_web_response_with_routines_projects_the_cap() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
            "seven_day_routines": { "utilization": 30 },
            "extra_usage": {
                "is_enabled": true,
                "monthly_credit_limit": 5000,
                "used_credits": 2400,
                "currency": "USD"
            }
        }"#,
    )
    .unwrap();

    let fetcher = ClaudeWebApiFetcher::new();
    let (snapshot, cost) = fetcher.build_usage_and_cost(&usage, usage.extra_usage.clone());
    let cost = cost.expect("capped spend cost");

    assert!(!snapshot.primary.is_informational);
    assert!((snapshot.primary.used_percent - 48.0).abs() < 0.01);
    assert_eq!(snapshot.primary_label.as_deref(), Some("Monthly"));
    let ids: Vec<_> = snapshot
        .extra_rate_windows
        .iter()
        .map(|window| window.id.as_str())
        .collect();
    assert_eq!(ids, ["claude-routines"]);
    assert!(cost.folded_into_primary);
}

#[test]
fn quota_web_response_keeps_session_and_unfolded_cost() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
            "five_hour": { "utilization": 10 },
            "extra_usage": {
                "is_enabled": true,
                "monthly_credit_limit": 2000,
                "used_credits": 550,
                "currency": "USD"
            }
        }"#,
    )
    .unwrap();

    let fetcher = ClaudeWebApiFetcher::new();
    let (snapshot, cost) = fetcher.build_usage_and_cost(&usage, usage.extra_usage.clone());
    let cost = cost.expect("quota cost");

    assert!((snapshot.primary.used_percent - 10.0).abs() < f64::EPSILON);
    assert!(snapshot.primary_label.is_none());
    assert!(!cost.folded_into_primary);
    assert_eq!(cost.limit, Some(20.0));
}

#[test]
fn disabled_extra_usage_web_response_has_no_meter_or_cost() {
    let usage: super::UsageResponse = serde_json::from_str(
        r#"{
            "extra_usage": {
                "is_enabled": false,
                "monthly_credit_limit": 5000,
                "used_credits": 1234,
                "currency": "USD"
            }
        }"#,
    )
    .unwrap();

    let fetcher = ClaudeWebApiFetcher::new();
    let (snapshot, cost) = fetcher.build_usage_and_cost(&usage, usage.extra_usage.clone());

    assert!(cost.is_none());
    assert!(snapshot.primary.is_informational);
    assert!(snapshot.primary_label.is_none());
}

/// Build the usage snapshot the way `fetch_with_cookie_header` does, with the
/// optional prepaid balance applied before the availability decision.
fn web_snapshot_for(
    json: &str,
    prepaid: Option<super::PrepaidBalance>,
) -> (UsageSnapshot, Option<CostSnapshot>) {
    let usage: super::UsageResponse = serde_json::from_str(json).unwrap();
    let fetcher = ClaudeWebApiFetcher::new();
    let (mut snapshot, mut cost) = fetcher.build_usage_and_cost(&usage, usage.extra_usage.clone());
    if let Some(balance) = prepaid {
        cost = Some(super::apply_prepaid_balance(balance, cost));
    }
    super::mark_limits_unavailable_without_quota(&mut snapshot, cost.as_ref());
    (snapshot, cost)
}

#[test]
fn null_quota_web_answer_reports_limits_unavailable() {
    let (snapshot, cost) = web_snapshot_for(r#"{"five_hour":null,"seven_day":null}"#, None);

    assert!(cost.is_none());
    assert!(snapshot.primary.is_informational);
    assert!(snapshot.primary.is_placeholder);
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("Limits not available")
    );
    assert!(snapshot.secondary.is_none());
    assert!(snapshot.model_specific.is_none());
    assert!(snapshot.tertiary.is_none());
    assert!(snapshot.extra_rate_windows.is_empty());
    assert!(snapshot.primary_label.is_none());
}

#[test]
fn disabled_extra_usage_without_quota_reports_limits_unavailable() {
    let (snapshot, cost) = web_snapshot_for(
        r#"{
            "five_hour": null,
            "seven_day": null,
            "extra_usage": {
                "is_enabled": false,
                "monthly_credit_limit": 5000,
                "used_credits": 1234,
                "currency": "USD"
            }
        }"#,
        None,
    );

    assert!(cost.is_none());
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("Limits not available")
    );
}

#[test]
fn weekly_only_web_answer_keeps_the_no_session_placeholder() {
    let (snapshot, _) = web_snapshot_for(r#"{"seven_day":{"utilization":20}}"#, None);

    assert!(snapshot.primary.is_informational);
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("No active 5h session")
    );
    assert!(snapshot.secondary.is_some());
}

#[test]
fn sonnet_only_web_answer_keeps_its_weekly_lane_available() {
    let (snapshot, _) = web_snapshot_for(
        r#"{"five_hour":null,"seven_day":null,"seven_day_sonnet":{"utilization":37}}"#,
        None,
    );

    let model = snapshot.model_specific.expect("sonnet weekly lane");
    assert!((model.used_percent - 37.0).abs() < f64::EPSILON);
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("No active 5h session")
    );
}

#[test]
fn opus_stays_the_model_lane_when_sonnet_is_also_reported() {
    let (snapshot, _) = web_snapshot_for(
        r#"{"seven_day_opus":{"utilization":11},"seven_day_sonnet":{"utilization":37}}"#,
        None,
    );

    let model = snapshot.model_specific.expect("model lane");
    assert!((model.used_percent - 11.0).abs() < f64::EPSILON);
}

#[test]
fn measured_session_web_answer_stays_available() {
    let (snapshot, _) = web_snapshot_for(r#"{"five_hour":{"utilization":12}}"#, None);

    assert!(!snapshot.primary.is_informational);
    assert!((snapshot.primary.used_percent - 12.0).abs() < f64::EPSILON);
}

#[test]
fn capped_spend_only_web_answer_keeps_the_projected_meter() {
    let (snapshot, cost) = web_snapshot_for(
        r#"{
            "extra_usage": {
                "is_enabled": true,
                "monthly_credit_limit": 5000,
                "used_credits": 1234,
                "currency": "USD"
            }
        }"#,
        None,
    );

    assert!(cost.expect("spend cost").folded_into_primary);
    assert!(!snapshot.primary.is_informational);
    assert_ne!(
        snapshot.primary.reset_description.as_deref(),
        Some("Limits not available")
    );
}

#[test]
fn prepaid_balance_alone_keeps_the_no_session_placeholder() {
    let (snapshot, cost) = web_snapshot_for(
        r#"{"five_hour":null,"seven_day":null}"#,
        Some(super::PrepaidBalance {
            amount_dollars: 4.25,
            currency_code: "USD".to_string(),
        }),
    );

    assert!(cost.is_some(), "balance-only cost stays visible");
    assert_eq!(
        snapshot.primary.reset_description.as_deref(),
        Some("No active 5h session")
    );
}

fn orgs(json: &str) -> Vec<Organization> {
    serde_json::from_str(json).unwrap()
}

#[test]
fn organization_choice_follows_codexbar_chat_then_not_api_only_then_first() {
    // A Console (API) organization listed before the claude.ai one answers 403 on /usage.
    let api_first = orgs(
        r#"[{"uuid": "api", "capabilities": ["api", "api_individual"]},
            {"uuid": "chat", "capabilities": ["chat", "claude_max"]}]"#,
    );
    assert_eq!(select_organization(api_first).as_deref(), Some("chat"));

    let api_only_first = orgs(
        r#"[{"uuid": "api", "capabilities": ["API"]},
            {"uuid": "other", "capabilities": ["raven"]}]"#,
    );
    assert_eq!(
        select_organization(api_only_first).as_deref(),
        Some("other")
    );

    let only_api = orgs(r#"[{"uuid": "api", "capabilities": ["api"]}]"#);
    assert_eq!(select_organization(only_api).as_deref(), Some("api"));

    let no_capabilities = orgs(r#"[{"uuid": "one"}, {"uuid": "two", "capabilities": []}]"#);
    assert_eq!(select_organization(no_capabilities).as_deref(), Some("one"));

    assert_eq!(select_organization(orgs("[]")), None);
}

#[tokio::test]
async fn session_without_last_active_org_reads_the_chat_organization_from_the_organization_list() {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response(
        &mut server,
        "GET",
        "/organizations",
        200,
        r#"[{"uuid": "api-org", "capabilities": ["api"]},
            {"uuid": "chat-org", "capabilities": ["chat"]}]"#,
    )
    .await;
    // The account's own membership order (API organization first) is not consulted.
    let account = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/account",
        200,
        r#"{"memberships": [{"organization": {"uuid": "api-org"}}]}"#,
        0,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let cookie = "sessionKey=sk-ant-fixture-token";
    let headers = ClaudeWebApiFetcher::build_headers(cookie);

    let org = fetcher.get_organization_id(cookie, &headers).await.unwrap();

    assert_eq!(org, "chat-org");
    list.assert_async().await;
    account.assert_async().await;
}

const NO_WINDOWS: &str = r#"{"five_hour":null,"seven_day":null}"#;
const TEAM_WINDOWS: &str = r#"{"five_hour":{"utilization":12.0,"resets_at":null},"seven_day":{"utilization":34.0,"resets_at":null}}"#;
const FREE_AND_TEAM: &str = r#"[{"uuid": "free"}, {"uuid": "team"}]"#;

/// Session percent `fetch_with_cookie_header` reads for a login whose
/// organization list and per-organization usage are mocked.
async fn session_percent(
    cookie: &str,
    list: &str,
    usage: &[(&str, &str)],
    list_hits: usize,
) -> f64 {
    fetch_for_login(cookie, list, usage, list_hits)
        .await
        .primary
        .used_percent
}

/// Usage `fetch_with_cookie_header` reads for a login whose organization list
/// and per-organization usage are mocked. `/account` is not mocked, so the
/// organization comes from the list, which must be asked exactly `list_hits`
/// times.
async fn fetch_for_login(
    cookie: &str,
    list: &str,
    usage: &[(&str, &str)],
    list_hits: usize,
) -> UsageSnapshot {
    let mut server = mockito::Server::new_async().await;
    let list_mock = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        list,
        list_hits,
    )
    .await;
    for (org, body) in usage {
        crate::providers::test_support::mock_response(
            &mut server,
            "GET",
            format!("/organizations/{org}/usage").as_str(),
            200,
            body,
        )
        .await;
    }
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let result = fetcher.fetch_with_cookie_header(cookie).await.unwrap();
    list_mock.assert_async().await;
    result.usage
}

#[tokio::test]
async fn free_plus_team_login_reads_the_team_organization_with_windows() {
    let got = session_percent(
        "sessionKey=sk-ant-fixture-token",
        FREE_AND_TEAM,
        &[("free", NO_WINDOWS), ("team", TEAM_WINDOWS)],
        2,
    )
    .await;

    assert!((got - 12.0).abs() < f64::EPSILON);
}

#[tokio::test]
async fn fallback_probes_at_most_four_other_organizations() {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        r#"[{"uuid": "free"}, {"uuid": "a"}, {"uuid": "b"}, {"uuid": "c"}, {"uuid": "d"}, {"uuid": "team"}]"#,
        2,
    )
    .await;
    let free = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/free/usage",
        200,
        NO_WINDOWS,
        1,
    )
    .await;
    let mut probed = Vec::new();
    for org in ["a", "b", "c", "d"] {
        let path = format!("/organizations/{org}/usage");
        probed.push(
            crate::providers::test_support::mock_response_expect(
                &mut server,
                "GET",
                path.as_str(),
                200,
                NO_WINDOWS,
                1,
            )
            .await,
        );
    }
    // The fifth other organization is past the cap, so it is never asked.
    let team = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/team/usage",
        200,
        TEAM_WINDOWS,
        0,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let result = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token")
        .await
        .unwrap();

    assert!(result.usage.primary.used_percent.abs() < f64::EPSILON);
    list.assert_async().await;
    free.assert_async().await;
    for mock in probed {
        mock.assert_async().await;
    }
    team.assert_async().await;
}

#[tokio::test]
async fn primary_billing_rate_limit_stops_organization_probes() {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        FREE_AND_TEAM,
        1,
    )
    .await;
    let free = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/free/usage",
        200,
        NO_WINDOWS,
        1,
    )
    .await;
    let billing = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/free/overage_spend_limit",
        429,
        "{}",
        1,
    )
    .await;
    let team = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/team/usage",
        200,
        TEAM_WINDOWS,
        0,
    )
    .await;
    // Prepaid credits are not read after a billing 429 (upstream #5444).
    let prepaid = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/free/prepaid/credits",
        200,
        "{}",
        0,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());

    let result = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token")
        .await
        .unwrap();

    assert!(result.usage.primary.used_percent.abs() < f64::EPSILON);
    list.assert_async().await;
    free.assert_async().await;
    billing.assert_async().await;
    team.assert_async().await;
    prepaid.assert_async().await;
}

#[tokio::test]
async fn free_only_login_keeps_the_free_organization_without_windows() {
    let got = session_percent(
        "sessionKey=sk-ant-fixture-token",
        r#"[{"uuid": "free"}]"#,
        &[("free", NO_WINDOWS)],
        2,
    )
    .await;

    assert!(got.abs() < f64::EPSILON);
}

#[tokio::test]
async fn team_listed_first_needs_no_extra_organizations_request() {
    let got = session_percent(
        "sessionKey=sk-ant-fixture-token",
        r#"[{"uuid": "team"}, {"uuid": "free"}]"#,
        &[("team", TEAM_WINDOWS), ("free", NO_WINDOWS)],
        1,
    )
    .await;

    assert!((got - 12.0).abs() < f64::EPSILON);
}

const LIMITS_ONLY: &str = r#"{"five_hour":null,"seven_day":null,"limits":[{"kind":"session","group":"session","percent":7,"resets_at":"2026-08-13T12:49:59Z"}]}"#;

#[tokio::test]
async fn limits_only_first_organization_keeps_its_window() {
    let got = session_percent(
        "sessionKey=sk-ant-fixture-token",
        FREE_AND_TEAM,
        &[("free", LIMITS_ONLY), ("team", TEAM_WINDOWS)],
        1,
    )
    .await;

    assert!((got - 7.0).abs() < f64::EPSILON);
}

#[tokio::test]
async fn limits_only_other_organization_is_a_fallback_candidate() {
    let got = session_percent(
        "sessionKey=sk-ant-fixture-token",
        FREE_AND_TEAM,
        &[("free", NO_WINDOWS), ("team", LIMITS_ONLY)],
        2,
    )
    .await;

    assert!((got - 7.0).abs() < f64::EPSILON);
}

/// Usage bodies whose only window is one the card shows as an extra row.
const EXTRA_ONLY: [&str; 3] = [
    r#"{"seven_day_oauth_apps":{"utilization":30.0,"resets_at":null}}"#,
    r#"{"seven_day_routines":{"utilization":5.0,"resets_at":null}}"#,
    r#"{"limits":[{"kind":"weekly_scoped","group":"weekly","percent":8,"scope":{"model":{"display_name":"Fable"}}}]}"#,
];

#[tokio::test]
async fn extra_window_only_first_organization_keeps_its_window() {
    for body in EXTRA_ONLY {
        let usage = fetch_for_login(
            "sessionKey=sk-ant-fixture-token",
            FREE_AND_TEAM,
            &[("free", body), ("team", TEAM_WINDOWS)],
            1,
        )
        .await;

        assert_eq!(usage.extra_rate_windows.len(), 1, "{body}");
    }
}

#[tokio::test]
async fn extra_window_only_other_organization_is_a_fallback_candidate() {
    for body in EXTRA_ONLY {
        let usage = fetch_for_login(
            "sessionKey=sk-ant-fixture-token",
            FREE_AND_TEAM,
            &[("free", NO_WINDOWS), ("team", body)],
            2,
        )
        .await;

        assert_eq!(usage.extra_rate_windows.len(), 1, "{body}");
    }
}

/// A $50 monthly Extra usage cap with $12.50 spent (cents on the wire).
const SPEND_CAP: &str =
    r#"{"monthly_credit_limit":5000,"used_credits":1250,"currency":"USD","is_enabled":true}"#;

/// Usage read for a login whose organization list, per-organization usage and
/// per-organization Extra usage cap are mocked. The list must be asked exactly
/// `list_hits` times.
async fn fetch_with_caps(
    usage: &[(&str, &str)],
    caps: &[(&str, &str)],
    list_hits: usize,
) -> UsageSnapshot {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        FREE_AND_TEAM,
        list_hits,
    )
    .await;
    for (org, body) in usage {
        crate::providers::test_support::mock_response(
            &mut server,
            "GET",
            format!("/organizations/{org}/usage").as_str(),
            200,
            body,
        )
        .await;
    }
    for (org, body) in caps {
        crate::providers::test_support::mock_response(
            &mut server,
            "GET",
            format!("/organizations/{org}/overage_spend_limit").as_str(),
            200,
            body,
        )
        .await;
    }
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let result = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token")
        .await
        .unwrap();
    list.assert_async().await;
    result.usage
}

#[tokio::test]
async fn spend_only_first_organization_keeps_its_cap() {
    let usage = fetch_with_caps(
        &[("free", NO_WINDOWS), ("team", TEAM_WINDOWS)],
        &[("free", SPEND_CAP)],
        1,
    )
    .await;

    assert!((usage.primary.used_percent - 25.0).abs() < f64::EPSILON);
}

#[tokio::test]
async fn spend_only_other_organization_is_not_a_fallback_candidate() {
    let usage = fetch_with_caps(
        &[("free", NO_WINDOWS), ("team", NO_WINDOWS)],
        &[("team", SPEND_CAP)],
        2,
    )
    .await;

    assert!(usage.primary.used_percent.abs() < f64::EPSILON);
}

#[tokio::test]
async fn last_active_org_cookie_is_not_overridden() {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        FREE_AND_TEAM,
        0,
    )
    .await;
    crate::providers::test_support::mock_response(
        &mut server,
        "GET",
        "/organizations/free/usage",
        200,
        NO_WINDOWS,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let result = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token; lastActiveOrg=free")
        .await
        .unwrap();

    assert!(result.usage.primary.used_percent.abs() < f64::EPSILON);
    list.assert_async().await;
}

const CONSOLE_CAPS: &str = r#"["api", "console_billing"]"#;

#[tokio::test]
async fn api_console_organizations_are_not_fallback_candidates() {
    let mut server = mockito::Server::new_async().await;
    let list_body = format!(
        r#"[{{"uuid": "free"}}, {{"uuid": "c1", "capabilities": {CONSOLE_CAPS}}}, {{"uuid": "c2", "capabilities": {CONSOLE_CAPS}}}, {{"uuid": "c3", "capabilities": {CONSOLE_CAPS}}}, {{"uuid": "c4", "capabilities": {CONSOLE_CAPS}}}, {{"uuid": "team"}}]"#
    );
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        list_body.as_str(),
        2,
    )
    .await;
    let free = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/free/usage",
        200,
        NO_WINDOWS,
        1,
    )
    .await;
    // Console organizations answer 403 on usage and must never be probed.
    let mut consoles = Vec::new();
    for org in ["c1", "c2", "c3", "c4"] {
        let path = format!("/organizations/{org}/usage");
        consoles.push(
            crate::providers::test_support::mock_response_expect(
                &mut server,
                "GET",
                path.as_str(),
                403,
                "{}",
                0,
            )
            .await,
        );
    }
    let team = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/team/usage",
        200,
        TEAM_WINDOWS,
        1,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let result = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token")
        .await
        .unwrap();

    assert!((result.usage.primary.used_percent - 12.0).abs() < f64::EPSILON);
    list.assert_async().await;
    free.assert_async().await;
    for mock in consoles {
        mock.assert_async().await;
    }
    team.assert_async().await;
}

#[tokio::test]
async fn chat_capable_fallback_is_probed_before_non_chat_organizations() {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        r#"[{"uuid": "chat1", "capabilities": ["chat"]}, {"uuid": "n1"}, {"uuid": "n2"},
            {"uuid": "n3"}, {"uuid": "n4"}, {"uuid": "team", "capabilities": ["chat", "claude_max"]}]"#,
        2,
    )
    .await;
    let chat1 = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/chat1/usage",
        200,
        NO_WINDOWS,
        1,
    )
    .await;
    // Four non-chat organizations listed before the Team one must not use up the probes.
    let mut others = Vec::new();
    for org in ["n1", "n2", "n3", "n4"] {
        let path = format!("/organizations/{org}/usage");
        others.push(
            crate::providers::test_support::mock_response_expect(
                &mut server,
                "GET",
                path.as_str(),
                200,
                NO_WINDOWS,
                0,
            )
            .await,
        );
    }
    let team = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/team/usage",
        200,
        TEAM_WINDOWS,
        1,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let result = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token")
        .await
        .unwrap();

    assert!((result.usage.primary.used_percent - 12.0).abs() < f64::EPSILON);
    list.assert_async().await;
    chat1.assert_async().await;
    for mock in others {
        mock.assert_async().await;
    }
    team.assert_async().await;
}

#[tokio::test]
async fn cloudflare_challenge_on_a_fallback_organization_ends_the_fetch() {
    let mut server = mockito::Server::new_async().await;
    let list = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations",
        200,
        r#"[{"uuid": "free"}, {"uuid": "blocked"}, {"uuid": "team"}]"#,
        2,
    )
    .await;
    let free = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/free/usage",
        200,
        NO_WINDOWS,
        1,
    )
    .await;
    let blocked = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/blocked/usage",
        403,
        "<html><title>Just a moment...</title></html>",
        1,
    )
    .await;
    // The challenge is terminal, so the Team organization after it is never asked.
    let team = crate::providers::test_support::mock_response_expect(
        &mut server,
        "GET",
        "/organizations/team/usage",
        200,
        TEAM_WINDOWS,
        0,
    )
    .await;
    let fetcher = ClaudeWebApiFetcher::new().with_base_url(server.url());
    let error = fetcher
        .fetch_with_cookie_header("sessionKey=sk-ant-fixture-token")
        .await
        .expect_err("a Cloudflare challenge on a fallback organization is terminal");

    assert!(matches!(
        &error,
        ProviderError::Other(message)
            if message.as_str() == crate::providers::claude::CLOUDFLARE_CHALLENGE_MESSAGE
    ));
    list.assert_async().await;
    free.assert_async().await;
    blocked.assert_async().await;
    team.assert_async().await;
}
