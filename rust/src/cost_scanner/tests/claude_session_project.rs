//! Claude cost grouped by session and project (upstream #5026): sessions and
//! projects are built from the same de-duplicated rows as the Claude total.

use super::*;

fn usage_line(session: Option<&str>, cwd: Option<&str>, request: &str) -> String {
    usage_line_with_model(session, cwd, request, "claude-sonnet-4-6")
}

fn usage_line_with_model(
    session: Option<&str>,
    cwd: Option<&str>,
    request: &str,
    model: &str,
) -> String {
    let mut value = serde_json::json!({
        "type": "assistant",
        "timestamp": Utc::now().to_rfc3339(),
        "requestId": format!("req_{request}"),
        "message": {
            "id": format!("msg_{request}"),
            "model": model,
            "usage": {"input_tokens": 100, "output_tokens": 50}
        }
    });
    if let Some(session) = session {
        value["sessionId"] = serde_json::json!(session);
    }
    if let Some(cwd) = cwd {
        value["cwd"] = serde_json::json!(cwd);
    }
    value.to_string()
}

fn write_transcript(dir: &Path, name: &str, lines: &[String]) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), format!("{}\n", lines.join("\n"))).unwrap();
}

/// Scans only `<config_dir>/projects`, the same isolation the account-mapped
/// production path uses; Pi/OMP merging stays off for a mapped account.
fn scan_projects(config_dir: &Path) -> CostSummary {
    CostScanner::new(30)
        .with_claude_account_config_dir(Some(config_dir.to_path_buf()))
        .scan_claude()
}

fn project_dir(config_dir: &Path, name: &str) -> PathBuf {
    config_dir.join("projects").join(name)
}

#[test]
fn cwd_read_from_top_level_line() {
    let event: ClaudeEvent = serde_json::from_str(
        r#"{"type":"assistant","cwd":"  /work/alpha  ","message":{"id":"msg_1","model":"claude-sonnet-4-6","usage":{"input_tokens":10}}}"#,
    )
    .unwrap();
    assert_eq!(event.cwd(), Some("/work/alpha"));

    let blank: ClaudeEvent = serde_json::from_str(
        r#"{"type":"assistant","cwd":"   ","message":{"id":"msg_1","model":"claude-sonnet-4-6","usage":{"input_tokens":10}}}"#,
    )
    .unwrap();
    assert_eq!(blank.cwd(), None);

    let absent: ClaudeEvent = serde_json::from_str(
        r#"{"type":"assistant","message":{"id":"msg_1","model":"claude-sonnet-4-6","usage":{"input_tokens":10}}}"#,
    )
    .unwrap();
    assert_eq!(absent.cwd(), None);
}

#[test]
fn sessions_and_projects_sum_to_total() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    write_transcript(
        &project_dir(&config, "alpha"),
        "s1.jsonl",
        &[
            usage_line(Some("sess-1"), Some("/work/alpha"), "a1"),
            usage_line(Some("sess-1"), Some("/work/alpha"), "a2"),
        ],
    );
    write_transcript(
        &project_dir(&config, "alpha"),
        "s2.jsonl",
        &[usage_line(Some("sess-2"), Some("/work/alpha"), "b1")],
    );
    write_transcript(
        &project_dir(&config, "beta"),
        "s3.jsonl",
        &[usage_line(Some("sess-3"), Some("/work/beta"), "c1")],
    );

    let summary = scan_projects(&config);
    assert_eq!(summary.claude_sessions.len(), 3);
    assert_eq!(summary.claude_projects.len(), 2);

    let session_tokens: u64 = summary
        .claude_sessions
        .iter()
        .map(|session| session.totals.total_tokens())
        .sum();
    let project_tokens: u64 = summary
        .claude_projects
        .iter()
        .map(|project| project.totals.total_tokens())
        .sum();
    let expected_tokens = summary
        .input_tokens
        .saturating_add(summary.output_tokens)
        .saturating_add(summary.cached_tokens);
    assert_eq!(session_tokens, expected_tokens);
    assert_eq!(project_tokens, expected_tokens);

    let session_cost: f64 = summary
        .claude_sessions
        .iter()
        .map(|session| session.totals.cost_usd)
        .sum();
    let project_cost: f64 = summary
        .claude_projects
        .iter()
        .map(|project| project.totals.cost_usd)
        .sum();
    assert!((session_cost - summary.total_cost_usd).abs() < 1e-9);
    assert!((project_cost - summary.total_cost_usd).abs() < 1e-9);
}

#[test]
fn first_cwd_wins_per_session_across_files() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let project = project_dir(&config, "alpha");
    // The parent transcript and the session's subagent directory share the
    // session id; files are walked before directories, so the parent's cwd
    // is the session's project.
    write_transcript(
        &project,
        "sess-parent.jsonl",
        &[usage_line(Some("sess-parent"), Some("/first"), "p1")],
    );
    write_transcript(
        &project.join("sess-parent").join("subagents"),
        "agent.jsonl",
        &[usage_line(Some("sess-parent"), Some("/second"), "p2")],
    );

    let summary = scan_projects(&config);
    assert_eq!(summary.claude_sessions.len(), 1);
    let session = &summary.claude_sessions[0];
    assert_eq!(session.session_id, "sess-parent");
    assert_eq!(session.cwd.as_deref(), Some("/first"));
    assert_eq!(session.totals.requests, 2);
    assert_eq!(summary.claude_projects.len(), 1);
    assert_eq!(summary.claude_projects[0].path.as_deref(), Some("/first"));
}

#[test]
fn two_sessions_one_file_get_separate_projects() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    write_transcript(
        &project_dir(&config, "mixed"),
        "shared.jsonl",
        &[
            usage_line(Some("sess-a"), Some("/work/a"), "m1"),
            usage_line(Some("sess-b"), Some("/work/b"), "m2"),
        ],
    );

    let summary = scan_projects(&config);
    assert_eq!(summary.claude_sessions.len(), 2);
    assert_eq!(summary.claude_projects.len(), 2);
    let mut paths: Vec<&str> = summary
        .claude_projects
        .iter()
        .filter_map(|project| project.path.as_deref())
        .collect();
    paths.sort_unstable();
    assert_eq!(paths, ["/work/a", "/work/b"]);
}

#[test]
fn subagent_file_uses_parent_session_id_from_path() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    // No sessionId on the lines: `<sessionId>/subagents/*.jsonl` maps back to
    // the parent session directory.
    write_transcript(
        &project_dir(&config, "alpha")
            .join("sess-sub-1")
            .join("subagents"),
        "agent.jsonl",
        &[usage_line(None, Some("/work/alpha"), "s1")],
    );

    let summary = scan_projects(&config);
    assert_eq!(summary.claude_sessions.len(), 1);
    assert_eq!(summary.claude_sessions[0].session_id, "sess-sub-1");
    assert_eq!(
        summary.claude_sessions[0].cwd.as_deref(),
        Some("/work/alpha")
    );
}

#[test]
fn duplicate_response_counted_once() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    let project = project_dir(&config, "alpha");
    // The same response copied into a resumed transcript keeps one dedup key;
    // the file walked first owns the row.
    write_transcript(
        &project,
        "a-first.jsonl",
        &[
            usage_line(Some("sess-x"), Some("/work/alpha"), "dup"),
            usage_line(Some("sess-x"), Some("/work/alpha"), "x2"),
        ],
    );
    write_transcript(
        &project,
        "b-second.jsonl",
        &[
            usage_line(Some("sess-y"), Some("/work/beta"), "dup"),
            usage_line(Some("sess-y"), Some("/work/beta"), "y2"),
        ],
    );

    let summary = scan_projects(&config);
    assert_eq!(summary.claude_sessions.len(), 2);
    let total_requests: u32 = summary
        .claude_sessions
        .iter()
        .map(|session| session.totals.requests)
        .sum();
    assert_eq!(total_requests, 3);
    // sess-x's file sorts first, so the shared row lands in sess-x only.
    let sess_x = summary
        .claude_sessions
        .iter()
        .find(|session| session.session_id == "sess-x")
        .unwrap();
    let sess_y = summary
        .claude_sessions
        .iter()
        .find(|session| session.session_id == "sess-y")
        .unwrap();
    assert_eq!(sess_x.totals.requests, 2);
    assert_eq!(sess_y.totals.requests, 1);
}

#[test]
fn unpriced_day_stays_unpriced_in_groups() {
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    write_transcript(
        &project_dir(&config, "alpha"),
        "u.jsonl",
        &[usage_line_with_model(
            Some("sess-u"),
            Some("/work/alpha"),
            "u1",
            "not-a-real-model",
        )],
    );

    let summary = scan_projects(&config);
    assert_eq!(summary.claude_sessions.len(), 1);
    let session = &summary.claude_sessions[0];
    assert_eq!(session.totals.requests, 1);
    assert_eq!(session.totals.unpriced_requests, 1);
    assert_eq!(summary.claude_projects.len(), 1);
    assert_eq!(summary.claude_projects[0].totals.unpriced_requests, 1);
}

#[test]
fn session_key_from_path_covers_transcripts_and_subagents() {
    assert_eq!(
        session_key_from_path(Path::new("/p/sess-1.jsonl")).as_deref(),
        Some("sess-1")
    );
    assert_eq!(
        session_key_from_path(Path::new("/p/sess-1/subagents/agent.jsonl")).as_deref(),
        Some("sess-1")
    );
    assert_eq!(
        session_key_from_path(Path::new("/d/task-a/audit.jsonl")).as_deref(),
        Some("task-a/audit")
    );
    assert_eq!(
        session_key_from_path(Path::new("/d/task-b/audit.jsonl")).as_deref(),
        Some("task-b/audit")
    );
    assert_eq!(session_key_from_path(Path::new("/")), None);
}
