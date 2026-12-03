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

fn stamp(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// Upstream's resumed-session fixture: the legacy counter resets after the
/// first request while typed records keep their identities.
fn reset_session_lines(legacy_first: bool) -> Vec<String> {
    let base = recent_codex_fixture_time();
    let a = stamp(base);
    let b = stamp(base + Duration::minutes(2));
    let c = stamp(base + Duration::minutes(2) + Duration::seconds(5));
    let mut lines = vec![
        json!({"type": "session_meta", "timestamp": a, "payload": {"id": "synthetic-thread"}}),
        json!({"type": "turn_context", "timestamp": a, "payload": {"turn_id": "synthetic-turn", "model": "gpt-5"}}),
    ];
    let requests = [
        (
            &a,
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
        ),
        (&b, [60, 20, 6, 3], [60, 20, 6, 3], [1060, 220, 106, 43]),
        (&c, [60, 20, 6, 3], [120, 40, 12, 6], [1120, 240, 112, 46]),
    ];
    for (index, (timestamp, usage, legacy_total, thread_total)) in requests.into_iter().enumerate()
    {
        let typed = json!({
            "type": "token_usage_record",
            "timestamp": timestamp,
            "payload": {
                "thread_id": "synthetic-thread",
                "session_id": "synthetic-thread",
                "turn_id": "synthetic-turn",
                "response_id": format!("response-{index}"),
                "usage": tokens(usage),
                "thread_token_usage": tokens(thread_total),
                "turn_token_usage": tokens(legacy_total),
            },
        });
        let counter = json!({
            "type": "event_msg",
            "timestamp": timestamp,
            "payload": {
                "type": "token_count",
                "turn_id": "synthetic-turn",
                "info": {"last_token_usage": tokens(usage), "total_token_usage": tokens(legacy_total)},
            },
        });
        if legacy_first {
            lines.extend([counter, typed]);
        } else {
            lines.extend([typed, counter]);
        }
    }
    lines
        .iter()
        .map(|line| format!("{}\n", serde_json::to_string(line).unwrap()))
        .collect()
}

fn token_sum(summary: &CostSummary) -> u64 {
    summary.input_tokens + summary.output_tokens
}

/// Splitting the rollout at any line and resuming from the cached prefix
/// must count exactly what a one-shot parse counts.
#[test]
fn resumed_appends_count_typed_requests_once_at_every_split() {
    for legacy_first in [false, true] {
        let lines = reset_session_lines(legacy_first);
        let (_root, sessions, cache_root) = codex_scan_dirs();
        let day_dir = partition_dir(
            &sessions,
            recent_codex_fixture_time()
                .with_timezone(&Local)
                .date_naive(),
        );
        std::fs::create_dir_all(&day_dir).unwrap();
        let one_shot_path = day_dir.join("one-shot.jsonl");
        std::fs::write(&one_shot_path, lines.concat()).unwrap();
        let (one_shot, _) = app_scanner(7, &cache_root, &sessions).scan_codex_detailed(None);
        assert_eq!(token_sum(&one_shot), 1232, "legacy_first={legacy_first}");

        let mut resumed_splits = 0;
        for split in 1..lines.len() {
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
            let scanner = app_scanner(7, &cache_root, &sessions);
            let _ = scanner.scan_codex_detailed(None);
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            file.write_all(lines[split..].concat().as_bytes()).unwrap();
            drop(file);
            let (resumed, stats) = app_scanner(7, &cache_root, &sessions).scan_codex_detailed(None);
            resumed_splits += stats.files_resumed;
            assert_eq!(
                token_sum(&resumed),
                token_sum(&one_shot),
                "legacy_first={legacy_first} split={split}"
            );
            assert_eq!(
                resumed.reasoning_tokens, one_shot.reasoning_tokens,
                "legacy_first={legacy_first} split={split}"
            );
        }
        assert!(resumed_splits > 0, "the append path was exercised");
    }
}
