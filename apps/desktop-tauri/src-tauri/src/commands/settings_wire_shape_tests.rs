//! Byte-for-byte wire fixtures for the settings-surface payloads (B3a).
//!
//! The fixtures live in `bridge/fixtures/`. Times, IDs and secrets are fixed
//! synthetic values so the files never churn.

use std::collections::{BTreeSet, HashMap};

use chrono::{DateTime, TimeZone, Utc};
use codexbar::agent_sessions::{
    AgentSession, AgentSessionActivity, AgentSessionDiscoveryResult, AgentSessionFocusTarget,
    AgentSessionHostResult, AgentSessionProvider, AgentSessionSource, AgentSessionState,
    AgentSessionWorkspace, PiSessionDialect, SessionFocusResult,
};
use codexbar::codex_workspaces::{
    CodexLocalProjectUsageSnapshot, CodexSessionDetails, CodexSessionRequest,
    CodexSessionToolActivity, CodexSessionTurn, CodexToolOperation, CodexToolOperationKind,
    CodexToolOperationOutcome, CodexToolOperationTiming, CostEstimate, DailyPoint, ProjectUsage,
    SessionDetailCheckpoint, SessionUsage, SourceStatus, UsageTotals,
};
use codexbar::cost_scanner::TokenActivityDay;
use codexbar::settings::{HttpServerConfig, HttpServerValidationError};
use codexbar::sound::NotificationSoundEvent;
use codexbar::spend_contract::{
    CostCoverageCounts, CostProvenance, ImportedSpendSource, LocalCostEstimate, SpendActivityCell,
    SpendContract, SpendDailyPoint, SpendModelRow, SpendTokenMix,
};
use codexbar::spend_model_ranking::{
    SpendModelCurrencyGroup, SpendModelRankingRow, SpendModelShareBasis,
};
use codexbar::spend_trend::{
    SpendTrend, SpendTrendDailyPoint, SpendTrendHourSlot, SpendTrendHourlyDay,
    SpendTrendHourlyPoint, SpendTrendSource,
};
use serde::Serialize;
use ts_rs::TS;

use super::*;
use crate::http_server::{HttpServerSnapshot, HttpServerStatus};
use crate::surface_target::SurfaceTarget;
use crate::tray_visibility::TrayVisibilityStatusDto;
use codexbar::tray::visibility::{PromotionStateSafe, TrayVisibilitySupport};

fn at(day: u32, hour: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, day, hour, 0, 0).unwrap()
}

fn assert_wire(value: &impl Serialize, fixture: &str) {
    let actual = serde_json::to_string_pretty(value).expect("payload serializes") + "\n";
    assert_eq!(actual, fixture);
}

/// Core roots that no exported shell type reaches.
#[test]
fn export_bindings_settings_core_roots() {
    let cfg = ts_rs::Config::from_env();
    AgentSessionDiscoveryResult::export_all(&cfg)
        .expect("could not export AgentSessionDiscoveryResult");
    SessionFocusResult::export_all(&cfg).expect("could not export SessionFocusResult");
    CodexLocalProjectUsageSnapshot::export_all(&cfg)
        .expect("could not export CodexLocalProjectUsageSnapshot");
    CodexSessionToolActivity::export_all(&cfg).expect("could not export CodexSessionToolActivity");
    CodexSessionDetails::export_all(&cfg).expect("could not export CodexSessionDetails");
    SessionDetailCheckpoint::export_all(&cfg).expect("could not export SessionDetailCheckpoint");
    NotificationSoundEvent::export_all(&cfg).expect("could not export NotificationSoundEvent");
}

fn coverage() -> CostCoverageCounts {
    CostCoverageCounts {
        priced: 12,
        unpriced: 1,
        unmetered: 2,
        estimated: 3,
    }
}

fn token_mix() -> SpendTokenMix {
    let mut mix = SpendTokenMix::default();
    mix.input_tokens = Some(120_000);
    mix.output_tokens = Some(8_000);
    mix.cache_read_tokens = Some(64_000);
    mix.cache_creation_tokens = Some(4_000);
    mix.reasoning_tokens = Some(2_000);
    mix
}

fn totals() -> UsageTotals {
    UsageTotals {
        input_tokens: 120_000,
        cached_input_tokens: 64_000,
        output_tokens: 8_000,
        total_tokens: 128_000,
    }
}

fn cost_estimate() -> CostEstimate {
    CostEstimate {
        known_usd: 1.25,
        unknown_tokens: 3_000,
    }
}

/// The turn-performance types are not re-exported from `codex_workspaces`, so the
/// value is built through serde like the sidecar loader does.
fn turn_performance<T: serde::de::DeserializeOwned>() -> T {
    serde_json::from_value(serde_json::json!({
        "sampleCount": 4,
        "outputTokensPerSecond": 42.5,
        "medianDurationMilliseconds": 1800.0,
        "medianFirstTokenMilliseconds": 650.0,
        "firstTokenSampleCount": 3,
        "details": {
            "p95DurationMilliseconds": 4200.0,
            "p95FirstTokenMilliseconds": null,
            "outputRateLowerQuartile": 30.0,
            "outputRateUpperQuartile": 55.0,
            "cachedInputFraction": 0.5,
            "cacheSampleCount": 4,
            "groups": [{
                "model": "gpt-5-codex",
                "reasoningEffort": "high",
                "sampleCount": 4,
                "firstTokenSampleCount": 3,
                "medianFirstTokenMilliseconds": 650.0,
                "medianDurationMilliseconds": 1800.0,
                "outputTokensPerSecond": 42.5
            }]
        }
    }))
    .expect("turn performance fixture parses")
}

fn session_usage() -> SessionUsage {
    SessionUsage {
        id: "019a0000-0000-7000-8000-000000000001".into(),
        project_id: "project-alpha".into(),
        display_title: "Refactor settings bridge".into(),
        cwd: Some("D:\\work\\alpha".into()),
        started_at: Some(at(20, 9)),
        latest_activity: Some(at(20, 11)),
        totals: totals(),
        cost_estimate: cost_estimate(),
        top_model: Some("gpt-5-codex".into()),
        turn_performance: Some(turn_performance()),
    }
}

fn project_usage() -> ProjectUsage {
    ProjectUsage {
        id: "project-alpha".into(),
        display_name: "alpha".into(),
        path: Some("D:\\work\\alpha".into()),
        totals: totals(),
        cost_estimate: cost_estimate(),
        session_count: 1,
        latest_activity: Some(at(20, 11)),
        top_model: Some("gpt-5-codex".into()),
        top_sessions: vec![session_usage()],
        is_projectless: false,
    }
}

fn model_row() -> SpendModelRow {
    SpendModelRow {
        model: "gpt-5-codex".into(),
        cost_usd: Some(1.25),
        input_tokens: Some(120_000),
        output_tokens: Some(8_000),
        cache_read_tokens: Some(64_000),
        total_tokens: Some(128_000),
        custom_pricing: true,
    }
}

fn spend_daily() -> SpendDailyPoint {
    SpendDailyPoint {
        day: "2026-11-20".into(),
        cost_usd: Some(1.25),
        total_tokens: Some(128_000),
    }
}

fn activity_cell() -> SpendActivityCell {
    SpendActivityCell {
        weekday: 4,
        hour: 9,
        conversations: 2,
    }
}

fn full_contract() -> SpendContract {
    SpendContract {
        provider_id: "codex".into(),
        history_days: 30,
        reporting_period: "30d".into(),
        known_cost_usd: Some(1.25),
        known_zero: false,
        provenance: CostProvenance::ListPriceEstimate,
        price_coverage: coverage(),
        price_coverage_ratio: Some(0.75),
        history_coverage_established: true,
        token_mix: token_mix(),
        token_total: Some(128_000),
        conversation_count: 1,
        models: vec![model_row()],
        projects: vec![project_usage()],
        conversations: vec![session_usage()],
        daily: vec![spend_daily()],
        hourly_activity: vec![activity_cell()],
        project_source_status: Some(SourceStatus::Complete),
        custom_pricing_active: true,
        imports: vec![ImportedSpendSource {
            source_id: "opencode".into(),
            display_name: "OpenCode".into(),
            request_count: 5,
            conversation_count: 2,
            known_cost_usd: Some(0.4),
            provenance: CostProvenance::VendorMetered,
            token_mix: token_mix(),
            token_total: Some(198_000),
            coverage: coverage(),
            models: vec![model_row()],
            daily: vec![spend_daily()],
            hourly_activity: vec![activity_cell()],
        }],
    }
}

fn empty_contract() -> SpendContract {
    SpendContract {
        provider_id: "claude".into(),
        history_days: 0,
        reporting_period: String::new(),
        known_cost_usd: None,
        known_zero: true,
        provenance: CostProvenance::Unknown,
        price_coverage: CostCoverageCounts::default(),
        price_coverage_ratio: None,
        history_coverage_established: false,
        token_mix: SpendTokenMix::default(),
        token_total: None,
        conversation_count: 0,
        models: Vec::new(),
        projects: Vec::new(),
        conversations: Vec::new(),
        daily: Vec::new(),
        hourly_activity: Vec::new(),
        project_source_status: None,
        custom_pricing_active: false,
        imports: Vec::new(),
    }
}

fn local_estimate() -> LocalCostEstimate {
    LocalCostEstimate {
        known_subtotal_usd: Some(0.9),
        coverage: coverage(),
        unpriced_models: BTreeSet::from(["mystery-model".to_string()]),
    }
}

#[test]
fn usage_spend_summary_full_wire_shape() {
    let summary = UsageSpendSummary {
        rows: vec![
            UsageSpendRow {
                provider_id: "codex".into(),
                display_name: "Codex".into(),
                seven_day: Some(4.5),
                thirty_day: Some(18.75),
                seven_day_estimate: Some(local_estimate()),
                thirty_day_estimate: Some(local_estimate()),
                period_estimate: None,
                seven_day_tokens: Some(900_000),
                thirty_day_tokens: Some(3_600_000),
                seven_day_tokens_lower_bound: true,
                thirty_day_tokens_lower_bound: true,
                period_cost: Some(18.75),
                period_cost_is_partial: false,
                period_tokens: Some(3_600_000),
                period_tokens_lower_bound: false,
                currency: "USD".into(),
                source: "local".into(),
                included_in_overview: true,
                daily: vec![UsageSpendDailyPoint {
                    day: "2026-11-20".into(),
                    amount: 1.25,
                }],
                refreshing: true,
                stale_updated_at: Some("2026-11-20T11:00:00Z".into()),
            },
            UsageSpendRow {
                provider_id: "claude".into(),
                display_name: "Claude".into(),
                seven_day: None,
                thirty_day: None,
                seven_day_estimate: None,
                thirty_day_estimate: None,
                period_estimate: None,
                seven_day_tokens: None,
                thirty_day_tokens: None,
                seven_day_tokens_lower_bound: false,
                thirty_day_tokens_lower_bound: false,
                period_cost: None,
                period_cost_is_partial: false,
                period_tokens: None,
                period_tokens_lower_bound: false,
                currency: "USD".into(),
                source: "api".into(),
                included_in_overview: false,
                daily: Vec::new(),
                refreshing: false,
                stale_updated_at: None,
            },
        ],
        contract: full_contract(),
        reporting_period: "30d".into(),
        reporting_day: "2026-11-20".into(),
        dashboard_timezone: "Europe/Berlin".into(),
        cost_tracking_enabled: true,
        token_activity: vec![TokenActivitySource {
            provider_id: "codex".into(),
            days: vec![
                TokenActivityDay {
                    day: "2026-11-20".into(),
                    total_tokens: Some(128_000),
                    is_scanned: true,
                },
                TokenActivityDay {
                    day: "2026-11-21".into(),
                    total_tokens: None,
                    is_scanned: false,
                },
            ],
        }],
        model_groups: vec![SpendModelCurrencyGroup {
            currency: "USD".into(),
            basis: Some(SpendModelShareBasis::Cost),
            partial: false,
            model_count: 1,
            collapsed_row_count: 1,
            rows: vec![SpendModelRankingRow {
                provider_id: "codex".into(),
                provider_name: "Codex".into(),
                model: "gpt-5".into(),
                cost_usd: Some(12.0),
                total_tokens: Some(170),
                share: Some(1.0),
            }],
        }],
        trend: Some(SpendTrend {
            start_day: "2026-11-14".into(),
            end_day: "2026-11-20".into(),
            time_zone: "Europe/Berlin".into(),
            sources: vec![SpendTrendSource {
                id: "codex".into(),
                provider_id: "codex".into(),
                display_name: "Codex".into(),
                known_zero: false,
            }],
            daily: vec![SpendTrendDailyPoint {
                source_id: "codex".into(),
                day: "2026-11-20".into(),
                cost_usd: Some(1.25),
            }],
            hourly: vec![SpendTrendHourlyPoint {
                source_id: "codex".into(),
                hour: "2026-11-20T09:00:00+01:00".into(),
                cost_usd: None,
            }],
            hourly_days: vec![SpendTrendHourlyDay {
                day: "2026-11-20".into(),
                start: "2026-11-20T00:00:00+01:00".into(),
                end: "2026-11-21T00:00:00+01:00".into(),
                hours: vec![SpendTrendHourSlot {
                    start: "2026-11-20T00:00:00+01:00".into(),
                    offset_minutes: 60,
                }],
            }],
        }),
    };
    assert_wire(
        &summary,
        include_str!("bridge/fixtures/usage_spend_summary_full.json"),
    );
}

#[test]
fn usage_spend_summary_empty_wire_shape() {
    let summary = UsageSpendSummary {
        rows: Vec::new(),
        contract: empty_contract(),
        reporting_period: "7d".into(),
        reporting_day: "2026-11-20".into(),
        dashboard_timezone: "UTC".into(),
        cost_tracking_enabled: false,
        token_activity: Vec::new(),
        trend: None,
        model_groups: Vec::new(),
    };
    assert_wire(
        &summary,
        include_str!("bridge/fixtures/usage_spend_summary_empty.json"),
    );
}

#[test]
fn codex_local_project_usage_snapshot_wire_shape() {
    let snapshot = CodexLocalProjectUsageSnapshot {
        updated_at: at(20, 12),
        history_days: 30,
        scope_signature: "scope-0001".into(),
        indexed_file_count: 12,
        skipped_file_count: 1,
        total: totals(),
        sessions: vec![session_usage()],
        projects: vec![project_usage()],
        daily: vec![DailyPoint {
            day: "2026-11-20".into(),
            total_tokens: 128_000,
            cached_input_tokens: 64_000,
            estimated_cost_usd: Some(1.25),
        }],
        source_status: SourceStatus::CatalogLocked,
    };
    assert_wire(
        &snapshot,
        include_str!("bridge/fixtures/codex_local_project_usage_snapshot.json"),
    );
}

#[test]
fn codex_session_details_wire_shape() {
    let details = CodexSessionDetails {
        session_id: "019a0000-0000-7000-8000-000000000001".into(),
        request_count: 2,
        turns: vec![
            CodexSessionTurn {
                turn_id: Some("turn-1".into()),
                first_activity: Some(at(20, 9)),
                last_activity: Some(at(20, 10)),
                input_tokens: 60_000,
                cached_input_tokens: 32_000,
                output_tokens: 4_000,
                reasoning_tokens: Some(1_000),
                total_tokens: 64_000,
                request_count: 1,
                cost_usd: Some(0.6),
                requests: vec![CodexSessionRequest {
                    id: "request-1".into(),
                    model_name: "gpt-5-codex".into(),
                    timestamp: Some(at(20, 9)),
                    input_tokens: 60_000,
                    cached_input_tokens: 32_000,
                    output_tokens: 4_000,
                    reasoning_tokens: Some(1_000),
                    total_tokens: 64_000,
                    cost_usd: Some(0.6),
                }],
            },
            CodexSessionTurn {
                turn_id: None,
                first_activity: None,
                last_activity: None,
                input_tokens: 0,
                cached_input_tokens: 0,
                output_tokens: 0,
                reasoning_tokens: None,
                total_tokens: 0,
                request_count: 1,
                cost_usd: None,
                requests: vec![CodexSessionRequest {
                    id: "request-2".into(),
                    model_name: "unknown".into(),
                    timestamp: None,
                    input_tokens: 0,
                    cached_input_tokens: 0,
                    output_tokens: 0,
                    reasoning_tokens: None,
                    total_tokens: 0,
                    cost_usd: None,
                }],
            },
        ],
    };
    assert_wire(
        &details,
        include_str!("bridge/fixtures/codex_session_details.json"),
    );
}

#[test]
fn session_detail_checkpoint_wire_shape() {
    let checkpoint = SessionDetailCheckpoint {
        totals: totals(),
        cost_estimate: cost_estimate(),
    };
    assert_wire(
        &checkpoint,
        include_str!("bridge/fixtures/session_detail_checkpoint.json"),
    );
}

#[test]
fn codex_session_tool_activity_wire_shape() {
    let activity = CodexSessionToolActivity {
        session_id: "019a0000-0000-7000-8000-000000000001".into(),
        operations: vec![
            CodexToolOperation {
                turn_id: "turn-1".into(),
                item_id: "item-1".into(),
                kind: CodexToolOperationKind::Command,
                name: "shell".into(),
                preview: Some("cargo test".into()),
                completed_at: at(20, 9),
                outcome: CodexToolOperationOutcome::NonzeroExit,
                exit_code: Some(101),
                duration_milliseconds: Some(5400.0),
                timing: Some(CodexToolOperationTiming::Native),
                needs_attention: true,
                is_slow: true,
            },
            CodexToolOperation {
                turn_id: "turn-1".into(),
                item_id: "item-2".into(),
                kind: CodexToolOperationKind::WebSearch,
                name: "web_search".into(),
                preview: None,
                completed_at: at(20, 10),
                outcome: CodexToolOperationOutcome::Completed,
                exit_code: None,
                duration_milliseconds: None,
                timing: None,
                needs_attention: false,
                is_slow: false,
            },
        ],
        ignored_record_count: 3,
        is_partial: true,
        redacted: false,
    };
    assert_wire(
        &activity,
        include_str!("bridge/fixtures/codex_session_tool_activity.json"),
    );
}

fn agent_session(
    id: &str,
    provider: AgentSessionProvider,
    focus_target: AgentSessionFocusTarget,
) -> AgentSession {
    AgentSession {
        id: id.into(),
        provider,
        dialect: None,
        session_name: None,
        source: AgentSessionSource::Cli,
        state: AgentSessionState::Active,
        pid: None,
        transcript_path: None,
        host: "local".into(),
        workspace: AgentSessionWorkspace {
            cwd: None,
            project_name: None,
        },
        activity: AgentSessionActivity {
            started_at: None,
            last_activity_at: None,
        },
        focus_target,
    }
}

#[test]
fn agent_session_discovery_wire_shapes() {
    let mut pi = agent_session(
        "session-pi",
        AgentSessionProvider::Pi,
        AgentSessionFocusTarget::Process { pid: 4242 },
    );
    pi.dialect = Some(PiSessionDialect::Omp);
    pi.session_name = Some("night shift".into());
    pi.source = AgentSessionSource::DesktopApp;
    pi.pid = Some(4242);
    pi.transcript_path = Some("C:\\Users\\synthetic\\.pi\\session.jsonl".into());
    pi.workspace = AgentSessionWorkspace {
        cwd: Some("D:\\work\\alpha".into()),
        project_name: Some("alpha".into()),
    };
    pi.activity = AgentSessionActivity {
        started_at: Some(at(20, 9)),
        last_activity_at: Some(at(20, 11)),
    };
    let mut claude = agent_session(
        "session-claude",
        AgentSessionProvider::Claude,
        AgentSessionFocusTarget::Transcript {
            transcript_path: "C:\\Users\\synthetic\\.claude\\session.jsonl".into(),
        },
    );
    claude.state = AgentSessionState::Idle;
    claude.source = AgentSessionSource::Ide;
    let codex = agent_session(
        "session-codex",
        AgentSessionProvider::Codex,
        AgentSessionFocusTarget::None,
    );
    let results = vec![
        AgentSessionDiscoveryResult::Disabled,
        AgentSessionDiscoveryResult::Hosts(vec![
            AgentSessionHostResult {
                host: "local".into(),
                sessions: vec![pi, claude, codex],
                error: None,
            },
            AgentSessionHostResult {
                host: "devbox".into(),
                sessions: Vec::new(),
                error: Some("ssh: connection refused".into()),
            },
        ]),
    ];
    assert_wire(
        &results,
        include_str!("bridge/fixtures/agent_session_discovery_results.json"),
    );
}

#[test]
fn session_focus_result_wire_shapes() {
    let results = vec![
        SessionFocusResult::Focused,
        SessionFocusResult::Unsupported {
            message: "Remote sessions cannot be focused".into(),
        },
        SessionFocusResult::Failed {
            message: "Window not found".into(),
        },
    ];
    assert_wire(
        &results,
        include_str!("bridge/fixtures/session_focus_results.json"),
    );
}

#[test]
fn surface_target_wire_shapes() {
    let targets = vec![
        SurfaceTarget::Summary,
        SurfaceTarget::Dashboard,
        SurfaceTarget::Provider {
            provider_id: "codex".into(),
        },
        SurfaceTarget::Settings {
            tab: "providers".into(),
        },
    ];
    assert_wire(
        &targets,
        include_str!("bridge/fixtures/surface_targets.json"),
    );
}

#[test]
fn current_surface_state_wire_shape() {
    let state = CurrentSurfaceState {
        mode: "settings".into(),
        target: SurfaceTarget::Settings {
            tab: "about".into(),
        },
    };
    assert_wire(
        &state,
        include_str!("bridge/fixtures/current_surface_state.json"),
    );
}

#[test]
fn http_server_wire_shapes() {
    let snapshot = HttpServerSnapshot {
        config: HttpServerConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: 8787,
            token: "synthetic-http-token".into(),
            refresh_interval_secs: 60.0,
            request_timeout_secs: 5.0,
            identity: "codexbar-synthetic".into(),
            allow_plain_http: false,
        },
        status: HttpServerStatus::Running {
            url: "http://127.0.0.1:8787".into(),
        },
    };
    assert_wire(
        &snapshot,
        include_str!("bridge/fixtures/http_server_snapshot.json"),
    );
    let statuses = vec![
        HttpServerStatus::Stopped,
        HttpServerStatus::Running {
            url: "http://127.0.0.1:8787".into(),
        },
        HttpServerStatus::Invalid {
            code: HttpServerValidationError::PlainHttpNotAccepted,
        },
        HttpServerStatus::StartFailed {
            detail: "address in use".into(),
        },
        HttpServerStatus::Exited {
            detail: "exit code 1".into(),
        },
        HttpServerStatus::LoadFailed,
        HttpServerStatus::SaveFailed,
    ];
    assert_wire(
        &statuses,
        include_str!("bridge/fixtures/http_server_statuses.json"),
    );
}

#[test]
fn small_settings_payload_wire_shapes() {
    assert_wire(
        &TrayVisibilityStatusDto {
            support: TrayVisibilitySupport::Supported,
            state: PromotionStateSafe::EntryNotFound,
        },
        include_str!("bridge/fixtures/tray_visibility_status.json"),
    );
    assert_wire(
        &DeepSeekPricingStatus {
            period: "offPeak",
            current_local_time: "2026-11-20T01:30:00+08:00".into(),
            next_transition_local_time: Some("2026-11-20T08:30:00+08:00".into()),
            effective_local_time: "2026-11-20T01:30:00+08:00".into(),
        },
        include_str!("bridge/fixtures/deepseek_pricing_status.json"),
    );
    assert_wire(
        &vec![
            ProviderStatusEntry {
                provider_id: "codex".into(),
                status: Some(ProviderServiceStatus {
                    indicator: "minor",
                    description: Some("Elevated error rates".into()),
                    updated_at: Some(at(20, 8).timestamp_millis()),
                }),
            },
            ProviderStatusEntry {
                provider_id: "claude".into(),
                status: None,
            },
        ],
        include_str!("bridge/fixtures/provider_status_entries.json"),
    );
    assert_wire(
        &CurrencyRatesSnapshot {
            rates: HashMap::from([("EUR".to_string(), 0.92)]),
            supported_codes: vec!["USD", "EUR"],
            preferred_code: "EUR".into(),
        },
        include_str!("bridge/fixtures/currency_rates_snapshot.json"),
    );
    assert_wire(
        &vec![
            LanguageOption {
                value: "en",
                display: "English",
            },
            LanguageOption {
                value: "de",
                display: "Deutsch",
            },
        ],
        include_str!("bridge/fixtures/language_options.json"),
    );
    assert_wire(
        &vec![ProviderSummary {
            id: "codex".into(),
            display_name: "Codex".into(),
            enabled: true,
            order: 0,
        }],
        include_str!("bridge/fixtures/provider_summaries.json"),
    );
}

/// `SettingsUpdate` is request-only (Deserialize), so the fixture is parsed
/// instead of compared byte for byte: every field must arrive populated.
#[test]
fn settings_update_full_fixture_populates_every_field() {
    let update: SettingsUpdate =
        serde_json::from_str(include_str!("bridge/fixtures/settings_update_full.json"))
            .expect("fixture parses as SettingsUpdate");
    let debug = format!("{update:?}");
    assert!(!debug.contains("None"), "unpopulated field in {debug}");
    assert_eq!(update.copilot_seat_credit_entitlement, Some(Some(300.0)));
    assert_eq!(update.weekly_progress_work_days, Some(Some(5)));
    assert_eq!(
        update.provider_accent_colors,
        Some(std::collections::HashMap::from([(
            "codex".to_string(),
            Some("#3B82F6".to_string())
        )]))
    );
}

#[test]
fn settings_update_null_clears_double_option_fields() {
    let update: SettingsUpdate = serde_json::from_str(
        r#"{"copilotSeatCreditEntitlement": null, "weeklyProgressWorkDays": null}"#,
    )
    .expect("null patch parses");
    assert_eq!(update.copilot_seat_credit_entitlement, Some(None));
    assert_eq!(update.weekly_progress_work_days, Some(None));
}

#[test]
fn export_bindings_provider_local_usage_summary() {
    let cfg = ts_rs::Config::from_env();
    ProviderLocalUsageSummary::export_all(&cfg)
        .expect("could not export ProviderLocalUsageSummary");
}
