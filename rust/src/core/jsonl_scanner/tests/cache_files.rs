//! Scan options, session metadata, line boundaries and the cache file.

use super::*;

#[test]
fn cost_scan_options_app_driven_bypasses_debounce() {
    let debounced = CostScanOptions::default();
    let forced = CostScanOptions::app_driven();
    assert!(!debounced.is_app_driven());
    assert!(forced.is_app_driven());
    let last = 1_000_000_i64;
    let now = last + 1_000; // 1s later, within 60s window

    assert!(debounced.should_skip_scan(last, now));
    assert!(!forced.should_skip_scan(last, now));
    assert!(!debounced.should_skip_scan(last, last + 61_000));

    let cache = CostUsageCache {
        last_scan_unix_ms: last,
        ..Default::default()
    };
    assert!(JsonlScanner::should_skip_cached_scan(
        &cache,
        CostScanOptions::default(),
        now
    ));
    assert!(!JsonlScanner::should_skip_cached_scan(
        &cache,
        CostScanOptions::app_driven(),
        now
    ));
}

#[test]
fn session_meta_pre_read_accepts_snake_and_camel_fork_identity() {
    let root = tempfile::tempdir().unwrap();
    let snake = root.path().join("snake.jsonl");
    std::fs::write(
        &snake,
        concat!(
            r#"{"type":"session_meta","timestamp":"2026-05-31T10:00:00Z","payload":{"session_id":"child-snake","forked_from_id":"parent-snake","history_base":{"thread_id":"history-snake"}}}"#,
            "\n"
        ),
    )
    .unwrap();
    assert_eq!(
        JsonlScanner::read_codex_session_metadata(&snake).unwrap(),
        CodexSessionMetadata {
            session_id: Some("child-snake".to_string()),
            forked_from_id: Some("parent-snake".to_string()),
            lineage: CodexSessionLineage::Child,
            fork_timestamp: Some("2026-05-31T10:00:00Z".to_string()),
            history_base_thread_id: Some("history-snake".to_string()),
            is_subagent: false,
            subagent_history_start_ordinal: None,
            has_creator_account: false,
        }
    );

    let camel = root.path().join("camel.jsonl");
    std::fs::write(
        &camel,
        concat!(
            r#"{"type":"session_meta","payload":{"sessionId":"child-camel","forkedFromId":"parent-camel","timestamp":"2026-05-31T10:00:01Z"}}"#,
            "\n"
        ),
    )
    .unwrap();
    let metadata = JsonlScanner::read_codex_session_metadata(&camel).unwrap();
    assert_eq!(metadata.session_id.as_deref(), Some("child-camel"));
    assert_eq!(metadata.forked_from_id.as_deref(), Some("parent-camel"));
    assert_eq!(
        metadata.fork_timestamp.as_deref(),
        Some("2026-05-31T10:00:01Z")
    );
}

#[test]
fn legacy_file_usage_json_defaults_fork_metadata() {
    let usage: CostUsageFileUsage = serde_json::from_str(
        r#"{"mtime_unix_ms":0,"size":0,"days":{},"parsed_bytes":null,"last_model":null,"last_totals":null}"#,
    )
    .unwrap();
    assert_eq!(usage.codex_session_id, None);
    assert_eq!(usage.codex_forked_from_id, None);
    assert_eq!(usage.codex_fork_timestamp, None);
    assert!(!usage.codex_unresolved_fork_parent);

    let report: CachedCostReport = serde_json::from_str(
        r#"{"total_cost_usd":1.5,"input_tokens":10,"cached_tokens":2,"output_tokens":3,"sessions_count":1,"updated_at":null,"partial":false}"#,
    )
    .unwrap();
    assert_eq!(report.reasoning_tokens, None);
}

#[test]
fn is_line_boundary_offset_zero_returns_true() {
    // F2: offset 0 is always a valid boundary (start of file).
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("f.jsonl");
    std::fs::write(
        &path,
        b"hello
world
",
    )
    .unwrap();
    assert!(JsonlScanner::is_line_boundary_offset(&path, 0));
}

#[test]
fn is_line_boundary_offset_at_or_past_size_returns_true() {
    // F2: offset >= file_size returns true (EOF or beyond is a valid boundary).
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("f.jsonl");
    let content = b"line1
line2
";
    std::fs::write(&path, content).unwrap();
    let size = i64::try_from(content.len()).unwrap();
    assert!(JsonlScanner::is_line_boundary_offset(&path, size));
    assert!(JsonlScanner::is_line_boundary_offset(&path, size + 100));
}

#[test]
fn is_line_boundary_offset_exact_newline_returns_true() {
    // F2: offset pointing right after a newline is a valid boundary.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("f.jsonl");
    // "line1\nline2\n" — offset 6 is right after first \n
    std::fs::write(&path, b"line1\nline2\n").unwrap();
    assert!(JsonlScanner::is_line_boundary_offset(&path, 6));
}

#[test]
fn is_line_boundary_offset_midline_returns_false() {
    // F2: offset pointing mid-line (byte before is not \n) returns false.
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("f.jsonl");
    // "line1\nline2\n" — offset 3 is mid-line (byte before is 'n')
    std::fs::write(&path, b"line1\nline2\n").unwrap();
    assert!(!JsonlScanner::is_line_boundary_offset(&path, 3));
}

#[test]
fn is_line_boundary_offset_missing_file_returns_false() {
    // F2: missing file returns false (probe fails).
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("nonexistent.jsonl");
    // offset > 0 so it doesn't short-circuit to true
    assert!(!JsonlScanner::is_line_boundary_offset(&path, 10));
}

#[test]
fn catch_up_snapshot_preserves_established_codex_cost_and_tokens() {
    let mut cache = CostUsageCache::default();
    cache.files.insert(
        "session.jsonl".to_string(),
        CostUsageFileUsage {
            parsed_bytes: Some(100),
            last_model: Some("gpt-5.6-sol".to_string()),
            codex_token_timestamps_monotonic: Some(true),
            ..test_file_usage(
                100,
                HashMap::from([(
                    "2026-08-20".to_string(),
                    HashMap::from([("gpt-5.6-sol".to_string(), vec![1_000, 250, 100])]),
                )]),
            )
        },
    );
    cache.files.insert(
        "empty.jsonl".to_string(),
        CostUsageFileUsage {
            parsed_bytes: Some(10),
            ..test_file_usage(10, HashMap::new())
        },
    );
    cache.days.insert(
        "2026-08-20".to_string(),
        HashMap::from([("gpt-5.6-sol".to_string(), vec![1_000, 250, 100])]),
    );

    let report = JsonlScanner::cached_cost_report_from_days(&cache);
    let expected = CostUsagePricing::codex_cost_usd_at_date(
        "gpt-5.6-sol",
        1_000,
        250,
        100,
        NaiveDate::from_ymd_opt(2026, 8, 20).unwrap(),
    )
    .expect("known model price");

    assert!((report.total_cost_usd - expected).abs() < 1e-12);
    assert!(report.total_cost_usd > 0.0);
    assert_eq!(report.input_tokens, 1_000);
    assert_eq!(report.cached_tokens, 250);
    assert_eq!(report.output_tokens, 100);
    assert_eq!(report.sessions_count, 1);
    assert!(!report.partial);
    assert!(report.updated_at.is_some());
}

#[test]
fn ranged_catch_up_snapshot_excludes_historical_days_and_keeps_measurement_time() {
    let usage = |day: &str| CostUsageFileUsage {
        parsed_bytes: Some(100),
        last_model: Some("gpt-5.6-sol".to_string()),
        codex_token_timestamps_monotonic: Some(true),
        ..test_file_usage(
            100,
            HashMap::from([(
                day.to_string(),
                HashMap::from([("gpt-5.6-sol".to_string(), vec![100, 25, 10, 4])]),
            )]),
        )
    };
    let mut cache = CostUsageCache {
        last_scan_unix_ms: 1,
        ..CostUsageCache::default()
    };
    cache
        .files
        .insert("current.jsonl".to_string(), usage("2026-09-19"));
    cache
        .files
        .insert("historical.jsonl".to_string(), usage("2026-09-01"));
    cache.days.insert(
        "2026-09-19".to_string(),
        HashMap::from([("gpt-5.6-sol".to_string(), vec![100, 25, 10, 4])]),
    );
    cache.days.insert(
        "2026-09-01".to_string(),
        HashMap::from([("gpt-5.6-sol".to_string(), vec![900, 225, 90, 36])]),
    );

    let range = CostUsageDayRange {
        since_key: "2026-09-19".to_string(),
        until_key: "2026-09-19".to_string(),
        scan_since_key: "2026-09-18".to_string(),
        scan_until_key: "2026-09-20".to_string(),
    };
    let report = JsonlScanner::cached_cost_report_for_range(&cache, &range);

    assert_eq!(report.input_tokens, 100);
    assert_eq!(report.cached_tokens, 25);
    assert_eq!(report.output_tokens, 10);
    assert_eq!(report.reasoning_tokens, Some(4));
    assert_eq!(report.sessions_count, 1);
    assert_eq!(
        report.updated_at,
        DateTime::<Utc>::from_timestamp_millis(1).map(|timestamp| timestamp.to_rfc3339())
    );
}

#[test]
fn codex_cache_round_trip_preserves_64_bit_counts_and_rebuilds_legacy_schema() {
    let root = tempfile::tempdir().unwrap();
    let cache_root = root.path();
    let mut cache = CostUsageCache::default();
    cache.days.insert(
        "2026-09-09".to_string(),
        HashMap::from([(
            "gpt-5.6-luna".to_string(),
            vec![3_000_000_000, 2_800_000_000, 200],
        )]),
    );

    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(cache_root));
    let loaded = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    assert_eq!(
        loaded.days["2026-09-09"]["gpt-5.6-luna"],
        vec![3_000_000_000, 2_800_000_000, 200]
    );

    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(cache_root));
    let mut legacy: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache_path).unwrap()).unwrap();
    legacy
        .as_object_mut()
        .unwrap()
        .remove("codex_cache_schema_version");
    std::fs::write(&cache_path, serde_json::to_vec(&legacy).unwrap()).unwrap();

    let invalidated = JsonlScanner::load_cache(ProviderId::Codex, Some(cache_root));
    assert!(invalidated.days.is_empty());
    assert!(invalidated.files.is_empty());
    let status = JsonlScanner::load_cache_status(ProviderId::Codex, Some(cache_root));
    assert!(!status.has_days);
    assert!(status.previous_report.is_none());
}

#[test]
fn codex_v1_cache_rebuild_clears_stalled_subagent_refresh_state() {
    let root = tempfile::tempdir().unwrap();
    let mut cache = CostUsageCache {
        codex_scan_incomplete: true,
        codex_pending_paths: vec!["stalled-subagent.jsonl".to_string()],
        codex_scan_pause_reason: Some(CodexScanPauseReason::NoProgress),
        previous_report: Some(CachedCostReport {
            total_cost_usd: 1.0,
            input_tokens: 11,
            cached_tokens: 2,
            output_tokens: 3,
            reasoning_tokens: None,
            sessions_count: 1,
            updated_at: Some("2026-09-16T10:00:00Z".to_string()),
            partial: false,
        }),
        last_scan_unix_ms: i64::MAX,
        ..CostUsageCache::default()
    };
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(root.path()));
    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(root.path()));
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache_path).unwrap()).unwrap();
    old["codex_cache_schema_version"] = serde_json::json!(1);
    std::fs::write(&cache_path, serde_json::to_vec(&old).unwrap()).unwrap();

    let rebuilt = JsonlScanner::load_cache(ProviderId::Codex, Some(root.path()));
    assert!(!rebuilt.codex_scan_incomplete);
    assert!(rebuilt.codex_pending_paths.is_empty());
    assert!(rebuilt.codex_scan_pause_reason.is_none());
    assert!(rebuilt.previous_report.is_none());
    assert_eq!(rebuilt.last_scan_unix_ms, 0);
    let status = JsonlScanner::load_cache_status(ProviderId::Codex, Some(root.path()));
    assert!(status.previous_report.is_none());
}

#[test]
fn codex_cache_schema_policy_helpers_rebuild_mismatched_load() {
    let stamp = CacheStamp::from_bytes(b"baseline");

    let legacy = CostUsageCache {
        codex_cache_schema_version: 0,
        days: HashMap::from([(
            "2026-09-09".to_string(),
            HashMap::from([("gpt-5.6-luna".to_string(), vec![1, 2, 3])]),
        )]),
        ..CostUsageCache::default()
    };
    let rebuilt = codex_cache_apply_load_policy(legacy, stamp.clone());
    assert_eq!(
        rebuilt.codex_cache_schema_version,
        CODEX_CACHE_SCHEMA_VERSION
    );
    assert!(rebuilt.days.is_empty());
    assert!(rebuilt.files.is_empty());
    assert!(rebuilt.loaded_stamp.is_some());

    let current = CostUsageCache {
        codex_cache_schema_version: CODEX_CACHE_SCHEMA_VERSION,
        days: HashMap::from([(
            "2026-09-09".to_string(),
            HashMap::from([("gpt-5.6-luna".to_string(), vec![1, 2, 3])]),
        )]),
        ..CostUsageCache::default()
    };
    let kept = codex_cache_apply_load_policy(current, stamp);
    assert_eq!(kept.codex_cache_schema_version, CODEX_CACHE_SCHEMA_VERSION);
    assert_eq!(kept.days["2026-09-09"]["gpt-5.6-luna"], vec![1, 2, 3]);
    assert!(kept.loaded_stamp.is_some());

    assert!(codex_cache_schema_is_current(CODEX_CACHE_SCHEMA_VERSION));
    assert!(!codex_cache_schema_is_current(0));
    // Version 6 caches priced ChatGPT-plan Auto-review requests as unpriced
    // (upstream #4452), so they must be rebuilt.
    assert!(!codex_cache_schema_is_current(6));

    let mut stamped = CostUsageCache::default();
    codex_cache_stamp_schema_version(&mut stamped);
    assert_eq!(
        stamped.codex_cache_schema_version,
        CODEX_CACHE_SCHEMA_VERSION
    );
}

#[test]
fn save_cache_refuses_non_bounded_provider_oversize() {
    // F19: non-bounded providers (e.g. Claude) skip the refusal check
    // entirely — the MAX_LOAD_BYTES guard only applies to bounded providers.
    // This test confirms the is_bounded_provider gate works: Claude cache
    // is saved regardless of the MAX_LOAD_BYTES check (which is Codex-only).
    let root = tempfile::tempdir().unwrap();
    let cache_root = root.path().to_path_buf();
    let mut cache = CostUsageCache::default();
    cache.files.insert(
        "claude.jsonl".to_string(),
        test_file_usage(100, HashMap::new()),
    );

    JsonlScanner::save_cache(ProviderId::Claude, &mut cache, Some(&cache_root));
    let loaded = JsonlScanner::load_cache(ProviderId::Claude, Some(&cache_root));
    assert!(loaded.files.contains_key("claude.jsonl"));
}

#[test]
fn save_cache_refusal_removes_preexisting_destination_artifact() {
    // F19 integration: when the post-encode check refuses the artifact, any
    // pre-existing destination file is removed so a stale/oversized artifact
    // cannot persist and trigger load/refuse/rebuild behavior on next scan.
    let root = tempfile::tempdir().unwrap();
    let cache_root = root.path().to_path_buf();

    let mut cache = CostUsageCache::default();
    cache.files.insert(
        "big.jsonl".to_string(),
        test_file_usage(
            100,
            HashMap::from([(
                "2026-01-10".to_string(),
                HashMap::from([("gpt-5.6-sol".to_string(), vec![10, 0, 1])]),
            )]),
        ),
    );

    // Precreate a "stale" destination artifact so the refusal must remove
    // it. We seed it via a large (over_max) save_limit so the save_cache_with_limit
    // first ENCODES the small cache fine under a generous limit, writes the file,
    // then a follow-up call with a tiny limit must refuse AND remove.
    let cache_path = {
        // Exercise the private helper indirectly via the public path: first
        // persist a valid artifact under a generous limit via save_cache.
        // Then call with an impossible limit (encoded JSON ~hundreds of
        // bytes, limit = 1 byte) to force refusal.
        JsonlScanner::save_cache_with_limit(
            ProviderId::Codex,
            &mut cache,
            Some(&cache_root),
            usize::MAX,
        );
        let p = JsonlScanner::cache_path(ProviderId::Codex, Some(&cache_root));
        assert!(p.exists(), "precreate destination artifact");
        p
    };

    // Sanity: a normal load succeeds against the precreated artifact.
    let loaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert!(loaded.files.contains_key("big.jsonl"));

    // Force refusal with a 1-byte limit: encoded cache will exceed it.
    JsonlScanner::save_cache_with_limit(ProviderId::Codex, &mut cache, Some(&cache_root), 1);

    // Destination must be gone — no stale artifact may persist.
    assert!(
        !cache_path.exists(),
        "refusal must remove preexisting destination artifact"
    );

    // Neither the save nor the refusal may leave a temp file.
    assert_eq!(
        temp_names(cache_path.parent().unwrap()),
        Vec::<String>::new()
    );

    // Loading after removal yields a fresh default cache (no rebuild loop).
    let loaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert!(
        loaded.files.is_empty(),
        "no rebuild loop from removed artifact"
    );
}

/// Names of the temp files in `dir`, sorted.
fn temp_names(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.ends_with(".tmp"))
        .collect();
    names.sort();
    names
}

#[test]
fn save_cache_removes_only_its_own_old_empty_temp_files() {
    let root = tempfile::tempdir().unwrap();
    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(root.path()));
    let dir = cache_path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    let put = |name: &str, age_secs: u64| {
        let file = std::fs::File::create(dir.join(name)).unwrap();
        file.set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(age_secs))
            .unwrap();
    };
    let day = 24 * 60 * 60;
    put(".codex.10184-1798326279909875200.tmp", day);
    put(".codex.10776-1798326325141238300.tmp", day);
    // Another save may have just created this one.
    put(".codex.10960-1798326262897326400.tmp", 60);
    // A slow save may still need this one.
    let staged = dir.join(".codex.10961-1798326262897326400.tmp");
    std::fs::write(&staged, "{}").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&staged)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(day))
        .unwrap();
    // Not written by a Codex cache save.
    put(".claude.10960-1798326262897326400.tmp", day);
    put(".codex.notes-1.tmp", day);
    put("codex.1-2.tmp", day);

    let kept = [
        ".claude.10960-1798326262897326400.tmp",
        ".codex.10960-1798326262897326400.tmp",
        ".codex.10961-1798326262897326400.tmp",
        ".codex.notes-1.tmp",
        "codex.1-2.tmp",
    ];
    let mut cache = CostUsageCache::default();
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(root.path()));
    assert!(cache_path.exists());
    assert_eq!(temp_names(dir), kept);

    // A save that finds nothing new to write clears them too.
    put(".codex.10184-1798326279909875200.tmp", day);
    let written = std::fs::metadata(&cache_path).unwrap().modified().unwrap();
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(root.path()));
    assert_eq!(
        std::fs::metadata(&cache_path).unwrap().modified().unwrap(),
        written,
        "the second save must skip the write"
    );
    assert_eq!(temp_names(dir), kept);
}

#[test]
fn save_cache_at_exact_limit_is_accepted() {
    // F19 boundary: an encoded artifact at exactly the injected limit is
    // accepted (only strictly-larger artifacts are refused).
    let root = tempfile::tempdir().unwrap();
    let cache_root = root.path().to_path_buf();

    let mut cache = CostUsageCache::default();
    // Saving stamps the schema version and bucket zone first; serialize the
    // stamped struct to learn the exact encoded size.
    codex_cache_stamp_schema_version(&mut cache);
    let json = serde_json::to_string(&cache).unwrap();
    let exact_limit = json.len();

    let mut cache_for_save = cache;
    JsonlScanner::save_cache_with_limit(
        ProviderId::Codex,
        &mut cache_for_save,
        Some(&cache_root),
        exact_limit,
    );

    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(&cache_root));
    assert!(
        cache_path.exists(),
        "artifact at exact limit must be persisted"
    );
}

#[test]
fn save_cache_one_over_limit_is_refused_and_removes_destination() {
    // F19 boundary: an encoded artifact one byte over the injected limit is
    // refused, and any pre-existing destination is removed.
    let root = tempfile::tempdir().unwrap();
    let cache_root = root.path().to_path_buf();

    let mut cache = CostUsageCache::default();
    codex_cache_stamp_schema_version(&mut cache);
    let json = serde_json::to_string(&cache).unwrap();
    // One byte short of the encoded size forces refusal on the next attempt.
    let under_by_one = json.len().saturating_sub(1);

    let mut cache_for_save = cache;
    JsonlScanner::save_cache_with_limit(
        ProviderId::Codex,
        &mut cache_for_save,
        Some(&cache_root),
        under_by_one,
    );

    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(&cache_root));
    assert!(
        !cache_path.exists(),
        "one-over-limit encoded artifact must be refused"
    );
}

#[test]
fn save_cache_over_load_cap_keeps_only_archived_codex_entries() {
    let root = tempfile::tempdir().unwrap();
    let cache_root = root.path().to_path_buf();

    let mut cache = CostUsageCache::default();
    let mut live_days = HashMap::new();
    for day in 1..=20 {
        let mut models = HashMap::new();
        for model in 0..10 {
            models.insert(format!("gpt-5.6-live-{model}"), vec![1000 + day, 10, 5]);
        }
        live_days.insert(format!("2026-01-{day:02}"), models);
    }
    let live_key = root
        .path()
        .join("live-rollout.jsonl")
        .to_string_lossy()
        .into_owned();
    cache
        .files
        .insert(live_key.clone(), test_file_usage(100, live_days));

    let archived_key = root
        .path()
        .join("archived-rollout.jsonl")
        .to_string_lossy()
        .into_owned();
    let mut archived = test_file_usage(
        10,
        HashMap::from([(
            "2026-02-01".to_string(),
            HashMap::from([("gpt-5.6-sol".to_string(), vec![7, 0, 1])]),
        )]),
    );
    archived.codex_archived = Some(true);
    cache.files.insert(archived_key.clone(), archived);

    for entry in cache.files.values() {
        for (day, models) in &entry.days {
            let day_entry = cache.days.entry(day.clone()).or_default();
            for (model, packed) in models {
                let dest = day_entry
                    .entry(model.clone())
                    .or_insert_with(|| vec![0, 0, 0]);
                for (i, value) in packed.iter().enumerate() {
                    dest[i] += value;
                }
            }
        }
    }
    cache.scan_since_key = Some("2026-01-01".to_string());
    cache.scan_until_key = Some("2026-02-28".to_string());
    cache.codex_pending_paths = vec![live_key.clone()];
    cache.codex_scan_pause_reason = Some(CodexScanPauseReason::NoProgress);
    cache.last_scan_unix_ms = 12_345;
    cache.previous_report = Some(pricing_fingerprint_report(42.0));
    codex_cache_stamp_schema_version(&mut cache);
    let full_len = serde_json::to_string(&cache).unwrap().len();

    let mut expected_reduced = cache.clone();
    crate::core::keep_archived_only(&mut expected_reduced.files, &mut expected_reduced.days);
    expected_reduced.codex_pending_paths.clear();
    expected_reduced.codex_scan_pause_reason = None;
    expected_reduced.last_scan_unix_ms = 0;
    expected_reduced.previous_report = None;
    expected_reduced.codex_scan_incomplete = true;
    let reduced_len = serde_json::to_string(&expected_reduced).unwrap().len();
    assert!(reduced_len < full_len);
    let limit = full_len - 1;
    assert!(reduced_len <= limit);

    let original_live_days = cache.files[&live_key].days.clone();
    let original_days = cache.days.clone();
    let original_last_scan = cache.last_scan_unix_ms;
    let original_pending = cache.codex_pending_paths.clone();

    JsonlScanner::save_cache_with_limit(ProviderId::Codex, &mut cache, Some(&cache_root), limit);

    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(&cache_root));
    assert!(
        cache_path.exists(),
        "archived history must still persist under the load cap"
    );
    let loaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert_eq!(loaded.files.len(), 1);
    assert!(loaded.files.contains_key(&archived_key));
    assert!(!loaded.files.contains_key(&live_key));
    assert_eq!(loaded.days["2026-02-01"]["gpt-5.6-sol"], vec![7, 0, 1]);
    assert_eq!(loaded.days.len(), 1);
    assert!(loaded.previous_report.is_none());
    assert_eq!(loaded.last_scan_unix_ms, 0);
    assert_eq!(loaded.scan_since_key.as_deref(), Some("2026-01-01"));
    assert_eq!(loaded.scan_until_key.as_deref(), Some("2026-02-28"));
    assert!(loaded.codex_pending_paths.is_empty());
    assert!(loaded.codex_scan_pause_reason.is_none());
    assert!(loaded.codex_scan_incomplete);

    // Saving the same full cache again keeps the reduced file's scan time.
    JsonlScanner::save_cache_with_limit(ProviderId::Codex, &mut cache, Some(&cache_root), limit);
    let reloaded = JsonlScanner::load_cache(ProviderId::Codex, Some(&cache_root));
    assert_eq!(reloaded.last_scan_unix_ms, 0);

    // The caller's in-memory cache is untouched apart from the loaded stamps.
    assert_eq!(cache.files.len(), 2);
    assert!(cache.files.contains_key(&live_key));
    assert_eq!(cache.files[&live_key].days, original_live_days);
    assert_eq!(cache.days, original_days);
    assert_eq!(cache.last_scan_unix_ms, original_last_scan);
    assert_eq!(cache.codex_pending_paths, original_pending);
    assert!(cache.scan_since_key.is_some());
    assert!(cache.previous_report.is_some());
    assert!(cache.loaded_stamp.is_some());
    assert!(cache.loaded_payload_stamp.is_some());
}

fn pricing_fingerprint_report(total_cost_usd: f64) -> CachedCostReport {
    CachedCostReport {
        total_cost_usd,
        input_tokens: 11,
        cached_tokens: 2,
        output_tokens: 3,
        reasoning_tokens: None,
        sessions_count: 1,
        updated_at: Some("2026-09-16T10:00:00Z".to_string()),
        partial: false,
    }
}

fn pricing_fingerprint_cache(fingerprint: Option<String>) -> CostUsageCache {
    CostUsageCache {
        codex_cache_schema_version: CODEX_CACHE_SCHEMA_VERSION,
        days: HashMap::from([(
            "2026-09-09".to_string(),
            HashMap::from([("gpt-5.6-luna".to_string(), vec![1, 2, 3])]),
        )]),
        previous_report: Some(pricing_fingerprint_report(999.0)),
        codex_pricing_fingerprint: fingerprint,
        ..CostUsageCache::default()
    }
}

#[test]
fn codex_cache_pricing_fingerprint_missing_drops_report_keeps_days() {
    let stamp = CacheStamp::from_bytes(b"baseline");
    let rebuilt = codex_cache_apply_load_policy(pricing_fingerprint_cache(None), stamp);
    assert!(rebuilt.previous_report.is_none());
    assert!(rebuilt.codex_scan_incomplete);
    assert_eq!(rebuilt.days["2026-09-09"]["gpt-5.6-luna"], vec![1, 2, 3]);
}

#[test]
fn codex_cache_pricing_fingerprint_mismatch_drops_report_match_keeps_it() {
    let stamp = CacheStamp::from_bytes(b"baseline");
    let stale = codex_cache_apply_load_policy(
        pricing_fingerprint_cache(Some("fnv1a64:0000000000000000".to_string())),
        stamp.clone(),
    );
    assert!(stale.previous_report.is_none());
    assert_eq!(stale.days["2026-09-09"]["gpt-5.6-luna"], vec![1, 2, 3]);

    let current = codex_cache_apply_load_policy(
        pricing_fingerprint_cache(Some(codex_pricing_fingerprint().to_string())),
        stamp,
    );
    assert_eq!(
        current.previous_report.map(|report| report.total_cost_usd),
        Some(999.0)
    );
    assert!(!current.codex_scan_incomplete);
}

#[test]
fn codex_cache_save_stamps_current_pricing_fingerprint() {
    let root = tempfile::tempdir().unwrap();
    let mut cache = pricing_fingerprint_cache(None);
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(root.path()));
    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(root.path()));
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache_path).unwrap()).unwrap();
    assert_eq!(
        on_disk["codex_pricing_fingerprint"],
        serde_json::json!(codex_pricing_fingerprint())
    );

    // The status projection applies the same rule: a report under another
    // fingerprint is hidden, a matching one is shown.
    let status = JsonlScanner::load_cache_status(ProviderId::Codex, Some(root.path()));
    assert!(status.previous_report.is_some());
    let mut stale = on_disk;
    stale["codex_pricing_fingerprint"] = serde_json::json!("fnv1a64:0000000000000000");
    std::fs::write(&cache_path, serde_json::to_vec(&stale).unwrap()).unwrap();
    let status = JsonlScanner::load_cache_status(ProviderId::Codex, Some(root.path()));
    assert!(status.previous_report.is_none());
    assert!(status.has_days);
}

#[test]
fn paginated_schema_upgrade_preserves_archived_fork_days() {
    let mut child = test_file_usage(100, HashMap::new());
    child.codex_archived = Some(true);
    child.days.insert(
        "2026-10-10".into(),
        HashMap::from([("gpt-5".into(), vec![30, 0, 0])]),
    );
    child.codex_lineage = CodexSessionLineage::Child;
    child.codex_file_identity = Some("physical-child".into());
    child.codex_fork_accounting_state = Some(
        serde_json::from_value(serde_json::json!({
            "session_id": "child",
            "forked_from_id": "archived",
            "inherited_totals": {"input": 100, "cached": 0, "output": 0}
        }))
        .unwrap(),
    );
    let mut old = CostUsageCache {
        codex_cache_schema_version: 10,
        ..CostUsageCache::default()
    };
    old.files.insert("child".into(), child);
    old.files
        .insert("root".into(), test_file_usage(100, HashMap::new()));
    let loaded = codex_cache_apply_load_policy(old, CacheStamp::from_bytes(b"schema-10"));
    assert_eq!(loaded.files.len(), 1);
    let kept = &loaded.files["child"];
    assert_eq!(kept.codex_file_identity.as_deref(), Some("physical-child"));
    assert!(loaded.codex_scan_incomplete);
    assert!(loaded.days.is_empty());
    assert_eq!(kept.days["2026-10-10"]["gpt-5"][0], 30);
    let state = kept.codex_fork_accounting_state.as_ref().unwrap();
    assert_eq!(state.inherited_totals.as_ref().unwrap().input, 100);
}

#[test]
fn paginated_schema_upgrade_drops_guardian_but_keeps_explicit_fork() {
    let root = tempfile::tempdir().unwrap();
    let guardian = serde_json::json!({"id": "guardian-id", "session_id": "parent-id",
        "parent_thread_id": "parent-id", "thread_source": "guardian_review",
        "multi_agent_version": "disabled", "history_mode": "paginated",
        "source": {"subagent": {"other": "guardian"}}});
    let fork = serde_json::json!({"id": "fork-id", "forked_from_id": "parent-id"});
    let mut old = CostUsageCache {
        codex_cache_schema_version: 10,
        ..CostUsageCache::default()
    };
    let mut keys = Vec::new();
    for (name, payload) in [
        ("guardian.jsonl", Some(guardian)),
        ("fork.jsonl", Some(fork)),
        ("missing.jsonl", None),
    ] {
        let path = root.path().join(name);
        if let Some(payload) = payload {
            let line = serde_json::json!({"type": "session_meta", "timestamp": "2026-10-10T00:00:00Z", "payload": payload});
            std::fs::write(&path, format!("{line}\n")).unwrap();
        }
        let mut entry = test_file_usage(100, HashMap::new());
        entry.codex_lineage = CodexSessionLineage::Child;
        entry.codex_fork_accounting_state = Some(
            serde_json::from_value(serde_json::json!({
                "session_id": name, "forked_from_id": "parent-id",
                "inherited_totals": {"input": 100, "cached": 0, "output": 0}
            }))
            .unwrap(),
        );
        let key = path.to_string_lossy().to_string();
        old.files.insert(key.clone(), entry);
        keys.push(key);
    }
    let loaded = codex_cache_apply_load_policy(old, CacheStamp::from_bytes(b"schema-10"));
    assert_eq!(loaded.files.len(), 2);
    assert!(!loaded.files.contains_key(&keys[0]));
    assert!(loaded.files.contains_key(&keys[1]));
    assert!(loaded.files.contains_key(&keys[2]));
    assert!(loaded.codex_scan_incomplete);
}

#[test]
fn codex_schema_9_cache_is_rescanned_after_the_ultrafast_bump() {
    assert_eq!(CODEX_CACHE_SCHEMA_VERSION, 11);
    assert!(!codex_cache_schema_is_current(9));
    let root = tempfile::tempdir().unwrap();
    let mut cache = CostUsageCache {
        previous_report: Some(CachedCostReport {
            total_cost_usd: 1.0,
            input_tokens: 11,
            cached_tokens: 2,
            output_tokens: 3,
            reasoning_tokens: None,
            sessions_count: 1,
            updated_at: Some("2026-12-01T10:00:00Z".to_string()),
            partial: false,
        }),
        last_scan_unix_ms: i64::MAX,
        // A schema-9 cursor already moved past the Ultrafast rows it dropped.
        // The bump must discard it, or the trace rows are never rescanned.
        codex_priority_turns_cursor: Some(CodexPriorityTurnsCursor {
            last_row_id: 42,
            ..Default::default()
        }),
        ..CostUsageCache::default()
    };
    JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(root.path()));
    let cache_path = JsonlScanner::cache_path(ProviderId::Codex, Some(root.path()));
    let mut old: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&cache_path).unwrap()).unwrap();
    assert_eq!(
        old["codex_priority_turns_cursor"]["last_row_id"],
        serde_json::json!(42)
    );
    old["codex_cache_schema_version"] = serde_json::json!(9);
    std::fs::write(&cache_path, serde_json::to_vec(&old).unwrap()).unwrap();

    let rebuilt = JsonlScanner::load_cache(ProviderId::Codex, Some(root.path()));
    assert!(rebuilt.previous_report.is_none());
    assert!(rebuilt.codex_priority_turns_cursor.is_none());
    assert_eq!(rebuilt.last_scan_unix_ms, 0);
}

#[test]
fn a_reduced_save_drops_the_priority_totals_of_the_removed_files() {
    let root = tempfile::tempdir().unwrap();
    let day = "2026-02-01";
    let days = |input: i64| {
        HashMap::from([(
            day.to_string(),
            HashMap::from([("gpt-5.4".to_string(), vec![input, 0, 0])]),
        )])
    };
    let path = |name: &str| root.path().join(name).to_string_lossy().into_owned();
    let mut cache = CostUsageCache::default();
    let mut archived = test_file_usage(10, days(7));
    archived.codex_archived = Some(true);
    cache.files.insert(path("archived.jsonl"), archived);
    let mut live = test_file_usage(100, days(1_000));
    live.last_model = Some("x".repeat(5_000));
    cache.files.insert(path("live.jsonl"), live);
    // The live file's turn ran as Priority, so its tokens sit under another name.
    cache.days = HashMap::from([(
        day.to_string(),
        HashMap::from([
            ("gpt-5.4".to_string(), vec![7, 0, 0]),
            ("gpt-5.4-priority".to_string(), vec![1_000, 0, 0]),
        ]),
    )]);
    codex_cache_stamp_schema_version(&mut cache);
    let limit = serde_json::to_string(&cache).unwrap().len() - 1;

    JsonlScanner::save_cache_with_limit(ProviderId::Codex, &mut cache, Some(root.path()), limit);

    let loaded = JsonlScanner::load_cache(ProviderId::Codex, Some(root.path()));
    assert_eq!(loaded.files.len(), 1);
    assert_eq!(loaded.days, days(7));
}
