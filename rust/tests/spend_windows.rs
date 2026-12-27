//! The Usage & Spend window shows 7 days, 30 days, a selected period and a year of
//! daily activity. These tests compare the shared scan behind those numbers with
//! separate scans that each start from a fresh cache.
//!
//! Every scan of a default folder runs in a child process whose home, Codex home and
//! cache live in a temp folder, so no real log is ever read. Only Linux takes all of
//! those folders from the environment.
#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration as StdDuration, SystemTime};

use chrono::{DateTime, Duration, FixedOffset, Local, NaiveDate, Offset, Utc};
use codexbar_base::core::CostScanOptions;
use codexbar_base::cost_reporting_period::CostReportingPeriod;
use codexbar_base::cost_scanner::{
    ClaudeDailyAndHourlyCosts, ClaudeUsageTotals, CostScanner, CostSummary,
    ModelPricingCompleteness, ModelTokenCounts, TOKEN_ACTIVITY_DAYS, TokenActivityDay,
    daily_token_activity, enable_claude_transcript_store, get_claude_daily_and_hourly_cost_history,
    scan_claude_spend_windows, scan_codex_spend_windows,
};
use serde_json::{Value, json};

const JOB: &str = "CODEXBAR_SPEND_WINDOWS_JOB";
const RESULT: &str = "CODEXBAR_SPEND_WINDOWS_RESULT";
const ROLLING_7: CostReportingPeriod = CostReportingPeriod::Rolling(7);
const ROLLING_45: CostReportingPeriod = CostReportingPeriod::Rolling(45);
const ROLLING_90: CostReportingPeriod = CostReportingPeriod::Rolling(90);
const PERIODS: [CostReportingPeriod; 4] = [
    ROLLING_7,
    ROLLING_45,
    CostReportingPeriod::MonthToDate,
    CostReportingPeriod::AllAvailable,
];

// ---------------------------------------------------------------------------
// Results as JSON, so two processes can be compared
// ---------------------------------------------------------------------------

fn tokens_json(tokens: &ModelTokenCounts) -> Value {
    let ModelTokenCounts {
        input_tokens,
        output_tokens,
        cached_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        reasoning_tokens,
    } = tokens;
    json!([
        input_tokens,
        output_tokens,
        cached_tokens,
        cache_read_tokens,
        cache_creation_tokens,
        reasoning_tokens
    ])
}

fn claude_totals_json(totals: &ClaudeUsageTotals) -> Value {
    json!({
        "input": totals.input_tokens,
        "output": totals.output_tokens,
        "cache": totals.cache_tokens,
        "cost": totals.cost_usd,
        "requests": totals.requests,
        "unpriced": totals.unpriced_requests,
    })
}

fn sorted(names: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort();
    names
}

/// Every public field; a new one has to be added here before this compiles.
fn summary_json(summary: &CostSummary) -> Value {
    let CostSummary {
        total_cost_usd,
        input_tokens,
        output_tokens,
        cached_tokens,
        reasoning_tokens,
        sessions_count,
        by_model,
        by_model_tokens,
        by_speed,
        by_speed_tokens,
        unknown_models,
        model_pricing_completeness,
        history_coverage_established,
        known_zero,
        saved_report_updated_at,
        incomplete_request_count,
        incomplete_by_model,
        unknown_token_rows,
        unknown_token_rows_by_model,
        recorded_cost_rows,
        pi_sessions,
        pi_projects,
        claude_sessions,
        claude_projects,
        claude_pi_merged,
        period_start,
        period_end,
    } = summary;
    let model_tokens = |map: &std::collections::HashMap<String, ModelTokenCounts>| -> Value {
        map.iter()
            .map(|(name, tokens)| (name.clone(), tokens_json(tokens)))
            .collect::<serde_json::Map<_, _>>()
            .into()
    };
    let unpriced = match model_pricing_completeness {
        ModelPricingCompleteness::Complete => Value::Null,
        ModelPricingCompleteness::Partial { unpriced_models } => {
            json!(sorted(unpriced_models.iter().cloned()))
        }
    };
    let mut sessions: Vec<Value> = claude_sessions
        .iter()
        .map(|row| {
            json!({
                "id": row.session_id,
                "cwd": row.cwd,
                "models": row.models,
                "last_activity": row.last_activity,
                "totals": claude_totals_json(&row.totals),
            })
        })
        .collect();
    sessions.sort_by_key(|row| row["id"].to_string());
    let mut projects: Vec<Value> = claude_projects
        .iter()
        .map(|row| json!({"path": row.path, "totals": claude_totals_json(&row.totals)}))
        .collect();
    projects.sort_by_key(|row| row["path"].to_string());
    json!({
        "cost": total_cost_usd,
        "input": input_tokens,
        "output": output_tokens,
        "cached": cached_tokens,
        "reasoning": reasoning_tokens,
        "sessions": sessions_count,
        "by_model": by_model,
        "by_model_tokens": model_tokens(by_model_tokens),
        "by_speed": by_speed,
        "by_speed_tokens": model_tokens(by_speed_tokens),
        "unknown_models": sorted(unknown_models.iter().cloned()),
        "unpriced": unpriced,
        "covered": history_coverage_established,
        "known_zero": known_zero,
        "saved_report_updated_at": saved_report_updated_at,
        "incomplete": incomplete_request_count,
        "incomplete_by_model": incomplete_by_model,
        "unknown_token_rows": unknown_token_rows,
        "unknown_token_rows_by_model": unknown_token_rows_by_model,
        "recorded_cost_rows": recorded_cost_rows,
        "pi_sessions": format!("{pi_sessions:?}"),
        "pi_projects": format!("{pi_projects:?}"),
        "claude_sessions": sessions,
        "claude_projects": projects,
        "claude_pi_merged": claude_pi_merged,
        "period_start": period_start,
        "period_end": period_end,
    })
}

fn activity_json(days: &[TokenActivityDay]) -> Value {
    json!(
        days.iter()
            .map(|day| json!([day.day, day.total_tokens, day.is_scanned]))
            .collect::<Vec<_>>()
    )
}

fn trend_json(trend: &ClaudeDailyAndHourlyCosts) -> Value {
    let (daily, hourly, complete) = trend;
    let hourly: Vec<Value> = hourly
        .iter()
        .map(|point| json!([point.hour_start, point.offset_minutes, point.cost_usd]))
        .collect();
    json!({"daily": daily, "hourly": hourly, "complete": complete})
}

/// Paths where two results differ; numbers may be 1e-9 apart.
fn differences(at: &str, left: &Value, right: &Value, found: &mut Vec<String>) {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            for key in a.keys().chain(b.keys()).collect::<HashSet<_>>() {
                let missing = json!("<missing>");
                differences(
                    &format!("{at}.{key}"),
                    a.get(key).unwrap_or(&missing),
                    b.get(key).unwrap_or(&missing),
                    found,
                );
            }
        }
        (Value::Array(a), Value::Array(b)) if a.len() == b.len() => {
            for (index, (a, b)) in a.iter().zip(b).enumerate() {
                differences(&format!("{at}[{index}]"), a, b, found);
            }
        }
        (Value::Number(a), Value::Number(b)) => {
            let close = a == b
                || ((a.is_f64() || b.is_f64())
                    && (a.as_f64().unwrap() - b.as_f64().unwrap()).abs() <= 1e-9);
            if !close {
                found.push(format!("{at}: {a} != {b}"));
            }
        }
        _ if left == right => {}
        _ => found.push(format!("{at}: {left} != {right}")),
    }
}

/// Compares the named parts of two results.
fn assert_same(label: &str, parts: &[&str], shared: &Value, separate: &Value) {
    let mut found = Vec::new();
    for part in parts {
        assert!(!separate[part].is_null(), "{label}: no separate {part}");
        differences(part, &shared[part], &separate[part], &mut found);
    }
    found.sort();
    found.truncate(12);
    assert!(
        found.is_empty(),
        "{label}: shared != separate\n{}",
        found.join("\n")
    );
}

// ---------------------------------------------------------------------------
// The child process
// ---------------------------------------------------------------------------

/// Bytes this process has read so far, from every thread.
fn bytes_read() -> u64 {
    let io = fs::read_to_string("/proc/self/io").unwrap();
    let line = io.lines().find(|line| line.starts_with("rchar:")).unwrap();
    line["rchar:".len()..].trim().parse().unwrap()
}

fn options_of(step: &Value) -> CostScanOptions {
    let mut options = CostScanOptions::default();
    if let Some(secs) = step["refresh"].as_u64() {
        options.refresh_min_interval_secs = secs;
    }
    if let Some(limit) = step["limit"].as_u64() {
        options.codex_candidate_limit = usize::try_from(limit).unwrap();
    }
    options.include_pi_sessions = step["pi"].as_bool().unwrap_or(false);
    options
}

fn period_of(step: &Value) -> CostReportingPeriod {
    CostReportingPeriod::parse(step["period"].as_str().unwrap()).expect("a valid period")
}

/// The shared scan under test.
fn open_windows(step: &Value) -> Value {
    let period = period_of(step);
    let options = options_of(step);
    let before = bytes_read();
    let mut result = if step["provider"] == "codex" {
        let windows = scan_codex_spend_windows(period, options);
        json!({
            "seven": summary_json(&windows.seven),
            "thirty": summary_json(&windows.thirty),
            "selected": summary_json(&windows.selected),
            "activity": activity_json(&windows.activity),
        })
    } else {
        let windows = scan_claude_spend_windows(period, options.include_pi_sessions);
        json!({
            "seven": summary_json(&windows.seven),
            "thirty": summary_json(&windows.thirty),
            "selected": summary_json(&windows.selected),
            "activity": activity_json(&windows.activity),
            "trend": trend_json(&windows.trend),
        })
    };
    result["read"] = json!(bytes_read() - before);
    result
}

/// The same numbers from one scan each, every scan with its own empty cache.
fn separate_scans(step: &Value) -> Value {
    let period = period_of(step);
    let options = options_of(step);
    let codex = step["provider"] == "codex";
    let scan = |period| {
        let cache = tempfile::tempdir().unwrap();
        let scanner = CostScanner::for_period(period)
            .with_options(options)
            .with_cache_root(cache.path());
        summary_json(&if codex {
            scanner.scan_codex()
        } else {
            scanner.scan_claude_with_cancel_and_pi_sessions(None, options.include_pi_sessions)
        })
    };
    let mut result = json!({
        "seven": scan(ROLLING_7),
        "thirty": scan(CostReportingPeriod::Rolling(30)),
        "selected": scan(period),
        "activity": activity_json(&daily_token_activity(
            step["provider"].as_str().unwrap(),
            TOKEN_ACTIVITY_DAYS,
        )),
    });
    if !codex {
        result["trend"] = trend_json(&get_claude_daily_and_hourly_cost_history(
            period.sidecar_days(Utc::now()),
        ));
    }
    result
}

/// One ordinary scan through the default cache, as the CLI and the tray do it.
fn main_cache_scan(step: &Value) -> Value {
    let scanner = CostScanner::for_period(period_of(step)).with_options(options_of(step));
    json!({"scan": summary_json(&if step["provider"] == "codex" {
        scanner.scan_codex()
    } else {
        scanner.scan_claude()
    })})
}

fn run_step(step: &Value) -> Value {
    let path = || PathBuf::from(step["path"].as_str().unwrap());
    let mtime = || DateTime::from_timestamp(step["mtime"].as_i64().unwrap(), 0).unwrap();
    match step["do"].as_str().unwrap() {
        "open" => return open_windows(step),
        "separate" => return separate_scans(step),
        "scan" => return main_cache_scan(step),
        "activity" => {
            let provider = step["provider"].as_str().unwrap();
            return activity_json(&daily_token_activity(provider, TOKEN_ACTIVITY_DAYS));
        }
        "sleep" => std::thread::sleep(StdDuration::from_millis(step["ms"].as_u64().unwrap())),
        "write" => write_log(&path(), step["text"].as_str().unwrap(), mtime()),
        "append" => {
            let body = fs::read_to_string(path()).unwrap() + step["text"].as_str().unwrap();
            write_log(&path(), &body, mtime());
        }
        "remove" => fs::remove_file(path()).unwrap(),
        other => panic!("unknown step {other}"),
    }
    Value::Null
}

/// Runs the steps a parent test asked for. On its own it does nothing.
#[test]
fn child_process() {
    let Ok(job) = std::env::var(JOB) else {
        return;
    };
    let job: Value = serde_json::from_str(&fs::read_to_string(job).unwrap()).unwrap();
    let offset = Local::now().offset().fix().local_minus_utc();
    assert_eq!(
        json!(offset),
        job["offset"],
        "the child must run in the zone its logs were written for"
    );
    enable_claude_transcript_store();
    let results: Vec<Value> = job["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(run_step)
        .collect();
    fs::write(std::env::var(RESULT).unwrap(), json!(results).to_string()).unwrap();
}

// ---------------------------------------------------------------------------
// A machine with generated logs
// ---------------------------------------------------------------------------

fn write_log(path: &Path, body: &str, mtime: DateTime<Utc>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut file = File::create(path).unwrap();
    file.write_all(body.as_bytes()).unwrap();
    file.set_modified(SystemTime::from(mtime)).unwrap();
}

fn stamp(at: DateTime<Utc>) -> String {
    at.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// One of the machine's folders and its time zone.
struct Machine {
    root: tempfile::TempDir,
    zone: &'static str,
    offset: FixedOffset,
    now: DateTime<Utc>,
}

impl Machine {
    fn new() -> Self {
        Self::in_zone("UTC", 0)
    }

    fn in_zone(zone: &'static str, hours: i32) -> Self {
        let offset = FixedOffset::east_opt(hours * 3600).unwrap();
        // Two scans on either side of midnight would rightly differ.
        let local = Utc::now().with_timezone(&offset);
        let midnight = (local.date_naive() + Duration::days(1))
            .and_hms_opt(0, 0, 0)
            .unwrap();
        let left = midnight - local.naive_local();
        if left < Duration::seconds(120) {
            std::thread::sleep((left + Duration::seconds(1)).to_std().unwrap());
        }
        let machine = Self {
            root: tempfile::tempdir().unwrap(),
            zone,
            offset,
            now: Utc::now(),
        };
        for folder in ["home", "tmp", "codex/sessions", "home/.claude/projects"] {
            fs::create_dir_all(machine.path(folder)).unwrap();
        }
        machine
    }

    fn path(&self, name: &str) -> PathBuf {
        self.root.path().join(name)
    }

    fn day(&self, age: i64) -> NaiveDate {
        self.now.with_timezone(&self.offset).date_naive() - Duration::days(age)
    }

    /// Local noon of a past day, far from every period edge. Today's row sits halfway
    /// between midnight and now, so it is never in the future.
    fn at(&self, age: i64) -> DateTime<Utc> {
        let start = self
            .day(age)
            .and_hms_opt(0, 0, 0)
            .unwrap()
            .and_local_timezone(self.offset)
            .unwrap()
            .to_utc();
        if age == 0 {
            start + (self.now - start) / 2
        } else {
            start + Duration::hours(12)
        }
    }

    /// Runs the steps in one new process that uses the named cache folder.
    fn run(&self, cache: &str, steps: Vec<Value>) -> Vec<Value> {
        let count = steps.len();
        let job = self.path(&format!("tmp/{cache}.job"));
        let result = self.path(&format!("tmp/{cache}.result"));
        let _ = fs::remove_file(&result);
        let offset = self.offset.local_minus_utc();
        fs::write(&job, json!({"offset": offset, "steps": steps}).to_string()).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["child_process", "--exact", "--nocapture"])
            .env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("HOME", self.path("home"))
            .env("CODEX_HOME", self.path("codex"))
            .env("XDG_CACHE_HOME", self.path(cache))
            .env("XDG_CONFIG_HOME", self.path("config"))
            .env("TMPDIR", self.path("tmp"))
            .env("TZ", self.zone)
            .env(JOB, &job)
            .env(RESULT, &result)
            .current_dir(self.path("home"))
            .output()
            .unwrap();
        assert!(
            output.status.success() && result.exists(),
            "child failed: {}\n{}\n{}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let results: Vec<Value> =
            serde_json::from_str(&fs::read_to_string(result).unwrap()).unwrap();
        assert_eq!(results.len(), count, "one result per step");
        results
    }

    // Codex logs

    fn codex_log(&self, age: i64, name: &str) -> PathBuf {
        let day = self.day(age).format("%Y/%m/%d").to_string();
        self.path("codex/sessions").join(day).join(name)
    }

    fn write_codex(&self, age: i64, id: u64, body: &str) -> PathBuf {
        let path = self.codex_log(age, &self.rollout_name(age, id));
        write_log(&path, body, self.at(age));
        path
    }

    fn rollout_name(&self, age: i64, id: u64) -> String {
        format!(
            "rollout-{}T12-00-00-{}.jsonl",
            self.day(age),
            codex_session(id)
        )
    }

    // Claude logs

    fn write_claude(&self, age: i64, project: &str, name: &str, lines: &[String]) -> PathBuf {
        let path = self
            .path("home/.claude/projects")
            .join(project)
            .join(format!("{name}.jsonl"));
        write_log(&path, &(lines.join("\n") + "\n"), self.at(age));
        path
    }
}

fn codex_session(id: u64) -> String {
    format!("0199a213-81c0-7800-8aa1-{id:012}")
}

fn codex_header(at: DateTime<Utc>, id: u64, model: &str, forked_from: Option<u64>) -> String {
    let mut payload = json!({
        "id": codex_session(id), "session_id": codex_session(id),
        "timestamp": stamp(at), "cwd": "/work/example",
    });
    if let Some(parent) = forked_from {
        payload["forked_from_id"] = json!(codex_session(parent));
    }
    let meta = json!({"timestamp": stamp(at), "type": "session_meta", "payload": payload});
    let turn = json!({"timestamp": stamp(at), "type": "turn_context", "payload": {"model": model}});
    format!("{meta}\n{turn}\n")
}

/// A running total, as Codex writes it after a request.
fn codex_total(at: DateTime<Utc>, input: u64, output: u64) -> String {
    let row = json!({
        "timestamp": stamp(at),
        "type": "event_msg",
        "payload": {"type": "token_count", "info": {"total_token_usage": {
            "input_tokens": input, "cached_input_tokens": input / 10, "output_tokens": output,
        }}},
    });
    format!("{row}\n")
}

fn codex_turn(at: DateTime<Utc>, turn: &str) -> String {
    let row = json!({
        "timestamp": stamp(at),
        "type": "event_msg",
        "payload": {"type": "task_started", "turn_id": turn},
    });
    format!("{row}\n")
}

fn codex_body(at: DateTime<Utc>, id: u64, model: &str, input: u64) -> String {
    codex_header(at, id, model, None) + &codex_total(at + Duration::seconds(10), input, 10)
}

/// Marks turns as sent on the faster tier, the way Codex records it.
fn write_priority_trace(home: &Path, turns: &[(DateTime<Utc>, &str, &str)]) {
    let trace = rusqlite::Connection::open(home.join("logs_2.sqlite")).unwrap();
    trace
        .execute_batch(
            "create table logs (id integer primary key autoincrement, ts integer not null, \
             feedback_log_body text); create index idx_logs_ts on logs(ts);",
        )
        .unwrap();
    for (at, turn, model) in turns {
        let body = format!(
            "thread_id=thread turn.id={turn} websocket request: \
             {{\"type\":\"response.create\",\"model\":\"{model}\",\"service_tier\":\"priority\"}}"
        );
        trace
            .execute(
                "insert into logs (ts, feedback_log_body) values (?1, ?2)",
                rusqlite::params![at.timestamp(), body],
            )
            .unwrap();
    }
}

fn claude_row(at: DateTime<Utc>, id: &str, session: &str, model: &str, input: u64) -> String {
    json!({
        "type": "assistant",
        "timestamp": stamp(at),
        "sessionId": session,
        "cwd": format!("/work/{model}"),
        "requestId": format!("req_{id}"),
        "message": {"id": format!("msg_{id}"), "model": model, "stop_reason": "end_turn",
            "usage": {"input_tokens": input, "output_tokens": 10,
                "cache_creation_input_tokens": 3, "cache_read_input_tokens": 5}},
    })
    .to_string()
}

const AGES: [i64; 9] = [0, 3, 12, 25, 40, 80, 200, 360, 400];

/// Input tokens of the plain log written on AGES[index].
fn plain_input(index: usize) -> u64 {
    1_000 << index
}

/// One plain log per age, one copy, one archived session and one fork.
fn write_codex_logs(machine: &Machine) {
    for (index, age) in AGES.into_iter().enumerate() {
        let at = machine.at(age);
        let id = index as u64 + 1;
        let model = ["gpt-5.4", "gpt-5.5"][index % 2];
        let body = codex_header(at, id, model, None)
            + &codex_turn(at + Duration::seconds(5), &format!("turn-{age}"))
            + &codex_total(at + Duration::seconds(10), plain_input(index) / 2, 5)
            + &codex_total(at + Duration::seconds(20), plain_input(index), 10);
        let path = machine.write_codex(age, id, &body);
        if age == 3 {
            write_log(&path.with_file_name("rollout-copy.jsonl"), &body, at);
        }
    }
    write_priority_trace(
        &machine.path("codex"),
        &[
            (machine.at(3), "turn-3", "gpt-5.5"),
            (machine.at(40), "turn-40", "gpt-5.4"),
        ],
    );
    write_log(
        &machine
            .path("codex/archived_sessions")
            .join(machine.rollout_name(25, 50)),
        &codex_body(machine.at(25), 50, "gpt-5.5", 700),
        machine.at(25),
    );
    // The child repeats the parent's 500 tokens and adds 140 of its own.
    let parent_at = machine.at(12) + Duration::minutes(1);
    let child_at = machine.at(12) + Duration::minutes(10);
    machine.write_codex(12, 60, &codex_body(parent_at, 60, "gpt-5.4", 500));
    let child = codex_header(child_at, 61, "gpt-5.4", Some(60))
        + &codex_total(child_at + Duration::seconds(10), 500, 10)
        + &codex_total(child_at + Duration::seconds(20), 640, 20);
    machine.write_codex(12, 61, &child);
}

/// One plain transcript per age, one copy, and one request that an old and a new
/// transcript both hold.
fn write_claude_logs(machine: &Machine) {
    for (index, age) in AGES.into_iter().enumerate() {
        let at = machine.at(age);
        let name = format!("session-{age}");
        let model = ["claude-sonnet-4-6", "claude-opus-4-6"][index % 2];
        let mut lines = vec![claude_row(
            at,
            &age.to_string(),
            &name,
            model,
            plain_input(index),
        )];
        if age == 3 || age == 40 {
            let later = at + Duration::minutes(5);
            lines.push(claude_row(later, "shared", &name, model, 300));
        }
        machine.write_claude(age, "alpha", &name, &lines);
        if age == 3 {
            machine.write_claude(age, "beta", "copy", &lines);
        }
    }
}

/// Rows that change the marks of the wider periods only: a model without a price, an
/// unfinished request, an unreadable line and Pi sessions.
fn write_marked_logs(machine: &Machine) {
    let at = machine.at(25);
    machine.write_codex(25, 70, &codex_body(at, 70, "example-model-x", 900));
    let mut broken = codex_body(machine.at(80), 71, "gpt-5.4", 90);
    broken.push_str("{\"type\":\"event_msg\",\"payload\":\n");
    machine.write_codex(80, 71, &broken);

    let row = claude_row(at, "odd", "odd", "example-model-x", 900);
    machine.write_claude(25, "alpha", "odd", &[row]);
    let unfinished = json!({
        "type": "assistant", "timestamp": stamp(machine.at(12)), "requestId": "req_open",
        "message": {"id": "msg_open", "model": "claude-sonnet-4-6", "stop_reason": null,
            "usage": {"input_tokens": 1_000}},
    });
    machine.write_claude(12, "alpha", "open", &[unfinished.to_string()]);
    let broken = [
        claude_row(machine.at(80), "80b", "broken", "claude-sonnet-4-6", 90),
        "{\"type\":\"assistant\",\"message\":{\"usage\":".to_string(),
    ];
    machine.write_claude(80, "alpha", "broken", &broken);

    for age in [3, 40] {
        let mut body = json!({"type": "session", "id": format!("pi-{age}"), "cwd": "/work/pi"})
            .to_string()
            + "\n";
        for (provider, model) in [
            ("openai-codex", "gpt-5"),
            ("anthropic", "claude-sonnet-4-6"),
        ] {
            let row = json!({
                "id": format!("{provider}-{age}"), "role": "assistant", "provider": provider,
                "model": model, "timestamp": stamp(machine.at(age)),
                "usage": {"input": 70, "output": 7},
            });
            body.push_str(&format!("{row}\n"));
        }
        let folder = machine.path("home/.pi/agent/sessions/example");
        write_log(
            &folder.join(format!("pi-{age}.jsonl")),
            &body,
            machine.at(age),
        );
    }
}

fn step(kind: &str, provider: &str, period: CostReportingPeriod) -> Value {
    json!({"do": kind, "provider": provider, "period": period.raw()})
}

/// A step with more settings on it.
fn with(mut step: Value, settings: Value) -> Value {
    for (name, value) in settings.as_object().unwrap() {
        step[name] = value.clone();
    }
    step
}

fn parts(provider: &str) -> &'static [&'static str] {
    if provider == "codex" {
        &["seven", "thirty", "selected", "activity"]
    } else {
        &["seven", "thirty", "selected", "activity", "trend"]
    }
}

/// Every period, opened cold in a process of its own and then warm in one process,
/// against separate scans. Returns the separate results by period.
fn assert_equal_to_separate(machine: &Machine, provider: &str, pi: bool) -> Vec<Value> {
    let ask = |kind: &str, period| with(step(kind, provider, period), json!({"pi": pi}));
    let mut results = Vec::new();
    for (index, period) in PERIODS.into_iter().enumerate() {
        let separate = machine.run(&format!("separate-{index}"), vec![ask("separate", period)]);
        let shared = machine.run(&format!("cold-{index}"), vec![ask("open", period)]);
        let label = format!("{provider} {} cold", period.raw());
        assert_same(&label, parts(provider), &shared[0], &separate[0]);
        results.push(separate[0].clone());
    }
    let warm = machine.run("warm", PERIODS.map(|period| ask("open", period)).to_vec());
    for (index, period) in PERIODS.into_iter().enumerate() {
        let label = format!("{provider} {} warm", period.raw());
        assert_same(&label, parts(provider), &warm[index], &results[index]);
    }
    results
}

fn input_of(result: &Value, part: &str) -> u64 {
    assert_eq!(result[part]["covered"], true, "{part} is complete");
    result[part]["input"].as_u64().unwrap()
}

fn activity_total(result: &Value) -> u64 {
    let days = result["activity"].as_array().unwrap();
    assert_eq!(days.len(), TOKEN_ACTIVITY_DAYS as usize);
    days.iter()
        .map(|day| day[1].as_u64().expect("a known day"))
        .sum()
}

// ---------------------------------------------------------------------------
// The tests
// ---------------------------------------------------------------------------

#[test]
fn codex_windows_equal_separate_scans() {
    let machine = Machine::new();
    write_codex_logs(&machine);
    let separate = assert_equal_to_separate(&machine, "codex", false);

    // By hand: plain logs 1000, 2000, 4000, 8000, 16000, ... and the special ones.
    let seven = 1_000 + 2_000;
    let thirty = seven + 4_000 + 8_000 + 700 + 500 + 140;
    let forty_five = thirty + 16_000;
    let year = forty_five + 32_000 + 64_000 + 128_000;
    assert_eq!(input_of(&separate[0], "seven"), seven);
    assert_eq!(input_of(&separate[0], "thirty"), thirty);
    assert_eq!(input_of(&separate[1], "selected"), forty_five);
    assert_eq!(input_of(&separate[3], "selected"), year + 256_000);
    // Ten output tokens for each of the 8 plain logs, the archive, the parent and the fork.
    assert_eq!(activity_total(&separate[0]), year + 11 * 10);
    assert!(
        separate[0]["seven"]["by_speed"]
            .as_object()
            .is_some_and(|speeds| !speeds.is_empty()),
        "the fixture must exercise the speed split"
    );
}

#[test]
fn claude_windows_equal_separate_scans() {
    let machine = Machine::new();
    write_claude_logs(&machine);
    let separate = assert_equal_to_separate(&machine, "claude", false);

    // By hand: the copy adds nothing and the shared request counts once per period.
    let seven = 1_000 + 2_000 + 300;
    let thirty = seven + 4_000 + 8_000;
    let forty_five = thirty + 16_000;
    let year = forty_five + 32_000 + 64_000 + 128_000;
    assert_eq!(input_of(&separate[0], "seven"), seven);
    assert_eq!(input_of(&separate[0], "thirty"), thirty);
    assert_eq!(input_of(&separate[1], "selected"), forty_five);
    assert_eq!(input_of(&separate[3], "selected"), year + 256_000);
    // 8 plain requests and the shared one: 10 output and 8 cache tokens each.
    assert_eq!(activity_total(&separate[0]), year + 9 * 18);
}

#[test]
fn codex_windows_keep_marks_and_pi_sessions_in_another_zone() {
    let machine = Machine::in_zone("Asia/Ho_Chi_Minh", 7);
    write_codex_logs(&machine);
    write_marked_logs(&machine);
    let separate = assert_equal_to_separate(&machine, "codex", true);
    assert_eq!(separate[0]["seven"]["unpriced"], Value::Null);
    assert_ne!(separate[0]["thirty"]["unpriced"], Value::Null);
    assert_eq!(input_of(&separate[0], "seven"), 3_000 + 70);
}

#[test]
fn claude_windows_keep_marks_and_pi_sessions_in_another_zone() {
    let machine = Machine::in_zone("Asia/Ho_Chi_Minh", 7);
    write_claude_logs(&machine);
    write_marked_logs(&machine);
    let separate = assert_equal_to_separate(&machine, "claude", true);
    // The unfinished request and the unreadable line lie outside the 7 days.
    assert_eq!(input_of(&separate[0], "seven"), 3_300 + 70);
    assert_eq!(separate[0]["seven"]["claude_pi_merged"], true);
    assert_eq!(separate[0]["thirty"]["incomplete"], 1);
    assert_eq!(separate[0]["thirty"]["covered"], false);
    assert_eq!(separate[3]["trend"]["complete"], false);
}

/// Four logs of 100 tokens aged 1, 40, 50 and 60 days, scanned in several orders with
/// room for only three logs in one pass.
#[test]
fn limit_stopped_scans_converge_in_any_order() {
    let orders: [&[u32]; 3] = [
        &[90, 7, 90, 90, 90],
        &[7, 30, 90, 7, 30, 90, 7, 30, 90],
        &[90, 90, 90],
    ];
    let mut wrong = Vec::new();
    for by_bytes in [false, true] {
        for refresh in [None, Some(0)] {
            for order in orders {
                let (root, log_bytes) = limited_codex_logs();
                let mut options = CostScanOptions::default();
                if let Some(refresh) = refresh {
                    options.refresh_min_interval_secs = refresh;
                }
                if by_bytes {
                    options.codex_max_scan_bytes_per_refresh = log_bytes * 7 / 2;
                } else {
                    options.codex_candidate_limit = 3;
                }
                let seen: Vec<(u32, u64, bool)> = order
                    .iter()
                    .map(|&days| {
                        let summary = CostScanner::new(days)
                            .with_sessions_dirs(vec![root.path().join("sessions")])
                            .with_cache_root(root.path().join("cache"))
                            .with_options(options)
                            .scan_codex();
                        let covered = summary.history_coverage_established;
                        (days, summary.input_tokens, covered)
                    })
                    .collect();
                let steps_right = seen.iter().all(|&(days, input, covered)| match days {
                    90 => input == 400 || (input < 400 && !covered),
                    _ => input == 100 && covered,
                });
                if !steps_right || seen.last() != Some(&(90, 400, true)) {
                    wrong.push(format!(
                        "byte limit {by_bytes}, refresh {refresh:?}: {seen:?}"
                    ));
                }
            }
        }
    }
    assert!(
        wrong.is_empty(),
        "(days, tokens, complete) per scan; 90 days must reach 400:\n{}",
        wrong.join("\n")
    );
}

/// The logs of the limit test and the size of one of them.
fn limited_codex_logs() -> (tempfile::TempDir, i64) {
    let root = tempfile::tempdir().unwrap();
    let mut bytes = 0;
    for (id, age) in [1_i64, 40, 50, 60].into_iter().enumerate() {
        let at = Utc::now() - Duration::days(age);
        let day = at.with_timezone(&Local).format("%Y/%m/%d").to_string();
        let path = root.path().join("sessions").join(day);
        let body = codex_body(at, id as u64 + 1, "gpt-5", 100);
        bytes = i64::try_from(body.len()).unwrap();
        write_log(&path.join(format!("rollout-{id}.jsonl")), &body, at);
    }
    (root, bytes)
}

#[test]
fn limit_stopped_windows_never_show_a_low_total_as_complete() {
    let logs = [
        (1_i64, 100_u64),
        (5, 200),
        (20, 400),
        (40, 800),
        (60, 1_600),
    ];
    for refresh in [0, 1] {
        let machine = Machine::new();
        for (id, (age, input)) in logs.into_iter().enumerate() {
            let id = id as u64 + 1;
            machine.write_codex(age, id, &codex_body(machine.at(age), id, "gpt-5.4", input));
        }
        let mut steps = Vec::new();
        for _ in 0..6 {
            steps.push(with(
                step("open", "codex", ROLLING_90),
                json!({"limit": 2, "refresh": refresh}),
            ));
            steps.push(json!({"do": "sleep", "ms": if refresh == 0 { 0 } else { 1_200 }}));
        }
        let rounds = machine.run("cache", steps);
        let rounds: Vec<&Value> = rounds.iter().step_by(2).collect();
        for (round, result) in rounds.iter().enumerate() {
            let last = round + 1 == rounds.len();
            for (part, want) in [("seven", 300), ("thirty", 700), ("selected", 3_100)] {
                let input = result[part]["input"].as_u64().unwrap();
                let covered = result[part]["covered"].as_bool().unwrap();
                assert!(
                    input == want || !covered,
                    "refresh {refresh}, round {round}: {part} shows {input} of {want} as complete"
                );
                assert!(
                    !last || (input == want && covered),
                    "refresh {refresh}: {part} ends at {input} of {want}, complete: {covered}"
                );
            }
            for day in result["activity"].as_array().unwrap() {
                let age = logs
                    .iter()
                    .find(|(age, _)| day[0] == json!(machine.day(*age).to_string()));
                let want = age.map_or(0, |(_, input)| input + 10);
                assert!(
                    day[1].is_null() || day[1] == json!(want),
                    "refresh {refresh}, round {round}: activity {day}, expected {want}"
                );
            }
        }
    }
}

/// Twelve logs of more than 1 MB each, nearly all of it lines without usage.
fn write_big_logs(machine: &Machine, provider: &str) -> u64 {
    let text = "example ".repeat(500);
    let ages = [0, 1, 3, 5, 9, 14, 20, 40, 80, 120, 200, 300];
    let mut total = 0;
    for (id, age) in ages.into_iter().enumerate() {
        let id = id as u64 + 1;
        let at = machine.at(age);
        let padding = if provider == "codex" {
            json!({"timestamp": stamp(at), "type": "response_item", "payload": {
                "type": "message", "role": "assistant",
                "content": [{"type": "output_text", "text": text}]}})
        } else {
            json!({"type": "user", "timestamp": stamp(at), "sessionId": format!("big-{id}"),
                "message": {"role": "user", "content": text}})
        };
        let padding = format!("{padding}\n").repeat(270);
        let path = if provider == "codex" {
            let body = codex_header(at, id, "gpt-5.4", None)
                + &padding
                + &codex_total(at + Duration::seconds(10), 1_000 + id, 10);
            machine.write_codex(age, id, &body)
        } else {
            let name = format!("big-{id}");
            let row = claude_row(at, &name, &name, "claude-sonnet-4-6", 1_000 + id);
            machine.write_claude(age, "alpha", &name, &[padding.trim_end().to_string(), row])
        };
        let bytes = fs::metadata(path).unwrap().len();
        assert!(bytes >= 1_000_000, "a log of {bytes} bytes is too small");
        total += bytes;
    }
    total
}

/// Counts the bytes the process reads, so a second read of the logs shows up on any
/// machine at any speed. `most` is what one scan of the longest period reads, in log
/// sizes, plus a small margin.
fn assert_each_log_is_read_once(provider: &str, most: f64) {
    let machine = Machine::new();
    let log_bytes = write_big_logs(&machine, provider);
    let open = step("open", provider, ROLLING_90);
    let first = machine.run("cache", vec![open.clone()]).remove(0);
    let separate = machine.run("separate", vec![step("separate", provider, ROLLING_90)]);
    assert_same(
        &format!("{provider} first open"),
        parts(provider),
        &first,
        &separate[0],
    );
    let share = |result: &Value| result["read"].as_f64().unwrap() / log_bytes as f64;
    assert!(
        share(&first) >= 0.9,
        "{provider}: the count must see the log reads, got {:.2} of the log bytes",
        share(&first)
    );
    assert!(
        share(&first) <= most,
        "{provider}: the first open read {:.2} times the log bytes",
        share(&first)
    );

    // Past the debounce and after a restart, with nothing changed on disk.
    std::thread::sleep(StdDuration::from_millis(1_200));
    let second = machine
        .run("cache", vec![with(open, json!({"refresh": 1}))])
        .remove(0);
    assert!(
        share(&second) <= 0.2,
        "{provider}: the second open read {:.2} times the log bytes",
        share(&second)
    );
    assert_same(
        &format!("{provider} second open"),
        parts(provider),
        &second,
        &first,
    );
}

#[test]
fn opening_the_window_reads_each_codex_log_once() {
    // Each log is parsed once and then hashed once for its cache receipt: 2.0 in total.
    assert_each_log_is_read_once("codex", 2.2);
}

#[test]
fn opening_the_window_reads_each_claude_log_once() {
    assert_each_log_is_read_once("claude", 1.5);
}

/// Opens, changes the logs and opens again in one process.
fn assert_changes_show(machine: &Machine, provider: &str, changes: Vec<Value>, seven: u64) {
    let mut steps = vec![step("open", provider, ROLLING_45)];
    steps.extend(changes);
    steps.push(with(
        step("open", provider, ROLLING_45),
        json!({"refresh": 0}),
    ));
    let opened = machine.run("cache", steps);
    let separate = machine.run("separate", vec![step("separate", provider, ROLLING_45)]);
    // Daily activity may be up to one debounce old, as before.
    let shown = if provider == "codex" {
        &["seven", "thirty", "selected"][..]
    } else {
        &["seven", "thirty", "selected", "trend"][..]
    };
    assert_eq!(input_of(&separate[0], "seven"), seven);
    assert_same(
        &format!("{provider} after the changes"),
        shown,
        opened.last().unwrap(),
        &separate[0],
    );
}

fn change(kind: &str, path: &Path, text: &str, mtime: DateTime<Utc>) -> Value {
    json!({"do": kind, "path": path, "text": text, "mtime": mtime.timestamp()})
}

#[test]
fn a_forced_codex_refresh_shows_appended_added_and_deleted_logs() {
    let machine = Machine::new();
    write_codex_logs(&machine);
    let grown = machine.codex_log(0, &machine.rollout_name(0, 1));
    let deleted = machine.codex_log(12, &machine.rollout_name(12, 3));
    let added = machine.codex_log(3, &machine.rollout_name(3, 90));
    let at = machine.at(0) + Duration::seconds(30);
    let changes = vec![
        change("append", &grown, &codex_total(at, 1_250, 30), machine.now),
        change(
            "write",
            &added,
            &codex_body(machine.at(3), 90, "gpt-5.4", 600),
            machine.at(3),
        ),
        change("remove", &deleted, "", machine.now),
    ];
    assert_changes_show(&machine, "codex", changes, 3_000 + 250 + 600);
}

#[test]
fn a_claude_refresh_shows_appended_added_and_deleted_logs() {
    let machine = Machine::new();
    write_claude_logs(&machine);
    let project = machine.path("home/.claude/projects/alpha");
    let model = "claude-sonnet-4-6";
    let row = |age, id: &str, input| claude_row(machine.at(age), id, id, model, input) + "\n";
    let changes = vec![
        change(
            "append",
            &project.join("session-0.jsonl"),
            &row(0, "more", 250),
            machine.now,
        ),
        change(
            "write",
            &project.join("added.jsonl"),
            &row(3, "added", 600),
            machine.at(3),
        ),
        change("remove", &project.join("session-12.jsonl"), "", machine.now),
    ];
    assert_changes_show(&machine, "claude", changes, 3_300 + 250 + 600);
}

#[test]
fn ordinary_scans_and_older_caches_survive_the_shared_windows() {
    for provider in ["codex", "claude"] {
        let machine = Machine::new();
        write_codex_logs(&machine);
        write_claude_logs(&machine);
        let thirty = step("scan", provider, CostReportingPeriod::Rolling(30));
        let forced = with(thirty.clone(), json!({"refresh": 0}));
        let open = step("open", provider, CostReportingPeriod::AllAvailable);

        let clean = machine.run("clean", vec![open.clone()]).remove(0);
        let mixed = machine.run(
            "mixed",
            vec![thirty.clone(), open.clone(), thirty.clone(), forced],
        );
        for after in &mixed[2..] {
            assert_same("30 days after an open", &["scan"], after, &mixed[0]);
        }
        assert_same("open after 30 days", parts(provider), &mixed[1], &clean);
        // A restart answers the same from the files left on disk.
        let restarted = machine.run("mixed", vec![thirty]);
        assert_same(
            "30 days after a restart",
            &["scan"],
            &restarted[0],
            &mixed[0],
        );

        machine.run(
            "year",
            vec![json!({"do": "activity", "provider": provider})],
        );
        let year = machine.run("year", vec![open]);
        assert_same("open after a year scan", parts(provider), &year[0], &clean);
    }
}

/// The app has no library target, so this reads its source instead of calling it.
#[test]
fn the_window_uses_the_shared_scans() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/desktop-gpui/src/usage_spend/build.rs");
    let source = fs::read_to_string(path).unwrap();
    let code: String = source
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .collect::<Vec<_>>()
        .join("\n");
    for call in ["scan_codex_spend_windows(", "scan_claude_spend_windows("] {
        assert!(code.contains(call), "the window must call {call}..)");
    }
    assert!(
        !code.contains("daily_token_activity("),
        "the window must not start its own year scan"
    );
}
