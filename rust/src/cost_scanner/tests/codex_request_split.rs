//! Per-request long-context pricing across the real scan, the debounce path,
//! the host summary and the cache-level helpers. gpt-6-astra: 1e-5 per short
//! input token, 2e-5 per long input token (whole request above 272,000), Fast = 2x.

use super::*;
use crate::core::{CodexSourcePricingEvidence, CodexSourceRowCache, CodexSourceUsageRow};

/// Writes one real-shaped rollout with two gpt-6-astra requests of 200,000
/// input tokens each on today's local day.
/// Two 200,000-input requests are 2 x $2.00, plus 10 output tokens at $5e-5 = $0.0005.
const TWO_ASTRA_REQUESTS_COST: f64 = 4.0005;

fn write_two_astra_requests(sessions: &Path) -> PathBuf {
    let base = recent_codex_fixture_time();
    let day = base.with_timezone(&Local).date_naive();
    let dir = partition_dir(sessions, day);
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = |offset: i64| {
        (base + Duration::seconds(offset))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string()
    };
    let (t0, t1) = (stamp(0), stamp(1));
    let body = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000900","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":200000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":200000,"cached_input_tokens":0,"output_tokens":5}}}}}}}}
{{"timestamp":"{t1}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":200000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":400000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    let path = dir.join("rollout-split-e2e.jsonl");
    std::fs::write(&path, body).unwrap();
    path
}

#[test]
fn two_200k_astra_requests_cost_four_dollars_on_a_real_app_scan() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_two_astra_requests(&sessions);
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (summary, stats, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert!(!stats.used_cache_debounce);
    assert!(
        (summary.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "app scan: expected 4.0005, got {}",
        summary.total_cost_usd
    );

    // (c) The host summary for today, folded from the same cache the scan used.
    let host = crate::codex_costs::build_codex_cost_summary(summary.clone(), &cache, 7);
    let today_cost = host.today.cost_usd.expect("today is priced");
    assert!(
        (today_cost - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "host today: expected 4.0005, got {today_cost}"
    );
}

#[test]
fn two_200k_astra_requests_cost_four_dollars_inside_the_debounce_window() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    write_two_astra_requests(&sessions);
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (first, _, _) = scanner.scan_codex_detailed_with_cache(None);
    assert!((first.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9);

    // Default options debounce a scan that follows within 60 seconds.
    let debounced = CostScanner::new(7)
        .with_options(CostScanOptions::default())
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (summary, stats) = debounced.scan_codex_detailed(None);
    assert!(stats.used_cache_debounce, "second scan is debounced");
    assert_eq!(stats.files_seen, 0);
    assert!(
        (summary.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "debounced: expected 4.0005, got {}",
        summary.total_cost_usd
    );
}

/// One more gpt-6-astra request line of 200,000 input and 5 output tokens,
/// `offset` seconds after the fixture start, carrying running totals for
/// `count` requests.
fn astra_request_line(offset: i64, count: i64) -> String {
    let stamp = (recent_codex_fixture_time() + Duration::seconds(offset))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string();
    format!(
        r#"{{"timestamp":"{stamp}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":200000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":{},"cached_input_tokens":0,"output_tokens":{}}}}}}}}}"#,
        200_000 * count,
        5 * count
    )
}

/// The start of a line Codex has not finished writing yet.
const UNFINISHED_LINE: &str =
    r#"{"timestamp":"2026-01-01T00:00:00.000Z","type":"event_msg","payload":{"type":"tok"#;

fn append(path: &Path, text: &str) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new().append(true).open(path).unwrap();
    file.write_all(text.as_bytes()).unwrap();
}

#[test]
fn two_200k_requests_in_a_file_still_being_written_cost_four_dollars() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let path = write_two_astra_requests(&sessions);
    append(&path, UNFINISHED_LINE);
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert!(
        !cache
            .codex_source_rows
            .contains_key(&path.to_string_lossy().to_string()),
        "precondition: a file with an unfinished line keeps no source rows"
    );
    assert!(
        (summary.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "active file: expected 4.0005, got {}",
        summary.total_cost_usd
    );
}

#[test]
fn an_active_file_keeps_per_request_pricing_across_a_reload_and_an_append() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let path = write_two_astra_requests(&sessions);
    append(&path, UNFINISHED_LINE);
    app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);

    // Codex finishes nothing new on the old line; it writes a third request
    // after it and starts another line. A fresh scanner reads the saved cache.
    append(
        &path,
        &format!("\n{}\n{UNFINISHED_LINE}", astra_request_line(2, 3)),
    );
    let (summary, _, cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert!(
        !cache
            .codex_source_rows
            .contains_key(&path.to_string_lossy().to_string()),
        "precondition: the file still keeps no source rows"
    );
    // Three 200,000-input requests at $2.00 each, plus 15 output tokens.
    let expected = 6.0 + 15.0 * 5e-5;
    assert!(
        (summary.total_cost_usd - expected).abs() < 1e-9,
        "after reload and append: expected {expected}, got {}",
        summary.total_cost_usd
    );
}

// ----- request-level cache fixtures -------------------------------------------

const DAY: &str = "2026-09-08";

#[derive(Clone, Copy)]
struct Req {
    input: i64,
    cached: i64,
    output: i64,
    priority: bool,
    /// Whether the file keeps its source rows (a file without rows cannot be split).
    has_row: bool,
}

fn req(input: i64) -> Req {
    Req {
        input,
        cached: 0,
        output: 0,
        priority: false,
        has_row: true,
    }
}

/// One file per request under `model`, on `DAY`, rebuilt the way a load does.
fn cache_from_requests(model: &str, requests: &[Req]) -> CostUsageCache {
    let mut cache = CostUsageCache::default();
    for (index, request) in requests.iter().enumerate() {
        let path = format!("request-{index}");
        let key = if request.priority {
            format!("{model}-priority")
        } else {
            model.to_string()
        };
        cache.files.insert(
            path.clone(),
            cached_usage_with_packed(
                DAY,
                &key,
                vec![request.input, request.cached, request.output],
            ),
        );
        if request.has_row {
            let row = CodexSourceUsageRow {
                day_key: DAY.to_string(),
                timestamp: None,
                model: model.to_string(),
                input: request.input,
                cached: request.cached,
                output: request.output,
                reasoning: None,
                source_end_offset: 1,
                pricing: CodexSourcePricingEvidence {
                    pricing_model: Some(model.to_string()),
                    pricing_mode: request.priority.then(|| "priority".to_string()),
                },
                turn_id: None,
            };
            cache.codex_source_rows.insert(
                path,
                CodexSourceRowCache {
                    file_identity: format!("identity-{index}"),
                    size: 1,
                    mtime_unix_ms: 1,
                    prefix_hash: 0,
                    rows: vec![row],
                    scan_since_key: None,
                    scan_until_key: None,
                },
            );
        }
    }
    rebuild_cache_days(&mut cache);
    cache
}

fn day_cost(cache: &CostUsageCache) -> f64 {
    let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 8).unwrap();
    JsonlScanner::cached_cost_report_for_range(cache, &CostUsageDayRange::new(day, day))
        .total_cost_usd
}

fn astra(requests: &[Req]) -> f64 {
    day_cost(&cache_from_requests("gpt-6-astra", requests))
}

#[test]
fn exactly_272000_input_tokens_stay_short_context() {
    // 272,000 x 1e-5 = $2.72
    let cost = astra(&[req(272_000)]);
    assert!((cost - 2.72).abs() < 1e-9, "expected 2.72, got {cost}");
}

#[test]
fn one_more_token_switches_the_request_to_long_context() {
    // 272,001 x 2e-5 = $5.44002
    let cost = astra(&[req(272_001)]);
    assert!(
        (cost - 5.44002).abs() < 1e-9,
        "expected 5.44002, got {cost}"
    );
}

#[test]
fn long_request_with_cached_input_and_output_prices_like_the_aggregate() {
    // A single request: its split must equal the whole-request price.
    let request = Req {
        input: 300_000,
        cached: 100_000,
        output: 1_000,
        priority: false,
        has_row: true,
    };
    let cost = astra(&[request]);
    let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 8);
    let expected = crate::core::CostUsagePricing::codex_day_aggregate_cost_usd(
        "gpt-6-astra",
        300_000,
        100_000,
        1_000,
        day,
    )
    .expect("gpt-6-astra is priced");
    assert!(
        (cost - expected).abs() < 1e-9,
        "expected {expected}, got {cost}"
    );
}

#[test]
fn a_bucket_with_a_file_that_has_no_rows_keeps_the_aggregate_price() {
    let mut without_rows = req(200_000);
    without_rows.has_row = false;
    // The file without rows cannot be split, so the whole day/model bucket
    // keeps the aggregate rule: 400,000 tokens at long rates = $8.00.
    let cost = astra(&[req(200_000), without_rows]);
    assert!((cost - 8.0).abs() < 1e-9, "expected 8.00, got {cost}");
}

#[test]
fn astra_fast_request_over_272k_is_twice_the_long_context_rate() {
    // 300,000 x 2e-5 = $6.00 long, Fast = 2x = $12.00.
    let mut fast = req(300_000);
    fast.priority = true;
    let cost = astra(&[fast]);
    assert!((cost - 12.0).abs() < 1e-9, "expected 12.00, got {cost}");
}

#[test]
fn catalog_priced_model_keeps_the_aggregate_rule_at_250k() {
    // Not in the bundled table, so the catalog's own threshold (200,000 here)
    // applies and the split never runs. The 250K request is long for the
    // catalog: 250,000 x $4 per million = $1.00, not the $0.50 short rate.
    let model = "gpt-catalog-only-test";
    let catalog = r#"{"openai":{"models":{"gpt-catalog-only-test":{"id":"gpt-catalog-only-test","cost":{"input":2,"output":8,"context_over_200k":{"input":4,"output":16}}}}}}"#;
    assert!(!crate::core::CostUsagePricing::has_bundled_codex_pricing(
        model
    ));
    crate::core::with_catalog_json_for_tests(catalog, || {
        let cache = cache_from_requests(model, &[req(250_000)]);
        assert!(
            cache
                .codex_request_splits
                .get(DAY)
                .and_then(|models| models.get(model))
                .is_none(),
            "catalog-priced model gets no request split"
        );
        let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 8);
        let aggregate =
            crate::core::CostUsagePricing::codex_day_aggregate_cost_usd(model, 250_000, 0, 0, day)
                .expect("catalog prices the model");
        assert!(
            (aggregate - 1.0).abs() < 1e-9,
            "aggregate expected 1.00, got {aggregate}"
        );
        let cost = day_cost(&cache);
        assert!(
            (cost - aggregate).abs() < 1e-9,
            "expected {aggregate}, got {cost}"
        );
    });
}

#[test]
fn days_without_files_survive_hydration_and_price_as_before() {
    // A loaded cache can hold days without files. Hydration derives splits only,
    // so the days stay and the bucket keeps the whole-aggregate price (8.00).
    let mut cache = CostUsageCache {
        days: std::collections::HashMap::from([(
            DAY.to_string(),
            std::collections::HashMap::from([("gpt-6-astra".to_string(), vec![400_000, 0, 0])]),
        )]),
        ..Default::default()
    };
    let before = cache.days.clone();
    crate::cost_scanner::hydrate_codex_request_splits(&mut cache);
    assert_eq!(cache.days, before, "hydration leaves days unchanged");
    assert!(cache.codex_request_splits.is_empty());
    let cost = day_cost(&cache);
    assert!((cost - 8.0).abs() < 1e-9, "expected 8.00, got {cost}");
}

#[test]
fn fork_files_keep_the_aggregate_rule() {
    // A forked session's last-only row carries input net of the inherited 100K
    // baseline. Its file must never contribute a split, so the bucket keeps the
    // whole-aggregate rule: 300,000 at long rates, exactly as main prices it.
    let model = "gpt-6-astra";
    let mut usage = cached_usage_with_packed(DAY, model, vec![300_000, 0, 0]);
    usage.codex_forked_from_id = Some("parent-session".to_string());
    let mut cache = CostUsageCache::default();
    cache.files.insert("fork.jsonl".to_string(), usage);
    cache.codex_source_rows.insert(
        "fork.jsonl".to_string(),
        CodexSourceRowCache {
            file_identity: "identity-fork".to_string(),
            size: 1,
            mtime_unix_ms: 1,
            prefix_hash: 0,
            rows: vec![CodexSourceUsageRow {
                day_key: DAY.to_string(),
                timestamp: None,
                model: model.to_string(),
                input: 300_000,
                cached: 0,
                output: 0,
                reasoning: None,
                source_end_offset: 1,
                pricing: CodexSourcePricingEvidence {
                    pricing_model: Some(model.to_string()),
                    pricing_mode: None,
                },
                turn_id: None,
            }],
            scan_since_key: None,
            scan_until_key: None,
        },
    );
    rebuild_cache_days(&mut cache);
    assert!(
        cache
            .codex_request_splits
            .get(DAY)
            .and_then(|models| models.get(model))
            .is_none(),
        "a forked bucket gets no request split"
    );
    let day = chrono::NaiveDate::from_ymd_opt(2026, 9, 8);
    let aggregate =
        crate::core::CostUsagePricing::codex_day_aggregate_cost_usd(model, 300_000, 0, 0, day)
            .expect("gpt-6-astra is priced");
    assert!(
        (aggregate - 6.0).abs() < 1e-9,
        "aggregate expected 6.00, got {aggregate}"
    );
    let cost = day_cost(&cache);
    assert!(
        (cost - aggregate).abs() < 1e-9,
        "expected {aggregate}, got {cost}"
    );
}

#[test]
fn a_previously_complete_file_that_grows_with_an_unfinished_line_keeps_per_request_pricing() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    let day = base.with_timezone(&Local).date_naive();
    let dir = partition_dir(&sessions, day);
    std::fs::create_dir_all(&dir).unwrap();
    let t0 = base.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let body = format!(
        "{}\n{}\n",
        format_args!(
            r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000901","timestamp":"{t0}","cwd":"/work"}}}}"#
        ),
        astra_request_line(0, 1),
    );
    let path = dir.join("rollout-complete-then-active.jsonl");
    std::fs::write(&path, body).unwrap();
    let key = path.to_string_lossy().to_string();

    // Scan 1 finishes cleanly and populates `codex_source_rows`.
    let (first, _, first_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert_eq!(
        first_cache
            .codex_source_rows
            .get(&key)
            .map(|entry| entry.rows.len()),
        Some(1),
        "precondition: Scan 1 stores one source row"
    );
    let one_request_cost = 2.0 + 5.0 * 5e-5;
    assert!(
        (first.total_cost_usd - one_request_cost).abs() < 1e-9,
        "scan 1: expected {one_request_cost}, got {}",
        first.total_cost_usd
    );

    // Codex starts a second turn: writes one complete 200K request and starts
    // streaming the next line. `codex_source_rows` stays stale at 1 row while
    // `usage.days` and `usage.codex_request_split` advance to 2 requests.
    append(
        &path,
        &format!("{}\n{UNFINISHED_LINE}", astra_request_line(1, 2)),
    );
    let (second, _, second_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert_eq!(
        second_cache
            .codex_source_rows
            .get(&key)
            .map(|entry| entry.rows.len()),
        Some(1),
        "precondition: stale source rows from Scan 1 remain while the tail is unfinished"
    );
    let day_key = CostUsageDayRange::day_key(day);
    assert_eq!(
        second_cache
            .codex_request_splits
            .get(&day_key)
            .and_then(|models| models.get("gpt-6-astra"))
            .copied(),
        Some(crate::core::CodexRequestSplit {
            short: [400_000, 0, 10],
            long: [0, 0, 0],
        }),
        "persisted split must be used when cached source rows are stale"
    );
    let report = JsonlScanner::cached_cost_report_for_range(
        &second_cache,
        &CostUsageDayRange::new(day, day),
    );
    assert!(
        (report.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "cached day report with stale source rows: expected {TWO_ASTRA_REQUESTS_COST}, got {}",
        report.total_cost_usd
    );
    let (_, day_summary_cost) = daily_history::codex_day_summary(
        &day_key,
        &second_cache.days[&day_key],
        &second_cache.codex_request_splits,
    )
    .expect("valid day key");
    assert!(
        (day_summary_cost - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "daily history: expected {TWO_ASTRA_REQUESTS_COST}, got {day_summary_cost}"
    );
    // Reloading from disk and hydrating splits reproduces the same cost.
    let mut reloaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    crate::cost_scanner::hydrate_codex_request_splits(&mut reloaded);
    let reloaded_report =
        JsonlScanner::cached_cost_report_for_range(&reloaded, &CostUsageDayRange::new(day, day));
    assert!(
        (reloaded_report.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "reloaded hydrated report: expected {TWO_ASTRA_REQUESTS_COST}, got {}",
        reloaded_report.total_cost_usd
    );
    assert!(
        (second.total_cost_usd - TWO_ASTRA_REQUESTS_COST).abs() < 1e-9,
        "returned summary with stale source rows: expected {TWO_ASTRA_REQUESTS_COST}, got {}",
        second.total_cost_usd
    );
}

#[test]
fn a_rewritten_active_file_with_same_token_sum_does_not_underprice_from_stale_source_rows() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    let day = base.with_timezone(&Local).date_naive();
    let dir = partition_dir(&sessions, day);
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = |offset: i64| {
        (base + Duration::seconds(offset))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string()
    };
    let (t0, t1) = (stamp(0), stamp(1));
    let path = dir.join("rollout-rewrite-same-sum.jsonl");

    // Scan 1: two 150K short requests (total 300K, short cost = $3.00 + output).
    let two_short = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000902","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}}}}}}}}
{{"timestamp":"{t1}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    std::fs::write(&path, two_short).unwrap();
    let (first, _, first_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    let key = path.to_string_lossy().to_string();
    assert_eq!(first_cache.codex_source_rows[&key].rows.len(), 2);
    assert!((first.total_cost_usd - (3.0 + 10.0 * 5e-5)).abs() < 1e-9);

    // File is rewritten to a single 300K long-context request (same 300K sum!)
    // plus an unfinished tail, so `codex_source_rows` stays stale at [150K, 150K].
    let one_long = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000903","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}},"total_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
{UNFINISHED_LINE}"#
    );
    std::fs::write(&path, one_long).unwrap();
    let (second, _, second_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert_eq!(
        second_cache.codex_source_rows[&key].rows.len(),
        2,
        "precondition: stale source rows from before rewrite remain in cache"
    );
    let day_key = CostUsageDayRange::day_key(day);
    assert_eq!(
        second_cache
            .codex_request_splits
            .get(&day_key)
            .and_then(|models| models.get("gpt-6-astra"))
            .copied(),
        Some(crate::core::CodexRequestSplit {
            short: [0, 0, 0],
            long: [300_000, 0, 10],
        }),
        "rewritten file must use its fresh parse-time long split, not stale source rows"
    );
    // One 300K long-context request: 300,000 * 2e-5 + 10 * 7.5e-5 = $6.00075.
    let expected_long = 6.0 + 10.0 * 7.5e-5;
    let report = JsonlScanner::cached_cost_report_for_range(
        &second_cache,
        &CostUsageDayRange::new(day, day),
    );
    assert!(
        (report.total_cost_usd - expected_long).abs() < 1e-9,
        "rewritten long request must not underprice from stale source rows: expected {expected_long}, got {}",
        report.total_cost_usd
    );
    let mut reloaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    crate::cost_scanner::hydrate_codex_request_splits(&mut reloaded);
    let reloaded_report =
        JsonlScanner::cached_cost_report_for_range(&reloaded, &CostUsageDayRange::new(day, day));
    assert!(
        (reloaded_report.total_cost_usd - expected_long).abs() < 1e-9,
        "reloaded hydrated report: expected {expected_long}, got {}",
        reloaded_report.total_cost_usd
    );
    assert!(
        (second.total_cost_usd - expected_long).abs() < 1e-9,
        "returned summary for rewritten long request: expected {expected_long}, got {}",
        second.total_cost_usd
    );
}

#[test]
fn a_rewritten_active_file_with_same_token_sum_keeps_long_split_under_priority_overlay() {
    let (root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    let day = base.with_timezone(&Local).date_naive();
    let dir = partition_dir(&sessions, day);
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = |offset: i64| {
        (base + Duration::seconds(offset))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string()
    };
    let (t0, t1) = (stamp(0), stamp(1));
    let path = dir.join("rollout-rewrite-same-sum-priority.jsonl");

    // Configure a Priority trace database in the same Codex home covering `turn-priority`.
    let db_path = root.path().join("logs_2.sqlite");
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    conn.execute_batch(
        "create table logs (id integer primary key autoincrement, ts integer not null, \
         feedback_log_body text); create index idx_logs_ts on logs(ts);",
    )
    .unwrap();
    let trace_body = "thread_id=thread turn.id=turn-priority websocket request: \
         {\"type\":\"response.create\",\"model\":\"gpt-6-astra\",\"service_tier\":\"priority\"}";
    conn.execute(
        "insert into logs (ts, feedback_log_body) values (?1, ?2)",
        rusqlite::params![base.timestamp(), trace_body],
    )
    .unwrap();
    drop(conn);

    let scanner = app_scanner(7, &cache_root, &sessions).with_codex_trace_database(&db_path);

    // Scan 1: two 150K short requests in `turn-priority` (Priority Fast = 2x short = $6.001).
    let two_short = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000910","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"task_started","turn_id":"turn-priority"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}}}}}}}}
{{"timestamp":"{t1}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    std::fs::write(&path, two_short).unwrap();
    let (first, _, first_cache) = scanner.scan_codex_detailed_with_cache(None);
    let key = path.to_string_lossy().to_string();
    let day_key = CostUsageDayRange::day_key(day);
    assert_eq!(first_cache.codex_source_rows[&key].rows.len(), 2);
    assert_eq!(
        first_cache
            .codex_request_splits
            .get(&day_key)
            .and_then(|models| models.get("gpt-6-astra-priority"))
            .copied(),
        Some(crate::core::CodexRequestSplit {
            short: [300_000, 0, 10],
            long: [0, 0, 0],
        })
    );
    let expected_short_priority = (3.0 + 10.0 * 5e-5) * 2.0;
    assert!(
        (first.total_cost_usd - expected_short_priority).abs() < 1e-9,
        "scan 1 Priority short: expected {expected_short_priority}, got {}",
        first.total_cost_usd
    );

    // Rewrite to a single 300K long-context request in `turn-priority` (same
    // 300K sum!) plus an unfinished tail so `codex_source_rows` stays stale at
    // [150K, 150K].
    let one_long = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000911","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"task_started","turn_id":"turn-priority"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}},"total_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
{UNFINISHED_LINE}"#
    );
    std::fs::write(&path, one_long).unwrap();
    let (second, _, second_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(
        second_cache.codex_source_rows[&key].rows.len(),
        2,
        "precondition: stale source rows from before rewrite remain in cache"
    );
    assert_eq!(
        second_cache
            .codex_request_splits
            .get(&day_key)
            .and_then(|models| models.get("gpt-6-astra-priority"))
            .copied(),
        Some(crate::core::CodexRequestSplit {
            short: [0, 0, 0],
            long: [300_000, 0, 10],
        }),
        "rewritten Priority file must keep its fresh long split under gpt-6-astra-priority"
    );
    // One 300K long-context Priority Fast request: (300,000 * 2e-5 + 10 * 7.5e-5) * 2 = $12.0015.
    let expected_long_priority = (6.0 + 10.0 * 7.5e-5) * 2.0;
    let report = JsonlScanner::cached_cost_report_for_range(
        &second_cache,
        &CostUsageDayRange::new(day, day),
    );
    assert!(
        (report.total_cost_usd - expected_long_priority).abs() < 1e-9,
        "cached day report under Priority overlay: expected {expected_long_priority}, got {}",
        report.total_cost_usd
    );
    let mut reloaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    crate::cost_scanner::hydrate_codex_request_splits(&mut reloaded);
    let reloaded_report =
        JsonlScanner::cached_cost_report_for_range(&reloaded, &CostUsageDayRange::new(day, day));
    assert!(
        (reloaded_report.total_cost_usd - expected_long_priority).abs() < 1e-9,
        "reloaded hydrated report under Priority overlay: expected {expected_long_priority}, got {}",
        reloaded_report.total_cost_usd
    );
    assert!(
        (second.total_cost_usd - expected_long_priority).abs() < 1e-9,
        "returned summary under Priority overlay: expected {expected_long_priority}, got {}",
        second.total_cost_usd
    );
}

#[test]
fn a_rewritten_short_only_fast_model_rejects_stale_priority_overlay_for_long_request() {
    use crate::core::{CodexPriorityTurnMetadata, CodexPriorityTurnsCursor, CodexRequestSplit};
    use std::collections::BTreeMap;

    let home = PathBuf::from("/codex-home");
    let path = home
        .join("sessions/sol-rewrite.jsonl")
        .to_string_lossy()
        .to_string();

    // Fresh parse-time usage: one 300K long gpt-5.6-sol request (above 272K,
    // which gpt-5.6-sol's Fast lane does NOT cover).
    let mut usage = cached_usage_with_packed(DAY, "gpt-5.6-sol", vec![300_000, 0, 10]);
    usage.codex_request_split.insert(
        DAY.to_string(),
        BTreeMap::from([(
            "gpt-5.6-sol".to_string(),
            CodexRequestSplit {
                short: [0, 0, 0],
                long: [300_000, 0, 10],
            },
        )]),
    );

    // Stale source rows from before rewrite: two 150K Priority requests.
    let stale_row = |offset: i64| CodexSourceUsageRow {
        day_key: DAY.to_string(),
        timestamp: None,
        model: "gpt-5.6-sol".to_string(),
        input: 150_000,
        cached: 0,
        output: 5,
        reasoning: None,
        source_end_offset: offset,
        pricing: CodexSourcePricingEvidence {
            pricing_model: Some("gpt-5.6-sol".to_string()),
            pricing_mode: Some("standard".to_string()),
        },
        turn_id: Some("turn-priority".to_string()),
    };

    let mut cache = CostUsageCache::default();
    cache.files.insert(path.clone(), usage);
    cache.codex_source_rows.insert(
        path,
        CodexSourceRowCache {
            file_identity: "id-sol".to_string(),
            size: 2,
            mtime_unix_ms: 1,
            prefix_hash: 0,
            rows: vec![stale_row(1), stale_row(2)],
            scan_since_key: None,
            scan_until_key: None,
        },
    );
    cache.codex_priority_turns_cursor = Some(CodexPriorityTurnsCursor {
        database_path: home.join("logs_2.sqlite").to_string_lossy().to_string(),
        request_sources: BTreeMap::from([(
            "turn-priority".to_string(),
            BTreeMap::from([(
                1,
                CodexPriorityTurnMetadata {
                    turn_id: "turn-priority".to_string(),
                    model: Some("gpt-5.6-sol".to_string()),
                    ..CodexPriorityTurnMetadata::default()
                },
            )]),
        )]),
        ..CodexPriorityTurnsCursor::default()
    });

    rebuild_cache_days(&mut cache);
    assert!(
        cache.days[DAY].contains_key("gpt-5.6-sol")
            && !cache.days[DAY].contains_key("gpt-5.6-sol-priority"),
        "long gpt-5.6-sol request must reject stale short-only Fast overlay: {:?}",
        cache.days[DAY]
    );
    assert_eq!(
        cache.codex_request_splits[DAY]["gpt-5.6-sol"],
        CodexRequestSplit {
            short: [0, 0, 0],
            long: [300_000, 0, 10],
        }
    );
    // Standard long gpt-5.6-sol (post-2026-08-21): 300,000 * 8e-6 + 10 * 3e-5 = $2.4003.
    let expected = 300_000.0 * 8e-6 + 10.0 * 3e-5;
    let cost = day_cost(&cache);
    assert!(
        (cost - expected).abs() < 1e-9,
        "expected standard long cost {expected}, got {cost}"
    );
}

#[test]
fn a_rewritten_mixed_turn_file_rejects_stale_priority_split_overlay() {
    use crate::core::{CodexPriorityTurnMetadata, CodexPriorityTurnsCursor, CodexRequestSplit};
    use std::collections::BTreeMap;

    let home = PathBuf::from("/codex-home");
    let path = home
        .join("sessions/mixed-rewrite.jsonl")
        .to_string_lossy()
        .to_string();

    // Fresh parse-time usage: one 300K long gpt-6-astra request.
    let mut usage = cached_usage_with_packed(DAY, "gpt-6-astra", vec![300_000, 0, 10]);
    usage.codex_request_split.insert(
        DAY.to_string(),
        BTreeMap::from([(
            "gpt-6-astra".to_string(),
            CodexRequestSplit {
                short: [0, 0, 0],
                long: [300_000, 0, 10],
            },
        )]),
    );

    // Stale source rows split the 300K across one Standard turn (150K) and one
    // Priority turn (150K). Keeping that stale overlay would split 300K into
    // two sub-272K buckets and underprice the rewritten long request.
    let mut cache = CostUsageCache::default();
    cache.files.insert(path.clone(), usage);
    cache.codex_source_rows.insert(
        path,
        CodexSourceRowCache {
            file_identity: "id-mixed".to_string(),
            size: 2,
            mtime_unix_ms: 1,
            prefix_hash: 0,
            rows: vec![
                CodexSourceUsageRow {
                    day_key: DAY.to_string(),
                    timestamp: None,
                    model: "gpt-6-astra".to_string(),
                    input: 150_000,
                    cached: 0,
                    output: 5,
                    reasoning: None,
                    source_end_offset: 1,
                    pricing: CodexSourcePricingEvidence {
                        pricing_model: Some("gpt-6-astra".to_string()),
                        pricing_mode: Some("standard".to_string()),
                    },
                    turn_id: Some("turn-standard".to_string()),
                },
                CodexSourceUsageRow {
                    day_key: DAY.to_string(),
                    timestamp: None,
                    model: "gpt-6-astra".to_string(),
                    input: 150_000,
                    cached: 0,
                    output: 5,
                    reasoning: None,
                    source_end_offset: 2,
                    pricing: CodexSourcePricingEvidence {
                        pricing_model: Some("gpt-6-astra".to_string()),
                        pricing_mode: Some("standard".to_string()),
                    },
                    turn_id: Some("turn-priority".to_string()),
                },
            ],
            scan_since_key: None,
            scan_until_key: None,
        },
    );
    cache.codex_priority_turns_cursor = Some(CodexPriorityTurnsCursor {
        database_path: home.join("logs_2.sqlite").to_string_lossy().to_string(),
        request_sources: BTreeMap::from([(
            "turn-priority".to_string(),
            BTreeMap::from([(
                1,
                CodexPriorityTurnMetadata {
                    turn_id: "turn-priority".to_string(),
                    model: Some("gpt-6-astra".to_string()),
                    ..CodexPriorityTurnMetadata::default()
                },
            )]),
        )]),
        ..CodexPriorityTurnsCursor::default()
    });

    rebuild_cache_days(&mut cache);
    assert_eq!(cache.days[DAY]["gpt-6-astra"], vec![300_000, 0, 10]);
    assert!(
        !cache.days[DAY].contains_key("gpt-6-astra-priority"),
        "stale mixed-turn overlay must be rejected when request grouping disagrees"
    );
    assert_eq!(
        cache.codex_request_splits[DAY]["gpt-6-astra"],
        CodexRequestSplit {
            short: [0, 0, 0],
            long: [300_000, 0, 10],
        }
    );
    let expected_long = 6.0 + 10.0 * 7.5e-5;
    let cost = day_cost(&cache);
    assert!(
        (cost - expected_long).abs() < 1e-9,
        "expected unfragmented long cost {expected_long}, got {cost}"
    );
}

#[test]
fn a_promoted_subtotal_reprices_downward_when_an_active_file_is_rewritten_to_lower_cost() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    let day = base.with_timezone(&Local).date_naive();
    let dir = partition_dir(&sessions, day);
    std::fs::create_dir_all(&dir).unwrap();
    let stamp = |offset: i64| {
        (base + Duration::seconds(offset))
            .format("%Y-%m-%dT%H:%M:%S%.3fZ")
            .to_string()
    };
    let (t0, t1) = (stamp(0), stamp(1));
    let path = dir.join("rollout-promote-then-reprice-down.jsonl");

    let two_short = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000904","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}}}}}}}}
{{"timestamp":"{t1}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":150000,"cached_input_tokens":0,"output_tokens":5}},"total_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
"#
    );
    let expected_short = 3.0 + 10.0 * 5e-5;
    let expected_long = 6.0 + 10.0 * 7.5e-5;

    // Scan 1: clean complete scan establishes the short-context report ($3.0005).
    std::fs::write(&path, &two_short).unwrap();
    let (first, _, _) = app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert!((first.total_cost_usd - expected_short).abs() < 1e-9);

    // Scan 2: rewrite to a single 300K long request + unfinished tail promotes
    // the interim subtotal to $6.00075.
    let one_long_streaming = format!(
        r#"{{"timestamp":"{t0}","type":"session_meta","payload":{{"id":"0199a213-81c0-7800-8aa1-000000000905","timestamp":"{t0}","cwd":"/work"}}}}
{{"timestamp":"{t0}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-6-astra","last_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}},"total_token_usage":{{"input_tokens":300000,"cached_input_tokens":0,"output_tokens":10}}}}}}}}
{UNFINISHED_LINE}"#
    );
    std::fs::write(&path, one_long_streaming).unwrap();
    let (second, _, second_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert!(second_cache.codex_scan_incomplete);
    assert!(second_cache.codex_previous_report_is_promoted);
    assert!(
        (second.total_cost_usd - expected_long).abs() < 1e-9,
        "promoted summary: expected {expected_long}, got {}",
        second.total_cost_usd
    );

    // Scan 3: rewrite back to two 150K short requests + unfinished tail.
    // The promoted subtotal must follow the lower corrected price instead of
    // sticking at the earlier $6.00075 interim figure.
    std::fs::write(&path, format!("{two_short}{UNFINISHED_LINE}")).unwrap();
    let (third, _, third_cache) =
        app_scanner(7, &cache_root, &sessions).scan_codex_detailed_with_cache(None);
    assert!(third_cache.codex_scan_incomplete);
    assert!(third_cache.codex_previous_report_is_promoted);
    assert!(
        (third.total_cost_usd - expected_short).abs() < 1e-9,
        "downward repriced summary: expected {expected_short}, got {}",
        third.total_cost_usd
    );
    let reloaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    let saved_cost = reloaded
        .previous_report
        .as_ref()
        .expect("promoted report stays saved while incomplete")
        .total_cost_usd;
    assert!(
        (saved_cost - expected_short).abs() < 1e-9,
        "persisted promoted report must update downward: expected {expected_short}, got {saved_cost}"
    );
}

#[test]
fn priority_overlaid_fork_does_not_poison_unrelated_standard_bucket() {
    use crate::core::{CodexPriorityTurnMetadata, CodexPriorityTurnsCursor};
    use std::collections::BTreeMap;

    let home = PathBuf::from("/codex-home");
    let standard_path = home
        .join("sessions/standard.jsonl")
        .to_string_lossy()
        .to_string();
    let fork_path = home
        .join("sessions/fork.jsonl")
        .to_string_lossy()
        .to_string();
    let priority_path = home
        .join("sessions/priority.jsonl")
        .to_string_lossy()
        .to_string();

    let mut cache = CostUsageCache::default();
    // Non-fork standard file: two 200K gpt-6-astra requests = $4.00 per request ($8.00 aggregate).
    cache.files.insert(
        standard_path.clone(),
        cached_usage_with_packed(DAY, "gpt-6-astra", vec![400_000, 0, 0]),
    );
    cache.codex_source_rows.insert(
        standard_path,
        CodexSourceRowCache {
            file_identity: "id-standard".to_string(),
            size: 2,
            mtime_unix_ms: 1,
            prefix_hash: 0,
            rows: vec![
                CodexSourceUsageRow {
                    day_key: DAY.to_string(),
                    timestamp: None,
                    model: "gpt-6-astra".to_string(),
                    input: 200_000,
                    cached: 0,
                    output: 0,
                    reasoning: None,
                    source_end_offset: 1,
                    pricing: CodexSourcePricingEvidence {
                        pricing_model: Some("gpt-6-astra".to_string()),
                        pricing_mode: None,
                    },
                    turn_id: None,
                },
                CodexSourceUsageRow {
                    day_key: DAY.to_string(),
                    timestamp: None,
                    model: "gpt-6-astra".to_string(),
                    input: 200_000,
                    cached: 0,
                    output: 0,
                    reasoning: None,
                    source_end_offset: 2,
                    pricing: CodexSourcePricingEvidence {
                        pricing_model: Some("gpt-6-astra".to_string()),
                        pricing_mode: None,
                    },
                    turn_id: None,
                },
            ],
            scan_since_key: None,
            scan_until_key: None,
        },
    );

    // Fork file: parsed as gpt-6-astra (100K), but its turn is Priority so
    // `rebuild_cache_days` moves all 100K into `gpt-6-astra-priority`.
    let mut fork_usage = cached_usage_with_packed(DAY, "gpt-6-astra", vec![100_000, 0, 0]);
    fork_usage.codex_forked_from_id = Some("parent-session".to_string());
    cache.files.insert(fork_path.clone(), fork_usage);
    cache.codex_fork_rows.insert(
        fork_path,
        vec![CodexSourceUsageRow {
            day_key: DAY.to_string(),
            timestamp: None,
            model: "gpt-6-astra".to_string(),
            input: 100_000,
            cached: 0,
            output: 0,
            reasoning: None,
            source_end_offset: 1,
            pricing: CodexSourcePricingEvidence {
                pricing_model: Some("gpt-6-astra".to_string()),
                pricing_mode: None,
            },
            turn_id: Some("turn-priority".to_string()),
        }],
    );

    // Non-fork Priority file on the same day: two 200K `gpt-6-astra-priority` requests.
    // Because the fork contributes to `gpt-6-astra-priority`, that bucket MUST stay unsplit.
    cache.files.insert(
        priority_path.clone(),
        cached_usage_with_packed(DAY, "gpt-6-astra-priority", vec![400_000, 0, 0]),
    );
    cache.codex_source_rows.insert(
        priority_path,
        CodexSourceRowCache {
            file_identity: "id-priority".to_string(),
            size: 2,
            mtime_unix_ms: 1,
            prefix_hash: 0,
            rows: vec![
                CodexSourceUsageRow {
                    day_key: DAY.to_string(),
                    timestamp: None,
                    model: "gpt-6-astra".to_string(),
                    input: 200_000,
                    cached: 0,
                    output: 0,
                    reasoning: None,
                    source_end_offset: 1,
                    pricing: CodexSourcePricingEvidence {
                        pricing_model: Some("gpt-6-astra".to_string()),
                        pricing_mode: Some("priority".to_string()),
                    },
                    turn_id: None,
                },
                CodexSourceUsageRow {
                    day_key: DAY.to_string(),
                    timestamp: None,
                    model: "gpt-6-astra".to_string(),
                    input: 200_000,
                    cached: 0,
                    output: 0,
                    reasoning: None,
                    source_end_offset: 2,
                    pricing: CodexSourcePricingEvidence {
                        pricing_model: Some("gpt-6-astra".to_string()),
                        pricing_mode: Some("priority".to_string()),
                    },
                    turn_id: None,
                },
            ],
            scan_since_key: None,
            scan_until_key: None,
        },
    );

    cache.codex_priority_turns_cursor = Some(CodexPriorityTurnsCursor {
        database_path: home.join("logs_2.sqlite").to_string_lossy().to_string(),
        request_sources: BTreeMap::from([(
            "turn-priority".to_string(),
            BTreeMap::from([(
                1,
                CodexPriorityTurnMetadata {
                    turn_id: "turn-priority".to_string(),
                    model: Some("gpt-6-astra".to_string()),
                    ..CodexPriorityTurnMetadata::default()
                },
            )]),
        )]),
        ..CodexPriorityTurnsCursor::default()
    });

    rebuild_cache_days(&mut cache);
    assert_eq!(cache.days[DAY]["gpt-6-astra"], vec![400_000, 0, 0]);
    assert_eq!(cache.days[DAY]["gpt-6-astra-priority"], vec![500_000, 0, 0]);
    assert_eq!(
        cache
            .codex_request_splits
            .get(DAY)
            .and_then(|models| models.get("gpt-6-astra"))
            .copied(),
        Some(crate::core::CodexRequestSplit {
            short: [400_000, 0, 0],
            long: [0, 0, 0],
        }),
        "standard bucket has no fork tokens and must keep its per-request split"
    );
    assert!(
        cache
            .codex_request_splits
            .get(DAY)
            .and_then(|models| models.get("gpt-6-astra-priority"))
            .is_none(),
        "priority bucket receives fork tokens and must keep aggregate pricing"
    );
    // Standard: 2 x 200K short = $4.00. Priority: 500K aggregate long Fast = 500K * 2e-5 * 2 = $20.00.
    let cost = day_cost(&cache);
    assert!((cost - 24.0).abs() < 1e-9, "expected 24.00, got {cost}");
}

#[test]
fn retracting_request_split_ignores_missing_and_prunes_empty_buckets() {
    use crate::codex_costs::merge_codex_records_into_request_split;
    use crate::core::{CodexFileRequestSplits, CodexUsageRecord};

    let record = (
        CodexUsageRecord {
            day_key: DAY.to_string(),
            timestamp: None,
            model: "gpt-6-astra".to_string(),
            input: 200_000,
            cached: 0,
            output: 5,
            reasoning: None,
            turn_id: None,
        },
        10,
    );
    let mut split = CodexFileRequestSplits::new();
    merge_codex_records_into_request_split(&mut split, std::slice::from_ref(&record), true);
    assert!(
        split.is_empty(),
        "retracting from an empty map must not insert zero entries"
    );

    merge_codex_records_into_request_split(&mut split, std::slice::from_ref(&record), false);
    assert_eq!(split[DAY]["gpt-6-astra"].short, [200_000, 0, 5]);
    merge_codex_records_into_request_split(&mut split, std::slice::from_ref(&record), true);
    assert!(
        split.is_empty(),
        "retracting all tokens from a bucket must prune empty model and day entries"
    );
}
