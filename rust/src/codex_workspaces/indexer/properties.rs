//! Property tests for `file_activity_bounds`.
//!
//! B083 (0.85.0): a Codex session's activity window comes from its first and
//! last token-event timestamps; without them it falls back to the usage-day
//! keys, and the window end is capped at the file's mtime so a day key never
//! reports activity later than the file was written.

use super::*;
use chrono::Duration;
use proptest::prelude::*;

/// `days` after today as a `YYYY-MM-DD` usage-day key.
fn day_key(days: i64) -> String {
    (Utc::now().date_naive() + Duration::days(days))
        .format("%Y-%m-%d")
        .to_string()
}

fn day_models_from(keys: Vec<String>) -> HashMap<String, HashMap<String, (u64, u64, u64)>> {
    keys.into_iter().map(|key| (key, HashMap::new())).collect()
}

/// A real rollout-shaped file whose mtime is "now".
fn scratch_file() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("scratch dir");
    let path = dir.path().join("rollout.jsonl");
    std::fs::write(&path, b"{}\n").expect("write rollout");
    (dir, path)
}

/// One RFC 3339 timestamp string: a base date plus a day offset, a time of
/// day, optional milliseconds, a numeric UTC offset (or `Z`), or junk that
/// must not parse.
fn rfc3339_stamp(
    days_from_base: i64,
    second_of_day: u32,
    millis: u32,
    offset_minutes: i32,
    zulu: bool,
) -> String {
    let date = NaiveDate::from_ymd_opt(2026, 6, 15).expect("valid base date")
        + Duration::days(days_from_base);
    let offset = if zulu && offset_minutes == 0 {
        "Z".to_string()
    } else {
        let sign = if offset_minutes < 0 { '-' } else { '+' };
        format!(
            "{sign}{:02}:{:02}",
            offset_minutes.abs() / 60,
            offset_minutes.abs() % 60
        )
    };
    format!(
        "{}T{:02}:{:02}:{:02}.{:03}{offset}",
        date.format("%Y-%m-%d"),
        second_of_day / 3600,
        (second_of_day % 3600) / 60,
        second_of_day % 60,
        millis
    )
}

fn stamp_text() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => (
            -800i64..=800,
            0u32..86_400,
            prop_oneof![Just(0u32), Just(1), Just(999), 0u32..1_000],
            -840i32..=840,
            any::<bool>(),
        )
            .prop_map(|(days, secs, millis, offset, zulu)| {
                rfc3339_stamp(days, secs, millis, offset, zulu)
            }),
        1 => prop_oneof![
            Just(String::new()),
            Just("   ".to_string()),
            Just("not-a-date".to_string()),
            Just("2026-13-40T25:61:61Z".to_string()),
            Just("2026-06-15".to_string()),
        ],
    ]
}

/// Strings that never parse as RFC 3339, so the day-key fallback always runs.
fn junk_stamp() -> impl Strategy<Value = String> {
    prop_oneof![
        Just(String::new()),
        Just("   ".to_string()),
        Just("not-a-date".to_string()),
        Just("2026-13-40T25:61:61Z".to_string()),
    ]
}

fn day_key_text() -> impl Strategy<Value = String> {
    prop_oneof![
        7 => (-400i64..=400).prop_map(day_key),
        3 => prop_oneof![
            Just("not-a-date".to_string()),
            Just(String::new()),
            Just("2026-13-40".to_string()),
            Just(" 2026-01-01 ".to_string()),
        ],
    ]
}

/// The documented day-key fallback contract: earliest valid day at 00:00,
/// latest valid day at 23:59:59 capped at the file mtime, start never past
/// the end. Mirrors the function's spec, not its body.
fn day_branch_bounds(
    day_models: &HashMap<String, HashMap<String, (u64, u64, u64)>>,
    modified: DateTime<Utc>,
) -> (Option<DateTime<Utc>>, Option<DateTime<Utc>>) {
    let mut earliest: Option<NaiveDate> = None;
    let mut latest: Option<NaiveDate> = None;
    for day in day_models.keys() {
        if let Ok(date) = NaiveDate::parse_from_str(day, "%Y-%m-%d") {
            earliest = Some(earliest.map_or(date, |e| e.min(date)));
            latest = Some(latest.map_or(date, |e| e.max(date)));
        }
    }
    let started = earliest
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|naive| Utc.from_utc_datetime(&naive));
    let day_end = latest
        .and_then(|date| date.and_hms_opt(23, 59, 59))
        .map(|naive| Utc.from_utc_datetime(&naive));
    let end = Some(day_end.map_or(modified, |end| end.min(modified)));
    let started = match (started, end) {
        (Some(start), Some(end)) => Some(start.min(end)),
        (start, end) => start.or(end),
    };
    (started, end)
}

proptest! {
    /// B083 (0.85.0): with at least one parseable token timestamp the
    /// activity window is exactly (min, max) of those stamps — usage-day
    /// keys, however adversarial, are ignored.
    #[test]
    fn token_event_times_define_the_activity_window(
        (first, last, mut day_keys) in (
            prop::option::of(stamp_text()),
            prop::option::of(stamp_text()),
            prop::collection::vec(day_key_text(), 0..=8),
        )
    ) {
        let stamps: Vec<DateTime<Utc>> = [first.as_deref(), last.as_deref()]
            .into_iter()
            .flatten()
            .filter_map(|text| DateTime::parse_from_rfc3339(text.trim()).ok())
            .map(|stamp| stamp.with_timezone(&Utc))
            .collect();
        prop_assume!(!stamps.is_empty(), "need at least one parseable stamp");
        let expected_start = *stamps.iter().min().expect("non-empty stamps");
        let expected_end = *stamps.iter().max().expect("non-empty stamps");
        // A day ending after "now" must not leak into the stamp-derived window.
        day_keys.push(day_key(2));
        let day_models = day_models_from(day_keys);
        let (_dir, path) = scratch_file();
        let (start, end) =
            file_activity_bounds(&path, &day_models, [first.as_deref(), last.as_deref()]);
        prop_assert_eq!((start, end), (Some(expected_start), Some(expected_end)));
    }

    /// B083 (0.85.0): without token timestamps the window comes from the
    /// usage-day keys and its end never passes the file's mtime, even when a
    /// day key ends later today or in the future.
    #[test]
    fn day_window_end_is_capped_at_file_mtime(
        (first, last, mut day_keys) in (
            prop::option::of(junk_stamp()),
            prop::option::of(junk_stamp()),
            prop::collection::vec(day_key_text(), 0..=8),
        )
    ) {
        // A day ending after "now" forces the mtime cap to bind.
        day_keys.push(day_key(2));
        let day_models = day_models_from(day_keys);
        let (_dir, path) = scratch_file();
        let modified = DateTime::<Utc>::from(
            std::fs::metadata(&path)
                .expect("file exists")
                .modified()
                .expect("mtime"),
        );
        let (start, end) =
            file_activity_bounds(&path, &day_models, [first.as_deref(), last.as_deref()]);
        prop_assert_eq!((start, end), day_branch_bounds(&day_models, modified));
    }
}
