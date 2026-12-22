//! Owned Codex `token_usage_record` accounting (upstream #4195).
//!
//! Fixtures follow upstream's request-ledger tests. Assertions group tokens by
//! event timestamp instead of day so they hold in any bucket zone.

use super::*;
use serde_json::json;

const TIMESTAMP_A: &str = "2026-08-29T15:59:00Z";
const TIMESTAMP_B: &str = "2026-08-29T16:01:00Z";
const TIMESTAMP_C: &str = "2026-08-29T16:01:05Z";

fn tokens(values: [i64; 4]) -> Value {
    json!({
        "input_tokens": values[0],
        "cached_input_tokens": values[1],
        "output_tokens": values[2],
        "reasoning_output_tokens": values[3],
    })
}

fn header() -> Vec<Value> {
    vec![
        json!({"type": "session_meta", "timestamp": TIMESTAMP_A, "payload": {"id": "synthetic-thread"}}),
        turn_context(),
    ]
}

fn turn_context() -> Value {
    json!({
        "type": "turn_context",
        "timestamp": TIMESTAMP_A,
        "payload": {"turn_id": "synthetic-turn", "model": "gpt-5"},
    })
}

fn record_full(
    id: &str,
    owner: &str,
    timestamp: &str,
    usage: [i64; 4],
    total: [i64; 4],
    turn_total: Option<[i64; 4]>,
) -> Value {
    json!({
        "type": "token_usage_record",
        "timestamp": timestamp,
        "payload": {
            "thread_id": owner,
            "session_id": owner,
            "turn_id": "synthetic-turn",
            "response_id": id,
            "usage": tokens(usage),
            "thread_token_usage": tokens(total),
            "turn_token_usage": tokens(turn_total.unwrap_or(total)),
        },
    })
}

fn record(id: &str, timestamp: &str, usage: [i64; 4], total: [i64; 4]) -> Value {
    record_full(id, "synthetic-thread", timestamp, usage, total, None)
}

fn legacy(timestamp: &str, usage: [i64; 4], total: [i64; 4]) -> Value {
    json!({
        "type": "event_msg",
        "timestamp": timestamp,
        "payload": {
            "type": "token_count",
            "turn_id": "synthetic-turn",
            "info": {"last_token_usage": tokens(usage), "total_token_usage": tokens(total)},
        },
    })
}

fn partial_legacy(last_only: bool) -> Value {
    let mut row = legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]);
    let removed = if last_only {
        "total_token_usage"
    } else {
        "last_token_usage"
    };
    row["payload"]["info"]
        .as_object_mut()
        .expect("info object")
        .remove(removed);
    row
}

fn jsonl(lines: &[Value]) -> String {
    lines
        .iter()
        .map(|line| format!("{}\n", serde_json::to_string(line).expect("fixture json")))
        .collect()
}

fn wide_range() -> CostUsageDayRange {
    CostUsageDayRange::new(
        NaiveDate::from_ymd_opt(2026, 8, 1).unwrap(),
        NaiveDate::from_ymd_opt(2026, 9, 30).unwrap(),
    )
}

fn parse_text(body: &str) -> Vec<CodexUsageRecord> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic.jsonl");
    std::fs::write(&path, body).unwrap();
    JsonlScanner::parse_codex_file(&path, &wide_range(), 0, None, None)
        .unwrap()
        .records
        .into_iter()
        .map(|(record, _)| record)
        .collect()
}

fn parse(lines: &[Value]) -> Vec<CodexUsageRecord> {
    parse_text(&jsonl(lines))
}

fn tokens_of(records: &[CodexUsageRecord]) -> i64 {
    records
        .iter()
        .map(|record| record.input + record.output)
        .sum()
}

/// Tokens of records stamped at or after `timestamp`.
fn tokens_since(records: &[CodexUsageRecord], timestamp: &str) -> i64 {
    let since = DateTime::parse_from_rfc3339(timestamp)
        .unwrap()
        .with_timezone(&Utc);
    records
        .iter()
        .filter(|record| record.timestamp.is_some_and(|value| value >= since))
        .map(|record| record.input + record.output)
        .sum()
}

#[test]
fn paginated_opening_mirrors_only_the_last_owned_request() {
    let mut lines = header();
    lines[0]["payload"] = json!({
        "id": "synthetic-thread", "session_id": "synthetic-thread",
        "history_mode": "paginated", "thread_source": "user",
        "history_base": {"thread_id": "synthetic-thread"}
    });
    lines.push(record("a", TIMESTAMP_A, [30, 0, 0, 0], [130, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&lines)), 30);
    let mut single = lines.clone();
    single.push(legacy(TIMESTAMP_A, [30, 0, 0, 0], [130, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&single)), 30);
    lines.push(record("b", TIMESTAMP_B, [5, 0, 0, 0], [135, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&lines)), 35);
    lines.push(legacy(TIMESTAMP_B, [5, 0, 0, 0], [135, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&lines)), 35);
    lines.push(legacy(TIMESTAMP_C, [7, 0, 0, 0], [142, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&lines)), 42);
}

#[test]
fn paginated_opening_after_typed_requests_keeps_them() {
    let mut lines = header();
    lines[0]["payload"] = json!({"id": "synthetic-thread", "session_id": "synthetic-thread",
        "history_mode": "paginated", "thread_source": "user",
        "history_base": {"thread_id": "synthetic-thread"}});
    lines.push(record("a", TIMESTAMP_A, [30, 0, 0, 0], [130, 0, 0, 0]));
    lines.push(record("b", TIMESTAMP_B, [5, 0, 0, 0], [135, 0, 0, 0]));
    let mut twin = lines.clone();
    twin.push(legacy(TIMESTAMP_B, [5, 0, 0, 0], [135, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&twin)), 35);
    // First legacy row is not a twin: it seeds 142 - 7 = 135 and adds 7.
    lines.push(legacy(TIMESTAMP_C, [7, 0, 0, 0], [142, 0, 0, 0]));
    assert_eq!(tokens_of(&parse(&lines)), 42);
}

#[test]
fn request_ledger_recovers_reset_counters_without_counting_both_formats() {
    let requests = [
        (
            TIMESTAMP_A,
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
        ),
        (
            TIMESTAMP_B,
            [60, 20, 6, 3],
            [60, 20, 6, 3],
            [1060, 220, 106, 43],
        ),
        (
            TIMESTAMP_C,
            [60, 20, 6, 3],
            [120, 40, 12, 6],
            [1120, 240, 112, 46],
        ),
    ];
    for legacy_first in [false, true] {
        for spaced_json in [false, true] {
            let mut lines = header();
            for (index, (timestamp, usage, legacy_total, thread_total)) in
                requests.iter().enumerate()
            {
                let typed = record_full(
                    &format!("response-{index}"),
                    "synthetic-thread",
                    timestamp,
                    *usage,
                    *thread_total,
                    Some(*legacy_total),
                );
                let counter = legacy(timestamp, *usage, *legacy_total);
                if legacy_first {
                    lines.extend([counter, typed]);
                } else {
                    lines.extend([typed, counter]);
                }
            }
            let mut body = jsonl(&lines);
            if spaced_json {
                body = body.replace("\":", "\": ");
            }
            let records = parse_text(&body);
            let case = format!("legacy_first={legacy_first} spaced_json={spaced_json}");
            assert_eq!(tokens_of(&records), 1232, "{case}");
            assert_eq!(tokens_since(&records, TIMESTAMP_B), 132, "{case}");
            let reasoning: i64 = records.iter().filter_map(|record| record.reasoning).sum();
            assert_eq!(reasoning, 46, "{case}");
        }
    }
}

#[test]
fn ledger_and_legacy_timestamps_may_differ() {
    let mut lines = header();
    lines.extend([
        legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        record(
            "one",
            "2026-08-29T15:59:01Z",
            [100, 20, 10, 4],
            [100, 20, 10, 4],
        ),
    ]);
    let records = parse(&lines);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].input, 100);
    assert_eq!(tokens_of(&records), 110);
}

#[test]
fn request_identity_suppresses_replay_even_when_replayed_counters_change() {
    let mut lines = header();
    lines.extend([
        record("one", TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        record("one", TIMESTAMP_A, [100, 20, 10, 4], [200, 40, 20, 8]),
        record("two", TIMESTAMP_A, [100, 20, 10, 4], [300, 60, 30, 12]),
    ]);
    let records = parse(&lines);
    assert_eq!(records.len(), 2);
    assert_eq!(tokens_of(&records), 220);
}

#[test]
fn replayed_identities_also_suppress_legacy_mirrors_with_changed_counters() {
    for legacy_first in [false, true] {
        let replay = record("one", TIMESTAMP_A, [100, 20, 10, 4], [200, 40, 20, 8]);
        let mirror = legacy(TIMESTAMP_B, [100, 20, 10, 4], [200, 40, 20, 8]);
        let mut lines = header();
        lines.extend([
            record("one", TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
            legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        ]);
        if legacy_first {
            lines.extend([mirror, replay]);
        } else {
            lines.extend([replay, mirror]);
        }
        let records = parse(&lines);
        assert_eq!(records.len(), 1, "legacy_first={legacy_first}");
        assert_eq!(tokens_of(&records), 110, "legacy_first={legacy_first}");
    }
}

#[test]
fn copied_parent_request_records_are_not_billed_to_a_child() {
    let mut lines = header();
    lines.extend([
        record_full(
            "copied",
            "parent",
            TIMESTAMP_A,
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
            None,
        ),
        record("owned", TIMESTAMP_A, [60, 20, 6, 3], [1060, 220, 106, 43]),
    ]);
    let records = parse(&lines);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].input, 60);
    assert_eq!(records[0].output, 6);
}

#[test]
fn legacy_prefix_remains_when_request_records_start_later() {
    let mut lines = header();
    lines.extend([
        legacy(TIMESTAMP_A, [1000, 200, 100, 40], [1000, 200, 100, 40]),
        record("new", TIMESTAMP_B, [60, 20, 6, 3], [1060, 220, 106, 43]),
        legacy(TIMESTAMP_B, [60, 20, 6, 3], [60, 20, 6, 3]),
    ]);
    let records = parse(&lines);
    assert_eq!(tokens_of(&records), 1166);
    assert_eq!(tokens_since(&records, TIMESTAMP_B), 66);
}

#[test]
fn legacy_only_requests_between_ledger_requests_remain_counted() {
    let mut lines = header();
    lines.extend([
        record("one", TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        legacy(TIMESTAMP_B, [50, 10, 5, 2], [150, 30, 15, 6]),
        record("three", TIMESTAMP_C, [60, 20, 6, 3], [210, 50, 21, 9]),
    ]);
    assert_eq!(tokens_of(&parse(&lines)), 231);
}

#[test]
fn totals_only_legacy_requests_retain_their_baseline_after_a_ledger_mirror() {
    let mut lines = header();
    lines.extend([
        record("one", TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        json!({
            "type": "event_msg",
            "timestamp": TIMESTAMP_B,
            "payload": {"type": "token_count", "info": {"total_token_usage": tokens([150, 30, 15, 6])}},
        }),
    ]);
    assert_eq!(tokens_of(&parse(&lines)), 165);
}

#[test]
fn invalid_ledger_does_not_disable_legacy_accounting() {
    let mut invalid = record("invalid", TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]);
    invalid["payload"]["usage"] =
        json!({"input_tokens": true, "cached_input_tokens": 20, "output_tokens": 10});
    let mut lines = header();
    lines.extend([
        invalid,
        legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
    ]);
    assert_eq!(tokens_of(&parse(&lines)), 110);
}

#[test]
fn ledger_ownership_distinguishes_thread_identity_from_execution_session_identity() {
    let mut lines = header();
    lines[0]["payload"] = json!({"id": "synthetic-thread", "session_id": "execution-session"});
    let mut owned = record("owned", TIMESTAMP_A, [60, 20, 6, 3], [60, 20, 6, 3]);
    owned["payload"]["session_id"] = json!("execution-session");
    let mut wrong_session = owned.clone();
    wrong_session["payload"]["response_id"] = json!("wrong-session");
    wrong_session["payload"]["session_id"] = json!("another-execution");
    lines.extend([owned, wrong_session]);
    let records = parse(&lines);
    assert_eq!(records.len(), 1);
    assert_eq!(tokens_of(&records), 66);
}

#[test]
fn adjacent_mirrors_reconcile_distinct_cumulative_domains_once() {
    for legacy_first in [false, true] {
        let typed = record("one", TIMESTAMP_A, [100, 20, 10, 4], [1100, 220, 110, 44]);
        let counter = legacy(TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]);
        let mut lines = header();
        if legacy_first {
            lines.extend([counter, typed]);
        } else {
            lines.extend([typed, counter]);
        }
        lines.extend([
            legacy(TIMESTAMP_B, [100, 20, 10, 4], [200, 40, 20, 8]),
            record("two", TIMESTAMP_C, [60, 20, 6, 3], [1260, 260, 126, 51]),
        ]);
        let records = parse(&lines);
        assert_eq!(tokens_of(&records), 286, "legacy_first={legacy_first}");
        assert_eq!(records.len(), 3, "legacy_first={legacy_first}");
    }
}

#[test]
fn typed_records_survive_an_escaped_timestamp_key() {
    let mut lines = header();
    lines.push(record(
        "escaped",
        TIMESTAMP_A,
        [100, 20, 10, 4],
        [100, 20, 10, 4],
    ));
    let body = jsonl(&lines).replace("\"timestamp\"", "\"time\\u0073tamp\"");
    assert_eq!(tokens_of(&parse_text(&body)), 110);
}

#[test]
fn repeated_counter_tuples_do_not_replace_an_earlier_legacy_request() {
    let usage = [100, 20, 10, 4];
    let mut lines = header();
    lines.extend([
        legacy(TIMESTAMP_A, usage, usage),
        turn_context(),
        record_full(
            "after-reset",
            "synthetic-thread",
            TIMESTAMP_B,
            usage,
            [200, 40, 20, 8],
            Some(usage),
        ),
        legacy(TIMESTAMP_B, usage, usage),
    ]);
    let records = parse(&lines);
    assert_eq!(tokens_of(&records), 220);
    assert_eq!(tokens_since(&records, TIMESTAMP_B), 110);
}

#[test]
fn adjacent_equal_usage_without_shared_timestamp_or_totals_remains_distinct() {
    let usage = [100, 20, 10, 4];
    let total = [200, 40, 20, 8];
    for ledger_first in [false, true] {
        let (first, second) = if ledger_first {
            (
                record("first", TIMESTAMP_A, usage, usage),
                legacy(TIMESTAMP_B, usage, total),
            )
        } else {
            (
                legacy(TIMESTAMP_A, usage, usage),
                record("second", TIMESTAMP_B, usage, total),
            )
        };
        let (typed, counter) = if ledger_first {
            (&first, &second)
        } else {
            (&second, &first)
        };
        // Nothing pairs them by key. A typed record followed by a counted
        // legacy row is that row's twin, so the legacy counters stand alone;
        // a typed record after the legacy row is added on top.
        let mut legacy_only = header();
        legacy_only.push(counter.clone());
        let legacy_tokens = tokens_of(&parse(&legacy_only));
        let typed_tokens = if ledger_first { 0 } else { 110 };
        let mut lines = header();
        lines.extend([first.clone(), second.clone()]);
        let records = parse(&lines);
        assert_eq!(
            tokens_of(&records),
            legacy_tokens + typed_tokens,
            "ledger_first={ledger_first} typed={typed}"
        );
    }
}

#[test]
fn partial_legacy_observations_mirror_a_typed_response_once() {
    for legacy_first in [false, true] {
        for last_only in [false, true] {
            let counter = partial_legacy(last_only);
            let typed = record("partial", TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]);
            let mut lines = header();
            if legacy_first {
                lines.extend([counter, typed]);
            } else {
                lines.extend([typed, counter]);
            }
            let records = parse(&lines);
            let case = format!("legacy_first={legacy_first} last_only={last_only}");
            assert_eq!(tokens_of(&records), 110, "{case}");
            assert_eq!(records.len(), 1, "{case}");
        }
    }
}

/// Without a counter reset, typed twins must not change what the legacy
/// counters already count: this is the double-counting guard.
#[test]
fn typed_twins_of_monotonic_counters_keep_legacy_totals() {
    let requests: [(&str, [i64; 4], [i64; 4]); 3] = [
        (TIMESTAMP_A, [100, 20, 10, 4], [100, 20, 10, 4]),
        (TIMESTAMP_B, [50, 10, 5, 2], [150, 30, 15, 6]),
        (TIMESTAMP_C, [70, 30, 7, 1], [220, 60, 22, 7]),
    ];
    let mut legacy_only = header();
    for (timestamp, usage, total) in requests {
        legacy_only.push(legacy(timestamp, usage, total));
    }
    let baseline = parse(&legacy_only);
    assert_eq!(tokens_of(&baseline), 242);
    for legacy_first in [false, true] {
        let mut lines = header();
        for (index, (timestamp, usage, total)) in requests.into_iter().enumerate() {
            let typed = record(&format!("response-{index}"), timestamp, usage, total);
            let counter = legacy(timestamp, usage, total);
            if legacy_first {
                lines.extend([counter, typed]);
            } else {
                lines.extend([typed, counter]);
            }
        }
        let records = parse(&lines);
        assert_eq!(records.len(), baseline.len(), "legacy_first={legacy_first}");
        assert_eq!(tokens_of(&records), 242, "legacy_first={legacy_first}");
        assert_eq!(
            tokens_since(&records, TIMESTAMP_B),
            tokens_since(&baseline, TIMESTAMP_B),
            "legacy_first={legacy_first}"
        );
    }
}

/// Version 8 caches counted post-reset requests as zero; loading one must
/// discard its stored totals so the rollouts are parsed again.
#[test]
fn version_8_codex_cache_is_discarded_for_the_typed_request_rebuild() {
    let undercounted = CostUsageCache {
        codex_cache_schema_version: 8,
        days: HashMap::from([(
            "2026-08-29".to_string(),
            HashMap::from([("gpt-5".to_string(), vec![1000, 200, 100])]),
        )]),
        files: HashMap::from([(
            "rollout.jsonl".to_string(),
            test_file_usage(1, HashMap::new()),
        )]),
        ..CostUsageCache::default()
    };
    let rebuilt = codex_cache_apply_load_policy(undercounted, CacheStamp::from_bytes(b"v8"));
    assert!(rebuilt.days.is_empty());
    assert!(rebuilt.files.is_empty());
    assert_eq!(
        rebuilt.codex_cache_schema_version,
        CODEX_CACHE_SCHEMA_VERSION
    );
    assert!(!codex_cache_schema_is_current(8));
}

/// A typed record without a turn of its own belongs to the open turn, also
/// when an append pass resumes after the `task_started` row that opened it.
#[test]
fn typed_records_keep_the_open_turn_across_an_append_pass() {
    let mut untagged = record("untagged", TIMESTAMP_B, [100, 20, 10, 4], [100, 20, 10, 4]);
    untagged["payload"]
        .as_object_mut()
        .expect("payload object")
        .remove("turn_id");
    let lines = [
        json!({"type": "session_meta", "timestamp": TIMESTAMP_A, "payload": {"id": "synthetic-thread"}}),
        json!({"type": "event_msg", "timestamp": TIMESTAMP_A, "payload": {"type": "task_started", "turn_id": "open-turn"}}),
        untagged,
    ];
    let turns = |records: &[(CodexUsageRecord, i64)]| -> Vec<Option<String>> {
        records
            .iter()
            .map(|(record, _)| record.turn_id.clone())
            .collect()
    };
    let one_shot = parse(&lines);
    assert_eq!(
        one_shot
            .iter()
            .map(|record| record.turn_id.clone())
            .collect::<Vec<_>>(),
        vec![Some("open-turn".to_string())]
    );

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("synthetic.jsonl");
    std::fs::write(&path, jsonl(&lines[..2])).unwrap();
    let prefix = JsonlScanner::parse_codex_file(&path, &wide_range(), 0, None, None).unwrap();
    std::fs::write(&path, jsonl(&lines)).unwrap();
    let resumed = JsonlScanner::parse_codex(
        &path,
        &wide_range(),
        CodexParseMode::Standard {
            start_offset: prefix.parsed_bytes,
            initial_model: prefix.last_model,
            initial_totals: prefix.last_totals,
            previous_token_timestamp: prefix.last_token_timestamp,
            token_timestamps_monotonic: prefix.token_timestamps_monotonic,
            request_ledger: prefix.request_ledger,
        },
        None,
        None,
        None,
    )
    .unwrap();
    assert_eq!(turns(&resumed.records), vec![Some("open-turn".to_string())]);
}
