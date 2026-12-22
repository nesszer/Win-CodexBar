use super::*;

#[test]
fn session_meta_paginated_v2_subagents_have_independent_usage_identity() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("subagent.jsonl");
    for source in [
        serde_json::json!({"thread_source": "subagent"}),
        serde_json::json!({"source": {"subagent": {"thread_spawn": {
            "parent_thread_id": "parent-id", "depth": 1
        }}}}),
    ] {
        let mut payload = serde_json::json!({
            "id": "child-id",
            "session_id": "parent-id",
            "forked_from_id": "parent-id",
            "parent_thread_id": "parent-id",
            "history_mode": "paginated",
            "subagent_history_start_ordinal": 42,
            "multi_agent_version": "v2"
        });
        payload
            .as_object_mut()
            .unwrap()
            .extend(source.as_object().unwrap().clone());
        let row = serde_json::json!({
            "type": "session_meta",
            "timestamp": "2026-09-17T10:00:00Z",
            "payload": payload
        });
        std::fs::write(&path, format!("{row}\n")).unwrap();

        let metadata = JsonlScanner::read_codex_session_metadata(&path).unwrap();
        assert_eq!(metadata.session_id.as_deref(), Some("child-id"));
        assert_eq!(metadata.forked_from_id, None, "source: {source}");
        assert_eq!(
            metadata.fork_timestamp.as_deref(),
            Some("2026-09-17T10:00:00Z")
        );
    }
}

#[test]
fn session_meta_creator_account_flags_only_non_blank_ids() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("creator.jsonl");
    for (payload, expected) in [
        (
            serde_json::json!({"id": "s", "creator_account_id": "acct-123"}),
            true,
        ),
        (
            serde_json::json!({"id": "s", "creator_account_id": "  "}),
            false,
        ),
        (
            serde_json::json!({"id": "s", "creator_account_id": null}),
            false,
        ),
        (serde_json::json!({"id": "s"}), false),
    ] {
        let row = serde_json::json!({"type": "session_meta", "payload": payload});
        std::fs::write(&path, format!("{row}\n")).unwrap();
        let metadata = JsonlScanner::read_codex_session_metadata(&path).unwrap();
        assert_eq!(metadata.has_creator_account, expected, "payload: {payload}");
    }
}

#[test]
fn source_rows_key_auto_review_requests_only_for_chatgpt_rollouts() {
    let root = tempfile::tempdir().unwrap();
    let after = "2026-10-06T08:00:00Z";
    for (creator, expected_model) in [
        (Some("acct-123"), "codex-auto-review-included"),
        (None, "codex-auto-review"),
    ] {
        let mut payload = serde_json::json!({"id": "auto-review-session"});
        if let Some(creator) = creator {
            payload["creator_account_id"] = serde_json::json!(creator);
        }
        let lines = [
            serde_json::json!({"type": "session_meta", "timestamp": after, "payload": payload}),
            serde_json::json!({
                "type": "turn_context", "timestamp": after,
                "payload": {"model": "codex-auto-review"}
            }),
            serde_json::json!({
                "type": "event_msg", "timestamp": after,
                "payload": {"type": "token_count", "info": {"last_token_usage": {
                    "input_tokens": 100, "cached_input_tokens": 20, "output_tokens": 10
                }}}
            }),
        ];
        let body: String = lines.iter().map(|line| format!("{line}\n")).collect();
        let path = root
            .path()
            .join(format!("rollout-creator-{}.jsonl", creator.is_some()));
        std::fs::write(&path, body).unwrap();
        let range = CostUsageDayRange::new(
            chrono::NaiveDate::from_ymd_opt(2026, 10, 1).unwrap(),
            chrono::NaiveDate::from_ymd_opt(2026, 10, 31).unwrap(),
        );
        let rows = read_source_rows(&path, &range).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].model, expected_model, "creator: {creator:?}");
        assert_eq!(rows[0].input, 100);
    }
}

#[test]
fn session_meta_incomplete_v2_markers_preserve_inherited_fork_accounting() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("fork.jsonl");
    for markers in [
        serde_json::json!({"history_mode": "paginated", "multi_agent_version": "v2"}),
        serde_json::json!({
            "history_mode": "paginated", "multi_agent_version": "v2", "thread_source": "cli"
        }),
        serde_json::json!({"history_mode": "paginated", "thread_source": "subagent"}),
        serde_json::json!({"multi_agent_version": "v2", "thread_source": "subagent"}),
        serde_json::json!({
            "history_mode": "paginated", "multi_agent_version": "v1", "thread_source": "subagent"
        }),
        serde_json::json!({
            "history_mode": "full", "multi_agent_version": "v2", "thread_source": "subagent"
        }),
        serde_json::json!({
            "history_mode": "paginated", "multi_agent_version": "v2",
            "source": {"subagent": {"thread_spawn": null}}
        }),
    ] {
        let mut payload = serde_json::json!({
            "id": "child-id",
            "session_id": "parent-id",
            "forked_from_id": "parent-id"
        });
        payload
            .as_object_mut()
            .unwrap()
            .extend(markers.as_object().unwrap().clone());
        let row = serde_json::json!({"type": "session_meta", "payload": payload});
        std::fs::write(&path, format!("{row}\n")).unwrap();

        let metadata = JsonlScanner::read_codex_session_metadata(&path).unwrap();
        assert_eq!(metadata.session_id.as_deref(), Some("child-id"));
        assert_eq!(
            metadata.forked_from_id.as_deref(),
            Some("parent-id"),
            "incomplete markers must not opt into independent counters: {markers}"
        );
    }
}

#[test]
fn paginated_guardian_and_continuation_count_only_owned_deltas() {
    use std::fmt::Write as _;

    let root = tempfile::tempdir().unwrap();
    let parent = "00000000-0000-4000-8000-000000000001";
    let child = "00000000-0000-4000-8000-000000000002";
    let day = chrono::NaiveDate::from_ymd_opt(2026, 10, 10).unwrap();
    let range = CostUsageDayRange::new(day.pred_opt().unwrap(), day.succ_opt().unwrap());
    let guardian = serde_json::json!({
        "id": child, "session_id": parent, "parent_thread_id": parent,
        "thread_source": "guardian_review", "multi_agent_version": "disabled",
        "source": {"subagent": {"other": "guardian"}}, "history_mode": "paginated"
    });
    let segment = serde_json::json!({
        "id": parent, "session_id": parent, "thread_source": "user",
        "history_mode": "paginated", "history_base": {"thread_id": parent}
    });
    for (suffix, payload, opening) in [
        (child.to_owned(), guardian.clone(), 0),
        (child.to_owned(), guardian, 100),
        (format!("{parent}_{child}"), segment, 100),
    ] {
        let path = root
            .path()
            .join(format!("rollout-2026-10-10T10-01-00-{suffix}.jsonl"));
        let meta = serde_json::json!({"type": "session_meta", "payload": payload});
        let context = serde_json::json!({"type": "turn_context", "payload": {"model": "gpt-5"}});
        let mut body = format!("{meta}\n{context}\n");
        std::fs::write(&path, &body).unwrap();
        let prefix = JsonlScanner::parse_codex_file(&path, &range, 0, None, None).unwrap();
        for (second, total, last) in [(1, opening + 30, 30), (2, opening + 35, 5)] {
            let row = serde_json::json!({
                "type": "event_msg",
                "timestamp": format!("2026-10-10T10:01:0{second}Z"),
                "payload": {"type": "token_count", "info": {
                    "model": "gpt-5",
                    "total_token_usage": {"input_tokens": total},
                    "last_token_usage": {"input_tokens": last}
                }}
            });
            writeln!(body, "{row}").unwrap();
        }
        std::fs::write(&path, body).unwrap();
        let meta = JsonlScanner::read_codex_session_metadata(&path).unwrap();
        assert_eq!(meta.session_id.as_deref(), Some(child));
        assert_eq!(meta.forked_from_id, None);
        let parsed = JsonlScanner::parse_codex_file(&path, &range, 0, None, None).unwrap();
        let inputs: Vec<_> = parsed.records.iter().map(|(row, _)| row.input).collect();
        assert_eq!(inputs, [30, 5]);
        assert_eq!(
            JsonlScanner::read_codex_request_thread_id(&path)
                .unwrap()
                .as_deref(),
            payload["id"].as_str()
        );
        let saved = serde_json::to_vec(&prefix.request_ledger).unwrap();
        let resumed = JsonlScanner::parse_codex(
            &path,
            &range,
            CodexParseMode::Standard {
                start_offset: prefix.parsed_bytes,
                initial_model: prefix.last_model,
                initial_totals: prefix.last_totals,
                previous_token_timestamp: prefix.last_token_timestamp,
                token_timestamps_monotonic: prefix.token_timestamps_monotonic,
                request_ledger: serde_json::from_slice(&saved).unwrap(),
            },
            None,
            None,
            None,
        )
        .unwrap();
        let appended: Vec<_> = resumed.records.iter().map(|(row, _)| row.input).collect();
        assert_eq!(appended, inputs);
    }
}

#[test]
fn session_meta_guardian_reviews_accept_both_source_spellings() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("guardian.jsonl");
    for other in ["guardian", "guardian_review"] {
        let line = serde_json::json!({"type": "session_meta", "timestamp": "2026-10-10T00:00:00Z", "payload": {
            "id": "child-id", "session_id": "parent-id", "parent_thread_id": "parent-id",
            "thread_source": "guardian_review", "multi_agent_version": "disabled",
            "history_mode": "paginated", "source": {"subagent": {"other": other}}}});
        std::fs::write(&path, format!("{line}\n")).unwrap();
        let metadata = JsonlScanner::read_codex_session_metadata(&path).unwrap();
        assert_eq!(metadata.session_id.as_deref(), Some("child-id"));
        assert_eq!(metadata.forked_from_id, None);
        assert_eq!(metadata.lineage, CodexSessionLineage::Independent);
    }
}
