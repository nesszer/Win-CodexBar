use super::*;

#[test]
fn json_output_emits_incomplete_request_count_only_when_positive() {
    let make = |incomplete_request_count| CostResult {
        provider: "claude".to_string(),
        display_name: "Claude".to_string(),
        summary: CostSummary {
            incomplete_request_count,
            ..CostSummary::default()
        },
        supported: true,
        token_history: None,
    };
    let payloads = build_json_payloads(
        &[make(3), make(0)],
        CostReportingPeriod::Rolling(30),
        30,
        &Settings::default(),
    );
    assert_eq!(payloads[0]["incompleteRequestCount"], 3);
    assert!(payloads[1].get("incompleteRequestCount").is_none());
}

#[test]
fn incomplete_suffix_marks_only_positive_counts() {
    assert_eq!(incomplete_suffix(0), "");
    assert_eq!(incomplete_suffix(2), " · Incomplete");
}

#[test]
fn antigravity_json_keeps_unknown_cost_distinct_from_zero() {
    use crate::spend_contract::{LocalHistoryCoverage, LocalTokenHistorySummary};
    let payload = crate::spend_contract::local_token_history_json(
        "antigravity",
        &LocalTokenHistorySummary {
            total_tokens: 12_345,
            session_count: 2,
            coverage: LocalHistoryCoverage::Complete,
            cost_estimate: Default::default(),
            ..Default::default()
        },
        30,
    );
    assert!(payload["cost"]["total_usd"].is_null());
    assert_eq!(payload["tokens"]["total"], 12_345);
    assert_eq!(payload["historyCoverage"], "complete");
    assert_eq!(payload["knownZero"], false);

    let partial = crate::spend_contract::local_token_history_json(
        "antigravity",
        &LocalTokenHistorySummary {
            total_tokens: 999,
            session_count: 1,
            coverage: LocalHistoryCoverage::Partial,
            cost_estimate: Default::default(),
            ..Default::default()
        },
        30,
    );
    assert!(partial["cost"]["total_usd"].is_null());
    assert!(partial["tokens"]["total"].is_null());
    assert_eq!(partial["historyCoverage"], "partial");
}

#[test]
fn antigravity_json_labels_public_price_estimates() {
    use crate::spend_contract::{LocalHistoryCoverage, LocalTokenHistorySummary};
    let payload = crate::spend_contract::local_token_history_json(
        "antigravity",
        &LocalTokenHistorySummary {
            total_tokens: 1_000,
            session_count: 1,
            coverage: LocalHistoryCoverage::Complete,
            cost_estimate: crate::spend_contract::LocalCostEstimate {
                known_subtotal_usd: Some(0.0125),
                coverage: crate::spend_contract::CostCoverageCounts {
                    estimated: 1,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        30,
    );
    assert_eq!(payload["cost"]["total_usd"], 0.0125);
    assert_eq!(payload["cost"]["known_subtotal_usd"], 0.0125);
    assert_eq!(payload["cost"]["currency"], "USD");
    assert!(payload["note"].as_str().unwrap().contains("not billed"));
}

#[test]
fn antigravity_json_keeps_partial_scan_cost_as_a_subtotal() {
    use crate::spend_contract::{
        CostCoverageCounts, LocalCostEstimate, LocalHistoryCoverage, LocalTokenHistorySummary,
    };
    let payload = crate::spend_contract::local_token_history_json(
        "antigravity",
        &LocalTokenHistorySummary {
            total_tokens: 1_000,
            session_count: 1,
            coverage: LocalHistoryCoverage::Partial,
            cost_estimate: LocalCostEstimate {
                known_subtotal_usd: Some(0.0125),
                coverage: CostCoverageCounts {
                    estimated: 1,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        30,
    );
    assert!(payload["cost"]["total_usd"].is_null());
    assert_eq!(payload["cost"]["known_subtotal_usd"], 0.0125);
    assert_eq!(payload["historyCoverage"], "partial");
    assert!(
        payload["note"]
            .as_str()
            .unwrap()
            .contains("history is incomplete")
    );
}

#[test]
fn antigravity_json_emits_zero_for_complete_empty_history() {
    use crate::spend_contract::{LocalHistoryCoverage, LocalTokenHistorySummary};
    let payload = crate::spend_contract::local_token_history_json(
        "antigravity",
        &LocalTokenHistorySummary {
            coverage: LocalHistoryCoverage::Complete,
            ..Default::default()
        },
        30,
    );
    assert_eq!(payload["cost"]["total_usd"], 0.0);
    assert!(payload["cost"]["known_subtotal_usd"].is_null());
    assert_eq!(payload["cost"]["currency"], "USD");
    assert_eq!(payload["knownZero"], true);
}

#[test]
fn antigravity_json_keeps_mixed_pricing_as_a_known_subtotal() {
    use crate::spend_contract::{
        CostCoverageCounts, LocalCostEstimate, LocalHistoryCoverage, LocalTokenHistorySummary,
    };
    let payload = crate::spend_contract::local_token_history_json(
        "antigravity",
        &LocalTokenHistorySummary {
            total_tokens: 1_500,
            session_count: 2,
            coverage: LocalHistoryCoverage::Complete,
            cost_estimate: LocalCostEstimate {
                known_subtotal_usd: Some(0.0125),
                coverage: CostCoverageCounts {
                    estimated: 1,
                    unpriced: 1,
                    ..Default::default()
                },
                ..Default::default()
            },
            ..Default::default()
        },
        30,
    );
    assert!(payload["cost"]["total_usd"].is_null());
    assert_eq!(payload["cost"]["known_subtotal_usd"], 0.0125);
    assert_eq!(payload["cost"]["pricingCoverage"]["estimated"], 1);
    assert_eq!(payload["cost"]["pricingCoverage"]["unpriced"], 1);
    assert!(payload["note"].as_str().unwrap().contains("subtotal"));
}

#[derive(clap::Parser)]
struct Wrapper {
    #[command(flatten)]
    args: CostArgs,
}

fn parse_args(argv: &[&str]) -> CostArgs {
    use clap::Parser;
    Wrapper::try_parse_from(std::iter::once("cost").chain(argv.iter().copied()))
        .expect("cost args parse")
        .args
}

#[test]
fn days_and_period_are_detectable_when_absent() {
    let args = parse_args(&[]);
    assert_eq!(args.days, None);
    assert_eq!(args.period, None);
    let args = parse_args(&["--period", "month-to-date", "--days", "7"]);
    assert_eq!(args.days, Some(7));
    assert_eq!(args.period.as_deref(), Some("month-to-date"));
}

#[test]
fn json_payload_carries_period_identity_and_totals() {
    let summary = CostSummary {
        total_cost_usd: 2.5,
        input_tokens: 10,
        output_tokens: 5,
        sessions_count: 1,
        ..Default::default()
    };
    let results = [CostResult {
        provider: "claude".to_string(),
        display_name: "Claude".to_string(),
        summary,
        supported: true,
        token_history: None,
    }];
    let settings = Settings::default();
    let payloads = build_json_payloads(&results, CostReportingPeriod::MonthToDate, 12, &settings);
    let payload = &payloads[0];
    assert_eq!(payload["reportingPeriod"], "month-to-date");
    assert_eq!(payload["historyLabel"], "Month to date");
    assert_eq!(payload["days_scanned"], 12);
    assert_eq!(payload["totals"]["totalCost"], 2.5);
    assert_eq!(payload["totals"]["totalTokens"], 15);
    // Existing fields keep their meaning.
    assert_eq!(payload["cost"]["total_usd"], 2.5);
    assert_eq!(payload["tokens"]["input"], 10);

    let rolling = build_json_payloads(&results, CostReportingPeriod::Rolling(30), 30, &settings);
    assert_eq!(rolling[0]["reportingPeriod"], "rolling:30");
    assert_eq!(rolling[0]["historyLabel"], "Last 30 days");
}

#[test]
fn token_history_payload_is_stamped_with_the_period() {
    use crate::spend_contract::{LocalHistoryCoverage, LocalTokenHistorySummary};
    let results = [CostResult {
        provider: "antigravity".to_string(),
        display_name: "Antigravity".to_string(),
        summary: CostSummary::default(),
        supported: true,
        token_history: Some(LocalTokenHistorySummary {
            total_tokens: 3,
            session_count: 1,
            coverage: LocalHistoryCoverage::Complete,
            ..Default::default()
        }),
    }];
    let settings = Settings::default();
    let payloads = build_json_payloads(
        &results,
        CostReportingPeriod::AllAvailable,
        20_000,
        &settings,
    );
    assert_eq!(payloads[0]["reportingPeriod"], "all");
    assert_eq!(payloads[0]["historyLabel"], "All");
    assert_eq!(payloads[0]["days_scanned"], 20_000);
}

#[test]
fn cost_output_format_rejects_toon() {
    assert!("toon".parse::<OutputFormat>().is_err());
}

#[test]
fn group_by_defaults_none_and_accepts_session() {
    assert_eq!(CostGroupBy::from_arg(None), CostGroupBy::None);
    assert_eq!(CostGroupBy::from_arg(Some("session")), CostGroupBy::Session);
    assert_eq!(CostGroupBy::from_arg(Some("project")), CostGroupBy::Project);
    assert_eq!(
        parse_args(&["--group-by", "project"]).group_by.as_deref(),
        Some("project")
    );
}

#[test]
fn identified_flags_parse_with_remote() {
    let args = parse_args(&[
        "--provider",
        "codex",
        "--format",
        "json",
        "--identified-only",
        "--identified-end",
        "1700000000000",
        "--remote",
        "build-host",
    ]);
    assert!(args.identified_only);
    assert_eq!(args.identified_end, Some(1_700_000_000_000));
    assert_eq!(args.remote.as_deref(), Some("build-host"));
    assert!(!parse_args(&[]).identified_only);
}

/// OpenCode Go window where one GLM row recorded no usable tokens (upstream #4629).
fn opencodego_with_unknown_glm_tokens() -> CostResult {
    use crate::cost_scanner::ModelTokenCounts;
    use std::collections::HashMap;
    CostResult {
        provider: "opencodego".to_string(),
        display_name: "OpenCode Go".to_string(),
        summary: CostSummary {
            total_cost_usd: 1.5,
            input_tokens: 1000,
            output_tokens: 400,
            cached_tokens: 50,
            sessions_count: 3,
            by_model: HashMap::from([("kimi-k2".to_string(), 1.0), ("glm-5".to_string(), 0.5)]),
            by_model_tokens: HashMap::from([(
                "kimi-k2".to_string(),
                ModelTokenCounts {
                    input_tokens: 1000,
                    output_tokens: 400,
                    cached_tokens: 50,
                    reasoning_tokens: None,
                    ..ModelTokenCounts::default()
                },
            )]),
            unknown_token_rows: 2,
            unknown_token_rows_by_model: HashMap::from([("glm-5".to_string(), 2)]),
            ..CostSummary::default()
        },
        supported: true,
        token_history: None,
    }
}

#[test]
fn opencodego_text_reports_unknown_tokens_not_zero() {
    let result = opencodego_with_unknown_glm_tokens();
    let mut out = String::new();
    render_result_text(
        &mut out,
        &result,
        false,
        CostReportingPeriod::Rolling(30),
        CostGroupBy::None,
        false,
        &registered_extension,
    );
    assert!(out.contains("  Tokens:   unknown (2 rows lacked complete token counts)"));
    assert!(out.contains("    kimi-k2: $1.00 · 1,000 input, 400 output, 50 cached"));
    assert!(
        out.contains("    glm-5: $0.50 · tokens unknown (2 rows lacked complete token counts)")
    );
}

#[test]
fn opencodego_json_nulls_unknown_tokens_and_lists_model_tokens() {
    let payloads = build_json_payloads(
        &[opencodego_with_unknown_glm_tokens()],
        CostReportingPeriod::Rolling(30),
        30,
        &Settings::default(),
    );
    let payload = &payloads[0];
    assert!(payload["tokens"].is_null());
    assert!(payload["totals"]["inputTokens"].is_null());
    assert!(payload["totals"]["totalTokens"].is_null());
    assert_eq!(payload["totals"]["totalCost"], 1.5);
    assert_eq!(payload["unknownTokenRowCount"], 2);
    assert_eq!(payload["byModelTokens"]["kimi-k2"]["inputTokens"], 1000);
    assert!(payload["byModelTokens"]["glm-5"]["inputTokens"].is_null());
}

#[test]
fn known_token_payload_keeps_numeric_fields_and_omits_unknown_count() {
    let mut result = opencodego_with_unknown_glm_tokens();
    result.summary.unknown_token_rows = 0;
    result.summary.unknown_token_rows_by_model.clear();
    let payloads = build_json_payloads(
        &[result],
        CostReportingPeriod::Rolling(30),
        30,
        &Settings::default(),
    );
    let payload = &payloads[0];
    assert_eq!(payload["tokens"]["input"], 1000);
    assert!(payload.get("unknownTokenRowCount").is_none());
}

#[test]
fn pi_json_projects_withhold_paths_under_hide_personal_info() {
    use crate::pi_session_cost::{PiProjectBreakdown, PiUsageTotals};
    let results = [CostResult {
        provider: "pi".to_string(),
        display_name: "Pi".to_string(),
        summary: CostSummary {
            pi_projects: vec![PiProjectBreakdown {
                path: Some("/Users/alice/proj".to_string()),
                slug: None,
                totals: PiUsageTotals {
                    requests: 1,
                    cost_usd: 0.5,
                    input_tokens: 10,
                    ..Default::default()
                },
            }],
            ..Default::default()
        },
        supported: true,
        token_history: None,
    }];
    let hidden_settings = Settings {
        hide_personal_info: true,
        ..Default::default()
    };
    let hidden = build_json_payloads(
        &results,
        CostReportingPeriod::MonthToDate,
        12,
        &hidden_settings,
    );
    assert_eq!(hidden[0]["projects"][0]["path"], serde_json::Value::Null);
    assert_eq!(hidden[0]["projects"][0]["name"], "Project 1");
    assert!(!hidden[0].to_string().contains("alice"));

    let shown_settings = Settings::default();
    let shown = build_json_payloads(
        &results,
        CostReportingPeriod::MonthToDate,
        12,
        &shown_settings,
    );
    assert_eq!(shown[0]["projects"][0]["path"], "/Users/alice/proj");
    assert_eq!(shown[0]["projects"][0]["totalCost"], 0.5);
}

#[test]
fn pi_session_text_uses_the_report_period_label() {
    use crate::pi_session_cost::{PiSessionBreakdown, PiUsageTotals};
    let result = CostResult {
        provider: "pi".to_string(),
        display_name: "Pi".to_string(),
        summary: CostSummary {
            pi_sessions: vec![PiSessionBreakdown {
                session_id: "s-a".to_string(),
                title: None,
                project_path: None,
                project_slug: None,
                models: Vec::new(),
                last_activity: None,
                totals: PiUsageTotals {
                    requests: 1,
                    ..Default::default()
                },
            }],
            ..Default::default()
        },
        supported: true,
        token_history: None,
    };
    let mut out = String::new();
    render_result_text(
        &mut out,
        &result,
        false,
        CostReportingPeriod::MonthToDate,
        CostGroupBy::Session,
        false,
        &registered_extension,
    );
    assert!(out.contains("  Conversations (Month to date):"), "{out}");
    assert!(out.contains("    Unknown model"), "{out}");
}

fn claude_grouped_result() -> CostResult {
    use crate::cost_scanner::{ClaudeProjectBreakdown, ClaudeSessionBreakdown, ClaudeUsageTotals};
    let totals = ClaudeUsageTotals {
        input_tokens: 1_000,
        output_tokens: 200,
        cost_usd: 0.5,
        requests: 1,
        ..Default::default()
    };
    CostResult {
        provider: "claude".to_string(),
        display_name: "Claude".to_string(),
        summary: CostSummary {
            total_cost_usd: 0.5,
            input_tokens: 1_000,
            output_tokens: 200,
            sessions_count: 1,
            history_coverage_established: true,
            claude_sessions: vec![ClaudeSessionBreakdown {
                session_id: "9f1c2d3e-4a5b-4c6d-8e9f-0a1b2c3d4e5f".to_string(),
                cwd: Some("/work/alpha".to_string()),
                models: vec!["claude-sonnet-4".to_string()],
                last_activity: None,
                totals: totals.clone(),
            }],
            claude_projects: vec![ClaudeProjectBreakdown {
                path: Some("/work/alpha".to_string()),
                totals,
            }],
            ..CostSummary::default()
        },
        supported: true,
        token_history: None,
    }
}

fn render_claude_grouped(group_by: CostGroupBy) -> String {
    let result = claude_grouped_result();
    let mut out = String::new();
    render_result_text(
        &mut out,
        &result,
        false,
        CostReportingPeriod::Rolling(30),
        group_by,
        false,
        &registered_extension,
    );
    out
}

#[test]
fn claude_group_by_project_text() {
    let out = render_claude_grouped(CostGroupBy::Project);
    assert!(out.contains("  Projects (Last 30 days):"), "{out}");
    assert!(out.contains("  alpha: $0.50 · 1,200 tokens"), "{out}");
    assert!(!out.contains("only available"), "{out}");
}

#[test]
fn claude_group_by_session_text_shows_short_id() {
    let out = render_claude_grouped(CostGroupBy::Session);
    assert!(out.contains("  Conversations (Last 30 days):"), "{out}");
    assert!(out.contains("  Session 9f1c...2c3d4e5f:"), "{out}");
    assert!(!out.contains("only available"), "{out}");
}
