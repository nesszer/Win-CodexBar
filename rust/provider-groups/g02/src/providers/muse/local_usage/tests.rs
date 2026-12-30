#[cfg(test)]
mod tests {
    use super::parse::read_bounded_line;
    use super::*;
    use tempfile::tempdir;

    fn record(id: &str, micros: u64, kind: &str, usage: &str, model: &str) -> String {
        format!(
            r#"{{"schema_version":1,"id":"{id}","recorded_at":{micros},"record_type":"event","payload_type":"runtime.session","payload_schema_version":1,"payload":{{"event":{{"kind":"{kind}","model":"{model}","usage":{usage}}}}}}}"#
        )
    }

    #[test]
    fn parses_token_turns_without_double_counting_cache_or_reasoning() {
        let value = record(
            "e1",
            1_788_177_600_000_000,
            "model_completed",
            r#"{"input_tokens":10,"output_tokens":2,"cached_tokens":9,"reasoning_tokens":1}"#,
            "muse-1",
        );
        assert_eq!(
            parse_line(value.as_bytes()).unwrap().unwrap().total_tokens,
            12
        );
    }

    #[test]
    fn ignores_telemetry_and_rejects_unknown_token_shapes() {
        let telemetry = record(
            "e1",
            1_788_177_600_000_000,
            "resource_usage_sampled",
            r#"{"cpu_self_ms":1}"#,
            "unknown",
        );
        assert_eq!(parse_line(telemetry.as_bytes()).unwrap(), None);
        let unknown = record(
            "e2",
            1_788_177_600_000_000,
            "future_inference",
            r#"{"input_tokens":1,"output_tokens":1}"#,
            "muse-1",
        );
        assert_eq!(parse_line(unknown.as_bytes()), Err(()));

        let schema_drift = telemetry.replace("\"schema_version\":1", "\"schema_version\":2");
        assert_eq!(parse_line(schema_drift.as_bytes()), Err(()));
    }

    #[test]
    fn scans_deduplicated_events_and_reuses_cache() {
        let root = tempdir().unwrap();
        let session = root.path().join("2026/08/31/a");
        fs::create_dir_all(&session).unwrap();
        let first = record(
            "first",
            1_788_177_600_000_000,
            "model_completed",
            r#"{"input_tokens":10,"output_tokens":2}"#,
            "muse-1",
        );
        let second = record(
            "second",
            1_788_177_601_000_000,
            "model_completed",
            r#"{"input_tokens":20,"output_tokens":4}"#,
            "muse-1",
        );
        fs::write(
            session.join("session.jsonl"),
            format!("{first}\n{second}\n{first}\n"),
        )
        .unwrap();
        let duplicate_session = root.path().join("2026/08/31/b");
        fs::create_dir_all(&duplicate_session).unwrap();
        fs::write(
            duplicate_session.join("session.jsonl"),
            format!("{first}\n"),
        )
        .unwrap();
        let cache = tempdir().unwrap();
        let cold = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        let warm = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cold.coverage, LocalHistoryCoverage::Complete);
        assert_eq!(cold.total_tokens, Some(36));
        assert_eq!(cold.session_count, 1);
        assert_eq!(warm.total_tokens, cold.total_tokens);
    }

    #[test]
    fn an_unchanged_tree_does_not_rewrite_the_cache_artifact() {
        let root = tempdir().unwrap();
        let first_session = root.path().join("2026/08/31/a");
        let second_session = root.path().join("2026/08/31/b");
        fs::create_dir_all(&first_session).unwrap();
        fs::create_dir_all(&second_session).unwrap();
        let first = record(
            "first",
            1_788_177_600_000_000,
            "model_completed",
            r#"{"input_tokens":10,"output_tokens":2}"#,
            "muse-1",
        );
        let second = record(
            "second",
            1_788_177_601_000_000,
            "model_completed",
            r#"{"input_tokens":20,"output_tokens":4}"#,
            "muse-1",
        );
        fs::write(first_session.join("session.jsonl"), format!("{first}\n")).unwrap();
        fs::write(second_session.join("session.jsonl"), format!("{second}\n")).unwrap();
        let cache = tempdir().unwrap();
        let cold = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cold.total_tokens, Some(36));
        let artifact = super::cache::cache_path(cache.path());
        let before = file_stamp(&artifact).unwrap();

        let warm = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(warm.total_tokens, cold.total_tokens);
        assert_eq!(file_stamp(&artifact).unwrap(), before);

        fs::remove_dir_all(&second_session).unwrap();
        let pruned = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(pruned.total_tokens, Some(12));
        assert_ne!(file_stamp(&artifact).unwrap(), before);
    }

    #[test]
    fn aggregate_overflow_downgrades_coverage_without_publishing_total() {
        let root = tempdir().unwrap();
        let first_session = root.path().join("2026/08/30/first");
        let second_session = root.path().join("2026/08/31/second");
        fs::create_dir_all(&first_session).unwrap();
        fs::create_dir_all(&second_session).unwrap();
        let value = u64::MAX;
        fs::write(
            first_session.join("session.jsonl"),
            record(
                "first",
                1_777_000_000_000_000,
                "model_completed",
                &format!(r#"{{"input_tokens":{value},"output_tokens":0}}"#),
                "muse-1",
            ),
        )
        .unwrap();
        fs::write(
            second_session.join("session.jsonl"),
            record(
                "second",
                1_777_086_400_000_000,
                "model_completed",
                &format!(r#"{{"input_tokens":{value},"output_tokens":0}}"#),
                "muse-1",
            ),
        )
        .unwrap();

        let report = scan_in(
            root.path(),
            tempdir().unwrap().path(),
            "2026-04-01",
            "2026-12-31",
            None,
        );
        assert_eq!(report.total_tokens, None);
        assert_eq!(report.coverage, LocalHistoryCoverage::Partial);
    }

    #[test]
    fn complete_scan_with_only_ignored_records_is_a_known_zero() {
        let root = tempdir().unwrap();
        let session = root.path().join("2026/08/31/empty");
        fs::create_dir_all(&session).unwrap();
        fs::write(
            session.join("session.jsonl"),
            record(
                "telemetry",
                1_788_177_600_000_000,
                "resource_usage_sampled",
                r#"{"cpu_self_ms":1}"#,
                "unknown",
            ),
        )
        .unwrap();

        let report = scan_in(
            root.path(),
            tempdir().unwrap().path(),
            "2026-08-31",
            "2026-08-31",
            None,
        );
        assert!(report.is_available());
        assert!(report.is_complete());
        assert_eq!(report.total_tokens, Some(0));
        assert_eq!(report.coverage, LocalHistoryCoverage::Complete);
    }

    #[test]
    fn discovery_errors_downgrade_coverage() {
        let root = tempdir().unwrap();
        fs::write(root.path().join("2026"), b"not a directory").unwrap();

        let report = scan_in(
            root.path(),
            tempdir().unwrap().path(),
            "2026-08-31",
            "2026-08-31",
            None,
        );
        assert!(!report.is_complete());
        assert_eq!(report.coverage, LocalHistoryCoverage::Partial);
    }

    #[test]
    fn old_malformed_history_does_not_downgrade_current_window() {
        let root = tempdir().unwrap();
        let old_session = root.path().join("2020/01/01/old");
        fs::create_dir_all(&old_session).unwrap();
        fs::write(old_session.join("session.jsonl"), b"not-json\n").unwrap();

        let report = scan_in(
            root.path(),
            tempdir().unwrap().path(),
            "2026-08-31",
            "2026-08-31",
            None,
        );
        assert_eq!(report.coverage, LocalHistoryCoverage::Complete);
        assert_eq!(report.total_tokens, Some(0));
    }

    #[test]
    fn continuing_session_in_old_directory_contributes_current_event() {
        let root = tempdir().unwrap();
        let old_session = root.path().join("2020/01/01/old");
        fs::create_dir_all(&old_session).unwrap();
        fs::write(
            old_session.join("session.jsonl"),
            record(
                "current",
                1_788_177_600_000_000,
                "model_completed",
                r#"{"input_tokens":10,"output_tokens":2}"#,
                "muse-1",
            ),
        )
        .unwrap();

        let report = scan_in(
            root.path(),
            tempdir().unwrap().path(),
            "2026-08-31",
            "2026-08-31",
            None,
        );
        assert_eq!(report.coverage, LocalHistoryCoverage::Complete);
        assert_eq!(report.total_tokens, Some(12));
        assert_eq!(report.session_count, 1);
    }

    #[test]
    fn oversized_line_is_discarded_without_consuming_the_next_record() {
        let mut input = vec![b'x'; MAX_LINE_BYTES + 1];
        input.push(b'\n');
        input.extend_from_slice(b"{}\n");
        let mut reader = BufReader::new(std::io::Cursor::new(input));
        assert!(
            read_bounded_line(&mut reader, MAX_LINE_BYTES)
                .unwrap()
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            read_bounded_line(&mut reader, MAX_LINE_BYTES)
                .unwrap()
                .unwrap(),
            b"{}\n"
        );
    }

    #[test]
    fn content_digest_changes_when_same_size_content_changes() {
        let dir = tempdir().unwrap();
        let path = dir.path().join("session.jsonl");
        fs::write(&path, b"aaaaaaaa").unwrap();
        let stamp = file_stamp(&path).unwrap();
        let mut state = ScanState {
            started: SystemTime::now(),
            files: 0,
            bytes: 0,
            retained_event_bytes: 0,
            cancelled: None,
        };
        let before = digest_bytes(&path, &stamp, &mut state).unwrap();
        fs::write(&path, b"bbbbbbbb").unwrap();
        let after = digest_bytes(&path, &stamp, &mut state);
        assert_ne!(after.as_deref(), Some(before.as_str()));
    }

    fn write_log(root: &Path, day_path: &str, session: &str, lines: &[String]) {
        let dir = root.join(day_path).join(session);
        fs::create_dir_all(&dir).unwrap();
        let mut content = String::new();
        for line in lines {
            content.push_str(line);
            content.push('\n');
        }
        fs::write(dir.join("session.jsonl"), content).unwrap();
    }

    fn token_record(id: &str, micros: u64) -> String {
        record(
            id,
            micros,
            "model_completed",
            r#"{"input_tokens":10,"output_tokens":2}"#,
            "muse-1",
        )
    }

    fn unknown_token_record(id: &str, micros: u64) -> String {
        record(
            id,
            micros,
            "future_inference",
            r#"{"input_tokens":5,"output_tokens":1}"#,
            "muse-1",
        )
    }

    #[test]
    fn unchanged_partial_log_is_reused_and_stays_partial() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "sess",
            &[
                token_record("e1", base),
                unknown_token_record("future", base),
            ],
        );
        let cache = tempdir().unwrap();
        reset_parse_calls();
        let cold = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cold.coverage, LocalHistoryCoverage::Partial);
        assert_eq!(cold.total_tokens, Some(12));
        assert_eq!(parse_calls(), 1);

        reset_parse_calls();
        let warm = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(warm.coverage, LocalHistoryCoverage::Partial);
        assert_eq!(warm.total_tokens, Some(12));
        assert_eq!(parse_calls(), 0);
    }

    #[test]
    fn narrower_then_wider_range_reuses_only_covered_cache_entries() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        let old = token_record("old", base - 35 * 86400 * 1_000_000);
        let current = token_record("current", base);
        let later = token_record("later", base + 86400 * 1_000_000);
        write_log(
            root.path(),
            "2026/07/27",
            "long-lived",
            &[old, current, later],
        );
        let cache = tempdir().unwrap();

        reset_parse_calls();
        let narrow = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(narrow.coverage, LocalHistoryCoverage::Complete);
        assert_eq!(narrow.total_tokens, Some(12));
        assert_eq!(parse_calls(), 1);

        reset_parse_calls();
        let cached_narrow = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cached_narrow.total_tokens, Some(12));
        assert_eq!(parse_calls(), 0);

        reset_parse_calls();
        let wider_until = scan_in(root.path(), cache.path(), "2026-08-31", "2026-09-01", None);
        assert_eq!(wider_until.total_tokens, Some(24));
        assert_eq!(parse_calls(), 1);

        reset_parse_calls();
        let wide = scan_in(root.path(), cache.path(), "2026-07-01", "2026-09-01", None);
        assert_eq!(wide.coverage, LocalHistoryCoverage::Complete);
        assert_eq!(wide.total_tokens, Some(36));
        assert_eq!(parse_calls(), 1);

        reset_parse_calls();
        let cached_wide = scan_in(root.path(), cache.path(), "2026-07-01", "2026-09-01", None);
        assert_eq!(cached_wide.total_tokens, Some(36));
        assert_eq!(parse_calls(), 0);

        reset_parse_calls();
        let cached_narrow_again =
            scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cached_narrow_again.total_tokens, Some(12));
        assert_eq!(parse_calls(), 0);
    }

    #[test]
    fn line_limit_change_clears_cached_files() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "sess",
            &[token_record("e1", base)],
        );
        let cache = tempdir().unwrap();
        reset_parse_calls();
        let cold = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cold.total_tokens, Some(12));
        assert_eq!(parse_calls(), 1);

        let mut cached = load_cache(cache.path(), root.path());
        assert_eq!(cached.line_byte_limit, Some(MAX_LINE_BYTES));
        assert_eq!(cached.files.len(), 1);
        cached.line_byte_limit = Some(32);
        save_cache(cache.path(), root.path(), cached);

        reset_parse_calls();
        let warm = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(warm.total_tokens, Some(12));
        assert_eq!(parse_calls(), 1);
        assert_eq!(
            load_cache(cache.path(), root.path()).line_byte_limit,
            Some(MAX_LINE_BYTES)
        );
    }

    #[test]
    fn complete_discovery_prunes_deleted_files_even_when_partial() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "keep",
            &[
                token_record("e1", base),
                unknown_token_record("future", base),
            ],
        );
        write_log(
            root.path(),
            "2026/08/31",
            "drop",
            &[token_record("e2", base)],
        );
        let cache = tempdir().unwrap();
        reset_parse_calls();
        let cold = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cold.coverage, LocalHistoryCoverage::Partial);
        assert_eq!(cold.total_tokens, Some(24));

        fs::remove_dir_all(root.path().join("2026/08/31/drop")).unwrap();
        reset_parse_calls();
        let warm = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(warm.coverage, LocalHistoryCoverage::Partial);
        assert_eq!(warm.total_tokens, Some(12));
        assert_eq!(parse_calls(), 0);
        let cached = load_cache(cache.path(), root.path());
        assert_eq!(cached.files.len(), 1);
        assert!(cached.files.keys().all(|path| path.contains("keep")));
    }

    #[test]
    fn tampered_cached_event_is_not_reused() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "sess",
            &[
                token_record("e1", base),
                unknown_token_record("future", base),
            ],
        );
        let cache = tempdir().unwrap();
        let cold = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(cold.total_tokens, Some(12));

        let mut cached = load_cache(cache.path(), root.path());
        let path = cached.files.keys().next().unwrap().clone();
        cached.files.get_mut(&path).unwrap().events[0].total_tokens += 1;
        save_cache(cache.path(), root.path(), cached);

        reset_parse_calls();
        let repaired = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(repaired.coverage, LocalHistoryCoverage::Partial);
        assert_eq!(repaired.total_tokens, Some(12));
        assert_eq!(parse_calls(), 1);
    }

    fn pricing_event(
        model: &str,
        input: u64,
        output: u64,
        cache_read: u64,
        cache_write: u64,
    ) -> Event {
        Event {
            id: "rate".to_string(),
            day: "2026-08-31".to_string(),
            model: model.to_string(),
            input_tokens: input,
            output_tokens: output,
            cache_read_tokens: cache_read,
            cache_write_tokens: cache_write,
            reasoning_tokens: 0,
            total_tokens: input + output,
        }
    }

    #[test]
    fn ember_switches_the_whole_request_to_long_context_rates_above_200k_input_tokens() {
        let custom = CustomPricing::default();
        let at_limit = pricing_event("muse-ember-1.0", 200_000, 100, 200_000, 0);
        let actual = pricing::estimate(&at_limit, &custom).unwrap();
        assert!((actual - 0.00085).abs() < 1e-9, "{actual}");
        let above = pricing_event("muse-ember-1.0", 200_001, 100, 200_000, 0);
        let actual = pricing::estimate(&above, &custom).unwrap();
        assert!((actual - 0.0025503).abs() < 1e-9, "{actual}");
    }

    #[test]
    fn published_muse_rates_charge_each_token_once() {
        let cases = [
            ("muse-wonder-1.0", 24.20),
            ("muse-spark-1.1", 5.65),
            ("muse-spark-1.2", 5.65),
            ("muse-spark-1.3", 5.65),
            ("muse-spark-1.2-contributor", 0.302),
            ("muse-spark-1.3-contributor", 0.302),
            ("muse-ember-1.0", 1.812),
            ("muse-ember-1.1", 0.422),
        ];
        for (model, expected) in cases {
            let event = pricing_event(model, 2_000_000, 1_000_000, 1_000_000, 0);
            let actual = pricing::estimate(&event, &CustomPricing::default()).unwrap();
            assert!(
                (actual - expected).abs() < 1e-9,
                "{model}: {actual} != {expected}"
            );
        }
        assert_eq!(
            pricing::estimate(
                &pricing_event("muse-custom-model", 100, 10, 0, 0),
                &CustomPricing::default()
            ),
            None
        );
    }

    #[test]
    fn custom_rates_override_published_rates_and_price_cache_writes_once() {
        let event = pricing_event("muse-custom-model", 1_000, 100, 200, 300);
        let with_writes = CustomPricing::parse(
            br#"{"muse/muse-custom-model":{"input":1,"output":10,"cacheRead":0.1,"cacheWrite":2}}"#,
        );
        let actual = pricing::estimate(&event, &with_writes).unwrap();
        assert!((actual - 0.00212).abs() < 1e-9, "{actual}");
        let ordinary = CustomPricing::parse(
            br#"{"muse/muse-custom-model":{"input":1,"output":10,"cacheRead":0.1}}"#,
        );
        let actual = pricing::estimate(&event, &ordinary).unwrap();
        assert!((actual - 0.00182).abs() < 1e-9, "{actual}");
        let overlapping = pricing_event("muse-custom-model", 1_000, 100, 200, 900);
        assert_eq!(pricing::estimate(&overlapping, &with_writes), None);
    }

    #[test]
    fn scan_prices_known_models_and_marks_unpriced_requests() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "sess",
            &[
                record(
                    "wonder",
                    base,
                    "model_completed",
                    r#"{"input_tokens":100,"output_tokens":10}"#,
                    "muse-wonder-1.0",
                ),
                record(
                    "custom",
                    base + 1,
                    "model_completed",
                    r#"{"input_tokens":100,"output_tokens":10}"#,
                    "muse-custom-model",
                ),
                record(
                    "plain",
                    base + 2,
                    "model_completed",
                    r#"{"input_tokens":100,"output_tokens":10}"#,
                    "muse-other",
                ),
            ],
        );
        let cache = tempdir().unwrap();
        let report = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert_eq!(report.coverage, LocalHistoryCoverage::Complete);
        assert_eq!(report.total_tokens, Some(330));
        assert_eq!(report.cost_estimate.coverage.estimated, 1);
        assert_eq!(report.cost_estimate.coverage.unpriced, 2);
        let day = &report.daily[0];
        assert_eq!(day.unpriced_count, 2);
        let wonder_cost = 100.0 * 4.0 / 1e6 + 10.0 * 20.0 / 1e6;
        assert!((day.cost_usd.unwrap() - wonder_cost).abs() < 1e-12);
        assert!((report.cost_estimate.known_subtotal_usd.unwrap() - wonder_cost).abs() < 1e-12);
        let summary: crate::spend_contract::LocalTokenHistorySummary = report.clone().into();
        assert_eq!(summary.total_tokens, 330);
        assert!(!summary.lower_bound);
        assert_eq!(
            summary.cost_estimate.known_subtotal_usd,
            report.cost_estimate.known_subtotal_usd
        );

        let custom = CustomPricing::parse(
            br#"{"muse/muse-custom-model":{"input":8,"output":40,"cacheRead":0.2}}"#,
        );
        let priced = scan_in_with_pricing(
            root.path(),
            cache.path(),
            "2026-08-31",
            "2026-08-31",
            None,
            &custom,
        );
        assert_eq!(priced.cost_estimate.coverage.estimated, 2);
        assert_eq!(priced.cost_estimate.coverage.unpriced, 1);
        assert_eq!(priced.daily[0].unpriced_count, 1);
        let custom_cost = 100.0 * 8.0 / 1e6 + 10.0 * 40.0 / 1e6;
        assert!((priced.daily[0].cost_usd.unwrap() - (wonder_cost + custom_cost)).abs() < 1e-12);
    }

    #[test]
    fn partial_priced_scan_keeps_the_subtotal_and_marks_a_lower_bound() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "sess",
            &[
                record(
                    "wonder",
                    base,
                    "model_completed",
                    r#"{"input_tokens":100,"output_tokens":10}"#,
                    "muse-wonder-1.0",
                ),
                unknown_token_record("future", base),
            ],
        );
        let report = scan_in(
            root.path(),
            tempdir().unwrap().path(),
            "2026-08-31",
            "2026-08-31",
            None,
        );
        assert_eq!(report.coverage, LocalHistoryCoverage::Partial);
        assert_eq!(report.cost_estimate.coverage.estimated, 1);
        let summary: crate::spend_contract::LocalTokenHistorySummary = report.into();
        assert!(summary.lower_bound);
        let wonder_cost = 100.0 * 4.0 / 1e6 + 10.0 * 20.0 / 1e6;
        assert!((summary.cost_estimate.known_subtotal_usd.unwrap() - wonder_cost).abs() < 1e-12);
    }

    #[test]
    fn an_unreadable_root_is_withheld_and_a_missing_one_is_not() {
        let cache = tempdir().unwrap();
        let scan = |root: &Path| scan_in(root, cache.path(), "2026-08-31", "2026-08-31", None);
        let missing = scan(&cache.path().join("absent"));
        assert_eq!(missing.coverage, LocalHistoryCoverage::Unavailable);
        // A NUL in the path fails the metadata read with something other than "not found".
        let unreadable = scan(Path::new("bad\0root"));
        assert_eq!(unreadable.coverage, LocalHistoryCoverage::Partial);
        assert!(!unreadable.is_available());
    }

    #[test]
    fn contradictory_event_ids_are_unavailable() {
        let root = tempdir().unwrap();
        let base = 1_788_177_600_000_000_u64;
        write_log(
            root.path(),
            "2026/08/31",
            "sess",
            &[
                token_record("e1", base),
                record(
                    "e1",
                    base,
                    "model_completed",
                    r#"{"input_tokens":99,"output_tokens":1}"#,
                    "muse-1",
                ),
            ],
        );
        let cache = tempdir().unwrap();
        let report = scan_in(root.path(), cache.path(), "2026-08-31", "2026-08-31", None);
        assert!(!report.trustworthy);
        assert!(!report.is_available());
        assert!(report.daily.is_empty());
        assert_eq!(report.total_tokens, None);
        let summary = crate::spend_contract::LocalTokenHistorySummary::from(report);
        assert!(summary.published_tokens().is_none());
        assert!(!summary.lower_bound);
    }
}
