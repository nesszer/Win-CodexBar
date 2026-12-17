use std::collections::{BTreeSet, HashMap};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::{TimeZone, Utc};

use super::*;
use crate::cli::serve::collection::{ProviderFetchEnvelope, RawCostPayload, SnapshotCollection};
use crate::cli::serve::dashboard;
use crate::cli::serve::dashboard::coordinator::{SnapshotArtifacts, SnapshotArtifactsBuildFn};
use crate::cli::serve::dashboard::snapshot::{DashboardIdentity, SnapshotInput, build_snapshot};
use crate::core::{
    NamedRateWindow, ProviderFetchResult, ProviderInventoryItem, RateWindow,
    ResetCreditsObservation, SubscriptionMetadata, UsageSnapshot,
};
use crate::providers::codex::CodexApi;
use crate::providers::openai::OpenAISubscriptionFetchResult;

fn at(hour: u32) -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 14, hour, 0, 0)
        .single()
        .unwrap()
}

fn provider(id: &str, fetch: Result<ProviderFetchResult, String>) -> ProviderFetchEnvelope {
    ProviderFetchEnvelope {
        id: id.to_string(),
        display_name: format!("Sensitive {id} name"),
        session_label: "Session".to_string(),
        weekly_label: "Weekly".to_string(),
        fetch,
    }
}

fn usage(primary: RateWindow) -> UsageSnapshot {
    let mut usage = UsageSnapshot::new(primary);
    usage.updated_at = at(1);
    usage.account_email = Some("owner@example.test".to_string());
    usage.login_method = Some("Sensitive plan".to_string());
    usage
}

fn codex_usage_from_json(json: serde_json::Value) -> UsageSnapshot {
    CodexApi::new()
        .build_result_from_json_for_test(&json)
        .expect("Codex usage")
        .0
}

fn input(
    providers: Vec<ProviderFetchEnvelope>,
    costs: HashMap<String, RawCostPayload>,
) -> SnapshotCollection {
    let enabled = providers
        .iter()
        .map(|provider| provider.id.clone())
        .collect::<BTreeSet<_>>();
    input_with_enabled(providers, costs, enabled)
}

fn input_with_enabled(
    providers: Vec<ProviderFetchEnvelope>,
    costs: HashMap<String, RawCostPayload>,
    enabled: BTreeSet<String>,
) -> SnapshotCollection {
    let order = enabled.iter().cloned().collect();
    SnapshotCollection {
        providers,
        costs,
        claude_accounts: None,
        provider_accounts: std::collections::HashMap::new(),
        generated_at: at(0),
        refresh_seconds: 60,
        order,
        enabled,
    }
}

fn metrics_snapshot(
    providers: Vec<ProviderFetchEnvelope>,
    costs: HashMap<String, RawCostPayload>,
) -> MetricsSnapshot {
    MetricsSnapshot::from_collection(&input(providers, costs))
}

fn artifacts(collection: SnapshotCollection) -> SnapshotArtifacts<MetricsSnapshot> {
    let metrics = MetricsSnapshot::from_collection(&collection);
    let input = SnapshotInput {
        collection,
        identity: DashboardIdentity::Full,
        version: Some("0.56.8".to_string()),
        usage_bars_show_used: None,
        weekly_work_days: None,
        all_accounts: false,
    };
    SnapshotArtifacts {
        dashboard: build_snapshot(&input),
        sidecar: Some(metrics),
    }
}

fn samples<'a>(body: &'a str, metric: &'a str) -> impl Iterator<Item = &'a str> {
    body.lines().filter(move |line| {
        line.starts_with(metric)
            && line
                .as_bytes()
                .get(metric.len())
                .is_some_and(|next| matches!(next, b' ' | b'{'))
    })
}

fn metric_name(line: &str) -> Option<&str> {
    if let Some(rest) = line
        .strip_prefix("# HELP ")
        .or_else(|| line.strip_prefix("# TYPE "))
    {
        return rest.split_ascii_whitespace().next();
    }
    if line.starts_with('#') || line.is_empty() {
        return None;
    }
    line.split(['{', ' ', '\t']).next()
}

fn assert_metric_families_are_contiguous(body: &str) {
    let mut closed = BTreeSet::new();
    let mut current = None;
    for line in body.lines() {
        let Some(name) = metric_name(line) else {
            continue;
        };
        if current == Some(name) {
            continue;
        }
        if let Some(previous) = current.replace(name) {
            closed.insert(previous);
        }
        assert!(
            !closed.contains(name),
            "metric family {name} is split into multiple groups"
        );
    }
}

#[test]
fn renders_enabled_provider_health_and_codex_metrics_without_private_text() {
    let mut codex_usage = usage(RateWindow::with_details(25.0, Some(300), Some(at(3)), None));
    codex_usage.secondary = Some(RateWindow::with_details(
        40.0,
        Some(10_080),
        Some(at(4)),
        None,
    ));
    let mut costs = HashMap::new();
    costs.insert(
        "codex".to_string(),
        RawCostPayload {
            today_usd: Some(1.25),
            last_30_days_usd: Some(12.5),
        },
    );
    costs.insert(
        "anthropic".to_string(),
        RawCostPayload {
            today_usd: Some(0.75),
            last_30_days_usd: None,
        },
    );
    let snapshot = metrics_snapshot(
        vec![
            provider(
                "openai",
                Ok(ProviderFetchResult::new(codex_usage, "sensitive-source")),
            ),
            provider("claude", Err("private provider failure".to_string())),
        ],
        costs,
    );

    let body = render_at(&snapshot, at(5)).unwrap();
    assert!(body.contains("codexbar_up 1\n"));
    assert!(body.contains("codexbar_provider_up{provider=\"codex\"} 1\n"));
    assert!(body.contains("codexbar_provider_up{provider=\"claude\"} 0\n"));
    assert!(body.contains("codexbar_quota_session_used_ratio{provider=\"codex\"} 0.25\n"));
    assert!(body.contains(
        "codexbar_quota_session_reset_timestamp_seconds{provider=\"codex\"} 1789354800\n"
    ));
    assert!(body.contains("codexbar_quota_weekly_remaining_ratio{provider=\"codex\"} 0.6\n"));
    assert!(body.contains("codexbar_cost_last_30_days_usd{provider=\"codex\"} 12.5\n"));
    assert!(!body.contains("codexbar_cost_today_usd{provider=\"claude\"}"));
    assert!(!body.contains("codexbar_build_info"));
    assert!(!body.contains("version=\""));
    assert!(!body.contains("window=\""));
    assert!(body.ends_with('\n'));

    for private in [
        "owner@example.test",
        "Sensitive plan",
        "Sensitive codex name",
        "sensitive-source",
        "private provider failure",
    ] {
        assert!(!body.contains(private), "private text leaked: {private}");
    }
}

#[test]
fn subscription_dates_require_explicit_provider_observation() {
    // 共享指标层不能按提供方名称推断导出资格，普通订阅元数据不会自动变成指标。
    let subscribed = usage(RateWindow::new(10.0)).with_subscription(Some(
        SubscriptionMetadata::new(Some(at(1)), Some(at(3)), Some(at(4))),
    ));
    let snapshot = metrics_snapshot(
        vec![
            provider(
                "codex",
                Ok(ProviderFetchResult::new(subscribed.clone(), "oauth")),
            ),
            provider("claude", Ok(ProviderFetchResult::new(subscribed, "oauth"))),
        ],
        HashMap::new(),
    );
    let body = render_at(&snapshot, at(5)).unwrap();
    assert!(
        !body
            .lines()
            .any(|line| line.starts_with("codexbar_subscription_")),
        "订阅指标必须由提供方显式准备的观测数据驱动"
    );
}

#[test]
fn subscription_dates_export_explicit_start_and_expiry_even_after_expiration() {
    // 已到期时间仍需保留，监控才能识别过期，而不能把它误判为缺失。
    let codex_usage = CodexApi::apply_subscription_result_for_test(
        usage(RateWindow::new(10.0)),
        OpenAISubscriptionFetchResult::Success(Some(SubscriptionMetadata::new(
            Some(at(1)),
            Some(at(3)),
            None,
        ))),
        None,
    );
    let snapshot = metrics_snapshot(
        vec![provider(
            "codex",
            Ok(ProviderFetchResult::new(codex_usage, "oauth")),
        )],
        HashMap::new(),
    );
    let body = render_at(&snapshot, at(5)).unwrap();
    for (name, date) in [
        ("codexbar_subscription_start_timestamp_seconds", at(1)),
        ("codexbar_subscription_expiry_timestamp_seconds", at(3)),
    ] {
        assert_eq!(
            samples(&body, name).collect::<Vec<_>>(),
            vec![format!("{name}{{provider=\"codex\"}} {}", date.timestamp())]
        );
        assert!(body.contains(&format!("# TYPE {name} gauge\n")));
    }
}

#[test]
fn subscription_renewal_exports_live_date_without_old_period_or_false_expiry() {
    use crate::providers::openai::parse_subscription_http_response;

    // 184 的实时 active_until 表示下一次续费，旧 id_token 的 10 月周期不能继续展示。
    let OpenAISubscriptionFetchResult::Success(metadata) = parse_subscription_http_response(
        200,
        r#"{"active_until":"2026-12-01T04:55:35Z","will_renew":true}"#,
    ) else {
        panic!("有效的订阅响应");
    };
    let unobserved = usage(RateWindow::new(10.0)).with_subscription(metadata);
    let period = crate::core::CredentialSubscriptionPeriod {
        starts_at: None,
        ends_at: Some("2026-10-01T03:17:52Z".parse().unwrap()),
        recorded_at: None,
    };
    let codex_usage = CodexApi::apply_subscription_result_for_test(
        unobserved.clone(),
        OpenAISubscriptionFetchResult::Unavailable,
        Some(&period),
    );
    let body = render_at(
        &metrics_snapshot(
            vec![
                provider("codex", Ok(ProviderFetchResult::new(codex_usage, "oauth"))),
                provider("claude", Ok(ProviderFetchResult::new(unobserved, "oauth"))),
            ],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();
    let renewal = "codexbar_subscription_renewal_timestamp_seconds";
    let expected: chrono::DateTime<Utc> = "2026-12-01T04:55:35Z".parse().unwrap();
    assert_eq!(
        samples(&body, renewal).collect::<Vec<_>>(),
        vec![format!(
            "{renewal}{{provider=\"codex\"}} {}",
            expected.timestamp()
        )]
    );
    assert!(body.contains(&format!("# TYPE {renewal} gauge\n")));
    for name in [
        "codexbar_subscription_expiry_timestamp_seconds",
        "codexbar_subscription_period_end_timestamp_seconds",
        "codexbar_subscription_start_timestamp_seconds",
    ] {
        assert_eq!(samples(&body, name).count(), 0);
    }
    assert!(body.contains("codexbar_subscription_dates_from_id_token{provider=\"codex\"} 0\n"));
}

#[test]
fn subscription_dates_do_not_infer_expiry_from_renewal_or_quota_reset() {
    // 自动续费日期和额度重置日期都不能代替订阅到期时间。
    for subscription in [
        None,
        Some(SubscriptionMetadata::new(None, None, Some(at(4)))),
    ] {
        let codex_usage = CodexApi::apply_subscription_result_for_test(
            usage(RateWindow::with_details(10.0, Some(300), Some(at(6)), None)),
            OpenAISubscriptionFetchResult::Success(subscription),
            None,
        );
        let body = render_at(
            &metrics_snapshot(
                vec![provider(
                    "codex",
                    Ok(ProviderFetchResult::new(codex_usage, "oauth")),
                )],
                HashMap::new(),
            ),
            at(2),
        )
        .unwrap();
        assert_eq!(
            samples(&body, "codexbar_subscription_start_timestamp_seconds").count(),
            0
        );
        assert_eq!(
            samples(&body, "codexbar_subscription_expiry_timestamp_seconds").count(),
            0
        );
    }
}

#[test]
fn subscription_dates_keep_independent_fields_and_codex_provider_scope() {
    // 各字段独立导出；其他提供方即使含有订阅日期，也不进入 Codex 指标。
    for (start, expiry) in [(Some(at(1)), None), (None, Some(at(3)))] {
        let subscribed = usage(RateWindow::new(10.0))
            .with_subscription(Some(SubscriptionMetadata::new(start, expiry, None)));
        let codex_usage = CodexApi::apply_subscription_result_for_test(
            subscribed.clone(),
            OpenAISubscriptionFetchResult::Unavailable,
            None,
        );
        let snapshot = metrics_snapshot(
            vec![
                provider("codex", Ok(ProviderFetchResult::new(codex_usage, "oauth"))),
                provider("claude", Ok(ProviderFetchResult::new(subscribed, "oauth"))),
            ],
            HashMap::new(),
        );
        let body = render_at(&snapshot, at(2)).unwrap();
        assert_eq!(
            samples(&body, "codexbar_subscription_start_timestamp_seconds").count(),
            usize::from(start.is_some())
        );
        assert_eq!(
            samples(&body, "codexbar_subscription_expiry_timestamp_seconds").count(),
            usize::from(expiry.is_some())
        );
        assert!(
            !body
                .lines()
                .any(|line| line.starts_with("codexbar_subscription_") && line.contains("claude"))
        );
    }
}

#[test]
fn subscription_dates_are_omitted_when_provider_fetch_fails() {
    let body = render_at(
        &metrics_snapshot(
            vec![provider("codex", Err("private error".into()))],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();
    assert_eq!(
        samples(&body, "codexbar_subscription_start_timestamp_seconds").count(),
        0
    );
    assert_eq!(
        samples(&body, "codexbar_subscription_expiry_timestamp_seconds").count(),
        0
    );
    assert!(!body.contains("private error"));
}

#[test]
fn subscription_period_exports_login_record_without_claiming_subscription_expiry() {
    // 登录记录是周期信息，不能生成 expiresAt 或输出账号、令牌。
    let unobserved = usage(RateWindow::new(10.0));
    let period = crate::core::CredentialSubscriptionPeriod {
        starts_at: Some(at(1)),
        ends_at: Some(at(3)),
        recorded_at: Some(at(0)),
    };
    let codex_usage = CodexApi::apply_subscription_result_for_test(
        unobserved.clone(),
        OpenAISubscriptionFetchResult::Unavailable,
        Some(&period),
    );
    let body = render_at(
        &metrics_snapshot(
            vec![
                provider("codex", Ok(ProviderFetchResult::new(codex_usage, "oauth"))),
                provider("claude", Ok(ProviderFetchResult::new(unobserved, "oauth"))),
            ],
            HashMap::new(),
        ),
        at(5),
    )
    .unwrap();
    for (name, value) in [
        (
            "codexbar_subscription_start_timestamp_seconds",
            at(1).timestamp(),
        ),
        (
            "codexbar_subscription_period_end_timestamp_seconds",
            at(3).timestamp(),
        ),
        (
            "codexbar_subscription_dates_recorded_timestamp_seconds",
            at(0).timestamp(),
        ),
        ("codexbar_subscription_dates_from_id_token", 1),
    ] {
        assert_eq!(
            samples(&body, name).collect::<Vec<_>>(),
            vec![format!("{name}{{provider=\"codex\"}} {value}")]
        );
    }
    assert_eq!(
        samples(&body, "codexbar_subscription_expiry_timestamp_seconds").count(),
        0
    );
    assert!(!body.contains("owner@example.test"));
}

#[test]
fn subscription_period_api_dates_take_priority_over_login_records() {
    let subscribed = usage(RateWindow::new(10.0)).with_subscription(Some(
        SubscriptionMetadata::new(Some(at(2)), Some(at(4)), None),
    ));
    let period = crate::core::CredentialSubscriptionPeriod {
        starts_at: Some(at(1)),
        ends_at: Some(at(3)),
        recorded_at: None,
    };
    let codex_usage = CodexApi::apply_subscription_result_for_test(
        subscribed,
        OpenAISubscriptionFetchResult::Unavailable,
        Some(&period),
    );
    let body = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(codex_usage, "oauth")),
            )],
            HashMap::new(),
        ),
        at(5),
    )
    .unwrap();
    assert!(body.contains(&format!(
        "codexbar_subscription_start_timestamp_seconds{{provider=\"codex\"}} {}\n",
        at(2).timestamp()
    )));
    assert_eq!(
        samples(&body, "codexbar_subscription_period_end_timestamp_seconds").count(),
        0
    );
    assert_eq!(
        samples(
            &body,
            "codexbar_subscription_dates_recorded_timestamp_seconds"
        )
        .count(),
        0
    );
    assert!(body.contains("codexbar_subscription_dates_from_id_token{provider=\"codex\"} 0\n"));
}

#[test]
fn reset_credits_export_count_and_only_future_expiry() {
    let result = ProviderFetchResult::new(usage(RateWindow::new(10.0)), "oauth")
        .with_reset_credits(ResetCreditsObservation {
            available_count: 2,
            next_expires_at: Some(at(5)),
            credits: Vec::new(),
        });
    let snapshot = metrics_snapshot(vec![provider("codex", Ok(result))], HashMap::new());
    let body = render_at(&snapshot, at(2)).unwrap();
    assert!(body.contains("codexbar_reset_credits_available{provider=\"codex\"} 2\n"));
    assert!(
        body.contains("codexbar_reset_credits_next_expiry_timestamp_seconds{provider=\"codex\"}")
    );
    let expired = render_at(&snapshot, at(6)).unwrap();
    assert_eq!(
        samples(
            &expired,
            "codexbar_reset_credits_next_expiry_timestamp_seconds"
        )
        .count(),
        0
    );

    let empty = ProviderFetchResult::new(usage(RateWindow::new(10.0)), "oauth").with_reset_credits(
        ResetCreditsObservation {
            available_count: 0,
            next_expires_at: Some(at(5)),
            credits: Vec::new(),
        },
    );
    let empty_body = render_at(
        &metrics_snapshot(vec![provider("codex", Ok(empty))], HashMap::new()),
        at(2),
    )
    .unwrap();
    assert!(empty_body.contains("codexbar_reset_credits_available{provider=\"codex\"} 0\n"));
    assert_eq!(
        samples(
            &empty_body,
            "codexbar_reset_credits_next_expiry_timestamp_seconds"
        )
        .count(),
        0
    );

    let unknown = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(
                    usage(RateWindow::new(10.0)),
                    "pat",
                )),
            )],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();
    assert!(unknown.contains("codexbar_reset_credits_available{provider=\"codex\"} -1\n"));

    // Display inventory rows are never a metrics source, so their titles
    // cannot reach the export either.
    let display_only = ProviderFetchResult::new(usage(RateWindow::new(10.0)), "oauth")
        .with_inventory_item(ProviderInventoryItem {
            id: "reset-credits".into(),
            title: "Sensitive card title".into(),
            available_count: 4,
            next_expires_at: Some(at(5)),
        });
    let display_body = render_at(
        &metrics_snapshot(vec![provider("codex", Ok(display_only))], HashMap::new()),
        at(2),
    )
    .unwrap();
    assert!(display_body.contains("codexbar_reset_credits_available{provider=\"codex\"} -1\n"));
    assert!(!display_body.contains("Sensitive card title"));
}

#[test]
fn exports_only_fixed_quota_slots_and_omits_extras() {
    let mut provider_usage = usage(RateWindow::no_active_session());
    provider_usage.secondary = Some(RateWindow::with_details(35.0, Some(10_080), None, None));
    provider_usage.tertiary = Some(RateWindow::with_details(45.0, Some(43_200), None, None));
    provider_usage = provider_usage.with_code_review(RateWindow::new(55.0));
    provider_usage.extra_rate_windows.extend([
        NamedRateWindow::new("reset-credits", "Reset credits", RateWindow::new(0.0)),
        NamedRateWindow::new("customer-defined", "Tenant Secret", RateWindow::new(99.0)),
        NamedRateWindow::new("codex-spark", "Codex Spark", RateWindow::new(20.0)),
    ]);
    let snapshot = metrics_snapshot(
        vec![provider(
            "codex",
            Ok(ProviderFetchResult::new(provider_usage, "cli")),
        )],
        HashMap::new(),
    );

    let body = render_at(&snapshot, at(2)).unwrap();
    assert_eq!(
        samples(&body, "codexbar_quota_session_used_ratio").count(),
        0
    );
    assert!(body.contains("codexbar_quota_weekly_used_ratio{provider=\"codex\"} 0.35\n"));
    assert!(body.contains("codexbar_quota_code_review_used_ratio{provider=\"codex\"} 0.55\n"));
    assert!(body.contains("codexbar_quota_monthly_used_ratio{provider=\"codex\"} 0.45\n"));
    for excluded in [
        "window=\"",
        "reset-credits",
        "customer-defined",
        "Tenant Secret",
        "codex-spark",
    ] {
        assert!(
            !body.contains(excluded),
            "unexpected exported value: {excluded}"
        );
    }
}

#[test]
fn canonical_provider_labels_keep_metric_families_bounded_and_contiguous() {
    let mut codex_usage = usage(RateWindow::new(25.0));
    codex_usage.extra_rate_windows.push(NamedRateWindow::new(
        "dynamic-tenant-id",
        "Sensitive tenant label",
        RateWindow::new(90.0),
    ));
    let body = render_at(
        &metrics_snapshot(
            vec![
                provider("openai", Ok(ProviderFetchResult::new(codex_usage, "cli"))),
                provider(
                    "anthropic",
                    Ok(ProviderFetchResult::new(
                        usage(RateWindow::new(50.0)),
                        "cli",
                    )),
                ),
                provider(
                    "co\"dex\\lan\nnode",
                    Ok(ProviderFetchResult::new(
                        usage(RateWindow::new(50.0)),
                        "cli",
                    )),
                ),
            ],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();

    assert_metric_families_are_contiguous(&body);
    assert_eq!(samples(&body, "codexbar_provider_up").count(), 2);
    assert!(body.contains("codexbar_provider_up{provider=\"codex\"} 1\n"));
    assert!(body.contains("codexbar_provider_up{provider=\"claude\"} 1\n"));
    assert!(!body.contains("dynamic-tenant-id"));
    assert!(!body.contains("Sensitive tenant label"));
    assert!(!body.contains("co\\\"dex"));
}

#[test]
fn does_not_infer_unknown_informational_non_finite_or_out_of_range_values() {
    let mut primary = RateWindow::with_details(25.0, Some(300), None, None);
    primary.used_percent = f64::NAN;
    let mut model = RateWindow::new(25.0);
    model.used_percent = 125.0;
    let mut tertiary = RateWindow::with_details(25.0, Some(43_200), None, None);
    tertiary.used_percent = -25.0;
    let mut provider_usage = usage(primary);
    provider_usage.secondary = Some(RateWindow::informational("unknown allowance"));
    provider_usage = provider_usage.with_code_review(model);
    provider_usage.tertiary = Some(tertiary);
    let mut costs = HashMap::new();
    costs.insert(
        "codex".to_string(),
        RawCostPayload {
            today_usd: Some(f64::NAN),
            last_30_days_usd: Some(f64::INFINITY),
        },
    );

    let body = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(provider_usage, "cli")),
            )],
            costs,
        ),
        at(2),
    )
    .unwrap();

    assert_eq!(
        samples(&body, "codexbar_quota_session_used_ratio").count(),
        0
    );
    assert_eq!(
        samples(&body, "codexbar_quota_weekly_used_ratio").count(),
        0
    );
    assert_eq!(
        samples(&body, "codexbar_quota_code_review_used_ratio").count(),
        0
    );
    assert_eq!(
        samples(&body, "codexbar_quota_monthly_used_ratio").count(),
        0
    );
    assert_eq!(samples(&body, "codexbar_cost_today_usd").count(), 0);
    assert_eq!(samples(&body, "codexbar_cost_last_30_days_usd").count(), 0);
    assert!(!body.contains("unknown allowance"));
}

#[test]
fn parsed_missing_usage_is_not_exported_as_zero() {
    let usage = codex_usage_from_json(serde_json::json!({
        "rate_limit": {
            "primary_window": {
                "limit_window_seconds": 18_000,
                "reset_at": 1_789_354_800
            }
        }
    }));
    let body = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(usage, "oauth")),
            )],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();

    assert!(body.contains("codexbar_provider_up{provider=\"codex\"} 1\n"));
    assert_eq!(
        samples(&body, "codexbar_quota_session_used_ratio").count(),
        0
    );
    assert_eq!(
        samples(&body, "codexbar_quota_session_reset_timestamp_seconds").count(),
        0
    );
}

#[test]
fn parsed_positional_fallback_without_cadence_is_not_exported() {
    let usage = codex_usage_from_json(serde_json::json!({
        "rate_limits": [
            { "used_percent": 10 },
            { "used_percent": 20 },
            { "used_percent": 30 },
            { "used_percent": 40 }
        ]
    }));
    let body = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(usage, "oauth")),
            )],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();

    for metric in [
        "codexbar_quota_session_used_ratio",
        "codexbar_quota_weekly_used_ratio",
        "codexbar_quota_monthly_used_ratio",
        "codexbar_quota_code_review_used_ratio",
    ] {
        assert_eq!(samples(&body, metric).count(), 0, "unexpected {metric}");
    }
}

#[test]
fn parsed_verified_cadences_and_code_review_are_exported() {
    let named = codex_usage_from_json(serde_json::json!({
        "rate_limit": {
            "primary_window": {
                "used_percent": 25,
                "limit_window_seconds": 18_000
            },
            "secondary_window": {
                "used_percent": 40,
                "limit_window_seconds": 604_800
            },
            "code_review_window": { "used_percent": 55 }
        }
    }));
    let named_body = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(named, "oauth")),
            )],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();
    assert!(named_body.contains("codexbar_quota_session_used_ratio{provider=\"codex\"} 0.25\n"));
    assert!(named_body.contains("codexbar_quota_weekly_used_ratio{provider=\"codex\"} 0.4\n"));
    assert!(
        named_body.contains("codexbar_quota_code_review_used_ratio{provider=\"codex\"} 0.55\n")
    );

    let array = codex_usage_from_json(serde_json::json!({
        "rate_limits": [
            { "used_percent": 45, "limit_window_seconds": 2_592_000 }
        ]
    }));
    let array_body = render_at(
        &metrics_snapshot(
            vec![provider(
                "codex",
                Ok(ProviderFetchResult::new(array, "oauth")),
            )],
            HashMap::new(),
        ),
        at(2),
    )
    .unwrap();
    assert!(array_body.contains("codexbar_quota_monthly_used_ratio{provider=\"codex\"} 0.45\n"));
}

#[test]
fn duplicate_series_invariant_failure_returns_http_500() {
    let mut snapshot = metrics_snapshot(
        vec![provider(
            "codex",
            Ok(ProviderFetchResult::new(
                usage(RateWindow::new(25.0)),
                "cli",
            )),
        )],
        HashMap::new(),
    );
    snapshot.providers.push(snapshot.providers[0].clone());

    let response = metrics_response(Some(&snapshot));

    assert!(response.starts_with("HTTP/1.1 500 Internal Server Error\r\n"));
    assert!(response.contains("codexbar_up 0\n"));
}

#[test]
fn freshness_metrics_are_deterministic_clamped_and_use_strict_staleness() {
    let snapshot = metrics_snapshot(
        vec![provider(
            "codex",
            Ok(ProviderFetchResult::new(
                usage(RateWindow::new(25.0)),
                "cli",
            )),
        )],
        HashMap::new(),
    );
    let at_threshold = render_at(
        &snapshot,
        snapshot.generated_at + chrono::Duration::seconds(180),
    )
    .unwrap();
    assert!(at_threshold.contains("codexbar_snapshot_age_seconds 180\n"));
    assert!(at_threshold.contains("codexbar_snapshot_stale 0\n"));

    let stale = render_at(
        &snapshot,
        snapshot.generated_at + chrono::Duration::seconds(181),
    )
    .unwrap();
    assert!(stale.contains("codexbar_snapshot_stale 1\n"));

    let before_provider_update = render_at(&snapshot, snapshot.generated_at).unwrap();
    assert!(
        before_provider_update
            .contains("codexbar_provider_data_age_seconds{provider=\"codex\"} 0\n")
    );
}

#[test]
fn partial_claude_failure_keeps_codex_metrics_usable() {
    let input = input_with_enabled(
        vec![
            provider(
                "codex",
                Ok(ProviderFetchResult::new(
                    usage(RateWindow::with_details(50.0, Some(300), None, None)),
                    "cli",
                )),
            ),
            provider("claude", Err("private failure".to_string())),
        ],
        HashMap::new(),
        ["codex", "claude", "cursor"]
            .into_iter()
            .map(str::to_string)
            .collect(),
    );
    let body = render_at(&MetricsSnapshot::from_collection(&input), at(2)).unwrap();

    assert!(body.contains("codexbar_provider_up{provider=\"codex\"} 1\n"));
    assert!(body.contains("codexbar_provider_up{provider=\"claude\"} 0\n"));
    assert!(body.contains("codexbar_provider_up{provider=\"cursor\"} 0\n"));
    assert!(body.contains("codexbar_quota_session_used_ratio{provider=\"codex\"} 0.5\n"));
    assert!(!body.contains("codexbar_quota_session_used_ratio{provider=\"claude\"}"));
    assert!(!body.contains("private failure"));

    let disabled = render_at(&metrics_snapshot(Vec::new(), HashMap::new()), at(2)).unwrap();
    assert_eq!(samples(&disabled, "codexbar_provider_up").count(), 0);
    assert!(disabled.contains("codexbar_up 1\n"));
}

#[tokio::test]
async fn scrape_reads_cache_and_single_flights_the_shared_snapshot_builder() {
    // The metrics route owns no provider client. Blocking the shared dashboard
    // builder proves scrapes return from cache and do not start a second path.
    let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
    let started_tx = Arc::new(Mutex::new(Some(started_tx)));
    let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
    let release_rx = Arc::new(Mutex::new(Some(release_rx)));
    let build_count = Arc::new(AtomicUsize::new(0));
    let payload = artifacts(input(
        vec![provider(
            "codex",
            Ok(ProviderFetchResult::new(
                usage(RateWindow::with_details(25.0, Some(300), None, None)),
                "cli",
            )),
        )],
        HashMap::new(),
    ));
    let builder_count = build_count.clone();
    let build: SnapshotArtifactsBuildFn<MetricsSnapshot> = Arc::new(move || {
        let started_tx = started_tx.clone();
        let release_rx = release_rx.clone();
        let build_count = builder_count.clone();
        let payload = payload.clone();
        Box::pin(async move {
            build_count.fetch_add(1, Ordering::SeqCst);
            if let Some(started_tx) = started_tx.lock().expect("poisoned").take() {
                started_tx
                    .send(())
                    .expect("background collection start receiver must remain alive");
            }
            let release_rx = release_rx.lock().expect("poisoned").take().unwrap();
            release_rx
                .await
                .expect("background collection release sender must remain alive");
            Ok(payload)
        })
    });
    let state = dashboard::DashboardState::stub_with_artifacts(
        build,
        3600,
        Some(DashboardIdentity::Redacted),
    );

    let first_snapshot = state.latest_metrics_snapshot();
    let first = metrics_response(first_snapshot.as_deref());
    assert!(first.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(first.contains("codexbar_up 0\n"));
    tokio::time::timeout(Duration::from_secs(5), started_rx)
        .await
        .expect("background collection did not start")
        .expect("background collection start sender dropped");

    let second_snapshot = state.latest_metrics_snapshot();
    let second = metrics_response(second_snapshot.as_deref());
    assert!(second.contains("codexbar_up 0\n"));
    assert_eq!(build_count.load(Ordering::SeqCst), 1);
    release_tx
        .send(())
        .expect("background collection must still be waiting");
    state.coordinator.get().await.unwrap();

    let ready_snapshot = state.latest_metrics_snapshot();
    let ready = metrics_response(ready_snapshot.as_deref());
    assert!(ready.contains("codexbar_up 1\n"));
    assert!(ready.contains("codexbar_quota_session_used_ratio"));
    assert_eq!(build_count.load(Ordering::SeqCst), 1);
}
