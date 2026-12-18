//! Local Grok CLI session-token activity for Usage & Spend (upstream 0.54 #3085).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Days, Local, NaiveDate};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DailyBucket {
    pub day: String,
    pub total_tokens: u64,
    pub session_count: u32,
    pub models: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub session_count: u32,
    pub total_tokens: u64,
    pub daily: Vec<DailyBucket>,
}

pub fn summarize(lookback_days: u32) -> Summary {
    let root = grok_home().join("sessions");
    summarize_root(&root, lookback_days, Local::now())
}

fn grok_home() -> PathBuf {
    std::env::var("GROK_HOME")
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".grok")))
        .unwrap_or_else(|| PathBuf::from(".grok"))
}

fn summarize_root(root: &Path, lookback_days: u32, now: DateTime<Local>) -> Summary {
    let (first_day, last_day) = calendar_day_window(now, lookback_days);
    let mut session_count = 0u32;
    let mut total_tokens = 0u64;
    let mut daily_tokens: BTreeMap<String, u64> = BTreeMap::new();
    let mut daily_sessions: BTreeMap<String, u32> = BTreeMap::new();
    let mut daily_models: HashMap<String, HashMap<String, u32>> = HashMap::new();

    for session in session_dirs(root) {
        let turns: Vec<Turn> = usage_turns(&session, first_day)
            .unwrap_or_else(|| {
                signals_turn(&session, first_day, last_day)
                    .into_iter()
                    .collect()
            })
            .into_iter()
            .filter(|turn| (first_day..=last_day).contains(&turn.ended_at.date_naive()))
            .collect();
        if turns.is_empty() {
            continue;
        }
        session_count = session_count.saturating_add(1);
        let mut session_days = BTreeSet::new();
        for turn in turns {
            total_tokens = total_tokens.saturating_add(turn.tokens);
            let day = turn.ended_at.format("%Y-%m-%d").to_string();
            let day_total = daily_tokens.entry(day.clone()).or_default();
            *day_total = day_total.saturating_add(turn.tokens);
            for model in turn.models {
                *daily_models
                    .entry(day.clone())
                    .or_default()
                    .entry(model)
                    .or_default() += 1;
            }
            session_days.insert(day);
        }
        for day in session_days {
            let day_sessions = daily_sessions.entry(day).or_default();
            *day_sessions = day_sessions.saturating_add(1);
        }
    }

    let daily = daily_tokens
        .into_iter()
        .map(|(day, total_tokens)| {
            let mut models: Vec<_> = daily_models
                .remove(&day)
                .unwrap_or_default()
                .into_iter()
                .collect();
            models.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.0.cmp(&right.0)));
            DailyBucket {
                session_count: daily_sessions.get(&day).copied().unwrap_or(0),
                day,
                total_tokens,
                models: models.into_iter().map(|(model, _)| model).collect(),
            }
        })
        .collect();
    Summary {
        session_count,
        total_tokens,
        daily,
    }
}

/// Token activity attributed to one local instant.
struct Turn {
    ended_at: DateTime<Local>,
    tokens: u64,
    models: Vec<String>,
}

/// Session directories at `sessions/<encoded_cwd>/<session_id>/`. Their subtrees
/// (artifacts) are never walked, so nested files do not count as sessions.
fn session_dirs(root: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    child_dirs(root).flat_map(|cwd| child_dirs(&cwd))
}

fn child_dirs(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| !entry.file_name().to_string_lossy().starts_with('.'))
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
}

/// Every turn in `usage.json`, dated by its `endedAt`. `None` when the file is
/// missing, last written before the window, or holds no readable turn.
fn usage_turns(session: &Path, first_day: NaiveDate) -> Option<Vec<Turn>> {
    let path = session.join("usage.json");
    let modified: DateTime<Local> = fs::metadata(&path).ok()?.modified().ok()?.into();
    if modified.date_naive() < first_day {
        return None;
    }
    let json = serde_json::from_str::<Value>(&fs::read_to_string(&path).ok()?).ok()?;
    let records = json.get("turns")?.as_array()?;
    if !records.iter().all(Value::is_object) {
        return None;
    }
    let turns: Vec<Turn> = records.iter().filter_map(usage_turn).collect();
    (!turns.is_empty()).then_some(turns)
}

fn usage_turn(record: &Value) -> Option<Turn> {
    let ended_at = DateTime::parse_from_rfc3339(record.get("endedAt")?.as_str()?)
        .ok()?
        .with_timezone(&Local);
    let tokens = record.get("totalTokens").and_then(nonnegative_u64)?;
    let usage_models: Vec<&str> = record
        .get("modelUsage")
        .and_then(Value::as_object)
        .map(|models| models.keys().map(String::as_str).collect())
        .unwrap_or_default();
    let models = if usage_models.is_empty() {
        record
            .get("primaryModelId")
            .and_then(Value::as_str)
            .into_iter()
            .collect()
    } else {
        usage_models
    };
    Some(Turn {
        ended_at,
        tokens,
        models: models
            .into_iter()
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_string)
            .collect(),
    })
}

/// The session-level figure in `signals.json`, dated by the file's modification time.
fn signals_turn(session: &Path, first_day: NaiveDate, last_day: NaiveDate) -> Option<Turn> {
    let path = session.join("signals.json");
    let modified: DateTime<Local> = fs::metadata(&path).ok()?.modified().ok()?.into();
    if !(first_day..=last_day).contains(&modified.date_naive()) {
        return None;
    }
    let json = serde_json::from_str::<Value>(&fs::read_to_string(&path).ok()?).ok()?;
    let before = json
        .get("totalTokensBeforeCompaction")
        .and_then(nonnegative_u64)
        .unwrap_or(0);
    let context = json
        .get("contextTokensUsed")
        .and_then(nonnegative_u64)
        .unwrap_or(0);
    let models = json
        .get("primaryModelId")
        .and_then(Value::as_str)
        .into_iter()
        .chain(
            json.get("modelsUsed")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str),
        )
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .collect();
    Some(Turn {
        ended_at: modified,
        tokens: before.saturating_add(context),
        models,
    })
}

/// Inclusive local-date window covering `max(1, days)` days through today.
fn calendar_day_window(now: DateTime<Local>, days: u32) -> (NaiveDate, NaiveDate) {
    let today = now.date_naive();
    let first_day = today
        .checked_sub_days(Days::new(u64::from(days.saturating_sub(1))))
        .unwrap_or(NaiveDate::MIN);
    (first_day, today)
}

fn nonnegative_u64(value: &Value) -> Option<u64> {
    value
        .as_u64()
        .or_else(|| value.as_i64().and_then(|number| u64::try_from(number).ok()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn summarizes_signal_token_totals_by_local_day() {
        let root = tempfile::tempdir().unwrap();
        let session = root.path().join("cwd").join("session");
        fs::create_dir_all(&session).unwrap();
        fs::write(
            session.join("signals.json"),
            r#"{"totalTokensBeforeCompaction":100,"contextTokensUsed":25,"primaryModelId":"grok-4","modelsUsed":["grok-4-fast"]}"#,
        )
        .unwrap();
        let summary = summarize_root(root.path(), 30, Local::now());
        assert_eq!(summary.session_count, 1);
        assert_eq!(summary.total_tokens, 125);
        assert_eq!(summary.daily.len(), 1);
        assert_eq!(summary.daily[0].total_tokens, 125);
        assert_eq!(summary.daily[0].models, vec!["grok-4", "grok-4-fast"]);
    }

    fn write_signals_at(root: &Path, name: &str, tokens: u64, modified: DateTime<Local>) {
        let session = root.join("project").join(name);
        fs::create_dir_all(&session).unwrap();
        let path = session.join("signals.json");
        fs::write(
            &path,
            format!(r#"{{"totalTokensBeforeCompaction":{tokens},"contextTokensUsed":0}}"#),
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified.into())
            .unwrap();
    }

    fn local_at(today: NaiveDate, offset: i64, hour: u32) -> DateTime<Local> {
        let day = if offset >= 0 {
            today.checked_add_days(Days::new(offset.unsigned_abs()))
        } else {
            today.checked_sub_days(Days::new(offset.unsigned_abs()))
        }
        .unwrap();
        Local
            .from_local_datetime(&day.and_hms_opt(hour, 0, 0).unwrap())
            .earliest()
            .unwrap()
    }

    #[test]
    fn scan_totals_cover_only_the_advertised_local_calendar_days() {
        for days in [1u32, 7, 30] {
            let root = tempfile::tempdir().unwrap();
            let today = Local::now().date_naive();
            let now = local_at(today, 0, 11);
            let back = i64::from(days);
            write_signals_at(root.path(), "outside", 100, local_at(today, -back, 12));
            write_signals_at(root.path(), "first", 100, local_at(today, -(back - 1), 12));
            write_signals_at(root.path(), "today", 100, local_at(today, 0, 12));
            write_signals_at(root.path(), "tomorrow", 100, local_at(today, 1, 12));

            let summary = summarize_root(root.path(), days, now);
            assert_eq!(summary.session_count, 2, "days={days}");
            assert_eq!(summary.total_tokens, 200, "days={days}");
            let daily_total: u64 = summary.daily.iter().map(|d| d.total_tokens).sum();
            assert_eq!(daily_total, summary.total_tokens, "days={days}");
        }
    }

    fn fixture_now() -> DateTime<Local> {
        Local.timestamp_opt(1_787_079_600, 0).unwrap()
    }

    fn write_signals(path: &Path, tokens: u64, model: &str, modified: DateTime<Local>) {
        fs::write(
            path,
            format!(
                r#"{{"contextTokensUsed":{tokens},"totalTokensBeforeCompaction":0,"primaryModelId":"{model}","modelsUsed":["{model}"]}}"#
            ),
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(modified.into())
            .unwrap();
    }

    #[test]
    fn only_session_root_signals_contribute_to_local_usage() {
        let root = tempfile::tempdir().unwrap();
        let session = root.path().join("project").join("session");
        let nested = session.join("artifacts").join("nested-session");
        fs::create_dir_all(&nested).unwrap();
        let now = fixture_now();
        write_signals(&session.join("signals.json"), 100, "example-model", now);
        write_signals(&nested.join("signals.json"), 900, "artifact-model", now);
        for hidden in [
            root.path().join(".hidden-project").join("session"),
            root.path().join("project").join(".hidden-session"),
        ] {
            fs::create_dir_all(&hidden).unwrap();
            write_signals(&hidden.join("signals.json"), 700, "hidden-model", now);
        }
        fs::write(
            root.path().join("project").join("unrelated.txt"),
            "unrelated",
        )
        .unwrap();

        let summary = summarize_root(root.path(), 30, now);
        assert_eq!(summary.session_count, 1);
        assert_eq!(summary.total_tokens, 100);
        assert_eq!(
            summary.daily,
            vec![DailyBucket {
                day: now.format("%Y-%m-%d").to_string(),
                total_tokens: 100,
                session_count: 1,
                models: vec!["example-model".to_string()],
            }]
        );
    }

    fn write_usage(
        session: &Path,
        turns: &[(DateTime<Local>, u64, &str)],
        modified: DateTime<Local>,
    ) {
        let records: Vec<Value> = turns
            .iter()
            .enumerate()
            .map(|(index, (ended_at, tokens, model))| {
                serde_json::json!({
                    "turnNumber": index + 1,
                    "endedAt": ended_at
                        .with_timezone(&chrono::Utc)
                        .format("%Y-%m-%dT%H:%M:%S%.3f176+00:00")
                        .to_string(),
                    "totalTokens": tokens,
                    "costUsdTicks": 10_000_000_000u64,
                    "primaryModelId": model,
                    "modelUsage": { *model: { "totalTokens": tokens, "costUsdTicks": 10_000_000_000u64 } },
                })
            })
            .collect();
        let path = session.join("usage.json");
        fs::write(
            &path,
            serde_json::json!({ "sessionId": "session-a", "turns": records }).to_string(),
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified.into())
            .unwrap();
    }

    fn session_a(root: &Path) -> PathBuf {
        let session = root.join("project").join("session-a");
        fs::create_dir_all(&session).unwrap();
        session
    }

    #[test]
    fn usage_file_turns_count_tokens_the_signals_file_has_compacted_away() {
        let root = tempfile::tempdir().unwrap();
        let session = session_a(root.path());
        let now = fixture_now();
        write_signals(
            &session.join("signals.json"),
            100,
            "grok-fixture-primary",
            now,
        );
        write_usage(
            &session,
            &[
                (now, 4000, "grok-fixture-primary"),
                (now, 1000, "grok-fixture-secondary"),
            ],
            now,
        );

        let summary = summarize_root(root.path(), 7, now);
        assert_eq!(summary.session_count, 1);
        assert_eq!(summary.total_tokens, 5000);
        assert_eq!(
            summary
                .daily
                .iter()
                .map(|d| d.session_count)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!(
            summary.daily[0].models,
            vec!["grok-fixture-primary", "grok-fixture-secondary"]
        );
    }

    #[test]
    fn usage_file_turns_land_on_the_day_they_ended_and_respect_the_window() {
        let root = tempfile::tempdir().unwrap();
        let session = session_a(root.path());
        let day = fixture_now().date_naive();
        let now = local_at(day, 0, 12);
        write_usage(
            &session,
            &[
                (local_at(day, -7, 12), 9000, "grok-fixture-secondary"),
                (local_at(day, -1, 12), 300, "grok-fixture-primary"),
                (now, 200, "grok-fixture-primary"),
            ],
            now,
        );

        let summary = summarize_root(root.path(), 7, now);
        assert_eq!(summary.total_tokens, 500);
        assert_eq!(
            summary
                .daily
                .iter()
                .map(|d| d.total_tokens)
                .collect::<Vec<_>>(),
            vec![300, 200]
        );
        assert_eq!(
            summary
                .daily
                .iter()
                .map(|d| d.session_count)
                .collect::<Vec<_>>(),
            vec![1, 1]
        );
        assert_eq!(summary.session_count, 1);
        assert!(
            summary
                .daily
                .iter()
                .all(|d| !d.models.iter().any(|m| m == "grok-fixture-secondary"))
        );
    }

    #[test]
    fn completed_turns_outside_the_window_do_not_count_a_fresh_signals_snapshot_again() {
        let root = tempfile::tempdir().unwrap();
        let session = session_a(root.path());
        let now = fixture_now();
        write_signals(&session.join("signals.json"), 100, "grok-test", now);
        write_usage(&session, &[(now - Days::new(7), 5000, "grok-test")], now);

        let summary = summarize_root(root.path(), 7, now);
        assert_eq!(summary.total_tokens, 0);
        assert_eq!(summary.session_count, 0);
        assert!(summary.daily.is_empty());
    }

    #[test]
    fn unusable_usage_file_falls_back_to_the_signals_file() {
        for contents in [
            "not json",
            r#"{"session":{}}"#,
            r#"{"turns":[]}"#,
            r#"{"turns":[{"totalTokens":5}]}"#,
        ] {
            let root = tempfile::tempdir().unwrap();
            let session = session_a(root.path());
            let now = fixture_now();
            write_signals(
                &session.join("signals.json"),
                100,
                "grok-fixture-primary",
                now,
            );
            fs::write(session.join("usage.json"), contents).unwrap();

            let summary = summarize_root(root.path(), 7, now);
            assert_eq!(summary.session_count, 1, "{contents}");
            assert_eq!(summary.total_tokens, 100, "{contents}");
        }
    }

    #[test]
    fn calendar_day_window_covers_the_requested_local_dates() {
        let now = local_at(Local::now().date_naive(), 0, 11);
        let today = now.date_naive();
        let (first_day, last_day) = calendar_day_window(now, 7);
        assert_eq!(first_day, today - Days::new(6));
        assert_eq!(last_day, today);
        let (zero_first_day, zero_last_day) = calendar_day_window(now, 0);
        assert_eq!((zero_first_day, zero_last_day), (today, today));
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// First day of the generated windows: 2024-01-01.
    fn base_day() -> NaiveDate {
        NaiveDate::from_ymd_opt(2024, 1, 1).expect("valid base day")
    }

    fn shift_day(day: NaiveDate, offset: i64) -> NaiveDate {
        if offset >= 0 {
            day.checked_add_days(Days::new(offset.unsigned_abs()))
        } else {
            day.checked_sub_days(Days::new(offset.unsigned_abs()))
        }
        .expect("generated day stays in range")
    }

    /// Writes `signals.json` into `<root>/project/session` and backdates its
    /// modification time to `modified`.
    fn write_signals_session(
        root: &Path,
        before: u64,
        context: u64,
        modified: DateTime<Local>,
    ) -> PathBuf {
        let session = root.join("project").join("session");
        fs::create_dir_all(&session).expect("create session dir");
        let path = session.join("signals.json");
        fs::write(
            &path,
            format!(
                r#"{{"totalTokensBeforeCompaction":{before},"contextTokensUsed":{context},"primaryModelId":"prop-model-a","modelsUsed":["prop-model-b"]}}"#
            ),
        )
        .expect("write signals.json");
        fs::File::options()
            .write(true)
            .open(&path)
            .expect("open signals.json")
            .set_modified(modified.into())
            .expect("set signals.json mtime");
        session
    }

    proptest! {
        /// B062 (0.85.0): Grok local token totals read `signals.json` only when
        /// its modification date falls inside the lookback window, so a
        /// session file outside `first_day..=last_day` yields no turn and one
        /// inside yields the summed token figure dated by that modification.
        #[test]
        fn signals_turn_honors_the_day_window(
            first_offset in 0i64..=365,
            span_days in 0i64..=60,
            mtime_offset in -25i64..=85,
            secs_of_day in 0u32..86_400,
            before in any::<u64>(),
            context in any::<u64>(),
        ) {
            let first_day = shift_day(base_day(), first_offset);
            let last_day = shift_day(first_day, span_days);
            // Build the instant in UTC, then read its local calendar day: the
            // window check runs on `modified.date_naive()` in local time.
            let mtime_naive = shift_day(first_day, mtime_offset)
                .and_hms_opt(
                    secs_of_day / 3600,
                    (secs_of_day / 60) % 60,
                    secs_of_day % 60,
                )
                .expect("valid time of day");
            let mtime_utc = mtime_naive.and_utc();
            let mtime_local = mtime_utc.with_timezone(&Local);
            let mtime_day = mtime_local.date_naive();

            let root = tempfile::tempdir().expect("tempdir");
            let session = write_signals_session(
                root.path(),
                before,
                context,
                mtime_local,
            );

            let in_window = (first_day..=last_day).contains(&mtime_day);
            match signals_turn(&session, first_day, last_day) {
                Some(turn) => {
                    prop_assert!(
                        in_window,
                        "turn returned for mtime day {mtime_day} outside {first_day}..={last_day}"
                    );
                    prop_assert_eq!(turn.tokens, before.saturating_add(context));
                    prop_assert_eq!(turn.ended_at.date_naive(), mtime_day);
                    prop_assert_eq!(
                        turn.models,
                        vec!["prop-model-a".to_string(), "prop-model-b".to_string()]
                    );
                }
                None => {
                    prop_assert!(
                        !in_window,
                        "turn missing for mtime day {mtime_day} inside {first_day}..={last_day}"
                    );
                }
            }
        }
    }
}
