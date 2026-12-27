//! The Usage & Spend window's Claude periods come from one walk. They must equal
//! separate scans that start with no cached transcript.

use super::*;
use crate::cost_scanner::claude_transcript_cache::forget_cached_transcripts;
use daily_history::ClaudeDailyCosts;
use spend_windows::scan_claude_spend_windows_in;
use token_activity::{ClaudeActivity, window_keys};

const CHILD_MARKER: &str = "CODEXBAR_SPEND_WINDOWS_CLAUDE_CHILD";
const CHILD_DONE: &str = "claude spend windows verified";

const PERIODS: [CostReportingPeriod; 6] = [
    CostReportingPeriod::Rolling(1),
    CostReportingPeriod::Rolling(7),
    CostReportingPeriod::Rolling(30),
    CostReportingPeriod::Rolling(45),
    CostReportingPeriod::MonthToDate,
    CostReportingPeriod::AllAvailable,
];

/// `age` days and an hour ago, so no row sits on a period's edge.
fn time_of(age: i64) -> DateTime<Utc> {
    Utc::now() - Duration::days(age) - Duration::hours(1)
}

fn row(at: Option<DateTime<Utc>>, id: &str, input: u64) -> String {
    let mut row = serde_json::json!({
        "type": "assistant",
        "sessionId": format!("session-{id}"),
        "cwd": "/work/example",
        "requestId": format!("request-{id}"),
        "message": {"id": id, "model": "claude-sonnet-4-6", "stop_reason": "end_turn",
            "usage": {"input_tokens": input, "output_tokens": 10,
                "cache_creation_input_tokens": 3, "cache_read_input_tokens": 5}},
    });
    if let Some(at) = at {
        row["timestamp"] = at.to_rfc3339().into();
    }
    row.to_string()
}

/// A request that has not finished yet.
fn preliminary(at: Option<DateTime<Utc>>, id: &str) -> String {
    let mut row = serde_json::json!({
        "type": "assistant",
        "requestId": format!("request-{id}"),
        "message": {"id": id, "model": "claude-sonnet-4-6", "stop_reason": null,
            "usage": {"input_tokens": 1_000}},
    });
    if let Some(at) = at {
        row["timestamp"] = at.to_rfc3339().into();
    }
    row.to_string()
}

fn write_log(path: &Path, lines: &[String], modified: DateTime<Utc>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
    set_modified(path, modified.into());
}

fn set_modified(path: &Path, modified: std::time::SystemTime) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified)
        .unwrap();
}

/// One transcript per age in `project`, a copy, a request that an old and a new
/// transcript both hold, and an old row in a recently written file.
fn write_history(project: &Path) -> usize {
    let ages = [0, 3, 12, 25, 40, 200, 400];
    for (index, age) in ages.into_iter().enumerate() {
        let mut lines = vec![row(Some(time_of(age)), &age.to_string(), 1_000 << index)];
        if age == 40 || age == 3 {
            lines.push(row(Some(time_of(age)), "shared", 300));
        }
        write_log(
            &project.join(format!("{age:03}.jsonl")),
            &lines,
            time_of(age),
        );
        if age == 3 {
            write_log(&project.join("copy.jsonl"), &lines, time_of(age));
        }
    }
    let old_rows = [
        row(Some(time_of(50)), "old", 70),
        row(Some(time_of(2)), "recent", 80),
        row(Some(time_of(1)), "40", 90),
    ];
    write_log(&project.join("resumed.jsonl"), &old_rows, time_of(1));
    ages.len() + 2
}

fn scanner_of(config: &Path, period: CostReportingPeriod) -> CostScanner {
    CostScanner::for_period(period).with_claude_account_config_dir(Some(config.to_path_buf()))
}

fn open(scanner: &CostScanner, include_pi_sessions: bool) -> (ClaudeSpendWindows, usize) {
    scan_claude_spend_windows_in(scanner, Utc::now(), include_pi_sessions, None)
}

/// The same numbers from one scan each, without a store.
fn separate(scanner: &CostScanner, include_pi_sessions: bool) -> ClaudeSpendWindows {
    let scanner = CostScanner {
        claude_transcript_store: None,
        ..scanner.clone()
    };
    let scan = |period| {
        CostScanner {
            period,
            ..scanner.clone()
        }
        .scan_claude_with_cancel_and_pi_sessions(None, include_pi_sessions)
    };
    let now = Utc::now();
    let keys = window_keys(cost_bucket_zone().date(now), TOKEN_ACTIVITY_DAYS);
    let mut activity = ClaudeActivity::new(now, TOKEN_ACTIVITY_DAYS, &keys);
    let cutoff = activity.cutoff;
    let activity_walk = scanner.walk_claude_records(&cutoff, None, |record| activity.add(record));
    let mut trend = ClaudeDailyCosts::new(now, scanner.period.sidecar_days(now));
    let cutoff = trend.cutoff;
    let trend_walk = scanner.walk_claude_records(&cutoff, None, |record| trend.add(record));
    ClaudeSpendWindows {
        seven: scan(CostReportingPeriod::Rolling(7)),
        thirty: scan(CostReportingPeriod::Rolling(30)),
        selected: scan(scanner.period),
        activity: activity.finish(activity_walk, false).0,
        trend: trend.finish(trend_walk, false).0,
    }
}

/// Every field of a summary, in an order that does not depend on map order.
fn fields(summary: &CostSummary) -> Vec<String> {
    let mut lines: Vec<String> = format!("{summary:#?}").lines().map(String::from).collect();
    lines.sort();
    lines
}

fn assert_same(label: &str, shared: &ClaudeSpendWindows, separate: &ClaudeSpendWindows) {
    for (part, shared, separate) in [
        ("seven", &shared.seven, &separate.seven),
        ("thirty", &shared.thirty, &separate.thirty),
        ("selected", &shared.selected, &separate.selected),
    ] {
        assert_eq!(shared.by_model, separate.by_model, "{label}: {part}");
        assert_eq!(
            shared.by_model_tokens, separate.by_model_tokens,
            "{label}: {part}"
        );
        assert_eq!(fields(shared), fields(separate), "{label}: {part}");
    }
    assert_eq!(shared.activity, separate.activity, "{label}: activity");
    assert_eq!(shared.trend, separate.trend, "{label}: trend");
}

fn assert_nothing_covered(windows: &ClaudeSpendWindows) {
    for summary in [&windows.seven, &windows.thirty, &windows.selected] {
        assert!(!summary.history_coverage_established);
        assert!(!summary.known_zero);
    }
    assert!(windows.activity.iter().all(|day| !day.is_scanned));
    assert!(windows.trend.1.is_empty() && !windows.trend.2);
}

#[test]
fn one_walk_equals_separate_scans_for_every_period() {
    let root = tempfile::tempdir().unwrap();
    let transcripts = write_history(&root.path().join("projects/sample"));
    for period in PERIODS {
        let scanner = scanner_of(root.path(), period);
        let (shared, walked) = open(&scanner, true);
        let in_year = transcripts - 1;
        let expected = if period == CostReportingPeriod::AllAvailable {
            transcripts
        } else {
            in_year
        };
        assert_eq!(walked, expected, "{period:?}: each transcript once");
        assert!(shared.selected.history_coverage_established);
        // 1000 + 2000 + the shared 300 + 80 + the request that is old elsewhere.
        assert_eq!(shared.seven.input_tokens, 3_470, "{period:?}");
        forget_cached_transcripts(root.path());
        assert_same(&format!("{period:?}"), &shared, &separate(&scanner, true));
    }
}

#[test]
fn undated_unfinished_and_unreadable_rows_mark_the_same_periods() {
    let at = |age| Some(time_of(age));
    let cases = [
        ("undated", 12, vec![row(None, "undated", 60)]),
        ("undated unfinished", 12, vec![preliminary(None, "open")]),
        ("unfinished", 12, vec![preliminary(at(12), "open")]),
        ("old unfinished", 2, vec![preliminary(at(35), "open")]),
        (
            "finished later",
            40,
            vec![preliminary(at(40), "done"), row(at(40), "done", 60)],
        ),
        ("finished elsewhere", 12, vec![preliminary(at(12), "3")]),
        ("unreadable", 40, vec!["{\"type\":".to_string()]),
    ];
    for (name, age, lines) in cases {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("projects/sample");
        write_history(&project);
        write_log(&project.join("marked.jsonl"), &lines, time_of(age));
        for period in PERIODS {
            let scanner = scanner_of(root.path(), period);
            let (shared, _) = open(&scanner, true);
            assert_same(
                &format!("{name}, {period:?}"),
                &shared,
                &separate(&scanner, true),
            );
            if name == "unreadable" {
                assert!(shared.thirty.history_coverage_established);
                assert!(shared.activity.iter().all(|day| !day.is_scanned));
            }
        }
    }
}

/// Changes the numbers in a transcript but not its length or times, so only a
/// scan that reads the file again can tell.
fn change_unseen(path: &Path) {
    let modified = std::fs::metadata(path).unwrap().modified().unwrap();
    let body = std::fs::read_to_string(path).unwrap();
    let changed = body.replace("\"output_tokens\":10", "\"output_tokens\":99");
    assert_ne!(changed, body);
    std::fs::write(path, changed).unwrap();
    set_modified(path, modified);
}

#[test]
fn unchanged_transcripts_are_not_read_again() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("projects/sample");
    let transcripts = write_history(&project);
    let scanner = scanner_of(root.path(), CostReportingPeriod::AllAvailable)
        .with_claude_transcript_store(root.path().join("store/transcripts.sqlite"));
    let (first, walked) = open(&scanner, false);
    assert_eq!(walked, transcripts);

    for entry in std::fs::read_dir(&project).unwrap() {
        change_unseen(&entry.unwrap().path());
    }
    assert_same("second open", &open(&scanner, false).0, &first);
    forget_cached_transcripts(root.path());
    assert_same("open after a restart", &open(&scanner, false).0, &first);

    // The control: without the store a new process has to read the files.
    forget_cached_transcripts(root.path());
    let read_again = separate(&scanner, false);
    assert!(read_again.seven.output_tokens > first.seven.output_tokens);
}

#[test]
fn appended_added_and_deleted_transcripts_are_seen() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("projects/sample");
    write_history(&project);
    let scanner = scanner_of(root.path(), CostReportingPeriod::Rolling(45))
        .with_claude_transcript_store(root.path().join("store/transcripts.sqlite"));
    let (first, _) = open(&scanner, false);

    let grown = project.join("000.jsonl");
    let mut file = File::options().append(true).open(&grown).unwrap();
    writeln!(file, "{}", row(Some(time_of(0)), "appended", 250)).unwrap();
    drop(file);
    write_log(
        &project.join("added.jsonl"),
        &[row(Some(time_of(3)), "added", 600)],
        time_of(3),
    );
    std::fs::remove_file(project.join("012.jsonl")).unwrap();

    let (second, _) = open(&scanner, false);
    assert_eq!(
        second.seven.input_tokens,
        first.seven.input_tokens + 250 + 600
    );
    assert_eq!(
        second.thirty.input_tokens,
        first.thirty.input_tokens + 250 + 600 - 4_000
    );
    forget_cached_transcripts(root.path());
    assert_same("after the changes", &second, &separate(&scanner, false));
}

#[test]
fn a_cancelled_walk_covers_nothing() {
    let root = tempfile::tempdir().unwrap();
    write_history(&root.path().join("projects/sample"));
    let scanner = scanner_of(root.path(), CostReportingPeriod::Rolling(45));
    let cancel = AtomicBool::new(true);
    let (windows, walked) =
        scan_claude_spend_windows_in(&scanner, Utc::now(), false, Some(&cancel));
    assert_eq!(walked, 0);
    assert_nothing_covered(&windows);
}

#[cfg(unix)]
#[test]
fn an_unreadable_entry_covers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let projects = root.path().join("projects");
    write_history(&projects.join("sample"));
    std::os::unix::fs::symlink(root.path().join("missing"), projects.join("broken")).unwrap();
    let scanner = scanner_of(root.path(), CostReportingPeriod::Rolling(45));
    let (windows, _) = open(&scanner, false);
    assert_eq!(windows.seven.input_tokens, 3_470);
    assert_nothing_covered(&windows);
    assert_same("unreadable", &windows, &separate(&scanner, false));
}

#[test]
fn a_missing_folder_covers_nothing() {
    let root = tempfile::tempdir().unwrap();
    let scanner = scanner_of(root.path(), CostReportingPeriod::Rolling(45));
    let (windows, walked) = open(&scanner, false);
    assert_eq!(walked, 0);
    assert_nothing_covered(&windows);
}

/// The combined history: the home folder, Claude Desktop and Pi sessions.
fn combined_history_child() {
    let home = PathBuf::from(std::env::var_os("CODEXBAR_TEST_HOME").unwrap());
    write_history(&home.join(".claude/projects/sample"));
    let app_data = home.join("appdata");
    write_log(
        &app_data.join("local-agent-mode-sessions/acct/ws/sess/audit.jsonl"),
        &[
            row(Some(time_of(3)), "3", 2_000),
            row(Some(time_of(3)), "desktop", 7),
        ],
        time_of(3),
    );
    for age in [3, 40] {
        let lines = [
            serde_json::json!({"type": "session", "id": format!("pi-{age}"), "cwd": "/work/pi"}),
            serde_json::json!({
                "id": format!("pi-row-{age}"), "role": "assistant", "provider": "anthropic",
                "model": "claude-sonnet-4-6", "timestamp": time_of(age).to_rfc3339(),
                "usage": {"input": 70, "output": 7},
            }),
        ]
        .map(|line| line.to_string());
        write_log(
            &home.join(format!(".pi/agent/sessions/example/pi-{age}.jsonl")),
            &lines,
            time_of(age),
        );
    }
    for period in PERIODS {
        let scanner = CostScanner::for_period(period)
            .with_claude_account_config_dir(None)
            .with_claude_desktop_app_data(vec![app_data.clone()]);
        for pi in [false, true] {
            let (shared, _) = open(&scanner, pi);
            let expected = 3_470 + 7 + if pi { 70 } else { 0 };
            assert_eq!(shared.seven.input_tokens, expected, "{period:?}, Pi {pi}");
            assert_eq!(shared.seven.claude_pi_merged, pi);
            assert_same(
                &format!("{period:?}, Pi {pi}"),
                &shared,
                &separate(&scanner, pi),
            );
        }
    }
    println!("{CHILD_DONE}");
}

#[test]
fn combined_history_equals_separate_scans() {
    if std::env::var_os(CHILD_MARKER).is_some() {
        combined_history_child();
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            std::thread::current().name().unwrap(),
            "--exact",
            "--nocapture",
        ])
        .env(CHILD_MARKER, "1")
        .env("CODEXBAR_TEST_HOME", home.path())
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("PI_CODING_AGENT_SESSION_DIR")
        .env_remove("PI_CODING_AGENT_DIR")
        .env_remove("PI_CONFIG_DIR")
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains(CHILD_DONE),
        "{stdout}\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
