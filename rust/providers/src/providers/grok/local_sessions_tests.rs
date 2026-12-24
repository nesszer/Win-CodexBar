use super::*;
use crate::spend_contract::{CostCoverageCounts, CustomPricing, LocalHistoryCoverage};
use chrono::{SecondsFormat, TimeZone};

fn fixture_now() -> DateTime<Local> {
    Local.timestamp_opt(1_787_079_600, 0).unwrap()
}

fn timestamp_utc(time: DateTime<Local>) -> String {
    time.with_timezone(&chrono::Utc)
        .to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn write_file_at(path: &Path, contents: &str, modified: DateTime<Local>) {
    fs::write(path, contents).unwrap();
    fs::File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified.into())
        .unwrap();
}

fn write_signals(path: &Path, tokens: u64, model: &str, modified: DateTime<Local>) {
    write_file_at(
        path,
        &format!(
            r#"{{"contextTokensUsed":{tokens},"totalTokensBeforeCompaction":0,"primaryModelId":"{model}","modelsUsed":["{model}"]}}"#
        ),
        modified,
    );
}

fn session_a(root: &Path) -> PathBuf {
    let session = root.join("sessions").join("project").join("session-a");
    fs::create_dir_all(&session).unwrap();
    session
}

#[test]
fn summarizes_signal_token_totals_by_local_day() {
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("sessions").join("cwd").join("session");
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

#[test]
fn an_unreadable_root_is_partial_and_a_missing_one_is_not() {
    let root = tempfile::tempdir().unwrap();
    let missing = summarize_root(&root.path().join("absent"), 30, Local::now()).history();
    assert_eq!(missing.coverage, LocalHistoryCoverage::Unavailable);
    // A NUL in the path fails the metadata read with something other than "not found".
    let unreadable = summarize_root(Path::new("bad\0home"), 30, Local::now()).history();
    assert_eq!(unreadable.coverage, LocalHistoryCoverage::Partial);
    assert!(unreadable.published_tokens().is_none());
}

fn write_signals_at(root: &Path, name: &str, tokens: u64, modified: DateTime<Local>) {
    let session = root.join("sessions").join("project").join(name);
    fs::create_dir_all(&session).unwrap();
    write_file_at(
        &session.join("signals.json"),
        &format!(r#"{{"totalTokensBeforeCompaction":{tokens},"contextTokensUsed":0}}"#),
        modified,
    );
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

#[test]
fn only_session_root_signals_contribute_to_local_usage() {
    let root = tempfile::tempdir().unwrap();
    let session = root.path().join("sessions").join("project").join("session");
    let nested = session.join("artifacts").join("nested-session");
    fs::create_dir_all(&nested).unwrap();
    let now = fixture_now();
    write_signals(&session.join("signals.json"), 100, "example-model", now);
    write_signals(&nested.join("signals.json"), 900, "artifact-model", now);
    for hidden in [
        root.path()
            .join("sessions")
            .join(".hidden-project")
            .join("session"),
        root.path()
            .join("sessions")
            .join("project")
            .join(".hidden-session"),
    ] {
        fs::create_dir_all(&hidden).unwrap();
        write_signals(&hidden.join("signals.json"), 700, "hidden-model", now);
    }
    fs::write(
        root.path()
            .join("sessions")
            .join("project")
            .join("unrelated.txt"),
        "unrelated",
    )
    .unwrap();

    let summary = summarize_root(root.path(), 30, now);
    assert_eq!(summary.session_count, 1);
    assert_eq!(summary.total_tokens, 100);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert_eq!(
        summary.daily,
        vec![DailyBucket {
            day: now.format("%Y-%m-%d").to_string(),
            total_tokens: 100,
            session_count: 1,
            models: vec!["example-model".to_string()],
            cost_usd: None,
            unpriced_count: 1,
        }]
    );
}

fn write_usage(session: &Path, turns: &[(DateTime<Local>, u64, &str)], modified: DateTime<Local>) {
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
    write_file_at(
        &path,
        &serde_json::json!({ "sessionId": "session-a", "turns": records }).to_string(),
        modified,
    );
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
    assert_eq!(summary.daily[0].cost_usd, None);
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
    assert!(summary.daily.iter().all(|d| d.cost_usd.is_none()));
    let history = summary.history();
    assert_eq!(history.total_usd(), None);
    assert_eq!(history.published_tokens(), Some(500));
    assert_eq!(history.coverage, LocalHistoryCoverage::Complete);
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
    assert_eq!(summary.coverage, LocalHistoryCoverage::Unavailable);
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
        write_file_at(&session.join("usage.json"), contents, now);

        let summary = summarize_root(root.path(), 7, now);
        assert_eq!(summary.session_count, 1, "{contents}");
        assert_eq!(summary.total_tokens, 100, "{contents}");
        let expected = if contents == r#"{"turns":[]}"# {
            LocalHistoryCoverage::Complete
        } else {
            LocalHistoryCoverage::Partial
        };
        assert_eq!(summary.coverage, expected, "{contents}");
    }
}

#[test]
fn agent_host_model_rows_include_distinct_legacy_history_and_ignore_migrated_copies() {
    let home = tempfile::tempdir().unwrap();
    let modern = home
        .path()
        .join("agent-host")
        .join("sessions")
        .join("example");
    let old = home.path().join("sessions").join("project").join("example");
    fs::create_dir_all(&modern).unwrap();
    fs::create_dir_all(&old).unwrap();
    let now = Local::now();
    let timestamp = timestamp_utc(now);
    let usage = format!(
        r#"{{"turns":[{{"endedAt":"{timestamp}","totalTokens":5,"primaryModelId":"grok-4.7"}},
          {{"endedAt":"{timestamp}","modelUsage":{{
            "grok-4.7":{{"inputTokens":125000,"cachedReadTokens":0,"outputTokens":0}}}}}}]}}"#
    );
    write_file_at(&modern.join("usage.json"), &usage, now);
    let legacy = format!(
        r#"{{"turns":[{{"endedAt":"{timestamp}","totalTokens":5,"primaryModelId":"grok-4.7",
          "inputTokens":5,"outputTokens":0,"cachedReadTokens":0}},{{"endedAt":"{timestamp}","totalTokens":10}}]}}"#
    );
    write_file_at(&old.join("usage.json"), &legacy, now);

    let summary = summarize_root(home.path(), 30, now);
    assert_eq!(summary.total_tokens, 125_015);
    let cost = summary
        .daily
        .first()
        .and_then(|bucket| bucket.cost_usd)
        .unwrap();
    assert!(abs_diff(cost, 0.25001) < 1e-9);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    assert!(!summary.lower_bound);
    assert_eq!(summary.session_count, 1);
    assert_eq!(summary.daily[0].unpriced_count, 1);
}

#[test]
fn unchanged_turns_reuse_the_scan_budget_and_pricing_changes_invalidate_cached_costs() {
    let home = tempfile::tempdir().unwrap();
    let session = home.path().join("sessions").join("project").join("session");
    fs::create_dir_all(&session).unwrap();
    let now = Local::now();
    let url = session.join("usage.json");
    let timestamp = timestamp_utc(now);
    let turn = format!(
        r#"{{"endedAt":"{timestamp}","primaryModelId":"grok-4.7-build","totalTokens":1000000,
         "inputTokens":1000000,"cachedReadTokens":400000,"outputTokens":0,"modelCalls":1}}"#
    );
    write_file_at(&url, &format!(r#"{{"turns":[{turn}]}}"#), now);
    let standard = summarize_root(home.path(), 30, now);
    let standard_cost = standard.daily[0].cost_usd.unwrap();
    assert!(abs_diff(standard_cost, 2.8) < 1e-9);
    let cached = summarize_with_pricing(home.path(), 30, now, &CustomPricing::default(), 0);
    assert_eq!(cached.daily, standard.daily);
    let prices = CustomPricing::parse(br#"{"xai/grok-4.7":{"input":2,"cacheRead":0.5}}"#);
    let repriced = summarize_with_pricing(home.path(), 30, now, &prices, MAX_PASS_BYTES);
    let repriced_cost = repriced.daily[0].cost_usd.unwrap();
    assert!(abs_diff(repriced_cost, 1.4) < 1e-9);
    write_file_at(&url, &format!(r#"{{"turns":[{turn},{turn}]}}"#), now);
    write_signals(&session.join("signals.json"), 800, "grok-4.7", now);
    let changed = summarize_with_pricing(home.path(), 30, now, &prices, 150);
    assert_eq!(changed.coverage, LocalHistoryCoverage::Partial);
    assert!(changed.daily.is_empty());
    assert_eq!(changed.total_tokens, 0);
    let skipped = changed.history();
    assert_eq!(skipped.coverage, LocalHistoryCoverage::Partial);
    assert_eq!(skipped.published_tokens(), None);
    assert_eq!(skipped.total_usd(), None);
    assert!(!skipped.lower_bound);
    assert_eq!(summarize_root(home.path(), 30, now).total_tokens, 2_000_000);
}

#[test]
fn incomplete_cli_usage_marks_priced_totals_as_a_lower_bound() {
    let home = tempfile::tempdir().unwrap();
    let session = home.path().join("sessions").join("project").join("session");
    fs::create_dir_all(&session).unwrap();
    let now = Local::now();
    let timestamp = timestamp_utc(now);
    let usage = format!(
        r#"{{"turns":[{{"endedAt":"{timestamp}","usageIsIncomplete":true,"primaryModelId":"grok-4.7",
          "totalTokens":125000,"inputTokens":125000,"cachedReadTokens":0,"outputTokens":0}}]}}"#
    );
    write_file_at(&session.join("usage.json"), &usage, now);
    let summary = summarize_root(home.path(), 30, now);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Partial);
    assert!(summary.lower_bound);
    assert_eq!(summary.total_tokens, 125_000);
    let cost = summary
        .daily
        .first()
        .and_then(|bucket| bucket.cost_usd)
        .unwrap();
    assert!(abs_diff(cost, 0.25) < 1e-9);
    let history = summary.history();
    assert_eq!(history.coverage, LocalHistoryCoverage::Partial);
    assert!(history.lower_bound);
    assert_eq!(history.published_tokens(), Some(125_000));
    assert_eq!(history.total_usd(), None);
}

#[test]
fn public_prices_account_for_cache_and_reasoning_without_reusing_discounted_ticks() {
    let home = tempfile::tempdir().unwrap();
    let session = home
        .path()
        .join("sessions")
        .join("project")
        .join("session-a");
    fs::create_dir_all(&session).unwrap();
    let now = fixture_now();
    let yesterday = now - Days::new(1);
    let timestamp = timestamp_utc(now);
    let prior = timestamp_utc(yesterday);
    let usage = format!(
        r#"{{"session":{{"costUsdTicks":1250000000}},"turns":[
          {{"endedAt":"{prior}","primaryModelId":"grok-4.7","totalTokens":0,
           "inputTokens":0,"cachedReadTokens":0,"outputTokens":0}},
          {{"endedAt":"{timestamp}","totalTokens":1050000,"costUsdTicks":3400000000,
           "inputTokens":1000000,"cachedReadTokens":900000,"outputTokens":50000,
           "reasoningTokens":40000,"modelCalls":1,"modelUsage":{{"grok-4.7-build":{{"costUsdTicks":3400000000}}}}}},
          {{"endedAt":"{timestamp}","totalTokens":10,"primaryModelId":"grok-4.7",
           "inputTokens":10,"cachedReadTokens":11,"outputTokens":0}},
          {{"endedAt":"{timestamp}","totalTokens":10,"primaryModelId":"grok-4.7",
           "inputTokens":10,"cachedReadTokens":true,"outputTokens":0}},
          {{"endedAt":"{timestamp}","totalTokens":10,"primaryModelId":"grok-fixture",
           "inputTokens":10,"cachedReadTokens":0,"outputTokens":0,"costUsdTicks":10000000000}},
          {{"endedAt":"{timestamp}","totalTokens":10,"primaryModelId":"grok-4.7","costUsdTicks":0}}
        ]}}"#
    );
    write_file_at(&session.join("usage.json"), &usage, now);
    let summary = summarize_root(home.path(), 7, now);
    assert_eq!(summary.total_tokens, 1_050_040);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Complete);
    // Long context: 100k fresh input ($0.40), 900k cached ($0.90), 50k output ($0.60).
    let today_cost = summary
        .daily
        .iter()
        .find(|bucket| bucket.total_tokens == 1_050_040)
        .and_then(|bucket| bucket.cost_usd)
        .unwrap();
    assert!(abs_diff(today_cost, 1.90) < 1e-9);
    assert_eq!(
        summary.daily.first().and_then(|bucket| bucket.cost_usd),
        Some(0.0)
    );
    let known = summary.cost_estimate.known_subtotal_usd.unwrap();
    assert!(abs_diff(known, 1.90) < 1e-9);
    assert_eq!(
        summary.cost_estimate.coverage,
        CostCoverageCounts {
            estimated: 2,
            unpriced: 4,
            ..CostCoverageCounts::default()
        }
    );
    assert_eq!(summary.history().published_tokens(), Some(1_050_040));
    assert_eq!(summary.history().total_usd(), None);
}

#[test]
fn mixed_models_apply_long_context_only_to_single_calls_and_skip_incomplete_splits() {
    let home = tempfile::tempdir().unwrap();
    let session = home.path().join("sessions").join("project").join("session");
    fs::create_dir_all(&session).unwrap();
    let now = Local::now();
    let timestamp = timestamp_utc(now);
    let usage = format!(
        r#"{{"turns":[
          {{"endedAt":"{timestamp}","totalTokens":400000,"modelUsage":{{
            "grok-4.7-build":{{"inputTokens":200000,"cachedReadTokens":0,"outputTokens":0,
              "modelCalls":1,"totalTokens":200000}},
            "grok-4.5":{{"inputTokens":200000,"cachedReadTokens":200000,"outputTokens":0,
              "modelCalls":1,"totalTokens":200000}}}}}},
          {{"endedAt":"{timestamp}","totalTokens":200000,"inputTokens":200000,"outputTokens":0,
           "cachedReadTokens":0,"modelUsage":{{"grok-4.7":{{"inputTokens":200000,"cachedReadTokens":0,
             "outputTokens":0,"modelCalls":1}}}}}},
          {{"endedAt":"{timestamp}","modelCalls":1,"modelUsage":{{
            "grok-4.7":{{"inputTokens":200000,"cachedReadTokens":0,"outputTokens":0}}}}}},
          {{"endedAt":"{timestamp}","totalTokens":200000,"primaryModelId":"grok-4.7",
           "inputTokens":200000,"cachedReadTokens":0,"outputTokens":0,"modelCalls":2}},
          {{"endedAt":"{timestamp}","totalTokens":10,"modelUsage":{{"grok-4.7":{{}},"grok-4.5":{{}}}}}}
        ]}}"#
    );
    write_file_at(&session.join("usage.json"), &usage, now);
    let summary = summarize_root(home.path(), 30, now);
    assert_eq!(summary.total_tokens, 1_000_010);
    assert_eq!(summary.session_count, 1);
    assert_eq!(summary.daily.len(), 1);
    let cost = summary.daily[0].cost_usd.unwrap();
    assert!(abs_diff(cost, 2.52) < 1e-9);
    assert_eq!(summary.daily[0].unpriced_count, 2);
    assert_eq!(
        summary.cost_estimate.coverage,
        CostCoverageCounts {
            estimated: 3,
            unpriced: 2,
            ..CostCoverageCounts::default()
        }
    );
}

#[test]
fn empty_homes_are_unavailable_and_a_partial_empty_scan_stays_partial() {
    let missing = tempfile::tempdir().unwrap();
    let now = fixture_now();
    let summary = summarize_root(&missing.path().join("absent"), 7, now);
    assert_eq!(summary.total_tokens, 0);
    assert!(summary.daily.is_empty());
    assert_eq!(summary.coverage, LocalHistoryCoverage::Unavailable);
    let history = summary.history();
    assert_eq!(history.published_tokens(), None);
    assert_eq!(history.total_usd(), None);

    let empty = tempfile::tempdir().unwrap();
    fs::create_dir_all(empty.path().join("sessions")).unwrap();
    let summary = summarize_root(empty.path(), 7, now);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Unavailable);

    let skipped = tempfile::tempdir().unwrap();
    let session = skipped
        .path()
        .join("sessions")
        .join("project")
        .join("session");
    fs::create_dir_all(&session).unwrap();
    write_file_at(&session.join("usage.json"), r#"{"turns":[]}"#, now);
    let summary = summarize_with_pricing(skipped.path(), 7, now, &CustomPricing::default(), 0);
    assert!(summary.daily.is_empty());
    assert_eq!(summary.total_tokens, 0);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Partial);
    assert!(!summary.lower_bound);
    let history = summary.history();
    assert_eq!(history.published_tokens(), None);
    assert_eq!(history.total_usd(), None);
}

#[test]
fn linked_subagent_work_already_folded_into_a_parent_is_counted_once() {
    let home = tempfile::tempdir().unwrap();
    let parent = home.path().join("sessions").join("project").join("parent");
    let child = home.path().join("sessions").join("project").join("child");
    fs::create_dir_all(&parent).unwrap();
    fs::create_dir_all(&child).unwrap();
    let today = Local::now().date_naive();
    let now = local_midnight(today, Local::now());
    write_file_at(
        &child.join("summary.json"),
        r#"{"session_kind":"subagent_fork","parent_session_id":"parent"}"#,
        now,
    );
    write_usage(&parent, &[(now, 400, "grok-4.7")], now);
    let usage = format!(
        r#"{{"turns":[
          {{"endedAt":"{}","totalTokens":100,"primaryModelId":"grok-4.7",
           "inputTokens":100,"cachedReadTokens":0,"outputTokens":0}},
          {{"endedAt":"{}","totalTokens":20,"primaryModelId":"grok-4.7"}}
        ]}}"#,
        timestamp_utc(now - chrono::Duration::seconds(10)),
        timestamp_utc(now + chrono::Duration::seconds(10)),
    );
    write_file_at(&child.join("usage.json"), &usage, now);

    let summary = summarize_root(home.path(), 30, now);
    assert_eq!(summary.total_tokens, 420);
    assert_eq!(summary.coverage, LocalHistoryCoverage::Partial);
    let child_cost = summary
        .daily
        .first()
        .and_then(|bucket| bucket.cost_usd)
        .unwrap();
    assert!(abs_diff(child_cost, 0.0002) < 1e-9);
    let today_summary = summarize_root(home.path(), 1, now);
    assert_eq!(today_summary.daily, summary.daily);

    let tomorrow = local_at(today, 1, 0);
    write_usage(&parent, &[(tomorrow, 400, "grok-4.7")], tomorrow);
    let resumed = summarize_root(home.path(), 30, tomorrow);
    assert_eq!(
        resumed
            .daily
            .iter()
            .map(|bucket| bucket.total_tokens)
            .collect::<Vec<_>>(),
        vec![100, 20, 400]
    );

    write_usage(&parent, &[(now, 20, "grok-4.7")], now);
    let separate = summarize_root(home.path(), 30, now);
    assert_eq!(separate.total_tokens, 140);
    assert_eq!(separate.coverage, LocalHistoryCoverage::Complete);

    write_usage(
        &parent,
        &[
            (now, 20, "grok-4.7"),
            (now + chrono::Duration::seconds(2), 400, "grok-4.7"),
        ],
        now,
    );
    assert_eq!(
        summarize_root(home.path(), 30, now).coverage,
        LocalHistoryCoverage::Partial
    );

    let later = now + chrono::Duration::seconds(30);
    write_usage(&parent, &[(later, 100, "grok-4.5")], later);
    assert_eq!(
        summarize_root(home.path(), 30, now).coverage,
        LocalHistoryCoverage::Complete
    );
    // Same size as the rewrite above, so only a newer modified time shows the
    // change on Windows, where the file keeps its creation time.
    let rewritten = later + chrono::Duration::seconds(1);
    write_usage(&parent, &[(later, 100, "grok-4.7")], rewritten);
    assert_eq!(summarize_root(home.path(), 30, now).total_tokens, 120);

    fs::remove_file(parent.join("usage.json")).unwrap();
    write_signals(&parent.join("signals.json"), 50, "grok-4.7", later);
    assert_eq!(summarize_root(home.path(), 30, now).total_tokens, 170);
    fs::remove_dir_all(&parent).unwrap();
    assert_eq!(summarize_root(home.path(), 30, now).total_tokens, 120);
}

#[test]
fn priced_ancestor_covers_nested_subagent_cost() {
    let home = tempfile::tempdir().unwrap();
    let today = Local::now().date_naive();
    let now = local_midnight(today, Local::now());
    for (id, parent, tokens) in [
        ("root", "", 100_000u64),
        ("middle", "root", 50_000),
        ("leaf", "middle", 10_000),
    ] {
        let directory = home.path().join("sessions").join("project").join(id);
        fs::create_dir_all(&directory).unwrap();
        if !parent.is_empty() {
            write_file_at(
                &directory.join("summary.json"),
                &format!(r#"{{"session_kind":"subagent_fork","parent_session_id":"{parent}"}}"#),
                now,
            );
        }
        if id == "middle" {
            write_usage(&directory, &[(now, tokens, "grok-4.7")], now);
            continue;
        }
        let end = if id == "root" {
            now + chrono::Duration::seconds(10)
        } else {
            now - chrono::Duration::seconds(10)
        };
        let usage = format!(
            r#"{{"turns":[{{"endedAt":"{}","primaryModelId":"grok-4.7","totalTokens":{tokens},
              "inputTokens":{tokens},"cachedReadTokens":0,"outputTokens":0}}]}}"#,
            timestamp_utc(end)
        );
        write_file_at(&directory.join("usage.json"), &usage, now);
    }
    let summary = summarize_root(home.path(), 30, now);
    assert_eq!(summary.total_tokens, 100_000);
    assert_eq!(summary.cost_estimate.coverage.estimated, 1);
    let cost = summary
        .daily
        .first()
        .and_then(|bucket| bucket.cost_usd)
        .unwrap();
    assert!(abs_diff(cost, 0.20) < 1e-9);

    let root = home.path().join("sessions").join("project").join("root");
    write_usage(
        &root,
        &[(now + chrono::Duration::seconds(10), 100_000, "grok-4.7")],
        now + chrono::Duration::seconds(1),
    );
    let fallback = summarize_root(home.path(), 30, now);
    assert_eq!(fallback.total_tokens, 100_000);
    let partial_cost = fallback
        .daily
        .first()
        .and_then(|bucket| bucket.cost_usd)
        .unwrap();
    assert!(abs_diff(partial_cost, 0.02) < 1e-9);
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

fn abs_diff(left: f64, right: f64) -> f64 {
    (left - right).abs()
}

#[cfg(test)]
mod properties {
    use super::super::*;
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
            before in 0u64..=(i64::MAX as u64),
            context in 0u64..=(i64::MAX as u64),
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
            // Upstream's Int counters reject a sum past Int.max, so the turn is dropped.
            let total = before
                .checked_add(context)
                .filter(|total| *total <= i64::MAX as u64);
            match signals_turn(&session, first_day, last_day) {
                Some(turn) => {
                    prop_assert!(
                        in_window,
                        "turn returned for mtime day {mtime_day} outside {first_day}..={last_day}"
                    );
                    prop_assert_eq!(turn.tokens, total.expect("overflowing sum yields no turn"));
                    prop_assert_eq!(turn.ended_at.date_naive(), mtime_day);
                    prop_assert_eq!(
                        turn.models,
                        vec!["prop-model-a".to_string(), "prop-model-b".to_string()]
                    );
                }
                None => {
                    prop_assert!(
                        !in_window || total.is_none(),
                        "turn missing for mtime day {mtime_day} inside {first_day}..={last_day}"
                    );
                }
            }
        }
    }
}
