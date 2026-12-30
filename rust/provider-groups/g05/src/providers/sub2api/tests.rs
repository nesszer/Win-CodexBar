use super::*;

#[test]
fn parses_quota_limited_key_usage() {
    let json = r#"
        {
          "mode": "quota_limited",
          "isValid": true,
          "status": "active",
          "remaining": 75,
          "unit": "USD",
          "quota": {
            "limit": 100,
            "used": 25,
            "remaining": 75,
            "unit": "USD"
          },
          "rate_limits": [
            {
              "window": "5h",
              "limit": 20,
              "used": 5,
              "remaining": 15,
              "reset_at": "2026-07-11T12:30:00Z"
            },
            {
              "window": "7d",
              "limit": 200,
              "used": 40,
              "remaining": 160
            }
          ],
          "expires_at": "2026-08-01T00:00:00Z",
          "usage": {
            "today": {
              "requests": 4,
              "total_tokens": 1200,
              "actual_cost": 1.25
            },
            "total": {
              "requests": 40,
              "total_tokens": 12000,
              "actual_cost": 25
            }
          }
        }
        "#;

    let parsed = parse_usage_body(json).unwrap();
    assert_eq!(parsed.mode, "quota_limited");
    assert_eq!(parsed.quota.as_ref().unwrap().remaining, 75.0);
    assert_eq!(parsed.rate_limits.len(), 2);
    assert_eq!(parsed.today.as_ref().unwrap().total_tokens, 1200);

    let result = snapshot_from_parsed(parsed);
    assert!((result.usage.primary.used_percent - 25.0).abs() < f64::EPSILON);
    assert!(result.cost.is_none());
    assert!(
        result
            .usage
            .extra_rate_windows
            .iter()
            .any(|w| w.id == "5h" && w.window.window_minutes == Some(300))
    );
    assert!(result.usage.extra_rate_windows.iter().any(|w| {
        w.id == "today"
            && w.window
                .reset_description
                .as_deref()
                .is_some_and(|d| d.contains("1200 tokens"))
    }));
    assert!(
        result
            .usage
            .extra_rate_windows
            .iter()
            .any(|w| w.id == "expires")
    );
}

#[test]
fn parses_subscription_usage_windows() {
    let json = r#"
        {
          "mode": "unrestricted",
          "isValid": true,
          "planName": "Claude Team",
          "remaining": 8,
          "unit": "USD",
          "subscription": {
            "daily_usage_usd": 2,
            "weekly_usage_usd": 10,
            "monthly_usage_usd": 30,
            "daily_limit_usd": 10,
            "weekly_limit_usd": 40,
            "monthly_limit_usd": 100,
            "expires_at": "2026-08-15T00:00:00.123Z"
          }
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    assert!((result.usage.primary.used_percent - 20.0).abs() < f64::EPSILON);
    assert!((result.usage.secondary.as_ref().unwrap().used_percent - 25.0).abs() < f64::EPSILON);
    assert!((result.usage.tertiary.as_ref().unwrap().used_percent - 30.0).abs() < f64::EPSILON);
    assert!(result.usage.account_organization.is_none());
    assert_eq!(
        result.usage.login_method.as_deref(),
        Some("Claude Team (unrestricted)")
    );
    assert!(
        result
            .usage
            .extra_rate_windows
            .iter()
            .any(|w| w.id == "expires")
    );
}

#[test]
fn subscription_without_limits_shows_usage_not_empty() {
    let json = r#"
        {
          "mode": "unrestricted",
          "planName": "Soft plan",
          "unit": "USD",
          "subscription": {
            "daily_usage_usd": 2.5,
            "weekly_usage_usd": 10,
            "monthly_usage_usd": 30
          },
          "balance": 12.0
        }
        "#;
    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    assert!(result.usage.primary.is_informational);
    assert!(
        result
            .usage
            .primary
            .reset_description
            .as_deref()
            .is_some_and(|d| d.contains("$2.50") && d.contains("day"))
    );
    assert!(result.cost.is_some());
    assert_eq!(result.cost.as_ref().unwrap().limit, Some(12.0));
    assert!(result.usage.account_organization.is_none());
    assert!(
        result
            .usage
            .login_method
            .as_deref()
            .is_some_and(|m| m.starts_with("Soft plan"))
    );
}

#[test]
fn preserves_authoritative_subscription_windows() {
    let json = r#"
        {
          "mode": "unrestricted",
          "subscription": {
            "daily_usage_usd": 120.23,
            "weekly_usage_usd": 229.20,
            "monthly_usage_usd": 1296.23,
            "daily_limit_usd": 120,
            "weekly_limit_usd": 700,
            "monthly_limit_usd": 2800
          }
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    assert!((result.usage.primary.used_percent - 100.0).abs() < f64::EPSILON);
    assert!(
        (result.usage.secondary.as_ref().unwrap().used_percent - (229.20 / 700.0 * 100.0)).abs()
            < 0.001
    );
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some("$120.23 / $120.00")
    );
    assert_eq!(
        result
            .usage
            .secondary
            .as_ref()
            .and_then(|w| w.reset_description.as_deref()),
        Some("$229.20 / $700.00")
    );
}

#[test]
fn parses_wallet_balance_only() {
    let json = r#"
        {
          "mode": "unrestricted",
          "isValid": true,
          "planName": "Wallet plan",
          "remaining": 42.5,
          "unit": "USD",
          "balance": 42.5
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    assert!(result.usage.primary.is_informational);
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some("$42.50 balance")
    );
    assert_eq!(
        result.usage.login_method.as_deref(),
        Some("Wallet plan (unrestricted)")
    );
    let cost = result.cost.unwrap();
    assert_eq!(cost.limit, Some(42.5));
    assert_eq!(cost.period, "balance");
}

#[test]
fn invalid_credentials_flag_is_detected() {
    let json = r#"{"mode":"unrestricted","isValid":false}"#;
    let parsed = parse_usage_body(json).unwrap();
    assert!(!parsed.is_valid);
}

#[test]
fn usage_url_accepts_root_versioned_and_complete_urls() {
    let root = Url::parse("https://api.example.com").unwrap();
    assert_eq!(
        usage_url(&root).unwrap().as_str(),
        "https://api.example.com/v1/usage"
    );

    let versioned = Url::parse("https://api.example.com/v1").unwrap();
    assert_eq!(
        usage_url(&versioned).unwrap().as_str(),
        "https://api.example.com/v1/usage"
    );

    let complete = Url::parse("https://api.example.com/v1/usage").unwrap();
    assert_eq!(
        usage_url(&complete).unwrap().as_str(),
        "https://api.example.com/v1/usage"
    );
}

#[test]
fn settings_allow_https_and_loopback_http_only() {
    assert!(validated_sub2api_base_url("https://api.example.com").is_ok());
    assert!(validated_sub2api_base_url("http://127.0.0.1:8080").is_ok());
    assert!(validated_sub2api_base_url("http://api.example.com").is_err());
    assert!(validated_sub2api_base_url("https://user:pass@api.example.com").is_err());
    assert!(validated_sub2api_base_url("https://api.example.com?token=secret").is_err());
    assert!(validated_sub2api_base_url("https://api.example.com#fragment").is_err());
}

#[test]
fn cleans_quoted_env_values() {
    assert_eq!(
        clean_env_value("  \"sk-test\"  ").as_deref(),
        Some("sk-test")
    );
    assert_eq!(clean_env_value("''"), None);
}

#[test]
fn a_lone_quote_env_value_is_empty() {
    for raw in ["\"", "'", " \" ", " ' "] {
        assert_eq!(clean_env_value(raw), None, "{raw:?}");
    }
}

#[test]
fn usage_request_includes_days_and_timezone() {
    let base = Url::parse("https://api.example.com").unwrap();
    let url = usage_request_url(&base).unwrap();
    let query: std::collections::HashMap<_, _> = url.query_pairs().into_owned().collect();
    assert_eq!(query.get("days").map(String::as_str), Some("30"));
    assert!(query.contains_key("timezone"));
    assert!(!query.get("timezone").unwrap().is_empty());
}

fn icon_lane_percent(snapshot: &UsageSnapshot, lane: IconLane) -> Option<f64> {
    // Mirrors the tray resolver: the primary meter is the upper lane; the lower
    // lane falls back to the extra window that declares it.
    match lane {
        IconLane::Primary => Some(snapshot.primary.used_percent),
        IconLane::Secondary => snapshot
            .secondary
            .as_ref()
            .map(|window| window.used_percent)
            .or_else(|| {
                snapshot
                    .extra_rate_windows
                    .iter()
                    .find(|extra| extra.icon_fallback == Some(lane))
                    .map(|extra| extra.window.used_percent)
            }),
    }
}

#[test]
fn rate_limit_only_key_promotes_5h_and_fills_icon_lanes() {
    let json = r#"
        {
          "isValid": true,
          "status": "active",
          "unit": "USD",
          "rate_limits": [
            {"window": "1d", "limit": 10, "used": 9, "remaining": 1},
            {"window": "7D", "limit": 200, "used": 40, "remaining": 160},
            {"window": "5h", "limit": 20, "used": 5, "remaining": 15}
          ]
        }
        "#;

    let parsed = parse_usage_body(json).unwrap();
    let result = snapshot_from_parsed(parsed);
    let usage = &result.usage;

    // The 5h window is promoted to primary and skipped in the extras.
    assert!((usage.primary.used_percent - 25.0).abs() < f64::EPSILON);
    assert!(usage.secondary.is_none());
    let ids: Vec<&str> = usage
        .extra_rate_windows
        .iter()
        .map(|extra| extra.id.as_str())
        .collect();
    assert_eq!(ids, ["1d", "7D"]);

    let weekly = usage
        .extra_rate_windows
        .iter()
        .find(|extra| extra.id == "7D")
        .unwrap();
    assert_eq!(weekly.icon_fallback, Some(IconLane::Secondary));
    let daily = usage
        .extra_rate_windows
        .iter()
        .find(|extra| extra.id == "1d")
        .unwrap();
    assert_eq!(daily.icon_fallback, None);

    assert_eq!(icon_lane_percent(usage, IconLane::Primary), Some(25.0));
    assert_eq!(icon_lane_percent(usage, IconLane::Secondary), Some(20.0));
}

#[test]
fn zero_and_negative_rate_limits_are_skipped() {
    let json = r#"
        {
          "isValid": true,
          "unit": "USD",
          "rate_limits": [
            {"window": "5h", "limit": 0, "used": 0, "remaining": 0},
            {"window": "1d", "limit": -1, "used": 0, "remaining": 0, "reset_at": ""},
            {"window": "7d", "limit": 10, "used": 2, "remaining": 8, "reset_at": ""}
          ]
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    let usage = &result.usage;
    assert!((usage.primary.used_percent - 20.0).abs() < f64::EPSILON);
    assert!(usage.primary.resets_at.is_none());
    for id in ["5h", "1d", "7d"] {
        assert!(
            usage.extra_rate_windows.iter().all(|w| w.id != id),
            "unexpected extra window {id}"
        );
    }
}

#[test]
fn zero_and_negative_rate_limits_are_skipped_with_quota() {
    let json = r#"
        {
          "isValid": true,
          "unit": "USD",
          "quota": {"limit": 100, "used": 25, "remaining": 75},
          "rate_limits": [
            {"window": "5h", "limit": 0, "used": 0, "remaining": 0},
            {"window": "1d", "limit": -1, "used": 0, "remaining": 0, "reset_at": ""},
            {"window": "7d", "limit": 10, "used": 2, "remaining": 8, "reset_at": ""}
          ]
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    let ids: Vec<&str> = result
        .usage
        .extra_rate_windows
        .iter()
        .map(|w| w.id.as_str())
        .collect();
    assert_eq!(ids, ["7d"]);
}

#[test]
fn zero_quota_limit_falls_back_to_informational() {
    let json = r#"
        {
          "isValid": true,
          "unit": "USD",
          "quota": {"limit": 0, "used": 0, "remaining": 0}
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    assert!(result.usage.primary.is_informational);
}

#[test]
fn quota_limited_key_keeps_quota_on_top_and_7d_on_bottom() {
    let json = r#"
        {
          "mode": "quota_limited",
          "isValid": true,
          "status": "active",
          "remaining": 75,
          "unit": "USD",
          "quota": {"limit": 100, "used": 25, "remaining": 75, "unit": "USD"},
          "rate_limits": [
            {"window": "5h", "limit": 20, "used": 5, "remaining": 15},
            {"window": "7d", "limit": 200, "used": 40, "remaining": 160}
          ]
        }
        "#;

    let parsed = parse_usage_body(json).unwrap();
    let result = snapshot_from_parsed(parsed);
    let usage = &result.usage;

    assert!((usage.primary.used_percent - 25.0).abs() < f64::EPSILON);
    let five_hour = usage
        .extra_rate_windows
        .iter()
        .find(|extra| extra.id == "5h")
        .unwrap();
    assert_eq!(five_hour.icon_fallback, Some(IconLane::Primary));

    assert_eq!(icon_lane_percent(usage, IconLane::Primary), Some(25.0));
    assert_eq!(icon_lane_percent(usage, IconLane::Secondary), Some(20.0));
}

#[test]
fn negative_balance_formats_with_leading_minus_and_has_no_cost() {
    let json = r#"
        {
          "mode": "unrestricted",
          "isValid": true,
          "balance": -5.5,
          "unit": "USD",
          "usage": {
            "today": {
              "requests": 1,
              "total_tokens": 10,
              "actual_cost": -1234.5
            }
          }
        }
        "#;

    let result = snapshot_from_parsed(parse_usage_body(json).unwrap());
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some("-$5.50 balance")
    );
    assert!(result.cost.is_none());
    assert!(
        result
            .display_details()
            .iter()
            .any(|row| row.title() == "Balance" && row.value() == "-$5.50")
    );
    let today = result
        .usage
        .extra_rate_windows
        .iter()
        .find(|w| w.id == "today")
        .unwrap();
    assert!(
        today
            .window
            .reset_description
            .as_deref()
            .is_some_and(|d| d.ends_with("-$1,234.50"))
    );
}
