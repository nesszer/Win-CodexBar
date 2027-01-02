//! Pins the JSON the provider and account bridge commands send to the
//! webview: keys, key order, and null versus absent. The fixtures are the
//! wire contract. Also exports the core types that commands return directly,
//! which no exported shell type reaches as a dependency.

use std::collections::HashMap;
use std::path::PathBuf;

use chrono::{DateTime, TimeZone, Utc};
use codexbar::codex_accounts::{
    AccountUsageSnapshot, CodexAccount, CodexAccountSource, CodexSwitchResult,
    CreditsBalanceSnapshot, UsageWindowSnapshot,
};
use codexbar::core::{CostDailyPoint, CostSnapshot, ProviderStateKind, SubscriptionMetadata};
use codexbar::providers::claude::claude_swap::{
    ClaudeSwapAccount, ClaudeSwapAccountAction, ClaudeSwapAccountSource,
    ClaudeSwapHistoricalUsageDto, ClaudeSwapScopedWindowDto, ClaudeSwapSessionForecastDto,
    ClaudeSwapSpendWindowDto, ClaudeSwapUsageWindowDto,
};
use codexbar::providers::grok::accounts::{GrokAccount, GrokAccountUsage};
use serde::Serialize;
use ts_rs::TS;
use uuid::Uuid;

use super::*;

fn at(day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, day, hour, 0, 0).unwrap()
}

fn assert_wire(value: &impl Serialize, fixture: &str) {
    let actual = serde_json::to_string_pretty(value).expect("payload serializes") + "\n";
    assert_eq!(actual, fixture);
}

#[test]
fn export_bindings_core_command_roots() {
    let cfg = ts_rs::Config::from_env();
    CodexSwitchResult::export_all(&cfg).expect("could not export CodexSwitchResult");
    GrokAccount::export_all(&cfg).expect("could not export GrokAccount");
    GrokAccountUsage::export_all(&cfg).expect("could not export GrokAccountUsage");
}

fn window(used_percent: f64) -> RateWindowSnapshot {
    RateWindowSnapshot {
        used_percent,
        remaining_percent: 100.0 - used_percent,
        window_minutes: Some(300),
        resets_at: Some("2026-11-28T15:00:00+00:00".to_string()),
        ..RateWindowSnapshot::default()
    }
}

fn empty_provider_detail() -> ProviderDetail {
    ProviderDetail {
        id: "codex".to_string(),
        display_name: "Codex".to_string(),
        enabled: false,
        auto_resume_after_quota_reset: false,
        auto_resume_supported: false,
        optional_details_supported: false,
        optional_details_enabled: false,
        email: None,
        plan: None,
        auth_type: None,
        source_label: None,
        organization: None,
        last_updated: None,
        session: None,
        weekly: None,
        primary_label: None,
        secondary_label: None,
        model_specific: None,
        tertiary: None,
        tertiary_label_key: None,
        monthly_plan_window_id: None,
        tokens_per_minute_metric: false,
        named_extra_metrics: Vec::new(),
        primary_metric_label: None,
        extra_rate_windows: Vec::new(),
        usage_items: Vec::new(),
        hidden_usage_item_ids: Vec::new(),
        inventory: Vec::new(),
        display_details: Vec::new(),
        subscription: None,
        cost: None,
        pace_authoritative: true,
        pace: None,
        open_ai_api_usage: None,
        last_error: None,
        error_state: None,
        dashboard_url: None,
        status_page_url: None,
        buy_credits_url: None,
        has_snapshot: false,
        usage_source: None,
        cookie_source: None,
        region: None,
        manual_cookie_missing: false,
        accepts_manual_user_agent: false,
        cookie_sign_in_supported: false,
        window_paces: None,
        opens_cli_login: false,
        region_heading_key: None,
    }
}

fn full_provider_detail() -> ProviderDetail {
    ProviderDetail {
        id: "codex".to_string(),
        display_name: "Codex".to_string(),
        enabled: true,
        auto_resume_after_quota_reset: true,
        auto_resume_supported: true,
        optional_details_supported: true,
        optional_details_enabled: true,
        email: Some("user@example.com".to_string()),
        plan: Some("Pro".to_string()),
        auth_type: Some("oauth".to_string()),
        source_label: Some("OAuth".to_string()),
        organization: Some("Acme".to_string()),
        last_updated: Some("2026-11-28T10:00:00+00:00".to_string()),
        session: Some(window(25.0)),
        weekly: Some(window(50.0)),
        primary_label: Some("Personal budget".to_string()),
        secondary_label: Some("Team budget".to_string()),
        model_specific: Some(window(10.0)),
        tertiary: Some(window(75.0)),
        tertiary_label_key: Some("monthlyLabel"),
        monthly_plan_window_id: Some("monthly-plan"),
        tokens_per_minute_metric: true,
        named_extra_metrics: vec![NamedExtraMetricOption {
            id: "grok-bot",
            label: "Grok Bot",
        }],
        primary_metric_label: Some("Credits"),
        extra_rate_windows: vec![NamedRateWindowSnapshot {
            id: "extra-1".to_string(),
            title: "Extra".to_string(),
            window: window(5.0),
            fallback_lane: true,
            icon_fallback: Some(codexbar::core::IconLane::Primary),
        }],
        usage_items: vec![ProviderUsageItemSnapshot {
            id: "primary".to_string(),
            title: "Session".to_string(),
            available: true,
            requires_cost_summary: true,
        }],
        hidden_usage_item_ids: vec!["extra-1".to_string()],
        inventory: vec![ProviderInventoryItemSnapshot {
            id: "reset-credit".to_string(),
            title: "Reset credits".to_string(),
            available_count: 2,
            next_expires_at: Some("2026-12-15T00:00:00+00:00".to_string()),
        }],
        display_details: vec![ProviderDisplayDetailSnapshot {
            id: "detail-1".to_string(),
            section_title: Some("Details".to_string()),
            title: "Requests".to_string(),
            value: "120".to_string(),
            secondary_value: None,
            progress: None,
            chart: None,
            hides_at: None,
        }],
        subscription: Some(SubscriptionMetadataSnapshot {
            starts_at: Some("2026-01-01T00:00:00+00:00".to_string()),
            expires_at: None,
            renews_at: Some("2027-01-01T00:00:00+00:00".to_string()),
            renews_at_is_date_only: true,
            expires_at_is_date_only: false,
        }),
        cost: Some(CostSnapshotBridge {
            used: 12.5,
            limit: Some(100.0),
            remaining: Some(87.5),
            currency_code: "USD".to_string(),
            currency_symbol: None,
            period: "month".to_string(),
            resets_at: Some("2026-12-01T00:00:00+00:00".to_string()),
            formatted_used: "$12.50".to_string(),
            formatted_limit: Some("$100.00".to_string()),
            balance: None,
            balance_updated_at: None,
            account_id: None,
            formatted_balance: None,
            daily: Vec::new(),
            always_visible: false,
            folded_into_primary: false,
            pay_as_you_go: false,
            title_key: None,
        }),
        pace_authoritative: true,
        pace: Some(PaceSnapshot {
            stage: "on_track".to_string(),
            delta_percent: 0.5,
            will_last_to_reset: true,
            eta_seconds: None,
            expected_used_percent: 24.5,
            actual_used_percent: 25.0,
            monthly_limit_block: None,
        }),
        open_ai_api_usage: Some(OpenAiApiUsageSnapshot {
            history_days: 30,
            project_id: Some("proj_abc".to_string()),
            daily: Vec::new(),
        }),
        last_error: Some("Rate limited".to_string()),
        error_state: Some(ProviderStateKind::ExpiredSession),
        dashboard_url: Some("https://example.com/dashboard".to_string()),
        status_page_url: Some("https://status.example.com".to_string()),
        buy_credits_url: Some("https://example.com/credits".to_string()),
        has_snapshot: true,
        usage_source: Some("oauth".to_string()),
        cookie_source: Some("manual".to_string()),
        region: Some("global".to_string()),
        manual_cookie_missing: true,
        accepts_manual_user_agent: true,
        cookie_sign_in_supported: true,
        opens_cli_login: false,
        region_heading_key: None,
        window_paces: Some(vec![WindowPaceDetail {
            window_id: "primary".to_string(),
            budget: Some(PaceBudgetSnapshot {
                now: 20.0,
                next_hour: 30.0,
                next_five_hours: 70.0,
                today: 50.0,
            }),
            chart: Some(PaceChartSnapshot {
                elapsed_percent: 40.0,
                used_percent: 20.0,
                projected_percent: 50.0,
            }),
        }]),
    }
}

#[test]
fn empty_provider_detail_wire_shape() {
    assert_wire(
        &empty_provider_detail(),
        include_str!("bridge/fixtures/provider_detail_empty.json"),
    );
}

#[test]
fn full_provider_detail_wire_shape() {
    assert_wire(
        &full_provider_detail(),
        include_str!("bridge/fixtures/provider_detail_full.json"),
    );
}

#[test]
fn empty_provider_chart_data_wire_shape() {
    let chart = ProviderChartData {
        provider_id: "claude".to_string(),
        cost_history: Vec::new(),
        credits_history: Vec::new(),
        usage_breakdown: Vec::new(),
        local_usage: None,
        tokens_history: Vec::new(),
        tokens_incomplete: false,
        cost_incomplete: false,
        quota_window_history: None,
    };
    assert_wire(
        &chart,
        include_str!("bridge/fixtures/provider_chart_data_empty.json"),
    );
}

#[test]
fn full_provider_chart_data_wire_shape() {
    let chart = ProviderChartData {
        provider_id: "claude".to_string(),
        cost_history: vec![
            DailyCostPoint {
                date: "2026-11-27".to_string(),
                value: Some(3.5),
                incomplete_request_count: Some(2),
                unpriced_request_count: None,
            },
            DailyCostPoint {
                date: "2026-11-28".to_string(),
                value: None,
                incomplete_request_count: None,
                unpriced_request_count: Some(4),
            },
        ],
        credits_history: vec![DailyCostPoint {
            date: "2026-11-28".to_string(),
            value: Some(10.0),
            incomplete_request_count: None,
            unpriced_request_count: None,
        }],
        usage_breakdown: vec![DailyUsageBreakdown {
            day: "2026-11-28".to_string(),
            services: vec![ServiceUsagePoint {
                service: "CLI".to_string(),
                credits_used: 4.0,
            }],
            total_credits_used: 4.0,
        }],
        local_usage: Some(ProviderLocalUsageSummary {
            today_cost: Some(1.25),
            thirty_day_cost: Some(40.0),
            thirty_day_tokens: Some(1_200_000),
            period_cost: Some(12.0),
            period_tokens: Some(300_000),
            reporting_period: "7d".to_string(),
            latest_tokens: Some(4_000),
            top_model: Some("claude-sonnet".to_string()),
            estimate_note: "Estimated from local logs".to_string(),
            token_cost_updated_at_ms: 1_764_324_000_000,
            incomplete_request_count: Some(3),
            tokens_are_lower_bound: false,
            today_unpriced_request_count: None,
            period_unpriced_request_count: None,
            tokens_only_until_priced: false,
        }),
        tokens_history: vec![DailyTokenPoint {
            date: "2026-11-28".to_string(),
            tokens: 50_000,
        }],
        tokens_incomplete: true,
        cost_incomplete: true,
        quota_window_history: Some(QuotaWindowHistoryBridge {
            provider_id: "claude".to_string(),
            account_scope: Some("account-1".to_string()),
            windows: vec![QuotaWindowHistoryPoint {
                offset: 0,
                start: "2026-11-28T10:00:00+00:00".to_string(),
                end: "2026-11-28T15:00:00+00:00".to_string(),
                total_tokens: Some(20_000),
                total_cost_usd: None,
                tokens_are_complete: true,
                cost_is_complete: false,
                entry_count: 14,
                boundaries_are_estimated: true,
            }],
            history_coverage_established: true,
        }),
    };
    assert_wire(
        &chart,
        include_str!("bridge/fixtures/provider_chart_data_full.json"),
    );
}

fn codex_account(id: Uuid) -> CodexAccount {
    CodexAccount {
        id,
        nickname: Some("Work".to_string()),
        email_hint: Some("user@example.com".to_string()),
        auth_subject: Some("auth0|abc".to_string()),
        provider_account_id: Some("acct_legacy".to_string()),
        workspace_account_id: Some("acct_workspace".to_string()),
        codex_home_path: PathBuf::from("managed-homes/work"),
        source: CodexAccountSource::ManagedByApp,
        created_at: at(1, 8),
        updated_at: at(20, 9),
        last_authenticated_at: Some(at(20, 9)),
    }
}

fn codex_snapshot() -> AccountUsageSnapshot {
    let mut cost = CostSnapshot::new(4.5, "USD", "Monthly");
    cost.limit = Some(50.0);
    cost.resets_at = Some(at(30, 0));
    cost.updated_at = at(28, 10);
    cost.balance = Some(20.0);
    cost.balance_updated_at = Some(at(28, 10));
    cost.account_id = Some("acct_workspace".to_string());
    cost.daily = vec![CostDailyPoint {
        day: "2026-11-28".to_string(),
        amount: 1.5,
    }];
    cost.always_visible = true;
    AccountUsageSnapshot {
        email: Some("user@example.com".to_string()),
        provider_account_id: Some("acct_workspace".to_string()),
        plan: Some("plus".to_string()),
        allowed: Some(true),
        limit_reached: Some(false),
        primary_window: Some(UsageWindowSnapshot {
            used_percent: 30.0,
            reset_at: Some(at(28, 15)),
            limit_window_seconds: 18_000,
        }),
        secondary_window: Some(UsageWindowSnapshot {
            used_percent: 60.0,
            reset_at: None,
            limit_window_seconds: 604_800,
        }),
        credits: Some(CreditsBalanceSnapshot {
            has_credits: true,
            unlimited: false,
            balance: Some(12.0),
        }),
        cost: Some(cost),
        subscription: Some(SubscriptionMetadata {
            starts_at: Some(at(1, 0)),
            expires_at: None,
            renews_at: Some(at(30, 0)),
            renews_at_is_date_only: true,
            expires_at_is_date_only: false,
        }),
        updated_at: at(28, 10),
    }
}

#[test]
fn empty_codex_accounts_state_wire_shape() {
    let state = CodexAccountsStateBridge {
        accounts: Vec::new(),
        display_names: HashMap::new(),
        account_ordinals: HashMap::new(),
        snapshots: HashMap::new(),
        needs_authentication: HashMap::new(),
    };
    assert_wire(
        &state,
        include_str!("bridge/fixtures/codex_accounts_state_empty.json"),
    );
}

#[test]
fn full_codex_accounts_state_wire_shape() {
    let id = Uuid::parse_str("6f1c2a9e-3b7d-4e1a-9c2f-5d8e7a6b4c3d").unwrap();
    let mut ambient =
        codex_account(Uuid::parse_str("0b5e8f7a-1c2d-4e3f-8a9b-7c6d5e4f3a2b").unwrap());
    ambient.nickname = None;
    ambient.email_hint = None;
    ambient.auth_subject = None;
    ambient.provider_account_id = None;
    ambient.workspace_account_id = None;
    ambient.codex_home_path = PathBuf::from(".codex");
    ambient.source = CodexAccountSource::Ambient;
    ambient.last_authenticated_at = None;
    let state = CodexAccountsStateBridge {
        accounts: vec![codex_account(id), ambient],
        display_names: HashMap::from([(id, "Work".to_string())]),
        account_ordinals: HashMap::from([(id, 1)]),
        snapshots: HashMap::from([(id, CodexAccountUsageSnapshot::from(&codex_snapshot()))]),
        needs_authentication: HashMap::from([(id, true)]),
    };
    assert_wire(
        &state,
        include_str!("bridge/fixtures/codex_accounts_state_full.json"),
    );
}

fn token_support() -> TokenAccountSupportBridge {
    TokenAccountSupportBridge {
        provider_id: "claude".to_string(),
        display_name: "Claude".to_string(),
        title: "Session tokens".to_string(),
        subtitle: "Paste a session key".to_string(),
        placeholder: "sk-ant-...".to_string(),
    }
}

#[test]
fn empty_provider_token_accounts_wire_shape() {
    let accounts = ProviderTokenAccountsBridge {
        provider_id: "claude".to_string(),
        support: token_support(),
        accounts: Vec::new(),
        active_index: 0,
        activation_error: None,
    };
    assert_wire(
        &accounts,
        include_str!("bridge/fixtures/provider_token_accounts_empty.json"),
    );
}

#[test]
fn full_provider_token_accounts_wire_shape() {
    let accounts = ProviderTokenAccountsBridge {
        provider_id: "claude".to_string(),
        support: token_support(),
        accounts: vec![
            TokenAccountBridge {
                id: "token-1".to_string(),
                label: "Work".to_string(),
                added_at: "2026-11-01T08:00:00+00:00".to_string(),
                last_used: Some("2026-11-28T10:00:00+00:00".to_string()),
                is_active: true,
                claude_config_directory: Some("C:/Users/user/.claude-work".to_string()),
                claude_config_directory_available: true,
            },
            TokenAccountBridge {
                id: "token-2".to_string(),
                label: "Personal".to_string(),
                added_at: "2026-11-02T08:00:00+00:00".to_string(),
                last_used: None,
                is_active: false,
                claude_config_directory: None,
                claude_config_directory_available: false,
            },
        ],
        active_index: 0,
        activation_error: None,
    };
    assert_wire(
        &accounts,
        include_str!("bridge/fixtures/provider_token_accounts_full.json"),
    );
}

fn usage_window(used_percent: f64) -> ClaudeSwapUsageWindowDto {
    ClaudeSwapUsageWindowDto {
        used_percent,
        resets_at: Some(at(28, 15)),
    }
}

fn claude_swap_account() -> ClaudeSwapAccount {
    let scoped = vec![ClaudeSwapScopedWindowDto {
        name: "Opus only".to_string(),
        used_percent: 12.0,
        resets_at: None,
    }];
    let spend = Some(ClaudeSwapSpendWindowDto {
        used: 5.0,
        limit: 20.0,
        used_percent: 25.0,
        currency_code: Some("USD".to_string()),
        resets_at: Some(at(30, 0)),
    });
    ClaudeSwapAccount {
        id: "claude-swap:2".to_string(),
        source: ClaudeSwapAccountSource::ClaudeSwap,
        slot: 2,
        label: "Work".to_string(),
        email: Some("user@example.com".to_string()),
        organization: Some("Acme".to_string()),
        alias: Some("Work".to_string()),
        is_active: true,
        action: Some(ClaudeSwapAccountAction::Switch),
        is_disabled: false,
        status: "ok".to_string(),
        error: None,
        five_hour: Some(usage_window(40.0)),
        seven_day: Some(usage_window(70.0)),
        scoped: scoped.clone(),
        spend: spend.clone(),
        usage_fetched_at: Some(at(28, 10)),
        historical_usage: Some(ClaudeSwapHistoricalUsageDto {
            five_hour: Some(usage_window(35.0)),
            seven_day: None,
            scoped,
            spend,
            fetched_at: at(27, 10),
            provenance: "source_reported_last_good",
        }),
        session_equivalent_forecast: Some(ClaudeSwapSessionForecastDto {
            estimated_windows_to_exhaust_weekly: 6.5,
            windows_until_reset: 4,
            available_windows_until_reset: 3.5,
            sample_count: 12,
            weekly_resets_at: at(30, 12),
            weekly_used_percent: 70.0,
        }),
    }
}

#[test]
fn empty_claude_swap_accounts_state_wire_shape() {
    let state = ClaudeSwapAccountsState {
        enabled: false,
        source: ClaudeSwapAccountSource::default(),
        executable_configured: false,
        accounts: Vec::new(),
        error: None,
    };
    assert_wire(
        &state,
        include_str!("bridge/fixtures/claude_swap_accounts_state_empty.json"),
    );
}

#[test]
fn full_claude_swap_accounts_state_wire_shape() {
    let mut pooled = claude_swap_account();
    pooled.id = "tcr:3".to_string();
    pooled.source = ClaudeSwapAccountSource::Tcr;
    pooled.slot = 3;
    pooled.email = None;
    pooled.organization = None;
    pooled.alias = None;
    pooled.is_active = false;
    pooled.action = Some(ClaudeSwapAccountAction::Reauthenticate);
    pooled.is_disabled = true;
    pooled.status = "token_expired".to_string();
    pooled.error = Some("Token expired".to_string());
    pooled.five_hour = None;
    pooled.seven_day = None;
    pooled.scoped = Vec::new();
    pooled.spend = None;
    pooled.usage_fetched_at = None;
    pooled.historical_usage = None;
    pooled.session_equivalent_forecast = None;
    let state = ClaudeSwapAccountsState {
        enabled: true,
        source: ClaudeSwapAccountSource::Tcr,
        executable_configured: true,
        accounts: vec![claude_swap_account(), pooled],
        error: Some("tcr list failed".to_string()),
    };
    assert_wire(
        &state,
        include_str!("bridge/fixtures/claude_swap_accounts_state_full.json"),
    );
}

#[test]
fn empty_hooks_config_wire_shape() {
    let snapshot = HooksConfigSnapshot {
        enabled: false,
        settings_enabled: false,
        file_enabled: false,
        rules: Vec::new(),
        path: "C:/Users/user/AppData/Roaming/CodexBar/hooks.json".to_string(),
        error: None,
        max_rules: 32,
        max_arguments: 16,
    };
    assert_wire(
        &snapshot,
        include_str!("bridge/fixtures/hooks_config_empty.json"),
    );
}

#[test]
fn full_hooks_config_wire_shape() {
    let snapshot = HooksConfigSnapshot {
        enabled: true,
        settings_enabled: true,
        file_enabled: true,
        rules: vec![
            HookRulePayload {
                enabled: true,
                event: Some("quota_low".to_string()),
                events: vec!["quota_reached".to_string()],
                provider: Some("codex".to_string()),
                threshold: Some(0.8),
                executable: "C:/tools/notify.exe".to_string(),
                arguments: vec!["--title".to_string(), "Quota".to_string()],
                timeout_secs: 30,
            },
            HookRulePayload {
                enabled: false,
                event: None,
                events: Vec::new(),
                provider: None,
                threshold: None,
                executable: "notify".to_string(),
                arguments: Vec::new(),
                timeout_secs: 10,
            },
        ],
        path: "C:/Users/user/AppData/Roaming/CodexBar/hooks.json".to_string(),
        error: Some("hooks.json could not be read".to_string()),
        max_rules: 32,
        max_arguments: 16,
    };
    assert_wire(
        &snapshot,
        include_str!("bridge/fixtures/hooks_config_full.json"),
    );
}
