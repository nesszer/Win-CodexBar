use super::{
    CostFetchFailure, ProviderLocalUsageSummary, cost_fetch_failure_allows_early_retry,
    estimate_note_for, grok_local_usage_summary, grok_token_history_slots,
    local_usage_summary_from_cost_summary, local_usage_summary_period_identity,
    localized_estimate_note, muse_local_usage_summary, unknown_model_pricing_provider,
};
use crate::providers::grok::local_sessions::{DailyBucket, Summary as GrokSummary};
use crate::providers::muse::local_usage::{DailyUsage, Report};
use codexbar_base::core::ProviderId;
use codexbar_base::cost_reporting_period::{CostReportingPeriod, CostTimeZone};
use codexbar_base::cost_scanner::{CostSummary, TodayUsage};
use codexbar_base::locale::{self, LocaleKey};
use codexbar_base::settings::Language;
use codexbar_base::spend_contract::{CostCoverageCounts, LocalCostEstimate, LocalHistoryCoverage};
use std::sync::atomic::AtomicBool;

fn estimate(subtotal: Option<f64>, unpriced: u32) -> LocalCostEstimate {
    LocalCostEstimate {
        known_subtotal_usd: subtotal,
        coverage: CostCoverageCounts {
            estimated: u32::from(subtotal.is_some()),
            unpriced,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn grok_summary(
    coverage: LocalHistoryCoverage,
    tokens: u64,
    subtotal: Option<f64>,
    unpriced: u32,
) -> GrokSummary {
    let mut daily = Vec::new();
    if tokens > 0 {
        daily.push(DailyBucket {
            day: super::today_day_key(),
            total_tokens: tokens,
            session_count: 1,
            models: vec!["grok-4.7".to_string()],
            cost_usd: subtotal,
            unpriced_count: unpriced,
        });
    }
    GrokSummary {
        session_count: u32::from(tokens > 0),
        total_tokens: tokens,
        daily,
        cost_estimate: estimate(subtotal, unpriced),
        coverage,
        lower_bound: coverage == LocalHistoryCoverage::Partial && tokens > 0,
    }
}

#[test]
fn local_cost_scan_is_only_available_for_providers_with_a_cost_extension() {
    let period = CostReportingPeriod::Rolling(30);
    for &id in ProviderId::all() {
        let scanned =
            super::scan_local_cost(id.cli_name(), period, Some(&AtomicBool::new(true))).is_some();
        assert_eq!(
            scanned,
            matches!(
                id,
                ProviderId::Codex | ProviderId::Claude | ProviderId::Pi | ProviderId::OpenCodeGo
            ),
            "{id}"
        );
    }
}

#[test]
fn local_estimate_note_key_is_claude_specific_only_for_claude() {
    for &id in ProviderId::all() {
        let note = localized_estimate_note(id.cli_name(), Language::English);
        let key = if id == ProviderId::Claude {
            LocaleKey::PanelEstimatedFromLocalLogsClaude
        } else {
            LocaleKey::PanelEstimatedFromLocalLogs
        };
        assert_eq!(note, locale::get_text(Language::English, key), "{id}");
    }
}

#[test]
fn only_codex_and_claude_refresh_unknown_model_pricing() {
    for &id in ProviderId::all() {
        let expected = match id {
            ProviderId::Codex => Some("openai"),
            ProviderId::Claude => Some("anthropic"),
            _ => None,
        };
        assert_eq!(
            unknown_model_pricing_provider(id.cli_name()),
            expected,
            "{id}"
        );
    }
}

#[test]
fn fast_cost_failures_allow_the_next_pass_to_retry() {
    assert!(cost_fetch_failure_allows_early_retry(
        CostFetchFailure::Failed
    ));
    assert!(!cost_fetch_failure_allows_early_retry(
        CostFetchFailure::TimedOut
    ));
}

#[test]
fn local_usage_summary_serializes_token_cost_timestamp() {
    let summary = ProviderLocalUsageSummary {
        today_cost: Some(1.0),
        thirty_day_cost: Some(2.0),
        thirty_day_tokens: Some(300),
        period_cost: Some(3.0),
        period_tokens: Some(400),
        reporting_period: "month-to-date".to_string(),
        latest_tokens: Some(40),
        top_model: Some("gpt-5".to_string()),
        estimate_note: "estimated".to_string(),
        token_cost_updated_at_ms: 1234,
        incomplete_request_count: None,
        tokens_are_lower_bound: false,
        today_unpriced_request_count: None,
        period_unpriced_request_count: None,
        tokens_only_until_priced: false,
    };

    let json = serde_json::to_value(summary).expect("serialize summary");
    assert_eq!(
        json.get("tokenCostUpdatedAtMs").and_then(|v| v.as_i64()),
        Some(1234)
    );
}

#[test]
fn local_usage_cache_identity_uses_the_summary_period_and_timestamp() {
    let scanned_at = chrono::DateTime::parse_from_rfc3339("2026-09-30T23:00:00Z")
        .expect("valid timestamp")
        .with_timezone(&chrono::Utc);
    let summary = ProviderLocalUsageSummary {
        today_cost: None,
        thirty_day_cost: None,
        thirty_day_tokens: None,
        period_cost: None,
        period_tokens: None,
        reporting_period: "month-to-date".to_string(),
        latest_tokens: None,
        top_model: None,
        estimate_note: String::new(),
        token_cost_updated_at_ms: scanned_at.timestamp_millis(),
        incomplete_request_count: None,
        tokens_are_lower_bound: false,
        today_unpriced_request_count: None,
        period_unpriced_request_count: None,
        tokens_only_until_priced: false,
    };

    assert_eq!(
        local_usage_summary_period_identity(&summary),
        Some(CostReportingPeriod::MonthToDate.identity(scanned_at, CostTimeZone::Local))
    );
}

#[test]
fn muse_local_usage_summary_exposes_complete_tokens_without_cost() {
    let report = Report {
        daily: vec![DailyUsage {
            day: "2026-09-20".to_string(),
            input_tokens: 10,
            output_tokens: 2,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 12,
            request_count: 1,
            models: vec![("muse-spark-1.3".to_string(), 12)],
            cost_usd: None,
            unpriced_count: 0,
        }],
        total_tokens: Some(12),
        today_tokens: Some(12),
        session_count: 1,
        top_model: Some("muse-spark-1.3".to_string()),
        coverage: LocalHistoryCoverage::Complete,
        cost_estimate: Default::default(),
        trustworthy: true,
    };
    let period = CostReportingPeriod::Rolling(30);
    let summary = muse_local_usage_summary(
        &report,
        &report,
        period,
        codexbar_base::settings::Language::default(),
    )
    .expect("complete history is visible");
    assert_eq!(summary.period_tokens, Some(12));
    assert_eq!(summary.reporting_period, "rolling:30");
    assert_eq!(summary.today_cost, None);
    assert_eq!(summary.thirty_day_cost, None);
    assert_eq!(summary.thirty_day_tokens, Some(12));
    assert_eq!(summary.latest_tokens, Some(12));
    assert_eq!(summary.top_model.as_deref(), Some("muse-spark-1.3"));

    let partial = Report {
        coverage: LocalHistoryCoverage::Partial,
        ..report
    };
    let partial_summary = muse_local_usage_summary(
        &partial,
        &partial,
        period,
        codexbar_base::settings::Language::default(),
    )
    .expect("partial history keeps its known tokens as a lower bound");
    assert_eq!(partial_summary.thirty_day_tokens, Some(12));
    assert_eq!(partial_summary.period_tokens, Some(12));
    assert!(partial_summary.tokens_are_lower_bound);
}

#[test]
fn muse_local_usage_summary_keeps_known_cost_subtotals_and_marks_unpriced_requests() {
    let report = Report {
        daily: vec![DailyUsage {
            day: super::today_day_key(),
            input_tokens: 200,
            output_tokens: 100,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 300,
            request_count: 2,
            models: vec![
                ("muse-wonder-1.0".to_string(), 200),
                ("muse-custom-model".to_string(), 100),
            ],
            cost_usd: Some(1.25),
            unpriced_count: 1,
        }],
        total_tokens: Some(300),
        today_tokens: Some(300),
        session_count: 1,
        top_model: Some("muse-wonder-1.0".to_string()),
        coverage: LocalHistoryCoverage::Complete,
        cost_estimate: estimate(Some(1.25), 1),
        trustworthy: true,
    };
    let period_report = Report {
        coverage: LocalHistoryCoverage::Partial,
        total_tokens: Some(150),
        cost_estimate: estimate(Some(0.5), 0),
        ..report.clone()
    };
    let summary = muse_local_usage_summary(
        &report,
        &period_report,
        CostReportingPeriod::MonthToDate,
        Language::English,
    )
    .expect("priced history is visible");
    assert_eq!(summary.today_cost, Some(1.25));
    assert_eq!(summary.thirty_day_cost, Some(1.25));
    assert_eq!(summary.thirty_day_tokens, Some(300));
    assert_eq!(summary.period_cost, Some(0.5));
    assert_eq!(summary.period_tokens, Some(150));
    assert!(summary.tokens_are_lower_bound);
    assert_eq!(
        summary.estimate_note,
        "Estimated from local logs; may differ from your bill · Partial estimate · Unpriced 1"
    );
}

#[test]
fn muse_local_usage_summary_marks_costs_as_floors_when_a_complete_scan_has_unpriced_requests() {
    let report = Report {
        daily: vec![DailyUsage {
            day: super::today_day_key(),
            input_tokens: 200,
            output_tokens: 100,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reasoning_tokens: 0,
            total_tokens: 300,
            request_count: 2,
            models: vec![
                ("muse-wonder-1.0".to_string(), 200),
                ("muse-custom-model".to_string(), 100),
            ],
            cost_usd: Some(1.25),
            unpriced_count: 1,
        }],
        total_tokens: Some(300),
        today_tokens: Some(300),
        session_count: 1,
        top_model: Some("muse-wonder-1.0".to_string()),
        coverage: LocalHistoryCoverage::Complete,
        cost_estimate: estimate(Some(1.25), 1),
        trustworthy: true,
    };
    let summary = muse_local_usage_summary(
        &report,
        &report,
        CostReportingPeriod::Rolling(30),
        Language::English,
    )
    .expect("priced history is visible");
    assert!(!summary.tokens_are_lower_bound);
    assert!(summary.today_cost_is_lower_bound());
    assert!(summary.period_cost_is_lower_bound());
}

#[test]
fn muse_local_usage_summary_keeps_the_tokens_only_note_when_nothing_is_priced() {
    let report = Report {
        daily: Vec::new(),
        total_tokens: Some(12),
        today_tokens: None,
        session_count: 1,
        top_model: None,
        coverage: LocalHistoryCoverage::Complete,
        cost_estimate: estimate(None, 2),
        trustworthy: true,
    };
    let summary = muse_local_usage_summary(
        &report,
        &report,
        CostReportingPeriod::Rolling(30),
        Language::English,
    )
    .expect("tokens are visible");
    assert_eq!(summary.today_cost, None);
    assert_eq!(summary.thirty_day_cost, None);
    assert_eq!(summary.period_cost, None);
    assert_eq!(
        summary.estimate_note,
        "Local token history; dollar costs unavailable · Partial estimate · Unpriced 2"
    );
}

#[test]
fn muse_local_usage_summary_hides_a_contradictory_scan() {
    let report = Report {
        daily: Vec::new(),
        total_tokens: Some(12),
        today_tokens: Some(12),
        session_count: 1,
        top_model: None,
        coverage: LocalHistoryCoverage::Partial,
        cost_estimate: estimate(Some(1.0), 0),
        trustworthy: false,
    };
    assert!(
        muse_local_usage_summary(
            &report,
            &report,
            CostReportingPeriod::Rolling(30),
            Language::English,
        )
        .is_none()
    );
}

#[test]
fn grok_local_usage_summary_reports_partial_subtotals_and_unpriced_requests() {
    let thirty_day = grok_summary(LocalHistoryCoverage::Partial, 125_100, Some(0.25), 1);
    let today = grok_summary(LocalHistoryCoverage::Complete, 125_100, Some(0.25), 0);
    let period = grok_summary(LocalHistoryCoverage::Complete, 50_000, Some(0.10), 0);
    let summary = grok_local_usage_summary(
        &thirty_day,
        &today,
        &period,
        CostReportingPeriod::Rolling(30),
        Language::English,
    )
    .expect("partial Grok history is visible");
    assert_eq!(summary.thirty_day_tokens, Some(125_100));
    assert_eq!(summary.thirty_day_cost, Some(0.25));
    assert_eq!(summary.today_cost, Some(0.25));
    assert_eq!(summary.latest_tokens, Some(125_100));
    assert_eq!(summary.period_tokens, Some(50_000));
    assert_eq!(summary.period_cost, Some(0.10));
    assert!(summary.tokens_are_lower_bound);
    assert_eq!(
        summary.estimate_note,
        "Estimated from local logs; may differ from your bill · Partial estimate · Unpriced 1"
    );
}

#[test]
fn grok_local_usage_summary_marks_only_the_period_cost_when_the_period_has_unpriced_requests() {
    let thirty_day = grok_summary(LocalHistoryCoverage::Complete, 500, Some(4.75), 1);
    let today = grok_summary(LocalHistoryCoverage::Complete, 100, Some(1.25), 0);
    let period_report = thirty_day.clone();
    let summary = grok_local_usage_summary(
        &thirty_day,
        &today,
        &period_report,
        CostReportingPeriod::Rolling(30),
        Language::English,
    )
    .expect("Grok history is visible");
    assert!(!summary.tokens_are_lower_bound);
    assert_eq!(summary.today_unpriced_request_count, None);
    assert_eq!(summary.period_unpriced_request_count, Some(1));
    assert!(!summary.today_cost_is_lower_bound());
    assert!(summary.period_cost_is_lower_bound());
}

#[test]
fn grok_local_usage_summary_hides_when_history_is_unavailable() {
    let empty = GrokSummary::default();
    assert!(
        grok_local_usage_summary(
            &empty,
            &empty,
            &empty,
            CostReportingPeriod::Rolling(30),
            Language::English,
        )
        .is_none()
    );
}

#[test]
fn grok_local_usage_summary_marks_a_partial_selected_period_as_a_lower_bound() {
    let thirty_day = grok_summary(LocalHistoryCoverage::Complete, 500, None, 0);
    let today = grok_summary(LocalHistoryCoverage::Unavailable, 0, None, 0);
    let period = grok_summary(LocalHistoryCoverage::Partial, 200, None, 0);
    let summary = grok_local_usage_summary(
        &thirty_day,
        &today,
        &period,
        CostReportingPeriod::MonthToDate,
        Language::English,
    )
    .expect("tokens are visible");
    assert_eq!(summary.thirty_day_tokens, Some(500));
    assert_eq!(summary.thirty_day_cost, None);
    assert_eq!(summary.today_cost, None);
    assert_eq!(summary.period_tokens, Some(200));
    assert!(summary.tokens_are_lower_bound);
    assert_eq!(
        summary.estimate_note,
        "Estimated from local logs; may differ from your bill"
    );
}

#[test]
fn grok_local_usage_summary_without_turns_in_the_period_is_not_a_lower_bound() {
    let thirty_day = grok_summary(LocalHistoryCoverage::Complete, 500, Some(1.25), 0);
    let empty = grok_summary(LocalHistoryCoverage::Unavailable, 0, None, 0);
    let summary = grok_local_usage_summary(
        &thirty_day,
        &empty,
        &empty,
        CostReportingPeriod::Rolling(7),
        Language::English,
    )
    .expect("30-day history is visible");
    assert_eq!(summary.thirty_day_cost, Some(1.25));
    assert_eq!(summary.period_tokens, None);
    assert!(!summary.tokens_are_lower_bound);
}

#[test]
fn grok_token_history_slots_fill_complete_days_and_keep_partial_days() {
    let day = chrono::Local::now().date_naive().to_string();
    let complete = GrokSummary {
        daily: vec![DailyBucket {
            day: day.clone(),
            total_tokens: 42,
            session_count: 1,
            models: vec!["grok-4.7".to_string()],
            cost_usd: Some(0.1),
            unpriced_count: 0,
        }],
        coverage: LocalHistoryCoverage::Complete,
        ..Default::default()
    };
    let slots = grok_token_history_slots(&complete, 7);
    assert_eq!(slots.len(), 7);
    assert_eq!(slots.last(), Some(&(day.clone(), 42)));
    assert!(slots[..6].iter().all(|(_, tokens)| *tokens == 0));

    let partial = GrokSummary {
        coverage: LocalHistoryCoverage::Partial,
        ..complete
    };
    assert_eq!(grok_token_history_slots(&partial, 7), vec![(day, 42)]);
}

#[test]
fn muse_and_grok_summaries_are_tokens_only_until_priced() {
    let report = Report {
        daily: Vec::new(),
        total_tokens: Some(12),
        today_tokens: Some(12),
        session_count: 1,
        top_model: None,
        coverage: LocalHistoryCoverage::Complete,
        cost_estimate: estimate(None, 0),
        trustworthy: true,
    };
    let muse = muse_local_usage_summary(
        &report,
        &report,
        CostReportingPeriod::Rolling(30),
        Language::English,
    )
    .expect("muse tokens are visible");
    assert!(muse.tokens_only_until_priced);

    let grok_day = grok_summary(LocalHistoryCoverage::Complete, 12, None, 0);
    let grok = grok_local_usage_summary(
        &grok_day,
        &grok_day,
        &grok_day,
        CostReportingPeriod::Rolling(30),
        Language::English,
    )
    .expect("grok tokens are visible");
    assert!(grok.tokens_only_until_priced);

    let cost = CostSummary {
        total_cost_usd: 1.0,
        ..CostSummary::default()
    };
    let other = local_usage_summary_from_cost_summary(
        "codex",
        &cost,
        CostReportingPeriod::Rolling(30),
        None,
        None,
    )
    .expect("cost summary is visible");
    assert!(!other.tokens_only_until_priced);
}

#[test]
fn local_usage_keeps_thirty_day_fixed_while_period_follows_selection() {
    let thirty = CostSummary {
        total_cost_usd: 30.0,
        input_tokens: 3_000,
        output_tokens: 0,
        ..CostSummary::default()
    };
    let month = CostSummary {
        total_cost_usd: 5.0,
        input_tokens: 400,
        output_tokens: 100,
        ..CostSummary::default()
    };
    let summary = local_usage_summary_from_cost_summary(
        "claude",
        &thirty,
        CostReportingPeriod::MonthToDate,
        Some(&month),
        Some(&TodayUsage {
            cost_usd: Some(1.25),
            tokens: 42,
        }),
    )
    .expect("usage is visible");
    assert_eq!(summary.today_cost, Some(1.25));
    assert_eq!(summary.latest_tokens, Some(42));
    assert_eq!(summary.thirty_day_cost, Some(30.0));
    assert_eq!(summary.thirty_day_tokens, Some(3_000));
    assert_eq!(summary.period_cost, Some(5.0));
    assert_eq!(summary.period_tokens, Some(500));
    assert_eq!(summary.reporting_period, "month-to-date");
}

#[test]
fn japanese_estimate_note_is_localized() {
    assert_eq!(
        localized_estimate_note("codex", Language::Japanese),
        "ローカルログから推定したもので、請求書と異なる場合があります"
    );
    assert_eq!(
        localized_estimate_note("claude", Language::Japanese),
        "ClaudeのローカルログからAPIレートで推定したもので、トークン総数が請求書と異なる場合があります"
    );
}

#[test]
fn english_estimate_note_is_localized() {
    assert_eq!(
        localized_estimate_note("codex", Language::English),
        "Estimated from local logs; may differ from your bill"
    );
    assert_eq!(
        localized_estimate_note("claude", Language::English),
        "Estimated from local Claude logs at API rates; token totals may differ from your bill"
    );
}

#[test]
fn recorded_opencode_spend_replaces_the_estimate_note() {
    let native = CostSummary::default();
    let recorded = CostSummary {
        recorded_cost_rows: 2,
        ..CostSummary::default()
    };
    assert_eq!(
        estimate_note_for("codex", &native, Language::English),
        "Estimated from local logs; may differ from your bill"
    );
    assert_eq!(
        estimate_note_for("codex", &recorded, Language::English),
        "Estimated from local logs, plus recorded OpenCode spend; may differ from your bill"
    );
}

#[test]
fn local_usage_today_hides_known_zero_and_unknown_cost_but_keeps_tokens() {
    let thirty = CostSummary {
        total_cost_usd: 30.0,
        input_tokens: 3_000,
        ..CostSummary::default()
    };
    let summary_for = |today: Option<&TodayUsage>| {
        local_usage_summary_from_cost_summary(
            "claude",
            &thirty,
            CostReportingPeriod::Rolling(30),
            None,
            today,
        )
        .expect("usage is visible")
    };
    let zero = summary_for(Some(&TodayUsage {
        cost_usd: Some(0.0),
        tokens: 0,
    }));
    assert_eq!((zero.today_cost, zero.latest_tokens), (None, None));
    let unpriced = summary_for(Some(&TodayUsage {
        cost_usd: None,
        tokens: 1_500,
    }));
    assert_eq!(
        (unpriced.today_cost, unpriced.latest_tokens),
        (None, Some(1_500))
    );
    let absent = summary_for(None);
    assert_eq!((absent.today_cost, absent.latest_tokens), (None, None));
}

#[test]
fn a_scan_that_finishes_after_track_costs_went_off_is_not_cached() {
    use super::{cached_provider_local_usage_summary, store_scanned_local_usage_summary};
    let summary = || ProviderLocalUsageSummary {
        today_cost: Some(1.25),
        thirty_day_cost: Some(12.5),
        thirty_day_tokens: Some(42_000),
        period_cost: Some(12.5),
        period_tokens: Some(42_000),
        reporting_period: "month-to-date".to_string(),
        latest_tokens: None,
        top_model: None,
        estimate_note: "estimated".to_string(),
        token_cost_updated_at_ms: 1234,
        incomplete_request_count: None,
        tokens_are_lower_bound: false,
        today_unpriced_request_count: None,
        period_unpriced_request_count: None,
        tokens_only_until_priced: false,
    };

    store_scanned_local_usage_summary("track-off-race", Some(summary()), false);
    assert!(cached_provider_local_usage_summary("track-off-race").is_none());

    store_scanned_local_usage_summary("track-on-scan", Some(summary()), true);
    assert_eq!(
        cached_provider_local_usage_summary("track-on-scan").and_then(|s| s.today_cost),
        Some(1.25)
    );
}

#[test]
fn codex_incomplete_history_marks_token_totals_as_lower_bound() {
    let incomplete = CostSummary {
        total_cost_usd: 2.0,
        input_tokens: 100,
        output_tokens: 50,
        history_coverage_established: false,
        ..CostSummary::default()
    };
    let codex = local_usage_summary_from_cost_summary(
        "codex",
        &incomplete,
        CostReportingPeriod::Rolling(30),
        None,
        None,
    )
    .expect("usage is visible");
    assert!(codex.tokens_are_lower_bound);

    let claude = local_usage_summary_from_cost_summary(
        "claude",
        &incomplete,
        CostReportingPeriod::Rolling(30),
        None,
        None,
    )
    .expect("usage is visible");
    assert!(!claude.tokens_are_lower_bound);

    let complete = CostSummary {
        total_cost_usd: 2.0,
        input_tokens: 100,
        output_tokens: 50,
        history_coverage_established: true,
        ..CostSummary::default()
    };
    let period_incomplete = local_usage_summary_from_cost_summary(
        "codex",
        &complete,
        CostReportingPeriod::MonthToDate,
        Some(&incomplete),
        None,
    )
    .expect("usage is visible");
    assert!(period_incomplete.tokens_are_lower_bound);

    let complete_codex = local_usage_summary_from_cost_summary(
        "codex",
        &complete,
        CostReportingPeriod::Rolling(30),
        None,
        None,
    )
    .expect("usage is visible");
    assert!(!complete_codex.tokens_are_lower_bound);
}

#[test]
fn tokens_are_a_floor_only_for_codex_without_history_coverage() {
    for &id in ProviderId::all() {
        for covered in [false, true] {
            let summary = CostSummary {
                total_cost_usd: 1.0,
                input_tokens: 100,
                history_coverage_established: covered,
                ..CostSummary::default()
            };
            let result = local_usage_summary_from_cost_summary(
                id.cli_name(),
                &summary,
                CostReportingPeriod::Rolling(30),
                None,
                None,
            )
            .expect("usage is visible");
            assert_eq!(
                result.tokens_are_lower_bound,
                id == ProviderId::Codex && !covered,
                "{id}"
            );
            assert!(!result.tokens_only_until_priced, "{id}");
        }
    }
}
