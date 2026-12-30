use super::*;
use chrono::TimeZone;

/// Parses one token_count event per timestamp in a fresh rollout file and
/// returns the scan-day bounds the narrow range recorded. Each event falls at
/// local noon, because day keys use the machine's time zone.
fn scan_day_bounds_for(days: &[&str]) -> Option<(String, String)> {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("rollout-bounds.jsonl");
    let mut body = String::new();
    body.push_str(&format!(
        "{}\n",
        serde_json::json!({"type": "turn_context", "timestamp": "2026-10-15T12:00:00Z", "payload": {"model": "gpt-5"}})
    ));
    for day in days {
        let noon = day
            .parse::<chrono::NaiveDate>()
            .unwrap()
            .and_hms_opt(12, 0, 0)
            .unwrap();
        let at = chrono::Local
            .from_local_datetime(&noon)
            .unwrap()
            .to_rfc3339();
        body.push_str(&format!(
            "{}\n",
            serde_json::json!({
                "type": "event_msg", "timestamp": at,
                "payload": {"type": "token_count", "info": {"last_token_usage": {
                    "input_tokens": 100, "cached_input_tokens": 20, "output_tokens": 10
                }}}
            })
        ));
    }
    std::fs::write(&path, body).unwrap();
    let range = CostUsageDayRange::new(
        chrono::NaiveDate::from_ymd_opt(2026, 10, 10).unwrap(),
        chrono::NaiveDate::from_ymd_opt(2026, 10, 20).unwrap(),
    );
    JsonlScanner::parse_codex_file(&path, &range, 0, None, None)
        .unwrap()
        .scan_day_bounds
}

#[test]
fn scan_day_bounds_are_none_without_events_in_the_scan_window() {
    assert_eq!(scan_day_bounds_for(&[]), None);
    assert_eq!(scan_day_bounds_for(&["2026-10-05"]), None);
    assert_eq!(scan_day_bounds_for(&["2026-10-25"]), None);
}

#[test]
fn scan_day_bounds_track_in_range_events_inside_the_narrow_window() {
    assert_eq!(
        scan_day_bounds_for(&["2026-10-12", "2026-10-15"]),
        Some(("2026-10-12".to_string(), "2026-10-15".to_string()))
    );
}

#[test]
fn scan_day_bounds_record_the_day_before_since_as_a_margin_event() {
    assert_eq!(
        scan_day_bounds_for(&["2026-10-15", "2026-10-09"]),
        Some(("2026-10-09".to_string(), "2026-10-15".to_string()))
    );
}

#[test]
fn scan_day_bounds_record_the_day_after_until_as_a_margin_event() {
    assert_eq!(
        scan_day_bounds_for(&["2026-10-21"]),
        Some(("2026-10-21".to_string(), "2026-10-21".to_string()))
    );
}
