//! Owned Codex request records across cached append passes (upstream #4195).

use super::*;
use serde_json::{Value, json};

fn tokens(values: [i64; 4]) -> Value {
    json!({
        "input_tokens": values[0],
        "cached_input_tokens": values[1],
        "output_tokens": values[2],
        "reasoning_output_tokens": values[3],
    })
}

/// A fixture event time `seconds` after a recent base.
fn at(seconds: i64) -> String {
    (recent_codex_fixture_time() + Duration::seconds(seconds))
        .format("%Y-%m-%dT%H:%M:%S%.3fZ")
        .to_string()
}

fn header() -> Vec<Value> {
    vec![
        json!({"type": "session_meta", "timestamp": at(0), "payload": {"id": "synthetic-thread"}}),
        json!({"type": "turn_context", "timestamp": at(0), "payload": {"turn_id": "synthetic-turn", "model": "gpt-5"}}),
    ]
}

fn typed(
    id: &str,
    timestamp: &str,
    usage: [i64; 4],
    thread_total: [i64; 4],
    turn_total: [i64; 4],
) -> Value {
    json!({
        "type": "token_usage_record",
        "timestamp": timestamp,
        "payload": {
            "thread_id": "synthetic-thread",
            "session_id": "synthetic-thread",
            "turn_id": "synthetic-turn",
            "response_id": id,
            "usage": tokens(usage),
            "thread_token_usage": tokens(thread_total),
            "turn_token_usage": tokens(turn_total),
        },
    })
}

fn counter(timestamp: &str, usage: [i64; 4], total: [i64; 4]) -> Value {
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

/// Upstream's resumed-session fixture: the legacy counter resets after the
/// first request while typed records keep their identities. `typed_delay`
/// stamps each typed record that many seconds after its legacy twin.
fn reset_session(legacy_first: bool, typed_delay: i64) -> Vec<Value> {
    let requests = [
        (
            0,
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
        ),
        (120, [60, 20, 6, 3], [60, 20, 6, 3], [1060, 220, 106, 43]),
        (125, [60, 20, 6, 3], [120, 40, 12, 6], [1120, 240, 112, 46]),
    ];
    let mut lines = header();
    for (index, (seconds, usage, legacy_total, thread_total)) in requests.into_iter().enumerate() {
        let record = typed(
            &format!("response-{index}"),
            &at(seconds + typed_delay),
            usage,
            thread_total,
            legacy_total,
        );
        let legacy = counter(&at(seconds), usage, legacy_total);
        if legacy_first {
            lines.extend([legacy, record]);
        } else {
            lines.extend([record, legacy]);
        }
    }
    lines
}

fn token_sum(summary: &CostSummary) -> u64 {
    summary.input_tokens + summary.output_tokens
}

/// An append pass must reproduce every total a one-shot scan reports.
fn assert_same_totals(resumed: &CostSummary, one_shot: &CostSummary, context: &str) {
    assert_eq!(token_sum(resumed), token_sum(one_shot), "{context}");
    assert_eq!(resumed.cached_tokens, one_shot.cached_tokens, "{context}");
    assert_eq!(
        resumed.reasoning_tokens, one_shot.reasoning_tokens,
        "{context}"
    );
    assert_eq!(
        resumed.by_model_tokens, one_shot.by_model_tokens,
        "{context}"
    );
    assert!(
        (resumed.total_cost_usd - one_shot.total_cost_usd).abs() < 1e-12,
        "{context}: cost {} vs {}",
        resumed.total_cost_usd,
        one_shot.total_cost_usd
    );
}

fn scan_once(lines: &[String]) -> CostSummary {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let day_dir = partition_dir(
        &sessions,
        recent_codex_fixture_time()
            .with_timezone(&Local)
            .date_naive(),
    );
    std::fs::create_dir_all(&day_dir).unwrap();
    std::fs::write(day_dir.join("one-shot.jsonl"), lines.concat()).unwrap();
    app_scanner(7, &cache_root, &sessions)
        .scan_codex_detailed(None)
        .0
}

/// Splitting the rollout after any token row and resuming from the cached
/// prefix must count exactly what a one-shot scan counts. Returns the one-shot
/// summary.
fn assert_resume_matches_one_shot(fixture: &[Value], expected: u64, case: &str) -> CostSummary {
    let lines: Vec<String> = fixture
        .iter()
        .map(|line| format!("{}\n", serde_json::to_string(line).unwrap()))
        .collect();
    let one_shot = scan_once(&lines);
    assert_eq!(token_sum(&one_shot), expected, "{case}");
    // The two header rows hold no tokens; every later split leaves a counted
    // prefix that the append pass must resume from.
    for split in 3..lines.len() {
        let (_root, sessions, cache_root) = codex_scan_dirs();
        let day_dir = partition_dir(
            &sessions,
            recent_codex_fixture_time()
                .with_timezone(&Local)
                .date_naive(),
        );
        std::fs::create_dir_all(&day_dir).unwrap();
        let path = day_dir.join("split.jsonl");
        std::fs::write(&path, lines[..split].concat()).unwrap();
        let _ = app_scanner(7, &cache_root, &sessions).scan_codex_detailed(None);
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(lines[split..].concat().as_bytes()).unwrap();
        drop(file);
        let (resumed, stats) = app_scanner(7, &cache_root, &sessions).scan_codex_detailed(None);
        assert_eq!(stats.files_resumed, 1, "{case} split={split}");
        assert_same_totals(&resumed, &one_shot, &format!("{case} split={split}"));
    }
    one_shot
}

#[test]
fn resumed_appends_count_typed_requests_once_at_every_split() {
    for legacy_first in [false, true] {
        for typed_delay in [0, 1] {
            assert_resume_matches_one_shot(
                &reset_session(legacy_first, typed_delay),
                1232,
                &format!("legacy_first={legacy_first} typed_delay={typed_delay}"),
            );
        }
    }
}

#[test]
fn resumed_appends_keep_legacy_only_requests_between_typed_requests() {
    let mut fixture = header();
    fixture.extend([
        typed(
            "one",
            &at(0),
            [100, 20, 10, 4],
            [100, 20, 10, 4],
            [100, 20, 10, 4],
        ),
        counter(&at(0), [100, 20, 10, 4], [100, 20, 10, 4]),
        counter(&at(120), [50, 10, 5, 2], [150, 30, 15, 6]),
        typed(
            "three",
            &at(125),
            [60, 20, 6, 3],
            [210, 50, 21, 9],
            [210, 50, 21, 9],
        ),
    ]);
    assert_resume_matches_one_shot(&fixture, 231, "legacy-only between typed");
}

/// A session recorded before Codex wrote typed records, then resumed: the
/// legacy counter continues from its last total while the typed thread total
/// restarts at zero, and each typed record lands a second before its legacy
/// twin. The legacy counter never resets, so the totals must stay what the
/// legacy rows alone count (measured on main: 3630 tokens, 42 reasoning).
#[test]
fn typed_records_after_a_legacy_baseline_count_each_request_once() {
    let mut fixture = header();
    for step in 1..=3 {
        fixture.push(counter(
            &at(step * 10),
            [1000, 200, 100, 10],
            [1000 * step, 200 * step, 100 * step, 10 * step],
        ));
    }
    let usage = [100, 20, 10, 4];
    for step in 1..=3 {
        let seconds = 100 + step * 60;
        let thread_total = [100 * step, 20 * step, 10 * step, 4 * step];
        fixture.push(typed(
            &format!("resumed-{step}"),
            &at(seconds),
            usage,
            thread_total,
            thread_total,
        ));
        fixture.push(counter(
            &at(seconds + 1),
            usage,
            [
                3000 + 100 * step,
                600 + 20 * step,
                300 + 10 * step,
                30 + 4 * step,
            ],
        ));
    }
    let one_shot = assert_resume_matches_one_shot(&fixture, 3630, "legacy baseline");
    assert_eq!(one_shot.reasoning_tokens, Some(42));
}

/// The cached prefix counted a typed record, and its legacy twin lands after
/// the boundary with a different delta and no shared key. A one-shot scan lets
/// the legacy row replace the typed record, so the append pass must too, on
/// the typed record's own model bucket.
#[test]
fn resumed_appends_replace_a_cached_typed_record_with_its_legacy_twin() {
    let usage = [100, 20, 10, 4];
    let cases = [
        (
            "larger legacy delta",
            None,
            [150, 30, 15, 6],
            [150, 30, 15, 6],
            165,
        ),
        (
            "smaller legacy delta",
            None,
            [50, 10, 5, 2],
            [50, 10, 5, 2],
            55,
        ),
        (
            "equal usage, distinct totals",
            None,
            usage,
            [200, 40, 20, 8],
            220,
        ),
        (
            "typed model differs",
            Some("gpt-5-mini"),
            [150, 30, 15, 6],
            [150, 30, 15, 6],
            165,
        ),
    ];
    for (case, model, legacy_usage, legacy_total, expected) in cases {
        let mut record = typed("first", &at(0), usage, usage, usage);
        if let Some(model) = model {
            record["payload"]["model"] = json!(model);
        }
        let mut fixture = header();
        fixture.extend([record, counter(&at(60), legacy_usage, legacy_total)]);
        assert_resume_matches_one_shot(&fixture, expected, case);
    }
}

/// The mirror image: the cached prefix counted a legacy row, and the typed
/// record keyed to it lands after the boundary. The legacy delta differs from
/// the typed usage, and a one-shot scan keeps the typed usage.
#[test]
fn resumed_appends_replace_a_cached_legacy_row_with_its_typed_twin() {
    let usage = [100, 20, 10, 4];
    // Two `at` calls can straddle a millisecond, and these twins pair only
    // on an equal timestamp, so both rows take one.
    let twin_time = at(0);
    let mut fixture = header();
    fixture.extend([
        counter(&twin_time, usage, [150, 30, 15, 6]),
        typed("first", &twin_time, usage, usage, usage),
    ]);
    assert_resume_matches_one_shot(&fixture, 110, "legacy first");
}
