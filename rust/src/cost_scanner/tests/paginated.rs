use super::*;
use chrono::{DateTime, Duration, Local, Utc};
use std::io::Write;
use std::path::{Path, PathBuf};

fn write_codex_paginated_subagent_fixture(
    sessions_root: &Path,
    name: &str,
    session_id: &str,
    base: DateTime<Utc>,
) -> PathBuf {
    let day = base.with_timezone(&Local).date_naive();
    let day_dir = partition_dir(sessions_root, day);
    std::fs::create_dir_all(&day_dir).unwrap();
    let path = day_dir.join(name);
    // Desktop v2 aliases session_id to the parent, while id identifies the
    // child. Its paginated token counters start at the child's own usage.
    let metadata = serde_json::json!({
        "type": "session_meta",
        "timestamp": base.to_rfc3339(),
        "payload": {
            "id": session_id,
            "session_id": "parent-id",
            "forked_from_id": "parent-id",
            "parent_thread_id": "parent-id",
            "source": {"subagent": {"thread_spawn": {
                "parent_thread_id": "parent-id", "depth": 1
            }}},
            "thread_source": "subagent",
            "history_mode": "paginated",
            "subagent_history_start_ordinal": 42,
            "multi_agent_version": "v2"
        }
    });
    let mut body = format!("{metadata}\n");
    let mut previous = [0, 0, 0];
    for (index, totals) in [[41_505, 19_328, 132], [42_005, 19_528, 142]]
        .into_iter()
        .enumerate()
    {
        let row = serde_json::json!({
            "type": "event_msg",
            "ordinal": 53 + index,
            "timestamp": (base + Duration::seconds(
                i64::try_from(index).expect("fixture index fits i64") + 1
            )).to_rfc3339(),
            "payload": {
                "type": "token_count",
                "info": {
                    "model": "gpt-5",
                    "total_token_usage": {
                        "input_tokens": totals[0],
                        "cached_input_tokens": totals[1],
                        "output_tokens": totals[2]
                    },
                    "last_token_usage": {
                        "input_tokens": totals[0] - previous[0],
                        "cached_input_tokens": totals[1] - previous[1],
                        "output_tokens": totals[2] - previous[2]
                    }
                }
            }
        });
        body.push_str(&format!("{row}\n"));
        previous = totals;
    }
    std::fs::write(&path, body).unwrap();
    path
}

fn write_codex_paginated_continuation_fixture(
    sessions_root: &Path,
    name: &str,
    session_id: &str,
    parent_id: &str,
    history_base_thread_id: &str,
    base: DateTime<Utc>,
) -> PathBuf {
    let day = base.with_timezone(&Local).date_naive();
    let day_dir = partition_dir(sessions_root, day);
    std::fs::create_dir_all(&day_dir).unwrap();
    let path = day_dir.join(name);
    let metadata = serde_json::json!({
        "type": "session_meta",
        "timestamp": base.to_rfc3339(),
        "payload": {
            "id": session_id,
            "session_id": session_id,
            "forked_from_id": parent_id,
            "history_mode": "paginated",
            "history_base": {"thread_id": history_base_thread_id}
        }
    });
    let pages = [
        (
            [740_012_153, 725_510_144, 1_564_472],
            [188_393, 188_288, 1_616],
        ),
        (
            [757_818_385, 742_942_720, 1_616_068],
            [138_824, 136_192, 1_200],
        ),
    ];
    let mut body = format!("{metadata}\n");
    for (index, (total, last)) in pages.into_iter().enumerate() {
        let row = serde_json::json!({
            "type": "event_msg",
            "timestamp": (base + Duration::seconds(i64::try_from(index + 1).unwrap())).to_rfc3339(),
            "payload": {
                "type": "token_count",
                "info": {
                    "model": "gpt-5",
                    "total_token_usage": {
                        "input_tokens": total[0],
                        "cached_input_tokens": total[1],
                        "output_tokens": total[2]
                    },
                    "last_token_usage": {
                        "input_tokens": last[0],
                        "cached_input_tokens": last[1],
                        "output_tokens": last[2]
                    }
                }
            }
        });
        body.push_str(&format!("{row}\n"));
    }
    std::fs::write(&path, body).unwrap();
    path
}

#[test]
fn paginated_continuation_raises_inherited_baseline_from_total_last() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_codex_fork_session_fixture(
        &sessions,
        "ancestor.jsonl",
        "original-ancestor",
        None,
        base,
        base,
        &[1_539_046],
    );
    let continuation = write_codex_paginated_continuation_fixture(
        &sessions,
        "continuation.jsonl",
        "thread-session",
        "original-ancestor",
        "thread-session",
        base + Duration::seconds(10),
    );
    let mut options = CostScanOptions::app_driven();
    options.prefer_newest_codex_sessions_first = false;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(summary.input_tokens, 19_533_671);
    assert_eq!(summary.cached_tokens, 17_620_864);
    assert_eq!(summary.output_tokens, 53_217);
    assert_eq!(summary.sessions_count, 2);
    let usage = &cache.files[&continuation.to_string_lossy().to_string()];
    let state = usage.codex_fork_accounting_state.as_ref().unwrap();
    assert_eq!(state.session_id.as_deref(), Some("thread-session"));
    assert_eq!(
        state.history_base_thread_id.as_deref(),
        Some("thread-session")
    );
    assert_eq!(state.inherited_totals.as_ref().unwrap().input, 739_823_760);
    assert_eq!(cached_input_total(usage), 17_994_625);

    let (cached_summary, stats, reloaded) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_summary.input_tokens, summary.input_tokens);
    assert!(stats.codex_history_read_paths.is_empty());
    assert_eq!(
        reloaded.files[&continuation.to_string_lossy().to_string()]
            .codex_fork_accounting_state
            .as_ref()
            .unwrap()
            .inherited_totals
            .as_ref()
            .unwrap()
            .input,
        739_823_760
    );
}

#[test]
fn bounded_paginated_continuation_raises_its_baseline_once() {
    let root = tempfile::tempdir().unwrap();
    let sessions = root.path().join("sessions");
    let base = Utc::now() - Duration::hours(1);
    write_codex_fork_session_fixture(
        &sessions,
        "ancestor.jsonl",
        "original-ancestor",
        None,
        base,
        base,
        &[1_539_046],
    );
    let continuation = write_codex_paginated_continuation_fixture(
        &sessions,
        "continuation.jsonl",
        "thread-session",
        "original-ancestor",
        "thread-session",
        base + Duration::seconds(10),
    );
    let mut options = CostScanOptions::app_driven();
    options.prefer_newest_codex_sessions_first = false;
    // One JSONL line per refresh, so each page is read by a resumed parse.
    options.codex_max_scan_bytes_per_refresh = 1;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(root.path().join("cache"))
        .with_sessions_dirs(vec![sessions]);

    let (summary, cache) = (0..20)
        .find_map(|_| {
            let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
            (!cache.codex_scan_incomplete).then_some((summary, cache))
        })
        .expect("bounded Codex scan never completed");
    // The first page raises the inherited baseline; the second page bills its
    // cumulative growth, exactly as one unbounded parse does.
    assert_eq!(summary.input_tokens, 19_533_671);
    assert_eq!(summary.cached_tokens, 17_620_864);
    assert_eq!(summary.output_tokens, 53_217);
    let usage = &cache.files[&continuation.to_string_lossy().to_string()];
    let state = usage.codex_fork_accounting_state.as_ref().unwrap();
    assert_eq!(state.inherited_totals.as_ref().unwrap().input, 739_823_760);
    assert!(state.resume.is_none(), "a finished parse keeps no cursor");
    assert_eq!(cached_input_total(usage), 17_994_625);
}

#[test]
fn paginated_history_base_equal_parent_keeps_true_fork_subtraction() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_codex_fork_session_fixture(
        &sessions,
        "parent.jsonl",
        "parent-id",
        None,
        base,
        base,
        &[1_000],
    );
    let child = write_codex_paginated_continuation_fixture(
        &sessions,
        "true-fork.jsonl",
        "child-id",
        "parent-id",
        "parent-id",
        base + Duration::seconds(10),
    );
    let mut options = CostScanOptions::app_driven();
    options.prefer_newest_codex_sessions_first = false;
    let scanner = CostScanner::new(7)
        .with_options(options)
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    let usage = &cache.files[&child.to_string_lossy().to_string()];
    assert_eq!(summary.input_tokens, 757_818_385);
    assert_eq!(cached_input_total(usage), 757_817_385);
    assert_eq!(
        usage
            .codex_fork_accounting_state
            .as_ref()
            .unwrap()
            .inherited_totals
            .as_ref()
            .unwrap()
            .input,
        1_000
    );
}

#[test]
fn paginated_v2_subagent_counts_own_usage_without_parent() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let child = write_codex_paginated_subagent_fixture(
        &sessions,
        "child.jsonl",
        "child-id",
        Utc::now() - Duration::hours(1),
    );
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);

    assert_eq!(summary.input_tokens, 42_005);
    assert_eq!(summary.cached_tokens, 19_528);
    assert_eq!(summary.output_tokens, 142);
    assert_eq!(summary.sessions_count, 1);
    assert!(summary.history_coverage_established);
    assert!(!cache.codex_scan_incomplete);
    assert!(cache.codex_pending_paths.is_empty());
    let usage = &cache.files[&child.to_string_lossy().to_string()];
    assert_eq!(usage.codex_session_id.as_deref(), Some("child-id"));
    assert!(!usage.codex_unresolved_fork_parent);
    assert_eq!(cached_input_total(usage), 42_005);

    let (cached_summary, stats, _) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_summary.input_tokens, summary.input_tokens);
    assert!(cached_summary.history_coverage_established);
    assert!(stats.codex_history_read_paths.is_empty());
}

#[test]
fn paginated_v2_subagent_does_not_subtract_or_double_count_continued_parent() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = Utc::now() - Duration::hours(1);
    let parent = write_codex_fork_session_fixture(
        &sessions,
        "parent.jsonl",
        "parent-id",
        None,
        base,
        base + Duration::seconds(10),
        &[1_000_000],
    );
    let child = write_codex_paginated_subagent_fixture(
        &sessions,
        "child.jsonl",
        "child-id",
        base + Duration::seconds(1),
    );
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);

    assert_eq!(summary.input_tokens, 1_042_005);
    assert_eq!(summary.cached_tokens, 19_528);
    assert_eq!(summary.output_tokens, 147);
    assert_eq!(summary.sessions_count, 2);
    assert!(summary.history_coverage_established);
    assert!(cache.codex_pending_paths.is_empty());
    assert_eq!(
        cached_input_total(&cache.files[&child.to_string_lossy().to_string()]),
        42_005
    );

    let continued = serde_json::json!({
        "type": "event_msg",
        "timestamp": (base + Duration::seconds(20)).to_rfc3339(),
        "payload": {"type": "token_count", "info": {
            "model": "gpt-5",
            "total_token_usage": {
                "input_tokens": 1_001_000, "cached_input_tokens": 0, "output_tokens": 10
            }
        }}
    });
    writeln!(
        File::options().append(true).open(&parent).unwrap(),
        "{continued}"
    )
    .unwrap();
    let (grown, _, grown_cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(grown.input_tokens, 1_043_005);
    assert_eq!(grown.cached_tokens, 19_528);
    assert_eq!(grown.output_tokens, 152);
    assert_eq!(grown.sessions_count, 2);
    assert!(grown.history_coverage_established);
    assert!(!grown_cache.codex_scan_incomplete);
}

#[test]
fn paginated_v2_subagent_recovers_unchanged_previously_unresolved_cache() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = Utc::now() - Duration::hours(1);
    let child = write_codex_paginated_subagent_fixture(&sessions, "child.jsonl", "child-id", base);
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (_, _, mut old_cache) = scanner.scan_codex_detailed_with_cache(None);
    let child_key = child.to_string_lossy().to_string();
    let old_usage = old_cache.files.get_mut(&child_key).unwrap();
    // Recreate the previous parser's cache entry without touching the JSONL's
    // bytes, size, mtime or file identity. Fresh metadata must clear this parent.
    old_usage.days.clear();
    old_usage.parsed_bytes = Some(0);
    old_usage.codex_scan_target_size = None;
    old_usage.last_model = None;
    old_usage.last_totals = None;
    old_usage.codex_token_timestamps_monotonic = None;
    old_usage.codex_last_token_timestamp = None;
    old_usage.codex_forked_from_id = Some("parent-id".to_string());
    old_usage.codex_fork_timestamp = Some(base.to_rfc3339());
    old_usage.codex_unresolved_fork_parent = true;
    old_cache.days.clear();
    old_cache.codex_pending_paths = vec![child_key.clone()];
    old_cache.codex_scan_incomplete = true;
    old_cache.codex_scan_pause_reason = Some(CodexScanPauseReason::NoProgress);
    old_cache.previous_report = Some(CachedCostReport {
        total_cost_usd: 0.1,
        input_tokens: 11,
        cached_tokens: 0,
        output_tokens: 3,
        reasoning_tokens: None,
        sessions_count: 1,
        updated_at: Some((base - Duration::days(1)).to_rfc3339()),
        partial: false,
    });
    JsonlScanner::save_cache(ProviderId::Codex, &mut old_cache, Some(&cache_root));

    let (summary, stats, recovered) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(summary.input_tokens, 42_005);
    assert_eq!(summary.cached_tokens, 19_528);
    assert_eq!(summary.output_tokens, 142);
    assert!(summary.history_coverage_established);
    assert!(stats.codex_metadata_read_paths.contains(&child_key));
    assert!(stats.codex_history_read_paths.contains(&child_key));
    assert!(!recovered.files[&child_key].codex_unresolved_fork_parent);
    assert!(recovered.files[&child_key].codex_forked_from_id.is_none());
    assert!(!recovered.codex_scan_incomplete);
    assert!(recovered.codex_pending_paths.is_empty());
    assert!(recovered.codex_scan_pause_reason.is_none());
    assert!(recovered.previous_report.is_none());
}

#[test]
fn paginated_v2_subagent_repairs_stale_complete_cache_metadata() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = Utc::now() - Duration::hours(1);
    let child = write_codex_paginated_subagent_fixture(&sessions, "child.jsonl", "child-id", base);
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (_, _, mut cache) = scanner.scan_codex_detailed_with_cache(None);
    let child_key = child.to_string_lossy().to_string();
    let usage = cache.files.get_mut(&child_key).unwrap();
    usage.codex_forked_from_id = Some("parent-id".to_string());
    usage.codex_lineage = CodexSessionLineage::Root;
    usage.codex_unresolved_fork_parent = false;
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&cache_root));

    let (_, stats, recovered) = scanner.scan_codex_detailed_with_cache(None);
    let usage = &recovered.files[&child_key];
    assert!(stats.codex_history_read_paths.contains(&child_key));
    assert_eq!(usage.codex_forked_from_id, None);
    assert_eq!(usage.codex_lineage, CodexSessionLineage::Independent);
    assert!(!usage.codex_unresolved_fork_parent);
}

#[test]
fn paginated_v2_subagent_background_refresh_adds_new_local_day_without_repair() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let today = Local::now().date_naive();
    let yesterday = today.pred_opt().unwrap();
    let local_noon = |day: chrono::NaiveDate| {
        day.and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .single()
            .expect("fixture local noon exists")
            .with_timezone(&Utc)
    };
    let prior_child = write_codex_paginated_subagent_fixture(
        &sessions,
        "yesterday-child.jsonl",
        "yesterday-child-id",
        local_noon(yesterday),
    );
    let background = CostScanner::new(7)
        .with_options(CostScanOptions::default())
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (initial, _, mut established) = background.scan_codex_detailed_with_cache(None);
    let yesterday_key = yesterday.format("%Y-%m-%d").to_string();
    let today_key = today.format("%Y-%m-%d").to_string();
    assert!(initial.history_coverage_established);
    assert_eq!(initial.input_tokens, 42_005);
    assert_eq!(
        established.days[&yesterday_key]["gpt-5"],
        vec![42_005, 19_528, 142]
    );
    assert!(!established.days.contains_key(&today_key));

    let new_child = write_codex_paginated_subagent_fixture(
        &sessions,
        "today-child.jsonl",
        "today-child-id",
        local_noon(today),
    );
    // Simulate the next scheduled interval without waiting out the debounce.
    established.last_scan_unix_ms = 0;
    JsonlScanner::save_cache(ProviderId::Codex, &mut established, Some(&cache_root));

    let (refreshed, stats, cache) = background.scan_codex_detailed_with_cache(None);
    assert!(!stats.used_cache_debounce);
    assert_eq!(refreshed.input_tokens, 84_010);
    assert_eq!(refreshed.cached_tokens, 39_056);
    assert_eq!(refreshed.output_tokens, 284);
    assert_eq!(refreshed.sessions_count, 2);
    assert!(refreshed.history_coverage_established);
    assert_eq!(
        cache.days[&yesterday_key]["gpt-5"],
        vec![42_005, 19_528, 142]
    );
    assert_eq!(cache.days[&today_key]["gpt-5"], vec![42_005, 19_528, 142]);
    for (path, session_id) in [
        (prior_child, "yesterday-child-id"),
        (new_child, "today-child-id"),
    ] {
        let usage = &cache.files[&path.to_string_lossy().to_string()];
        assert_eq!(usage.codex_session_id.as_deref(), Some(session_id));
        assert!(!usage.codex_unresolved_fork_parent);
    }
    assert!(!cache.codex_scan_incomplete);
    assert!(cache.codex_pending_paths.is_empty());
    assert!(cache.codex_scan_pause_reason.is_none());
    assert!(cache.previous_report.is_none());
}

#[test]
fn unresolved_legacy_fork_keeps_background_daily_usage_live() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let today = Local::now().date_naive();
    let yesterday = today.pred_opt().unwrap();
    let local_noon = |day: chrono::NaiveDate| {
        day.and_hms_opt(12, 0, 0)
            .unwrap()
            .and_local_timezone(Local)
            .single()
            .expect("fixture local noon exists")
            .with_timezone(&Utc)
    };
    let yesterday_noon = local_noon(yesterday);
    let today_noon = local_noon(today);
    let healthy_yesterday = write_codex_fork_session_fixture(
        &sessions,
        "healthy-yesterday.jsonl",
        "healthy-yesterday-id",
        None,
        yesterday_noon,
        yesterday_noon,
        &[100],
    );
    let background = CostScanner::new(7)
        .with_options(CostScanOptions::default())
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions.clone()]);
    let (initial, _, mut established) = background.scan_codex_detailed_with_cache(None);
    assert!(initial.history_coverage_established);
    assert_eq!(initial.input_tokens, 100);

    let unresolved = write_codex_fork_session_fixture(
        &sessions,
        "legacy-fork.jsonl",
        "legacy-child-id",
        Some("parent-outside-history-window"),
        today_noon,
        today_noon,
        &[1_000_000, 1_000_140],
    );
    let healthy_today = write_codex_fork_session_fixture(
        &sessions,
        "healthy-today.jsonl",
        "healthy-today-id",
        None,
        today_noon,
        today_noon,
        &[200],
    );
    established.last_scan_unix_ms = 0;
    JsonlScanner::save_cache(ProviderId::Codex, &mut established, Some(&cache_root));

    let (live, _, cache) = background.scan_codex_detailed_with_cache(None);
    let yesterday_key = yesterday.format("%Y-%m-%d").to_string();
    let today_key = today.format("%Y-%m-%d").to_string();
    let unresolved_key = unresolved.to_string_lossy().to_string();
    assert_eq!(live.input_tokens, 300);
    assert_eq!(live.output_tokens, 10);
    assert_eq!(live.sessions_count, 2);
    assert!(!live.history_coverage_established);
    assert!(!live.known_zero);
    assert_eq!(cache.days[&yesterday_key]["gpt-5"], vec![100, 0, 5]);
    assert_eq!(cache.days[&today_key]["gpt-5"], vec![200, 0, 5]);
    assert_eq!(cache.codex_pending_paths, vec![unresolved_key.clone()]);
    assert!(cache.files[&unresolved_key].codex_unresolved_fork_parent);
    assert!(cache.files[&unresolved_key].days.is_empty());
    assert!(cache.codex_scan_incomplete);
    assert!(cache.codex_scan_pause_reason.is_none());
    assert!(cache.previous_report.is_none());

    // A quiet interval must not turn the unresolved fork into a global pause.
    let (quiet, _, quiet_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(quiet.input_tokens, 300);
    assert!(quiet_cache.codex_scan_pause_reason.is_none());
    assert!(quiet_cache.previous_report.is_none());

    let appended = serde_json::json!({
        "type": "event_msg",
        "timestamp": (today_noon + Duration::minutes(1)).to_rfc3339(),
        "payload": {"type": "token_count", "info": {
            "model": "gpt-5",
            "total_token_usage": {
                "input_tokens": 350, "cached_input_tokens": 0, "output_tokens": 10
            }
        }}
    });
    writeln!(
        File::options().append(true).open(&healthy_today).unwrap(),
        "{appended}"
    )
    .unwrap();
    let (grown, _, grown_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(grown.input_tokens, 450);
    assert_eq!(grown.output_tokens, 15);
    assert_eq!(grown.sessions_count, 2);
    assert!(!grown.history_coverage_established);
    assert!(!grown.known_zero);
    assert_eq!(grown_cache.days[&yesterday_key]["gpt-5"], vec![100, 0, 5]);
    assert_eq!(grown_cache.days[&today_key]["gpt-5"], vec![350, 0, 10]);
    assert_eq!(
        grown_cache.codex_pending_paths,
        vec![unresolved_key.clone()]
    );
    assert!(grown_cache.files[&unresolved_key].days.is_empty());
    assert!(grown_cache.codex_scan_pause_reason.is_none());
    assert!(grown_cache.previous_report.is_none());

    let (stable, stable_stats, stable_cache) = background.scan_codex_detailed_with_cache(None);
    assert_eq!(stable.input_tokens, 450);
    for healthy_path in [&healthy_yesterday, &healthy_today] {
        assert!(
            !stable_stats
                .codex_history_read_paths
                .contains(&healthy_path.to_string_lossy().to_string()),
            "unchanged healthy history must remain cached while a legacy fork is pending"
        );
    }
    assert!(stable_cache.codex_scan_pause_reason.is_none());
    assert!(stable_cache.previous_report.is_none());
}

#[test]
fn unresolved_legacy_fork_old_no_progress_pause_retains_report_in_background() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = Utc::now() - Duration::hours(1);
    let unresolved = write_codex_fork_session_fixture(
        &sessions,
        "legacy-fork.jsonl",
        "legacy-child-id",
        Some("missing-parent-id"),
        base,
        base,
        &[1_000_000, 1_000_140],
    );
    write_codex_fork_session_fixture(
        &sessions,
        "healthy.jsonl",
        "healthy-id",
        None,
        base,
        base,
        &[100],
    );
    let initial = app_scanner(7, &cache_root, &sessions);
    let (_, _, mut paused) = initial.scan_codex_detailed_with_cache(None);
    let unresolved_key = unresolved.to_string_lossy().to_string();
    let unchanged_fork = paused.files[&unresolved_key].clone();
    assert!(unchanged_fork.codex_unresolved_fork_parent);
    assert_eq!(paused.codex_pending_paths, vec![unresolved_key.clone()]);
    paused.codex_scan_pause_reason = Some(CodexScanPauseReason::NoProgress);
    paused.previous_report = Some(CachedCostReport {
        total_cost_usd: 0.1,
        input_tokens: 11,
        cached_tokens: 0,
        output_tokens: 3,
        reasoning_tokens: None,
        sessions_count: 1,
        updated_at: Some((base - Duration::days(1)).to_rfc3339()),
        partial: false,
    });
    JsonlScanner::save_cache(ProviderId::Codex, &mut paused, Some(&cache_root));
    write_codex_fork_session_fixture(
        &sessions,
        "new-healthy.jsonl",
        "new-healthy-id",
        None,
        base + Duration::minutes(1),
        base + Duration::minutes(1),
        &[200],
    );

    let background = CostScanner::new(7)
        .with_options(CostScanOptions::default())
        .with_cache_root(&cache_root)
        .with_sessions_dirs(vec![sessions]);
    let (summary, stats, cache) = background.scan_codex_detailed_with_cache(None);
    // v0.60.5 keeps the last validated report while unresolved current work
    // remains queued; newly discovered rows are not authoritative yet.
    assert_eq!(summary.input_tokens, 11);
    assert_eq!(summary.output_tokens, 3);
    assert_eq!(summary.sessions_count, 1);
    assert!(!summary.history_coverage_established);
    assert!(!summary.known_zero);
    assert!(stats.files_seen > 0);
    assert!(cache.codex_scan_incomplete);
    assert_eq!(cache.codex_pending_paths, vec![unresolved_key.clone()]);
    let still_unresolved = &cache.files[&unresolved_key];
    assert!(still_unresolved.codex_unresolved_fork_parent);
    assert!(still_unresolved.days.is_empty());
    assert_eq!(still_unresolved.size, unchanged_fork.size);
    assert_eq!(still_unresolved.mtime_unix_ms, unchanged_fork.mtime_unix_ms);
    assert!(cache.codex_scan_pause_reason.is_none());
    assert_eq!(
        cache
            .previous_report
            .as_ref()
            .map(|report| report.input_tokens),
        Some(11)
    );
}

#[test]
fn paginated_guardian_opening_survives_an_append_resume() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    let day_dir = partition_dir(&sessions, base.with_timezone(&Local).date_naive());
    std::fs::create_dir_all(&day_dir).unwrap();
    let path = day_dir.join("guardian.jsonl");
    let meta = serde_json::json!({"type": "session_meta", "timestamp": base.to_rfc3339(), "payload": {
        "id": "guardian-id", "session_id": "parent-id", "parent_thread_id": "parent-id",
        "thread_source": "guardian_review", "multi_agent_version": "disabled",
        "history_mode": "paginated", "source": {"subagent": {"other": "guardian"}}}});
    let context = serde_json::json!({"type": "turn_context", "payload": {"model": "gpt-5"}});
    std::fs::write(&path, format!("{meta}\n{context}\n")).unwrap();
    let scanner = app_scanner(7, &cache_root, &sessions);
    let _ = scanner.scan_codex_detailed_with_cache(None);
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap();
    for (seconds, total, last) in [(1, 130, 30), (2, 135, 5)] {
        let row = serde_json::json!({"type": "event_msg",
            "timestamp": (base + Duration::seconds(seconds)).to_rfc3339(),
            "payload": {"type": "token_count", "info": {"model": "gpt-5",
                "total_token_usage": {"input_tokens": total},
                "last_token_usage": {"input_tokens": last}}}});
        writeln!(file, "{row}").unwrap();
    }
    drop(file);
    let (summary, stats, _cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(stats.files_resumed, 1);
    assert_eq!(summary.input_tokens, 35);
}

const PAGED_THREAD: &str = "11111111-1111-4111-8111-111111111111";
const PAGE_ONE: &str = "22222222-2222-4222-8222-222222222222";
const PAGE_TWO: &str = "33333333-3333-4333-8333-333333333333";
const FORKED_THREAD: &str = "44444444-4444-4444-8444-444444444444";
const FORKED_PAGE: &str = "55555555-5555-4555-8555-555555555555";

fn thread_rollout_name(thread: &str) -> String {
    format!("rollout-2026-01-01T00-00-00-{thread}.jsonl")
}

/// One page of a continued thread: its counter is cumulative for the thread.
fn write_codex_thread_segment(
    sessions_root: &Path,
    thread: &str,
    segment: &str,
    forked_from: Option<&str>,
    start: DateTime<Utc>,
    (total, last): (i64, i64),
) -> PathBuf {
    let day_dir = partition_dir(sessions_root, Local::now().date_naive());
    std::fs::create_dir_all(&day_dir).unwrap();
    let path = day_dir.join(format!(
        "rollout-2026-01-01T00-00-00-{thread}_{segment}.jsonl"
    ));
    let mut metadata = serde_json::json!({
        "type": "session_meta",
        "timestamp": start.to_rfc3339(),
        "payload": {
            "id": thread,
            "session_id": thread,
            "thread_source": "user",
            "history_mode": "paginated",
            "history_base": {"thread_id": thread}
        }
    });
    if let Some(parent) = forked_from {
        metadata["payload"]["forked_from_id"] = serde_json::json!(parent);
    }
    let row = serde_json::json!({
        "type": "event_msg",
        "timestamp": (start + Duration::seconds(1)).to_rfc3339(),
        "payload": {
            "type": "token_count",
            "info": {
                "model": "gpt-5",
                "total_token_usage": {
                    "input_tokens": total,
                    "cached_input_tokens": 0,
                    "output_tokens": 5
                },
                "last_token_usage": {
                    "input_tokens": last,
                    "cached_input_tokens": 0,
                    "output_tokens": 0
                }
            }
        }
    });
    std::fs::write(&path, format!("{metadata}\n{row}\n")).unwrap();
    path
}

/// The paged thread's unsuffixed rollout, ending at 100 input tokens.
fn write_paged_thread_root(sessions_root: &Path, base: DateTime<Utc>) {
    write_codex_fork_session_fixture(
        sessions_root,
        &thread_rollout_name(PAGED_THREAD),
        PAGED_THREAD,
        None,
        base,
        base,
        &[100],
    );
}

fn write_fork_of(
    sessions_root: &Path,
    id: &str,
    parent: &str,
    forked_at: DateTime<Utc>,
    totals: &[i64],
) -> PathBuf {
    write_codex_fork_session_fixture(
        sessions_root,
        &format!("{id}.jsonl"),
        id,
        Some(parent),
        forked_at,
        forked_at + Duration::seconds(1),
        totals,
    )
}

#[test]
fn fork_after_a_continuation_inherits_the_thread_totals() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (130, 30),
    );
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(20),
        &[130, 135],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 5);
    assert_eq!(summary.input_tokens, 135);

    let (again, stats, _) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(again.input_tokens, 135);
    assert!(stats.codex_history_read_paths.is_empty());
}

#[test]
fn fork_before_a_continuation_keeps_the_earlier_totals() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(5),
        &[120, 125],
    );
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (130, 30),
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 25);
    assert_eq!(summary.input_tokens, 155);
}

#[test]
fn each_fork_uses_the_latest_segment_started_before_it() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (130, 30),
    );
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_TWO,
        None,
        base + Duration::seconds(20),
        (170, 40),
    );
    let between = write_fork_of(
        &sessions,
        "between",
        PAGED_THREAD,
        base + Duration::seconds(15),
        &[130, 137],
    );
    let after = write_fork_of(
        &sessions,
        "after",
        PAGED_THREAD,
        base + Duration::seconds(30),
        &[170, 175],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &between)), 7);
    assert_eq!(cached_input_total(cached_file(&cache, &after)), 5);
    assert_eq!(summary.input_tokens, 182);
}

#[test]
fn a_segment_supplies_the_baseline_when_the_first_rollout_is_missing() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (130, 30),
    );
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(20),
        &[130, 135],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 5);
    assert_eq!(summary.input_tokens, 35);
}

#[test]
fn a_segment_found_after_the_fork_was_cached_rebuilds_it() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(20),
        &[130, 135],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (_, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 35);

    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (130, 30),
    );
    // The first pass caches the segment; the next one sees that the child's
    // baseline is stale.
    scanner.scan_codex_detailed_with_cache(None);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 5);
    assert_eq!(summary.input_tokens, 135);
}

#[test]
fn fork_of_a_continued_fork_uses_its_latest_segment() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(2),
        (105, 5),
    );
    write_codex_fork_session_fixture(
        &sessions,
        &thread_rollout_name(FORKED_THREAD),
        FORKED_THREAD,
        Some(PAGED_THREAD),
        base + Duration::seconds(5),
        base + Duration::seconds(6),
        &[110],
    );
    let page = write_codex_thread_segment(
        &sessions,
        FORKED_THREAD,
        FORKED_PAGE,
        Some(PAGED_THREAD),
        base + Duration::seconds(10),
        (130, 20),
    );
    let child = write_fork_of(
        &sessions,
        "child",
        FORKED_THREAD,
        base + Duration::seconds(20),
        &[130, 135],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &page)), 20);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 5);
    assert_eq!(summary.input_tokens, 135);

    let (again, stats, _) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(again.input_tokens, 135);
    assert!(stats.codex_history_read_paths.is_empty());
}

#[test]
fn a_continued_forks_segment_inherits_from_the_parents_first_rollout() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_codex_fork_session_fixture(
        &sessions,
        &thread_rollout_name(FORKED_THREAD),
        FORKED_THREAD,
        Some(PAGED_THREAD),
        base + Duration::seconds(5),
        base + Duration::seconds(6),
        &[110],
    );
    let parent_page = write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (1000, 900),
    );
    let page = write_codex_thread_segment(
        &sessions,
        FORKED_THREAD,
        FORKED_PAGE,
        Some(PAGED_THREAD),
        base + Duration::seconds(20),
        (130, 20),
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &page)), 20);
    assert_eq!(summary.input_tokens, 1030);

    let row = serde_json::json!({
        "type": "event_msg",
        "timestamp": (base + Duration::seconds(30)).to_rfc3339(),
        "payload": {
            "type": "token_count",
            "info": {
                "model": "gpt-5",
                "total_token_usage": {
                    "input_tokens": 1100,
                    "cached_input_tokens": 0,
                    "output_tokens": 5
                },
                "last_token_usage": {
                    "input_tokens": 100,
                    "cached_input_tokens": 0,
                    "output_tokens": 0
                }
            }
        }
    });
    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&parent_page)
        .unwrap();
    writeln!(file, "{row}").unwrap();
    drop(file);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &page)), 20);
    assert_eq!(summary.input_tokens, 1130);
}

#[test]
fn a_segment_forked_from_its_own_thread_inherits_from_its_first_rollout() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    let page = write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        Some(PAGED_THREAD),
        base + Duration::seconds(10),
        (130, 30),
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &page)), 30);
    assert_eq!(summary.input_tokens, 130);

    let (again, stats, _) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(again.input_tokens, 130);
    assert!(stats.codex_history_read_paths.is_empty());
}

/// A segment whose session_meta is at `opened` and whose one row is at `used`.
fn write_late_segment(
    sessions_root: &Path,
    segment: &str,
    opened: DateTime<Utc>,
    used: DateTime<Utc>,
    usage: (i64, i64),
) {
    let start = used - Duration::seconds(1);
    let path = write_codex_thread_segment(sessions_root, PAGED_THREAD, segment, None, start, usage);
    let text = std::fs::read_to_string(&path).unwrap();
    let text = text.replacen(&start.to_rfc3339(), &opened.to_rfc3339(), 1);
    std::fs::write(&path, text).unwrap();
}

#[test]
fn a_segment_with_no_usage_by_the_fork_leaves_the_earlier_totals() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_late_segment(
        &sessions,
        PAGE_ONE,
        base + Duration::seconds(10),
        base + Duration::seconds(20),
        (130, 30),
    );
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(15),
        &[100, 105],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 5);
    assert_eq!(summary.input_tokens, 135);
}

#[test]
fn a_fork_skips_a_segment_with_no_usage_yet_for_the_one_before_it() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(2),
        (130, 30),
    );
    write_late_segment(
        &sessions,
        PAGE_TWO,
        base + Duration::seconds(10),
        base + Duration::seconds(20),
        (170, 40),
    );
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(15),
        &[130, 137],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 7);
    assert_eq!(summary.input_tokens, 177);
}

#[test]
fn a_continued_fork_ignores_a_parent_segment_above_its_own_opening() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    write_codex_fork_session_fixture(
        &sessions,
        &thread_rollout_name(FORKED_THREAD),
        FORKED_THREAD,
        Some(PAGED_THREAD),
        base + Duration::seconds(5),
        base + Duration::seconds(6),
        &[110],
    );
    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (120, 20),
    );
    let page = write_codex_thread_segment(
        &sessions,
        FORKED_THREAD,
        FORKED_PAGE,
        Some(PAGED_THREAD),
        base + Duration::seconds(20),
        (130, 20),
    );
    let scanner = app_scanner(7, &cache_root, &sessions);

    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &page)), 20);
    assert_eq!(summary.input_tokens, 150);
}

#[test]
fn an_archived_fork_is_decoded_again_when_a_segment_changes_its_baseline() {
    let (root, sessions, cache_root) = codex_scan_dirs();
    let base = recent_codex_fixture_time();
    write_paged_thread_root(&sessions, base);
    let child = write_fork_of(
        &sessions,
        "child",
        PAGED_THREAD,
        base + Duration::seconds(20),
        &[130, 135],
    );
    let scanner = app_scanner(7, &cache_root, &sessions);
    let (_, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 35);

    write_codex_thread_segment(
        &sessions,
        PAGED_THREAD,
        PAGE_ONE,
        None,
        base + Duration::seconds(10),
        (130, 30),
    );
    let compressed = ruzstd::encoding::compress_to_vec(
        std::fs::read(&child).unwrap().as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    std::fs::write(format!("{}.zst", child.display()), compressed).unwrap();
    std::fs::rename(&child, root.path().join("child.moved")).unwrap();

    scanner.scan_codex_detailed_with_cache(None);
    let (summary, _, cache) = scanner.scan_codex_detailed_with_cache(None);
    assert_eq!(cached_input_total(cached_file(&cache, &child)), 5);
    assert_eq!(summary.input_tokens, 135);
}
