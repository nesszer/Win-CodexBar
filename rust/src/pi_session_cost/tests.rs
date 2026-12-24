use super::*;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

fn empty_pricing() -> ModelsDevPricingSnapshot {
    ModelsDevPricingSnapshot::from_catalog_json_for_tests("{}").expect("empty catalog")
}

fn catalog(json: &str) -> ModelsDevPricingSnapshot {
    ModelsDevPricingSnapshot::from_catalog_json_for_tests(json).expect("catalog")
}

fn parse_pi_assistant_entry(value: &Value, target: PiMappedProvider) -> Option<PiEntry> {
    let entry = parse_pi_assistant_entry_any(value, &empty_pricing())?;
    (entry.provider == Some(target)).then_some(entry)
}

fn assert_cost(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1e-12,
        "expected {expected}, got {actual}"
    );
}

/// Synthetic models.dev fixture: Bedrock regional IDs with distinct rates, a
/// non-Bedrock row for the same bare Claude ID, and no `eu.` entry.
const BEDROCK_CATALOG: &str = r#"{
    "amazon-bedrock": {"models": {
        "global.anthropic.claude-sonnet-4-6": {"id": "global.anthropic.claude-sonnet-4-6",
            "cost": {"input": 3, "output": 5, "cache_read": 0.5, "cache_write": 3}},
        "us.anthropic.claude-sonnet-4-6": {"id": "us.anthropic.claude-sonnet-4-6",
            "cost": {"input": 3.3, "output": 5, "cache_read": 0.5, "cache_write": 3}},
        "global.openai.gpt-5.4": {"id": "global.openai.gpt-5.4",
            "cost": {"input": 2, "output": 5, "cache_read": 0.5, "cache_write": 3}},
        "claude-sonnet-4-6": {"id": "claude-sonnet-4-6",
            "cost": {"input": 3, "output": 5, "cache_read": 0.5, "cache_write": 3}}
    }}
}"#;

const SCAN_CUTOFF: &str = "2026-07-01T00:00:00Z";
const ROW_TIMESTAMP: &str = "2026-07-20T12:00:00Z";
const STANDARD_USAGE: &str = r#"{"input":100,"output":20,"cacheRead":10,"cacheWrite":10}"#;

fn scan_cutoff() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(SCAN_CUTOFF)
        .unwrap()
        .with_timezone(&Utc)
}

fn bedrock_row(id: &str, model: &str, timestamp: Option<&str>, usage: &str) -> String {
    let timestamp = timestamp
        .map(|ts| format!(r#""timestamp":"{ts}","#))
        .unwrap_or_default();
    format!(
        r#"{{"id":"{id}","role":"assistant","provider":"amazon-bedrock","model":"{model}",{timestamp}"usage":{usage}}}"#
    )
}

#[test]
fn maps_openai_codex_and_anthropic_providers() {
    assert_eq!(
        map_provider("openai-codex-responses"),
        Some(PiMappedProvider::Codex)
    );
    assert_eq!(map_provider("anthropic"), Some(PiMappedProvider::Claude));
    assert_eq!(
        map_provider("amazon-bedrock"),
        Some(PiMappedProvider::Bedrock)
    );
    // Only the exact Pi backend id is Bedrock; other Bedrock aliases stay unpriced.
    assert_eq!(map_provider("amazon-bedrock-runtime"), None);
    assert_eq!(map_provider("google"), None);
}

#[test]
fn parses_assistant_usage_row() {
    let raw = serde_json::json!({
        "id": "msg-1",
        "role": "assistant",
        "provider": "openai-codex",
        "model": "gpt-5",
        "timestamp": "2026-07-20T12:00:00Z",
        "usage": { "input": 100, "output": 20, "cacheRead": 10 }
    });
    let entry = parse_pi_assistant_entry(&raw, PiMappedProvider::Codex).unwrap();
    assert_eq!(entry.input, 100);
    assert_eq!(entry.output, 20);
    assert_eq!(entry.cache_read, 10);
    assert_eq!(entry.model, "gpt-5");
    assert!(entry.pricing_known);
}

#[test]
fn parses_astra_cache_write_and_prices_it() {
    let raw = serde_json::json!({
        "id": "astra-msg-1",
        "role": "assistant",
        "provider": "openai-codex",
        "model": "gpt-6-astra",
        "usage": {
            "input": 1_000,
            "output": 100,
            "cacheRead": 200,
            "cacheWrite": 300
        }
    });
    let entry = parse_pi_assistant_entry(&raw, PiMappedProvider::Codex).unwrap();
    let expected = 500.0 * 1e-5 + 200.0 * 1e-6 + 300.0 * 1.25e-5 + 100.0 * 5e-5;
    assert_eq!(entry.cache_create, 300);
    assert!((entry.cost - expected).abs() < 1e-12);
    assert!(entry.pricing_known);
}

#[test]
fn prices_codex_rows_at_their_utc_timestamp() {
    let cost = |timestamp: Option<&str>| {
        let mut raw = serde_json::json!({
            "id": "sol-1", "role": "assistant", "provider": "openai-codex",
            "model": "gpt-5.6-sol",
            "usage": { "input": 100, "output": 5, "cacheRead": 10, "cacheWrite": 20 }
        });
        if let Some(timestamp) = timestamp {
            raw["timestamp"] = timestamp.into();
        }
        parse_pi_assistant_entry(&raw, PiMappedProvider::Codex)
            .unwrap()
            .cost
    };
    let historical = 70.0 * 5e-6 + 10.0 * 5e-7 + 20.0 * 6.25e-6 + 5.0 * 3e-5;
    let current = 70.0 * 4e-6 + 10.0 * 4e-7 + 20.0 * 5e-6 + 5.0 * 2e-5;
    for (timestamp, expected) in [
        (Some("2026-07-10T12:00:00Z"), historical),
        (Some("2026-08-20T23:59:59Z"), historical),
        (Some("2026-08-21T00:00:00Z"), current),
        (Some("2026-09-10T12:00:00Z"), current),
        (None, current),
    ] {
        assert!((cost(timestamp) - expected).abs() < 1e-12, "{timestamp:?}");
    }
}

#[test]
fn unknown_model_keeps_tokens_and_marks_pricing_incomplete() {
    let raw = serde_json::json!({
        "id": "unknown-model-1",
        "role": "assistant",
        "provider": "openai-codex",
        "model": "future-model-without-a-rate",
        "usage": { "input": 11, "output": 3 }
    });
    let entry = parse_pi_assistant_entry_any(&raw, &empty_pricing()).unwrap();
    assert!(!entry.pricing_known);
    assert_eq!(entry.cost, 0.0);

    let mut summary = CostSummary::default();
    apply_entry(&mut summary, &entry);
    assert_eq!(summary.input_tokens, 11);
    assert_eq!(summary.output_tokens, 3);
    assert!(
        summary
            .unknown_models
            .contains("future-model-without-a-rate")
    );
    assert!(summary.model_pricing_completeness.is_partial());
}

#[test]
fn standalone_parser_keeps_the_mapped_provider_for_mixed_history() {
    let codex = serde_json::json!({
        "id": "codex-1",
        "role": "assistant",
        "provider": "openai-codex",
        "model": "gpt-5",
        "usage": { "input": 100, "output": 20 }
    });
    let claude = serde_json::json!({
        "id": "claude-1",
        "role": "assistant",
        "provider": "anthropic",
        "model": "claude-sonnet-4-6",
        "usage": { "input": 100, "output": 20 }
    });

    assert_eq!(
        parse_pi_assistant_entry_any(&codex, &empty_pricing())
            .expect("Codex row should parse")
            .provider,
        Some(PiMappedProvider::Codex)
    );
    assert_eq!(
        parse_pi_assistant_entry_any(&claude, &empty_pricing())
            .expect("Claude row should parse")
            .provider,
        Some(PiMappedProvider::Claude)
    );
}

#[test]
fn unsupported_backend_keeps_tokens_as_unpriced_standalone_history() {
    let raw = serde_json::json!({
        "id": "google-1",
        "role": "assistant",
        "provider": "google",
        "model": "gemini-sample",
        "timestamp": "2026-07-20T12:00:00Z",
        "usage": { "input": 11, "output": 3, "cacheRead": 2 }
    });
    let entry = parse_pi_assistant_entry_any(&raw, &empty_pricing())
        .expect("unsupported backend row should parse");
    assert_eq!(entry.provider, None);
    assert_eq!(entry.model, "google/gemini-sample");
    assert!(!entry.pricing_known);
    assert_eq!(entry.cost, 0.0);

    let mut summary = CostSummary::default();
    apply_entry(&mut summary, &entry);
    assert_eq!(summary.input_tokens, 11);
    assert_eq!(summary.output_tokens, 3);
    assert_eq!(summary.cached_tokens, 2);
    assert!(summary.unknown_models.contains("google/gemini-sample"));
    assert!(summary.model_pricing_completeness.is_partial());
}

#[test]
fn native_scans_skip_unsupported_backends_without_losing_completeness() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let codex = r#"{"id":"codex-1","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    let dated = r#"{"id":"google-1","role":"assistant","provider":"google","model":"gemini","timestamp":"2026-07-20T13:00:00Z","usage":{"input":70,"output":7}}"#;
    let undated = r#"{"id":"google-2","role":"assistant","provider":"google","model":"gemini","usage":{"input":9,"output":1}}"#;
    std::fs::write(
        sessions.join("mixed.jsonl"),
        format!("{codex}\n{dated}\n{undated}\n"),
    )
    .unwrap();
    let cutoff = scan_cutoff();
    let pricing = empty_pricing();

    let mut native = CostSummary::default();
    let evidence = scan_roots_into(
        &mut native,
        cutoff,
        None,
        &mut HashSet::new(),
        vec![sessions.clone()],
        Some(PiMappedProvider::Codex),
        &pricing,
    );
    assert!(evidence.complete);
    assert_eq!(native.input_tokens, 50);
    assert!(native.unknown_models.is_empty());

    // The undated unsupported row keeps standalone history incomplete, but its
    // tokens are still retained.
    let mut standalone = CostSummary::default();
    let evidence = scan_roots_into(
        &mut standalone,
        cutoff,
        None,
        &mut HashSet::new(),
        vec![sessions],
        None,
        &pricing,
    );
    assert!(!evidence.complete);
    assert_eq!(standalone.input_tokens, 50 + 70 + 9);
    assert_eq!(
        standalone.total_tokens_for_provider("pi"),
        50 + 5 + 70 + 7 + 9 + 1
    );
}

#[test]
fn malformed_unsupported_backend_row_marks_only_standalone_history_incomplete() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let codex = r#"{"id":"codex-1","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    let malformed = r#"{"id":"google-bad","role":"assistant","provider":"google","model":"gemini","timestamp":"2026-07-20T13:00:00Z","usage":{"input":"many"}}"#;
    std::fs::write(
        sessions.join("mixed.jsonl"),
        format!("{codex}\n{malformed}\n"),
    )
    .unwrap();
    let cutoff = scan_cutoff();
    let pricing = empty_pricing();

    let mut native = CostSummary::default();
    let evidence = scan_roots_into(
        &mut native,
        cutoff,
        None,
        &mut HashSet::new(),
        vec![sessions.clone()],
        Some(PiMappedProvider::Codex),
        &pricing,
    );
    assert!(evidence.complete);
    assert_eq!(native.input_tokens, 50);

    let scan = scan_pi_daily_from_roots(cutoff, None, vec![sessions], &pricing);
    assert!(!scan.history_coverage_established);
    assert_eq!(scan.tokens.values().sum::<u64>(), 55);
}

#[test]
fn malformed_bedrock_row_marks_native_history_incomplete() {
    // Bedrock is a mapped backend, so a malformed row is a native failure too
    // (upstream: the row's mapped provider is non-nil, so it is not "unsupported").
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let codex = r#"{"id":"codex-1","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    let malformed = bedrock_row(
        "bedrock-bad",
        "us.anthropic.claude-sonnet-4-6",
        Some(ROW_TIMESTAMP),
        r#"{"input":"many"}"#,
    );
    std::fs::write(
        sessions.join("mixed.jsonl"),
        format!("{codex}\n{malformed}\n"),
    )
    .unwrap();

    let mut native = CostSummary::default();
    let evidence = scan_roots_into(
        &mut native,
        scan_cutoff(),
        None,
        &mut HashSet::new(),
        vec![sessions],
        Some(PiMappedProvider::Codex),
        &empty_pricing(),
    );
    assert!(!evidence.complete);
    assert_eq!(native.input_tokens, 50);
}

#[test]
fn undated_bedrock_row_marks_native_history_incomplete_but_keeps_native_totals() {
    // Upstream: an undated Bedrock row cannot be bucketed, and its mapped
    // provider is non-nil, so native scans cannot advance past it.
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let codex = r#"{"id":"codex-1","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    let undated = bedrock_row(
        "bedrock-undated",
        "us.anthropic.claude-sonnet-4-6",
        None,
        STANDARD_USAGE,
    );
    std::fs::write(
        sessions.join("mixed.jsonl"),
        format!("{codex}\n{undated}\n"),
    )
    .unwrap();

    let mut native = CostSummary::default();
    let evidence = scan_roots_into(
        &mut native,
        scan_cutoff(),
        None,
        &mut HashSet::new(),
        vec![sessions],
        Some(PiMappedProvider::Codex),
        &catalog(BEDROCK_CATALOG),
    );
    assert!(!evidence.complete);
    assert_eq!(native.input_tokens, 50);
    assert!(
        native
            .by_model
            .keys()
            .all(|model| model != "us.anthropic.claude-sonnet-4-6")
    );
}

#[test]
fn bedrock_rows_price_by_exact_regional_model_id_and_stay_standalone() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let rows = [
        bedrock_row(
            "b-global",
            "global.anthropic.claude-sonnet-4-6",
            Some(ROW_TIMESTAMP),
            STANDARD_USAGE,
        ),
        bedrock_row(
            "b-regional",
            "us.anthropic.claude-sonnet-4-6",
            Some(ROW_TIMESTAMP),
            STANDARD_USAGE,
        ),
        bedrock_row(
            "b-other",
            "global.openai.gpt-5.4",
            Some(ROW_TIMESTAMP),
            STANDARD_USAGE,
        ),
        // No `eu.` entry, and the exact-ID rule must not borrow the bare
        // `claude-sonnet-4-6` price.
        bedrock_row(
            "b-unknown",
            "eu.anthropic.claude-sonnet-4-6",
            Some(ROW_TIMESTAMP),
            STANDARD_USAGE,
        ),
    ];
    std::fs::write(sessions.join("bedrock.jsonl"), rows.join("\n")).unwrap();
    let cutoff = scan_cutoff();
    let pricing = catalog(BEDROCK_CATALOG);

    let mut standalone = CostSummary::default();
    let evidence = scan_roots_into(
        &mut standalone,
        cutoff,
        None,
        &mut HashSet::new(),
        vec![sessions.clone()],
        None,
        &pricing,
    );
    assert!(evidence.complete);
    assert_eq!(standalone.total_tokens_for_provider("pi"), 4 * 140);
    assert_cost(
        standalone.by_model["global.anthropic.claude-sonnet-4-6"],
        0.000435,
    );
    assert_cost(
        standalone.by_model["us.anthropic.claude-sonnet-4-6"],
        0.000465,
    );
    assert_cost(standalone.by_model["global.openai.gpt-5.4"], 0.000335);
    assert_cost(standalone.by_model["eu.anthropic.claude-sonnet-4-6"], 0.0);
    assert!(
        standalone
            .unknown_models
            .contains("eu.anthropic.claude-sonnet-4-6")
    );
    assert!(standalone.model_pricing_completeness.is_partial());

    // Bedrock never lands in a native Codex or Claude summary.
    for target in [PiMappedProvider::Codex, PiMappedProvider::Claude] {
        let mut native = CostSummary::default();
        let evidence = scan_roots_into(
            &mut native,
            cutoff,
            None,
            &mut HashSet::new(),
            vec![sessions.clone()],
            Some(target),
            &pricing,
        );
        assert!(evidence.complete, "{target:?}");
        assert_eq!(native.input_tokens, 0, "{target:?}");
        assert!(native.by_model.is_empty(), "{target:?}");
        assert_eq!(native.total_cost_usd, 0.0, "{target:?}");
    }

    let daily = scan_pi_daily_from_roots(cutoff, None, vec![sessions.clone()], &pricing);
    assert!(daily.history_coverage_established);
    assert_eq!(daily.tokens.values().sum::<u64>(), 4 * 140);
    assert_eq!(daily.unpriced_days.len(), 1);

    // A refreshed catalog reprices the same history on the next scan.
    let repriced = catalog(
        r#"{"amazon-bedrock": {"models": {"global.anthropic.claude-sonnet-4-6": {
            "id": "global.anthropic.claude-sonnet-4-6",
            "cost": {"input": 6, "output": 5, "cache_read": 0.5, "cache_write": 3}}}}}"#,
    );
    let mut after = CostSummary::default();
    scan_roots_into(
        &mut after,
        cutoff,
        None,
        &mut HashSet::new(),
        vec![sessions],
        None,
        &repriced,
    );
    assert_cost(
        after.by_model["global.anthropic.claude-sonnet-4-6"],
        0.000735,
    );
}

#[test]
fn bedrock_rows_stay_unpriced_without_a_catalog_entry() {
    let row = serde_json::json!({
        "id": "b-1", "role": "assistant", "provider": "amazon-bedrock",
        "model": "us.anthropic.claude-sonnet-4-6", "timestamp": ROW_TIMESTAMP,
        "usage": {"input": 100, "output": 20}
    });
    // A stale or missing models.dev catalog yields an empty snapshot.
    let entry = parse_pi_assistant_entry_any(&row, &empty_pricing()).unwrap();
    assert_eq!(entry.provider, Some(PiMappedProvider::Bedrock));
    assert_eq!(entry.model, "us.anthropic.claude-sonnet-4-6");
    assert!(!entry.pricing_known);
    assert_eq!(entry.cost, 0.0);
}

#[test]
fn bedrock_one_hour_cache_writes_bill_at_twice_the_input_rate() {
    let pricing = catalog(BEDROCK_CATALOG);
    let cost = |usage: Value| {
        let row = serde_json::json!({
            "id": "b-1", "role": "assistant", "provider": "amazon-bedrock",
            "model": "us.anthropic.claude-sonnet-4-6", "timestamp": ROW_TIMESTAMP,
            "usage": usage,
        });
        parse_pi_assistant_entry_any(&row, &pricing).unwrap().cost
    };
    // 4 five-minute writes at 3.0 plus 6 one-hour writes at 2 x 3.3.
    assert_cost(
        cost(serde_json::json!({
            "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10, "cacheWrite1h": 6
        })),
        0.0004866,
    );
    assert_cost(
        cost(serde_json::json!({
            "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10,
            "cttl": {"ephemeral1h": 6}
        })),
        0.0004866,
    );
    // A one-hour share above the total writes is clamped to them: 10 x 2 x 3.3.
    assert_cost(
        cost(serde_json::json!({
            "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10, "cacheWrite1h": 99
        })),
        0.000501,
    );
}

#[test]
fn anthropic_one_hour_cache_writes_bill_above_five_minute_writes() {
    let cost = |usage: Value| {
        let row = serde_json::json!({
            "id": "a-1", "role": "assistant", "provider": "anthropic",
            "model": "claude-sonnet-4-6", "timestamp": ROW_TIMESTAMP,
            "usage": usage,
        });
        parse_pi_assistant_entry_any(&row, &empty_pricing()).unwrap()
    };
    let five_minute = cost(serde_json::json!({
        "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10
    }));
    let one_hour = cost(serde_json::json!({
        "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10, "cacheWrite1h": 6
    }));
    // Built-in Sonnet 4.6 rates: input 3e-6, cache write 3.75e-6, cache read
    // 3e-7, output 1.5e-5. Four five-minute writes at 3.75e-6 plus six
    // one-hour writes at 2 x 3e-6 replace ten writes at 3.75e-6: +6 x 2.25e-6.
    assert_cost(five_minute.cost, 0.0006405);
    assert_cost(one_hour.cost, 0.000654);
    assert!(one_hour.cost > five_minute.cost);
    assert!(one_hour.pricing_known);
    assert_eq!(one_hour.cache_create, 10);
    assert_eq!(five_minute.provider, Some(PiMappedProvider::Claude));
}

#[test]
fn anthropic_one_hour_cache_writes_use_catalog_rates_for_unbuilt_in_models() {
    let pricing = catalog(
        r#"{"anthropic": {"models": {"claude-fixture-9": {
            "id": "claude-fixture-9",
            "cost": {"input": 2, "output": 4, "cache_read": 0.25, "cache_write": 3}}}}}"#,
    );
    let cost = |usage: Value| {
        let row = serde_json::json!({
            "id": "a-2", "role": "assistant", "provider": "anthropic",
            "model": "claude-fixture-9", "timestamp": ROW_TIMESTAMP,
            "usage": usage,
        });
        let entry = parse_pi_assistant_entry_any(&row, &pricing).unwrap();
        assert!(entry.pricing_known);
        entry.cost
    };
    // Catalog rates: input 2e-6, cache write 3e-6, one-hour writes 2 x 2e-6.
    assert_cost(
        cost(serde_json::json!({
            "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10
        })),
        0.0003125,
    );
    assert_cost(
        cost(serde_json::json!({
            "input": 100, "output": 20, "cacheRead": 10, "cacheWrite": 10,
            "cttl": {"ephemeral1h": 6}
        })),
        0.0003185,
    );
}

#[test]
fn anthropic_one_hour_writes_count_toward_the_long_context_threshold() {
    let pricing = catalog(
        r#"{"anthropic": {"models": {"claude-threshold-fixture": {
            "id": "claude-threshold-fixture",
            "cost": {"input": 2, "output": 4, "cache_read": 0.25, "cache_write": 3,
                "context_over_200k": {"input": 7, "output": 11, "cache_read": 0.5, "cache_write": 9}}}}}}"#,
    );
    let cost = |usage: Value| {
        let row = serde_json::json!({
            "id": "a-4", "role": "assistant", "provider": "anthropic",
            "model": "claude-threshold-fixture", "timestamp": ROW_TIMESTAMP,
            "usage": usage,
        });
        let entry = parse_pi_assistant_entry_any(&row, &pricing).unwrap();
        assert!(entry.pricing_known);
        entry.cost
    };
    // 100k input plus 150k one-hour writes is 250k total, above the 200k
    // boundary, so every token bills at the long-context rates: input 7e-6,
    // one-hour writes 2 x 7e-6. The ordinary 100k input alone would stay below.
    assert_cost(
        cost(serde_json::json!({
            "input": 100_000, "output": 0, "cacheWrite": 150_000, "cacheWrite1h": 150_000
        })),
        2.8,
    );
}

#[test]
fn bedrock_uses_the_catalog_context_boundary() {
    let pricing = catalog(
        r#"{"amazon-bedrock": {"models": {"us.anthropic.claude-sonnet-4-6": {
            "id": "us.anthropic.claude-sonnet-4-6",
            "cost": {"input": 3, "output": 5, "cache_read": 0.5, "cache_write": 3,
                "context_over_200k": {"input": 6, "output": 10, "cache_read": 1, "cache_write": 6}}}}}}"#,
    );
    let row = serde_json::json!({
        "id": "b-1", "role": "assistant", "provider": "amazon-bedrock",
        "model": "us.anthropic.claude-sonnet-4-6", "timestamp": ROW_TIMESTAMP,
        "usage": {"input": 250_000, "output": 0}
    });
    // 250k input tokens exceed the 200k boundary, so the above-threshold rate applies.
    let entry = parse_pi_assistant_entry_any(&row, &pricing).unwrap();
    assert_cost(entry.cost, 1.5);
}

#[test]
fn dedupes_shared_entry_ids_across_files() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let header = r#"{"type":"session","id":"session-1"}"#;
    let line = r#"{"id":"shared-1","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    for name in ["a.jsonl", "b.jsonl"] {
        let mut f = File::create(sessions.join(name)).unwrap();
        writeln!(f, "{header}").unwrap();
        writeln!(f, "{line}").unwrap();
    }

    // Point home at temp so roots resolve under .omp
    let home = dir.path().to_path_buf();
    // Manually walk the sessions we created via for_each
    let mut seen = HashSet::new();
    let mut summary = CostSummary::default();
    let mut total = 0u32;
    let pricing = empty_pricing();
    for name in ["a.jsonl", "b.jsonl"] {
        total += for_each_pi_entry(
            &sessions.join(name),
            DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
                .unwrap()
                .with_timezone(&Utc),
            Some(PiMappedProvider::Codex),
            &mut seen,
            &pricing,
            |entry| apply_entry(&mut summary, &entry),
        )
        .counted;
    }
    assert_eq!(seen.len(), 1);
    assert_eq!(summary.input_tokens, 50);
    assert_eq!(total, 1); // second file deduped
    let _ = home;
}

#[test]
fn same_message_id_in_distinct_sessions_is_not_deduped() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let line = r#"{"id":"reused-message","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    for session in ["session-a", "session-b"] {
        let mut f = File::create(sessions.join(format!("{session}.jsonl"))).unwrap();
        writeln!(f, "{{\"type\":\"session\",\"id\":\"{session}\"}}").unwrap();
        writeln!(f, "{line}").unwrap();
    }

    let cutoff = DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let mut seen = HashSet::new();
    let mut summary = CostSummary::default();
    let mut total = 0u32;
    let pricing = empty_pricing();
    for session in ["session-a", "session-b"] {
        total += for_each_pi_entry(
            &sessions.join(format!("{session}.jsonl")),
            cutoff,
            Some(PiMappedProvider::Codex),
            &mut seen,
            &pricing,
            |entry| apply_entry(&mut summary, &entry),
        )
        .counted;
    }
    assert_eq!(total, 2);
    assert_eq!(summary.input_tokens, 100);
}

#[test]
fn configured_roots_include_explicit_pi_and_omp_profile_sources() {
    let home = tempdir().unwrap();
    let cwd = home.path().join("project");
    std::fs::create_dir_all(&cwd).unwrap();
    let mut environment = EnvMap::new();
    environment.insert(
        "PI_CODING_AGENT_SESSION_DIR".to_string(),
        "pi-sessions".to_string(),
    );
    environment.insert("PI_CONFIG_DIR".to_string(), "config".to_string());
    environment.insert("OMP_PROFILE".to_string(), "work".to_string());

    let roots = pi_compatible_session_roots_for(home.path(), &cwd, &environment);
    let pi_root = cwd.join("pi-sessions");
    let omp_root = home
        .path()
        .join("config")
        .join("profiles")
        .join("work")
        .join("agent")
        .join("sessions");
    assert!(roots.iter().any(|root| root == &pi_root));
    assert!(roots.iter().any(|root| root == &omp_root));

    let duplicate = concat!(
        r#"{"type":"session","id":"session-1"}"#,
        "\n",
        r#"{"id":"shared","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#,
        "\n"
    );
    let unique = concat!(
        r#"{"type":"session","id":"session-2"}"#,
        "\n",
        r#"{"id":"unique","role":"assistant","provider":"anthropic","model":"claude-sonnet-4-6","timestamp":"2026-07-20T13:00:00Z","usage":{"input":70,"output":7}}"#,
        "\n"
    );
    std::fs::create_dir_all(&pi_root).unwrap();
    std::fs::create_dir_all(&omp_root).unwrap();
    std::fs::write(pi_root.join("session.jsonl"), duplicate).unwrap();
    std::fs::write(omp_root.join("session.jsonl"), duplicate).unwrap();
    std::fs::write(omp_root.join("unique.jsonl"), unique).unwrap();

    let scan = scan_pi_daily_from_roots(
        DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        None,
        roots,
        &empty_pricing(),
    );
    assert!(scan.history_coverage_established);
    assert_eq!(scan.tokens.values().sum::<u64>(), 132);
}

#[test]
fn malformed_usage_input_keeps_valid_rows_but_marks_source_incomplete() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let valid = r#"{"id":"valid","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":11,"output":3}}"#;
    std::fs::write(
        sessions.join("mixed.jsonl"),
        format!("{valid}\n{{\"role\":\"assistant\",\"usage\":\n"),
    )
    .unwrap();
    let pricing = empty_pricing();

    let scan = scan_pi_daily_from_roots(
        DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        None,
        vec![sessions.clone()],
        &pricing,
    );
    assert!(!scan.history_coverage_established);
    assert_eq!(scan.tokens.values().sum::<u64>(), 14);

    let mut summary = CostSummary::default();
    let mut seen = HashSet::new();
    let evidence = scan_roots_into(
        &mut summary,
        DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        None,
        &mut seen,
        vec![sessions],
        None,
        &pricing,
    );
    assert!(!evidence.complete);
    assert_eq!(summary.input_tokens, 11);
}

#[test]
fn standalone_daily_scan_dedupes_pi_and_omp_roots() {
    let dir = tempdir().unwrap();
    let pi_sessions = dir.path().join(".pi").join("agent").join("sessions");
    let omp_sessions = dir.path().join(".omp").join("agent").join("sessions");
    std::fs::create_dir_all(&pi_sessions).unwrap();
    std::fs::create_dir_all(&omp_sessions).unwrap();
    let codex = r#"{"id":"shared","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":50,"output":5}}"#;
    let claude = r#"{"id":"claude-only","role":"assistant","provider":"anthropic","model":"claude-sonnet-4-6","timestamp":"2026-07-20T13:00:00Z","usage":{"input":70,"output":7}}"#;
    std::fs::write(
        pi_sessions.join("one.jsonl"),
        format!("{codex}\n{claude}\n"),
    )
    .unwrap();
    std::fs::write(omp_sessions.join("one.jsonl"), format!("{codex}\n")).unwrap();

    let scan = scan_pi_daily_from_roots(
        DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
            .unwrap()
            .with_timezone(&Utc),
        None,
        vec![pi_sessions, omp_sessions],
        &empty_pricing(),
    );
    assert!(scan.history_coverage_established);
    assert_eq!(scan.tokens.values().sum::<u64>(), 132);
    assert_eq!(scan.tokens.len(), 1);
}

#[test]
fn daily_tokens_count_cache_like_the_window_total() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let codex = r#"{"id":"cached-codex","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"2026-07-20T12:00:00Z","usage":{"input":100,"output":20,"cacheRead":10,"cacheWrite":5}}"#;
    let claude = r#"{"id":"cached-claude","role":"assistant","provider":"anthropic","model":"claude-sonnet-4-6","timestamp":"2026-07-20T13:00:00Z","usage":{"input":40,"output":4,"cacheRead":300,"cacheWrite":30}}"#;
    std::fs::write(
        sessions.join("cached.jsonl"),
        format!("{codex}\n{claude}\n"),
    )
    .unwrap();
    let cutoff = DateTime::parse_from_rfc3339("2026-07-01T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
    let pricing = empty_pricing();

    let scan = scan_pi_daily_from_roots(cutoff, None, vec![sessions.clone()], &pricing);
    assert!(scan.history_coverage_established);
    let daily_total = scan.tokens.values().sum::<u64>();
    assert_eq!(daily_total, 135 + 374);

    let mut summary = CostSummary::default();
    let mut seen = HashSet::new();
    let evidence = scan_roots_into(
        &mut summary,
        cutoff,
        None,
        &mut seen,
        vec![sessions],
        None,
        &pricing,
    );
    assert!(evidence.complete);
    assert_eq!(summary.total_tokens_for_provider("pi"), daily_total);
}

#[test]
fn session_roots_include_pi_and_omp() {
    let dir = tempdir().unwrap();
    let home = dir.path().to_path_buf();
    let roots = pi_compatible_session_roots_for(&home, &home, &EnvMap::new());
    assert!(
        roots
            .iter()
            .any(|p| p.ends_with(".pi/agent/sessions") || p.ends_with(".pi\\agent\\sessions"))
    );
    assert!(
        roots
            .iter()
            .any(|p| p.ends_with(".omp/agent/sessions") || p.ends_with(".omp\\agent\\sessions"))
    );
}

fn path_has_component(path: &Path, name: &str) -> bool {
    path.components()
        .any(|component| component.as_os_str() == name)
}

fn non_unicode_os(label: &str) -> OsString {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStringExt;
        let mut wide: Vec<u16> = label.encode_utf16().collect();
        wide.push(0xD800);
        OsString::from_wide(&wide)
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::OsStringExt;
        let mut bytes = label.as_bytes().to_vec();
        bytes.push(0xff);
        OsString::from_vec(bytes)
    }
}

fn non_unicode_child(parent: &Path, name: &str) -> PathBuf {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        let mut wide: Vec<u16> = parent.as_os_str().encode_wide().collect();
        wide.push(u16::from(b'\\'));
        wide.extend(name.encode_utf16());
        wide.push(0xD800);
        PathBuf::from(OsString::from_wide(&wide))
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::ffi::{OsStrExt, OsStringExt};
        let mut bytes = parent.as_os_str().as_bytes().to_vec();
        bytes.push(b'/');
        bytes.extend(name.as_bytes());
        bytes.push(0xff);
        PathBuf::from(OsString::from_vec(bytes))
    }
}

#[test]
fn non_unicode_omp_profile_does_not_scan_every_profile() {
    let home = tempdir().unwrap();
    let cwd = home.path().to_path_buf();
    for name in ["work", "other"] {
        std::fs::create_dir_all(home.path().join("config").join("profiles").join(name)).unwrap();
    }
    let config = (OsString::from("PI_CONFIG_DIR"), OsString::from("config"));
    let open =
        pi_compatible_session_roots_from_os(home.path(), &cwd, std::slice::from_ref(&config));
    assert!(
        open.iter().any(|root| path_has_component(root, "work")),
        "an absent selector still reads profile roots: {open:?}"
    );

    let closed = pi_compatible_session_roots_from_os(
        home.path(),
        &cwd,
        &[
            config,
            (OsString::from("OMP_PROFILE"), non_unicode_os("selector")),
        ],
    );
    assert!(
        closed
            .iter()
            .all(|root| !path_has_component(root, "work") && !path_has_component(root, "other")),
        "a non-Unicode selector must not fall open: {closed:?}"
    );
}

#[test]
fn non_unicode_session_dir_is_used_instead_of_the_default_root() {
    let home = tempdir().unwrap();
    let cwd = home.path().to_path_buf();
    let session = non_unicode_child(home.path(), "pi-sessions");
    let roots = pi_compatible_session_roots_from_os(
        home.path(),
        &cwd,
        &[(
            OsString::from("PI_CODING_AGENT_SESSION_DIR"),
            session.as_os_str().to_os_string(),
        )],
    );
    assert!(
        roots.iter().any(|root| root == &session),
        "configured session dir was dropped: {roots:?}"
    );
    assert!(
        roots.iter().all(|root| {
            !root.ends_with(".pi/agent/sessions") && !root.ends_with(".pi\\agent\\sessions")
        }),
        "the default root replaced the configured one: {roots:?}"
    );
}

#[test]
fn agent_dir_override_still_selects_the_omp_root() {
    for custom in [OsString::from("omp-agent"), non_unicode_os("omp-agent")] {
        let home = tempdir().unwrap();
        let cwd = home.path().to_path_buf();
        let roots = pi_compatible_session_roots_from_os(
            home.path(),
            &cwd,
            &[
                (
                    OsString::from("PI_CODING_AGENT_SESSION_DIR"),
                    OsString::from("pi-history"),
                ),
                (OsString::from("PI_CODING_AGENT_DIR"), custom.clone()),
            ],
        );
        assert!(roots.contains(&cwd.join("pi-history")), "{roots:?}");
        assert!(
            roots
                .iter()
                .any(|root| path_has_os_component(root, &custom) && root.ends_with("sessions")),
            "the custom OMP root was dropped: {roots:?}"
        );
        assert!(
            roots.iter().all(|root| !path_has_component(root, ".omp")),
            "the default OMP root replaced the custom one: {roots:?}"
        );
    }
}

fn path_has_os_component(path: &Path, name: &OsString) -> bool {
    path.components()
        .any(|component| component.as_os_str() == name.as_os_str())
}

// --- U85-071: per-session and per-project Pi rows (upstream #5025) ---

fn pi_breakdown_row(id: &str, timestamp: &str, input: u64, output: u64, cache_read: u64) -> String {
    format!(
        r#"{{"id":"{id}","role":"assistant","provider":"openai-codex","model":"gpt-5","timestamp":"{timestamp}","usage":{{"input":{input},"output":{output},"cacheRead":{cache_read}}}}}"#
    )
}

fn scan_pi_breakdowns(roots: Vec<PathBuf>) -> (CostSummary, PiBreakdowns) {
    let mut summary = CostSummary::default();
    let mut seen = HashSet::new();
    let mut breakdowns = PiBreakdowns::default();
    let evidence = scan_roots_with_breakdowns(
        &mut summary,
        scan_cutoff(),
        None,
        &mut seen,
        roots,
        None,
        &empty_pricing(),
        Some(&mut breakdowns),
    );
    assert!(evidence.complete);
    (summary, breakdowns)
}

#[test]
fn breakdown_rows_land_in_their_session_and_project() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let header_a = r#"{"type":"session","id":"s-a","cwd":"/work/alpha"}"#;
    let row_a = pi_breakdown_row("row-a1", "2026-07-20T12:00:00Z", 1000, 100, 0);
    std::fs::write(sessions.join("a.jsonl"), format!("{header_a}\n{row_a}\n")).unwrap();
    let header_b = r#"{"type":"session","id":"s-b"}"#;
    let row_b = pi_breakdown_row("row-b1", "2026-07-21T12:00:00Z", 40, 4, 0);
    std::fs::write(sessions.join("b.jsonl"), format!("{header_b}\n{row_b}\n")).unwrap();

    let (summary, breakdowns) = scan_pi_breakdowns(vec![sessions]);
    let (rows, projects) = breakdowns.into_rows();
    assert_eq!(summary.input_tokens, 1040);

    assert_eq!(rows.len(), 2);
    let a = rows.iter().find(|row| row.session_id == "s-a").unwrap();
    assert_eq!(a.project_path.as_deref(), Some("/work/alpha"));
    assert_eq!(a.totals.input_tokens, 1000);
    assert_eq!(a.totals.requests, 1);
    assert_eq!(
        a.last_activity,
        Some(
            DateTime::parse_from_rfc3339("2026-07-20T12:00:00Z")
                .unwrap()
                .with_timezone(&Utc)
        )
    );
    let b = rows.iter().find(|row| row.session_id == "s-b").unwrap();
    assert_eq!(b.project_path, None);
    assert_eq!(b.totals.input_tokens, 40);

    assert_eq!(projects.len(), 2);
    let alpha = projects
        .iter()
        .find(|project| project.path.as_deref() == Some("/work/alpha"))
        .unwrap();
    assert_eq!(alpha.totals.input_tokens, 1000);
    let unknown = projects
        .iter()
        .find(|project| project.path.is_none())
        .unwrap();
    assert_eq!(unknown.totals.input_tokens, 40);
}

#[test]
fn breakdown_rows_partition_the_summary_totals() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let header = r#"{"type":"session","id":"s-p","cwd":"/work/beta"}"#;
    let rows = [
        pi_breakdown_row("row-p1", "2026-07-20T12:00:00Z", 500, 50, 25),
        pi_breakdown_row("row-p2", "2026-07-20T13:00:00Z", 70, 7, 0),
    ];
    std::fs::write(
        sessions.join("p.jsonl"),
        format!("{header}\n{}\n{}\n", rows[0], rows[1]),
    )
    .unwrap();
    let other = r#"{"type":"session","id":"s-q"}"#;
    let claude = r#"{"id":"row-q1","role":"assistant","provider":"anthropic","model":"unpriced-model","timestamp":"2026-07-21T12:00:00Z","usage":{"input":9,"output":3}}"#;
    std::fs::write(sessions.join("q.jsonl"), format!("{other}\n{claude}\n")).unwrap();

    let (summary, breakdowns) = scan_pi_breakdowns(vec![sessions]);
    let (session_rows, project_rows) = breakdowns.into_rows();

    let input: u64 = session_rows.iter().map(|row| row.totals.input_tokens).sum();
    let output: u64 = session_rows
        .iter()
        .map(|row| row.totals.output_tokens)
        .sum();
    let cached: u64 = session_rows
        .iter()
        .map(|row| row.totals.cache_read_tokens + row.totals.cache_write_tokens)
        .sum();
    let requests: u32 = session_rows.iter().map(|row| row.totals.requests).sum();
    let cost: f64 = session_rows.iter().map(|row| row.totals.cost_usd).sum();
    assert_eq!(input, summary.input_tokens);
    assert_eq!(output, summary.output_tokens);
    assert_eq!(cached, summary.cached_tokens);
    assert_eq!(requests, 3);
    assert!((cost - summary.total_cost_usd).abs() < 1e-9);

    let project_input: u64 = project_rows.iter().map(|row| row.totals.input_tokens).sum();
    let project_cost: f64 = project_rows.iter().map(|row| row.totals.cost_usd).sum();
    assert_eq!(project_input, summary.input_tokens);
    assert!((project_cost - summary.total_cost_usd).abs() < 1e-9);

    // The row without a known price is counted as unpriced, not as zero cost.
    let q = session_rows
        .iter()
        .find(|row| row.session_id == "s-q")
        .unwrap();
    assert_eq!(q.totals.requests, 1);
    assert_eq!(q.totals.unpriced_requests, 1);
}

#[test]
fn breakdown_title_latest_rename_wins_and_empty_name_clears() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let row = pi_breakdown_row("row-t", "2026-07-20T12:00:00Z", 10, 1, 0);
    let renamed = format!(
        "{}\n{}\n{}\n{row}\n",
        r#"{"type":"session","id":"s-renamed","title":"Header title"}"#,
        r#"{"type":"session_info","name":"First name"}"#,
        r#"{"type":"session_info","name":"Latest name"}"#,
    );
    std::fs::write(sessions.join("renamed.jsonl"), renamed).unwrap();
    let cleared = format!(
        "{}\n{}\n{}\n{row}\n",
        r#"{"type":"session","id":"s-cleared"}"#,
        r#"{"type":"session_info","name":"Gone"}"#,
        r#"{"type":"session_info","name":""}"#,
    );
    std::fs::write(sessions.join("cleared.jsonl"), cleared).unwrap();
    let header_only = format!(
        "{}\n{row}\n",
        r#"{"type":"session","id":"s-header","title":"Kept header"}"#,
    );
    std::fs::write(sessions.join("header.jsonl"), header_only).unwrap();

    let (_, breakdowns) = scan_pi_breakdowns(vec![sessions]);
    let (rows, _) = breakdowns.into_rows();
    let title_of = |id: &str| {
        rows.iter()
            .find(|row| row.session_id == id)
            .unwrap()
            .title
            .clone()
    };
    assert_eq!(title_of("s-renamed").as_deref(), Some("Latest name"));
    assert_eq!(title_of("s-cleared"), None);
    assert_eq!(title_of("s-header").as_deref(), Some("Kept header"));
}

#[test]
fn breakdown_counts_a_session_mirrored_into_two_roots_once() {
    let dir = tempdir().unwrap();
    let pi_sessions = dir.path().join(".pi").join("agent").join("sessions");
    let omp_sessions = dir.path().join(".omp").join("agent").join("sessions");
    std::fs::create_dir_all(&pi_sessions).unwrap();
    std::fs::create_dir_all(&omp_sessions).unwrap();
    let body = format!(
        "{}\n{}\n",
        r#"{"type":"session","id":"s-m","cwd":"/work/gamma"}"#,
        pi_breakdown_row("row-m1", "2026-07-20T12:00:00Z", 30, 3, 0),
    );
    std::fs::write(pi_sessions.join("m.jsonl"), &body).unwrap();
    std::fs::write(omp_sessions.join("m.jsonl"), &body).unwrap();

    let (summary, breakdowns) = scan_pi_breakdowns(vec![pi_sessions, omp_sessions]);
    let (rows, projects) = breakdowns.into_rows();
    assert_eq!(summary.input_tokens, 30);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].totals.requests, 1);
    assert_eq!(rows[0].totals.input_tokens, 30);
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0].path.as_deref(), Some("/work/gamma"));
}

#[test]
fn breakdown_folds_trailing_separators_and_names_slug_only_projects() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    let slug_dir = sessions.join("--Users-test-proj--");
    std::fs::create_dir_all(&slug_dir).unwrap();
    let header_c = r#"{"type":"session","id":"s-c"}"#;
    let row_c = pi_breakdown_row("row-c1", "2026-07-20T12:00:00Z", 5, 1, 0);
    std::fs::write(slug_dir.join("c.jsonl"), format!("{header_c}\n{row_c}\n")).unwrap();
    let header_a = r#"{"type":"session","id":"s-a","cwd":"/work/alpha"}"#;
    let row_a = pi_breakdown_row("row-a1", "2026-07-20T12:00:00Z", 1000, 100, 0);
    std::fs::write(sessions.join("a.jsonl"), format!("{header_a}\n{row_a}\n")).unwrap();
    let header_e = r#"{"type":"session","id":"s-e","cwd":"/work/alpha/"}"#;
    let row_e = pi_breakdown_row("row-e1", "2026-07-21T12:00:00Z", 300, 30, 0);
    std::fs::write(sessions.join("e.jsonl"), format!("{header_e}\n{row_e}\n")).unwrap();

    let (_, breakdowns) = scan_pi_breakdowns(vec![sessions]);
    let (rows, projects) = breakdowns.into_rows();
    let e = rows.iter().find(|row| row.session_id == "s-e").unwrap();
    assert_eq!(e.project_path.as_deref(), Some("/work/alpha"));
    assert_eq!(e.models, vec!["gpt-5".to_string()]);
    let alpha: Vec<_> = projects
        .iter()
        .filter(|project| project.path.as_deref() == Some("/work/alpha"))
        .collect();
    assert_eq!(
        alpha.len(),
        1,
        "a trailing separator must not split the project"
    );
    assert_eq!(alpha[0].totals.input_tokens, 1300);
    let slug = projects
        .iter()
        .find(|project| project.path.is_none() && project.slug.is_some())
        .unwrap();
    assert_eq!(slug.slug.as_deref(), Some("--Users-test-proj--"));
    assert_eq!(slug.name(), "Users-test-proj");
    assert_eq!(slug.totals.input_tokens, 5);
}

#[test]
fn breakdown_title_drops_control_characters() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let header = "{\"type\":\"session\",\"id\":\"s-t\",\"cwd\":\"/work/t\",\"title\":\"\\u001b[31mRed\\nTitle\"}";
    let row = pi_breakdown_row("row-t1", "2026-07-20T12:00:00Z", 10, 1, 0);
    std::fs::write(sessions.join("t.jsonl"), format!("{header}\n{row}\n")).unwrap();

    let (_, breakdowns) = scan_pi_breakdowns(vec![sessions]);
    let (rows, _) = breakdowns.into_rows();
    let title = rows[0].title.as_deref().unwrap();
    assert!(!title.contains('\u{1b}'));
    assert!(!title.contains('\n'));
    assert_eq!(title, "[31mRedTitle");
}

#[test]
fn breakdown_dates_a_session_without_timestamps_by_file_mtime() {
    let dir = tempdir().unwrap();
    let sessions = dir.path().join("agent").join("sessions");
    std::fs::create_dir_all(&sessions).unwrap();
    let header = r#"{"type":"session","id":"s-m","cwd":"/work/m"}"#;
    let row = r#"{"id":"row-m1","role":"assistant","provider":"openai-codex","model":"gpt-5","usage":{"input":10,"output":1}}"#;
    std::fs::write(sessions.join("m.jsonl"), format!("{header}\n{row}\n")).unwrap();

    let mut summary = CostSummary::default();
    let mut seen = HashSet::new();
    let mut breakdowns = PiBreakdowns::default();
    let _ = scan_roots_with_breakdowns(
        &mut summary,
        scan_cutoff(),
        None,
        &mut seen,
        vec![sessions],
        None,
        &empty_pricing(),
        Some(&mut breakdowns),
    );
    let (rows, _) = breakdowns.into_rows();
    let last = rows[0].last_activity.expect("mtime fallback");
    assert!((Utc::now() - last).num_minutes().abs() < 5);
}
