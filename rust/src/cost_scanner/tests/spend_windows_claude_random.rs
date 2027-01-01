//! Seeded Claude histories. One walk for all Usage & Spend windows must give the
//! same numbers as one separate walk per window with no cached transcript.

use super::*;
use crate::cost_reporting_period::CostTimeZone;
use crate::cost_scanner::claude_pricing::ClaudeScanPricingResolver;
use crate::cost_scanner::claude_scan::ClaudeSummaryBuilder;
use crate::cost_scanner::claude_transcript_cache::forget_cached_transcripts;
use crate::cost_scanner::daily_history::ClaudeDailyCosts;
use crate::cost_scanner::spend_windows::scan_claude_spend_windows_in;
use crate::cost_scanner::token_activity::{ClaudeActivity, window_keys};
use chrono::SecondsFormat;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;

const SEEDS: u64 = 32;
const PERIODS: [CostReportingPeriod; 6] = [
    CostReportingPeriod::Rolling(1),
    CostReportingPeriod::Rolling(7),
    CostReportingPeriod::Rolling(30),
    CostReportingPeriod::Rolling(45),
    CostReportingPeriod::MonthToDate,
    CostReportingPeriod::AllAvailable,
];
const MODELS: [&str; 3] = ["claude-sonnet-4-6", "claude-opus-4-1", "unknown-model-x"];
const FIXED_NOW: &str = "2026-12-27T12:00:00Z";

/// A fixed instant, so cutoff edge rows do not drift with the wall clock.
fn fixed_now() -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(FIXED_NOW)
        .unwrap()
        .with_timezone(&Utc)
}

/// A small seeded generator, so every history is the same on every run.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn below_usize(&mut self, n: u64) -> usize {
        usize::try_from(self.below(n)).unwrap()
    }

    fn below_i64(&mut self, n: u64) -> i64 {
        i64::try_from(self.below(n)).unwrap()
    }
}

enum RowKey<'a> {
    Request {
        message_id: Option<&'a str>,
        request_id: &'a str,
    },
    Session {
        session_id: &'a str,
        message_id: &'a str,
    },
    NoIds {
        session_id: &'a str,
    },
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn apply_key(row: &mut serde_json::Value, key: RowKey<'_>) {
    match key {
        RowKey::Request {
            message_id,
            request_id,
        } => {
            row["requestId"] = request_id.into();
            if let Some(message_id) = message_id {
                row["message"]["id"] = message_id.into();
            }
        }
        RowKey::Session {
            session_id,
            message_id,
        } => {
            row["sessionId"] = session_id.into();
            row["message"]["id"] = message_id.into();
        }
        RowKey::NoIds { session_id } => {
            row["sessionId"] = session_id.into();
        }
    }
}

#[allow(
    clippy::too_many_arguments,
    reason = "one test row's key, timestamp, model, tokens, caches and completion"
)]
fn finished_row(
    at: Option<DateTime<Utc>>,
    key: RowKey<'_>,
    model: &str,
    input: u64,
    output: u64,
    cache_create: Option<u64>,
    cache_read: Option<u64>,
    done: bool,
    session: &str,
) -> String {
    let mut usage = serde_json::json!({
        "input_tokens": input,
        "output_tokens": output,
    });
    if let Some(cache_create) = cache_create {
        usage["cache_creation_input_tokens"] = cache_create.into();
    }
    if let Some(cache_read) = cache_read {
        usage["cache_read_input_tokens"] = cache_read.into();
    }
    let mut row = serde_json::json!({
        "type": "assistant",
        "sessionId": session,
        "cwd": "/work/example",
        "message": {
            "model": model,
            "stop_reason": if done { serde_json::json!("end_turn") } else { serde_json::Value::Null },
            "usage": usage,
        },
    });
    apply_key(&mut row, key);
    if let Some(at) = at {
        row["timestamp"] = stamp(at).into();
    }
    row.to_string()
}

/// An assistant row with a null stop reason, output 0 and no cache fields:
/// `is_preliminary_claude_usage` matches it.
fn preliminary_row(
    at: Option<DateTime<Utc>>,
    key: RowKey<'_>,
    model: &str,
    input: u64,
    session: &str,
) -> String {
    let mut row = serde_json::json!({
        "type": "assistant",
        "sessionId": session,
        "cwd": "/work/example",
        "message": {
            "model": model,
            "stop_reason": serde_json::Value::Null,
            "usage": {"input_tokens": input, "output_tokens": 0},
        },
    });
    apply_key(&mut row, key);
    if let Some(at) = at {
        row["timestamp"] = stamp(at).into();
    }
    row.to_string()
}

fn write_log(path: &Path, lines: &[String], modified: DateTime<Utc>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, lines.join("\n") + "\n").unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(modified.into())
        .unwrap();
}

/// Writes one seeded history under `config/projects`: 5 to 40 files over two
/// projects, some in a subagents folder, with dated finished rows, request and
/// session dedup keys, rows without ids, varied cache fields and unknown models.
/// Dedicated files add preliminary rows, malformed and undated rows, and rows
/// exactly on each period cutoff and 1 ms either side of it.
fn write_history(config: &Path, seed: u64, now: DateTime<Utc>) -> usize {
    let mut rng = Xorshift(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let files = 5 + rng.below_usize(36);
    for file in 0..files {
        let project = ["alpha", "beta"][file % 2];
        let session = format!("s{seed}-{file}");
        let path = if file % 4 == 3 {
            config
                .join("projects")
                .join(project)
                .join(&session)
                .join("subagents")
                .join(format!("agent-{file}.jsonl"))
        } else {
            config
                .join("projects")
                .join(project)
                .join(format!("{session}.jsonl"))
        };
        let rows = 1 + rng.below_usize(6);
        let mut lines = Vec::new();
        for r in 0..rows {
            let age = rng.below_i64(60);
            let at =
                Some(now - Duration::days(age) - Duration::hours(1 + i64::try_from(r).unwrap()));
            let model = MODELS[rng.below_usize(MODELS.len() as u64)];
            let input = 1 + rng.below(5_000);
            let output = 1 + rng.below(20);
            let cache_create = match rng.below(4) {
                0 => None,
                1 => Some(0),
                _ => Some(1 + rng.below(80)),
            };
            let cache_read = match rng.below(4) {
                0 => None,
                1 => Some(0),
                _ => Some(1 + rng.below(200)),
            };
            let done = rng.below(7) != 0;
            let id = if rng.below(4) == 0 {
                format!("m{seed}-shared-{}", rng.below(8))
            } else {
                format!("m{seed}-{file}-{r}")
            };
            let line = match rng.below(8) {
                0 => {
                    let session_id = if rng.below(2) == 0 {
                        format!("s{seed}-shared-{}", rng.below(4))
                    } else {
                        session.clone()
                    };
                    finished_row(
                        at,
                        RowKey::Session {
                            session_id: &session_id,
                            message_id: &id,
                        },
                        model,
                        input,
                        output,
                        cache_create,
                        cache_read,
                        done,
                        &session_id,
                    )
                }
                1 => {
                    let request_id = format!("request-only-{id}");
                    finished_row(
                        at,
                        RowKey::Request {
                            message_id: None,
                            request_id: &request_id,
                        },
                        model,
                        input,
                        output,
                        cache_create,
                        cache_read,
                        done,
                        &session,
                    )
                }
                2 => finished_row(
                    at,
                    RowKey::NoIds {
                        session_id: &session,
                    },
                    model,
                    input,
                    output,
                    cache_create,
                    cache_read,
                    done,
                    &session,
                ),
                _ => {
                    let request_id = format!("request-{id}");
                    finished_row(
                        at,
                        RowKey::Request {
                            message_id: Some(&id),
                            request_id: &request_id,
                        },
                        model,
                        input,
                        output,
                        cache_create,
                        cache_read,
                        done,
                        &session,
                    )
                }
            };
            lines.push(line);
        }
        let modified = now - Duration::days(rng.below_i64(50)) - Duration::hours(1);
        write_log(&path, &lines, modified);
    }

    // Old noisy file: mtime older than the 365-day activity and trend cutoffs,
    // so it only enters All Available's selected window. It carries the
    // preliminary, malformed and undated row classes.
    let old = config.join("projects").join("old").join("noisy.jsonl");
    let prelim_done = format!("prelim-done-{seed}");
    let prelim_done_request = format!("request-prelim-done-{seed}");
    let prelim_open = format!("prelim-open-{seed}");
    let prelim_open_request = format!("request-prelim-open-{seed}");
    let prelim_undated = format!("prelim-undated-{seed}");
    let prelim_undated_request = format!("request-prelim-undated-{seed}");
    let undated = format!("undated-{seed}");
    let undated_request = format!("request-undated-{seed}");
    let old_id = format!("old-{seed}");
    let old_request = format!("request-old-{seed}");
    let old_lines = vec![
        preliminary_row(
            Some(now - Duration::days(2)),
            RowKey::Request {
                message_id: Some(&prelim_done),
                request_id: &prelim_done_request,
            },
            MODELS[0],
            100,
            &format!("s{seed}-old"),
        ),
        preliminary_row(
            Some(now - Duration::days(2)),
            RowKey::Request {
                message_id: Some(&prelim_open),
                request_id: &prelim_open_request,
            },
            MODELS[1],
            200,
            &format!("s{seed}-old"),
        ),
        preliminary_row(
            None,
            RowKey::Request {
                message_id: Some(&prelim_undated),
                request_id: &prelim_undated_request,
            },
            MODELS[2],
            300,
            &format!("s{seed}-old"),
        ),
        "{\"type\":\"assistant\",\"message\":".to_string(),
        finished_row(
            None,
            RowKey::Request {
                message_id: Some(&undated),
                request_id: &undated_request,
            },
            MODELS[0],
            50,
            10,
            Some(3),
            Some(5),
            true,
            &format!("s{seed}-old"),
        ),
        finished_row(
            Some(now - Duration::days(400)),
            RowKey::Request {
                message_id: Some(&old_id),
                request_id: &old_request,
            },
            MODELS[1],
            40,
            10,
            None,
            None,
            true,
            &format!("s{seed}-old"),
        ),
    ];
    write_log(&old, &old_lines, now - Duration::days(400));

    // Mid file: mtime 40 days old. It enters Rolling(45), All Available and
    // activity, but not Rolling(1/7/30) or Month to Date. Its preliminary rows
    // make Rolling(45) and All Available trends incomplete.
    let mid = config.join("projects").join("mid").join("mid.jsonl");
    let mid_done = format!("mid-done-{seed}");
    let mid_done_request = format!("request-mid-done-{seed}");
    let mid_open = format!("mid-open-{seed}");
    let mid_open_request = format!("request-mid-open-{seed}");
    let mid_lines = vec![
        preliminary_row(
            Some(now - Duration::days(35)),
            RowKey::Request {
                message_id: Some(&mid_done),
                request_id: &mid_done_request,
            },
            MODELS[0],
            123,
            &format!("s{seed}-mid"),
        ),
        preliminary_row(
            Some(now - Duration::days(35)),
            RowKey::Request {
                message_id: Some(&mid_open),
                request_id: &mid_open_request,
            },
            MODELS[1],
            321,
            &format!("s{seed}-mid"),
        ),
    ];
    write_log(&mid, &mid_lines, now - Duration::days(40));

    // Finished rows matching the dated preliminary rows in other files/windows.
    let matched = config.join("projects").join("recent").join("matched.jsonl");
    let matched_lines = vec![
        finished_row(
            Some(now),
            RowKey::Request {
                message_id: Some(&prelim_done),
                request_id: &prelim_done_request,
            },
            MODELS[0],
            150,
            10,
            Some(7),
            Some(9),
            true,
            &format!("s{seed}-matched"),
        ),
        finished_row(
            Some(now - Duration::days(35)),
            RowKey::Request {
                message_id: Some(&mid_done),
                request_id: &mid_done_request,
            },
            MODELS[0],
            234,
            11,
            Some(4),
            Some(6),
            true,
            &format!("s{seed}-matched"),
        ),
    ];
    write_log(&matched, &matched_lines, now);

    // Session-key rows (sessionId + message.id, no requestId), request-key
    // rows (requestId, no message.id), id-less rows and their duplicates.
    let keys = config.join("projects").join("recent").join("keys.jsonl");
    let key_session = format!("s{seed}-key");
    let key_message = format!("session-msg-{seed}");
    let only_request = format!("request-only-key-{seed}");
    let key_lines = vec![
        finished_row(
            Some(now - Duration::days(3)),
            RowKey::Session {
                session_id: &key_session,
                message_id: &key_message,
            },
            MODELS[0],
            111,
            12,
            Some(7),
            Some(9),
            true,
            &key_session,
        ),
        finished_row(
            Some(now - Duration::days(4)),
            RowKey::Request {
                message_id: None,
                request_id: &only_request,
            },
            MODELS[1],
            333,
            13,
            Some(11),
            Some(13),
            true,
            &key_session,
        ),
        finished_row(
            Some(now - Duration::days(5)),
            RowKey::NoIds {
                session_id: &format!("s{seed}-noid"),
            },
            MODELS[2],
            444,
            14,
            Some(1),
            Some(2),
            true,
            &format!("s{seed}-noid"),
        ),
    ];
    write_log(&keys, &key_lines, now);
    let keys_copy = config
        .join("projects")
        .join("recent")
        .join("keys_copy.jsonl");
    let key_copy_lines = vec![
        finished_row(
            Some(now - Duration::days(3)),
            RowKey::Session {
                session_id: &key_session,
                message_id: &key_message,
            },
            MODELS[0],
            222,
            22,
            Some(8),
            Some(10),
            true,
            &key_session,
        ),
        finished_row(
            Some(now - Duration::days(4)),
            RowKey::Request {
                message_id: None,
                request_id: &only_request,
            },
            MODELS[1],
            555,
            15,
            Some(5),
            Some(6),
            true,
            &key_session,
        ),
    ];
    write_log(&keys_copy, &key_copy_lines, now);

    // Rows exactly on every period cutoff and 1 ms before/after it.
    let edge = config.join("projects").join("edge").join("edge.jsonl");
    let mut edge_lines = Vec::new();
    for (index, period) in PERIODS.iter().enumerate() {
        let cutoff = CostScanner::for_period(*period).claude_window(now).cutoff;
        for (suffix, offset) in [("before", -1i64), ("on", 0), ("after", 1)] {
            let at = cutoff + Duration::milliseconds(offset);
            let tag = format!("edge-{index}-{suffix}-{seed}");
            let request_id = format!("request-{tag}");
            let model = MODELS[(index + usize::try_from(offset + 1).unwrap()) % MODELS.len()];
            let input =
                10 + u64::try_from(index).unwrap() * 10 + u64::try_from(offset + 1).unwrap();
            edge_lines.push(finished_row(
                Some(at),
                RowKey::Request {
                    message_id: Some(&tag),
                    request_id: &request_id,
                },
                model,
                input,
                5,
                Some(2 + u64::try_from(index).unwrap()),
                Some(3 + u64::try_from(index).unwrap() * 2),
                true,
                &format!("s{seed}-edge"),
            ));
        }
    }
    write_log(&edge, &edge_lines, now);
    files
}

fn scanner_at(config: &Path, period: CostReportingPeriod, store: &Path) -> CostScanner {
    CostScanner::for_period(period)
        .with_claude_account_config_dir(Some(config.to_path_buf()))
        .with_claude_transcript_store(store.to_path_buf())
}

/// One walk per window, from parsed logs only: no saved store and, at the start,
/// no cached transcript.
fn separate(config: &Path, period: CostReportingPeriod, now: DateTime<Utc>) -> ClaudeSpendWindows {
    forget_cached_transcripts(&config.join("projects"));
    let scanner = CostScanner {
        claude_transcript_store: None,
        ..CostScanner::for_period(period).with_claude_account_config_dir(Some(config.to_path_buf()))
    };
    let scan = |period| {
        let scanner = CostScanner {
            period,
            ..scanner.clone()
        };
        let window = scanner.claude_window(now);
        let mut summary = ClaudeSummaryBuilder::new(&window);
        let walk = scanner.walk_claude_records(&window.cutoff, None, |record| summary.add(record));
        summary.finish(walk, false, None)
    };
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
        selected: scan(period),
        activity: activity.finish(activity_walk, false).0,
        trend: trend.finish(trend_walk, false).0,
    }
}

fn totals_text(totals: &ClaudeUsageTotals) -> String {
    format!(
        "in {} out {} cache {} cost {:?} requests {} unpriced {}",
        totals.input_tokens,
        totals.output_tokens,
        totals.cache_tokens,
        totals.cost_usd.to_bits(),
        totals.requests,
        totals.unpriced_requests,
    )
}

fn session_text(session: &ClaudeSessionBreakdown) -> String {
    format!(
        "session {} cwd {:?} models {:?} last {:?} [{}]",
        session.session_id,
        session.cwd,
        session.models,
        session.last_activity,
        totals_text(&session.totals),
    )
}

fn project_text(project: &ClaudeProjectBreakdown) -> String {
    format!(
        "project path {:?} [{}]",
        project.path,
        totals_text(&project.totals),
    )
}

fn model_tokens_text(model: &str, tokens: &ModelTokenCounts) -> String {
    format!(
        "tokens {model} in {} out {} cached {} read {} create {} reasoning {:?}",
        tokens.input_tokens,
        tokens.output_tokens,
        tokens.cached_tokens,
        tokens.cache_read_tokens,
        tokens.cache_creation_tokens,
        tokens.reasoning_tokens,
    )
}

fn summary_text(s: &CostSummary) -> String {
    let mut out = vec![
        format!("cost {:?}", s.total_cost_usd.to_bits()),
        format!("input {:?}", s.input_tokens),
        format!("output {:?}", s.output_tokens),
        format!("cached {:?}", s.cached_tokens),
        format!("reasoning {:?}", s.reasoning_tokens),
        format!("sessions {:?}", s.sessions_count),
        format!("coverage {:?}", s.history_coverage_established),
        format!("known_zero {:?}", s.known_zero),
        format!("incomplete {:?}", s.incomplete_request_count),
        format!("unknown_token_rows {:?}", s.unknown_token_rows),
        format!("pi {:?}", s.claude_pi_merged),
    ];
    let mut models: Vec<String> = s
        .by_model
        .iter()
        .map(|(m, c)| format!("model {m} {:?}", c.to_bits()))
        .collect();
    models.sort();
    out.extend(models);
    let mut unknown: Vec<String> = s
        .unknown_models
        .iter()
        .map(|m| format!("unknown {m}"))
        .collect();
    unknown.sort();
    out.extend(unknown);
    let mut incomplete: Vec<String> = s
        .incomplete_by_model
        .iter()
        .map(|(m, count)| format!("incomplete_model {m} {count}"))
        .collect();
    incomplete.sort();
    out.extend(incomplete);
    let mut tokens: Vec<String> = s
        .by_model_tokens
        .iter()
        .map(|(m, t)| model_tokens_text(m, t))
        .collect();
    tokens.sort();
    out.extend(tokens);
    let mut sessions: Vec<String> = s.claude_sessions.iter().map(session_text).collect();
    sessions.sort();
    out.extend(sessions);
    let mut projects: Vec<String> = s.claude_projects.iter().map(project_text).collect();
    projects.sort();
    out.extend(projects);
    out.join("\n")
}

/// The Usage & Spend numbers as self-contained lines, floats as their bits.
fn windows_text(w: &ClaudeSpendWindows) -> String {
    let mut out = vec![
        format!("seven\n{}", summary_text(&w.seven)),
        format!("thirty\n{}", summary_text(&w.thirty)),
        format!("selected\n{}", summary_text(&w.selected)),
    ];
    for day in &w.activity {
        out.push(format!(
            "activity {} {:?} {}",
            day.day, day.total_tokens, day.is_scanned
        ));
    }
    for (day, cost) in &w.trend.0 {
        out.push(format!("trend {day} {:?}", cost.map(f64::to_bits)));
    }
    for point in &w.trend.1 {
        out.push(format!(
            "hour {} offset {} cost {:?}",
            point.hour_start,
            point.offset_minutes,
            point.cost_usd.map(f64::to_bits),
        ));
    }
    out.push(format!("trend complete {:?}", w.trend.2));
    out.join("\n")
}

fn assert_same(label: &str, shared: &ClaudeSpendWindows, separate: &ClaudeSpendWindows) {
    assert_eq!(windows_text(shared), windows_text(separate), "{label}");
}

// Independent plain-key model for the core summary, activity and trend fields.
// It parses the written JSONL files itself, walks them in the scanner's file
// order (a folder's files sorted by path, then sorted subfolders), and uses one
// HashSet<String> of plain dedup keys per window. Pricing calls the existing
// resolver per counted row. It covers the summary cost (as f64 bits), token
// sums, sessions_count (files with usage), by_model/by_model_tokens,
// unknown_models, coverage/known_zero, incomplete_request_count and
// incomplete_by_model; activity per day; and trend daily cost, hourly cost and
// completeness. Session/project breakdowns and the raw Debug fields are covered
// by the shared-vs-separate text comparison above, not by this model.

#[derive(Debug, Clone)]
enum OracleRow {
    Preliminary {
        key: Option<String>,
        model: String,
        timestamp: Option<DateTime<Utc>>,
    },
    Usage {
        key: Option<String>,
        model: String,
        timestamp: Option<DateTime<Utc>>,
        input: u64,
        output: u64,
        cache_create: u64,
        cache_create_1h: u64,
        cache_read: u64,
    },
}

struct OracleFile {
    modified: DateTime<Utc>,
    malformed_lines: u32,
    rows: Vec<OracleRow>,
}

fn collect_paths(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        let metadata = std::fs::metadata(&path).unwrap();
        if metadata.is_dir() {
            dirs.push(path);
        } else {
            files.push(path);
        }
    }
    files.sort();
    dirs.sort();
    for path in files {
        if path
            .extension()
            .is_some_and(|extension| extension == "jsonl")
        {
            out.push(path);
        }
    }
    for path in dirs {
        collect_paths(&path, out);
    }
}

fn trimmed_str<'a>(value: &'a serde_json::Value, key: &str) -> Option<&'a str> {
    value
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
}

fn plain_key(event: &serde_json::Value) -> Option<String> {
    let message_id = event
        .get("message")
        .and_then(|message| trimmed_str(message, "id"));
    let request_id = event
        .get("requestId")
        .or_else(|| event.get("request_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty());
    if let Some(request_id) = request_id {
        return Some(match message_id {
            Some(message_id) => format!(
                "request|some|{}:{message_id}|{}:{request_id}",
                message_id.len(),
                request_id.len(),
            ),
            None => format!("request|none|{}:{request_id}", request_id.len()),
        });
    }
    let session_id = event
        .get("sessionId")
        .or_else(|| event.get("session_id"))
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())?;
    let message_id = message_id?;
    Some(format!(
        "session|{}:{session_id}|{}:{message_id}",
        session_id.len(),
        message_id.len(),
    ))
}

fn oracle_timestamp(event: &serde_json::Value) -> Option<DateTime<Utc>> {
    event
        .get("timestamp")
        .and_then(serde_json::Value::as_str)
        .and_then(|text| DateTime::parse_from_rfc3339(text).ok())
        .map(|at| at.with_timezone(&Utc))
}

fn oracle_row_from_value(event: &serde_json::Value) -> Option<OracleRow> {
    if event.get("type").and_then(serde_json::Value::as_str) != Some("assistant") {
        return None;
    }
    let message = event.get("message")?;
    let usage = message.get("usage")?;
    let model = message
        .get("model")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("claude-3-5-sonnet")
        .to_string();
    let input = usage
        .get("input_tokens")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let output = usage
        .get("output_tokens")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let cache_create = usage
        .get("cache_creation_input_tokens")
        .and_then(serde_json::Value::as_u64);
    let cache_read = usage
        .get("cache_read_input_tokens")
        .and_then(serde_json::Value::as_u64);
    let stop_reason_null = message
        .get("stop_reason")
        .is_some_and(serde_json::Value::is_null);
    let timestamp = oracle_timestamp(event);
    let key = plain_key(event);
    if stop_reason_null
        && input > 0
        && output == 0
        && cache_create.is_none()
        && cache_read.is_none()
    {
        return Some(OracleRow::Preliminary {
            key,
            model,
            timestamp,
        });
    }
    let cache_create = cache_create.unwrap_or(0);
    let cache_read = cache_read.unwrap_or(0);
    if input == 0 && output == 0 && cache_create == 0 && cache_read == 0 {
        return None;
    }
    let cache_create_1h = usage
        .get("cache_creation")
        .and_then(|creation| creation.get("ephemeral_1h_input_tokens"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
        .min(cache_create);
    Some(OracleRow::Usage {
        key,
        model,
        timestamp,
        input,
        output,
        cache_create,
        cache_create_1h,
        cache_read,
    })
}

fn collect_oracle_files(projects: &Path) -> Vec<OracleFile> {
    let mut paths = Vec::new();
    collect_paths(projects, &mut paths);
    paths
        .into_iter()
        .map(|path| {
            let modified = std::fs::metadata(&path).unwrap().modified().unwrap().into();
            let content = std::fs::read_to_string(&path).unwrap();
            let mut malformed_lines = 0;
            let mut rows = Vec::new();
            for line in content.lines() {
                if line.trim().is_empty() {
                    continue;
                }
                match serde_json::from_str::<serde_json::Value>(line) {
                    Ok(event) => {
                        if let Some(row) = oracle_row_from_value(&event) {
                            rows.push(row);
                        }
                    }
                    Err(_) => malformed_lines += 1,
                }
            }
            OracleFile {
                modified,
                malformed_lines,
                rows,
            }
        })
        .collect()
}

fn oracle_day(zone: CostTimeZone, at: DateTime<Utc>) -> String {
    zone.date(at).format("%Y-%m-%d").to_string()
}

#[derive(Clone, Default)]
struct OracleSummary {
    total_cost_usd: f64,
    input_tokens: u64,
    output_tokens: u64,
    cached_tokens: u64,
    reasoning_tokens: Option<u64>,
    sessions_count: u32,
    by_model: HashMap<String, f64>,
    by_model_tokens: HashMap<String, ModelTokenCounts>,
    unknown_models: HashSet<String>,
    history_coverage_established: bool,
    known_zero: bool,
    incomplete_request_count: u32,
    incomplete_by_model: HashMap<String, u32>,
}

fn oracle_summary(files: &[OracleFile], cutoff: DateTime<Utc>) -> OracleSummary {
    let mut pricing = ClaudeScanPricingResolver::default();
    let mut out = OracleSummary::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut tracker_keys: HashSet<String> = HashSet::new();
    let mut tracker_rows: Vec<(Option<String>, String)> = Vec::new();
    let mut malformed_lines = 0u32;
    let mut incomplete_requests = 0u32;
    let mut aggregation_failures = 0u32;
    let mut files_with_usage = 0u32;
    for file in files {
        if file.modified < cutoff {
            continue;
        }
        malformed_lines = malformed_lines.saturating_add(file.malformed_lines);
        let mut file_counted = false;
        for row in &file.rows {
            match row {
                OracleRow::Preliminary {
                    key,
                    model,
                    timestamp,
                } => {
                    incomplete_requests = incomplete_requests.saturating_add(1);
                    if timestamp.is_some_and(|at| at < cutoff) {
                        continue;
                    }
                    if let Some(key) = key
                        && !tracker_keys.insert(key.clone())
                    {
                        continue;
                    }
                    tracker_rows.push((key.clone(), model.clone()));
                }
                OracleRow::Usage {
                    key,
                    model,
                    timestamp,
                    input,
                    output,
                    cache_create,
                    cache_create_1h,
                    cache_read,
                } => {
                    if timestamp.is_some_and(|at| at < cutoff) {
                        continue;
                    }
                    if let Some(key) = key
                        && !seen.insert(key.clone())
                    {
                        continue;
                    }
                    file_counted = true;
                    let pricing_known = pricing.is_known(model);
                    let cost = pricing.cost_usd_with_cache_ttl(
                        model,
                        *timestamp,
                        *input,
                        *cache_create,
                        *cache_create_1h,
                        *cache_read,
                        *output,
                    );
                    let record_cost = cost.is_finite().then_some(cost);
                    if !pricing_known {
                        out.unknown_models.insert(model.clone());
                    }
                    let cached = cache_create + cache_read;
                    out.input_tokens += input;
                    out.output_tokens += output;
                    out.cached_tokens += cached;
                    let mut add_ok = record_cost.is_some();
                    if let Some(cost) = record_cost {
                        out.total_cost_usd += cost;
                        *out.by_model.entry(model.clone()).or_insert(0.0) += cost;
                    } else {
                        add_ok = false;
                    }
                    let tokens = out.by_model_tokens.entry(model.clone()).or_default();
                    tokens.input_tokens += input;
                    tokens.output_tokens += output;
                    tokens.cached_tokens += cached;
                    tokens.cache_read_tokens += cache_read;
                    tokens.cache_creation_tokens += cache_create;
                    if !add_ok || timestamp.is_none() {
                        aggregation_failures = aggregation_failures.saturating_add(1);
                    }
                }
            }
        }
        if file_counted {
            files_with_usage += 1;
        }
    }
    let mut incomplete_by_model: HashMap<String, u32> = HashMap::new();
    let mut incomplete_request_count = 0u32;
    for (key, model) in tracker_rows {
        if key.as_ref().is_some_and(|key| seen.contains(key)) {
            continue;
        }
        incomplete_request_count += 1;
        *incomplete_by_model.entry(model).or_insert(0) += 1;
    }
    let complete = malformed_lines == 0 && incomplete_requests == 0 && aggregation_failures == 0;
    out.sessions_count = files_with_usage;
    out.history_coverage_established = complete;
    out.known_zero = complete
        && out.sessions_count == 0
        && out.input_tokens == 0
        && out.output_tokens == 0
        && out.cached_tokens == 0
        && out.total_cost_usd == 0.0;
    out.incomplete_request_count = incomplete_request_count;
    out.incomplete_by_model = incomplete_by_model;
    out
}

fn oracle_activity(files: &[OracleFile], now: DateTime<Utc>) -> Vec<TokenActivityDay> {
    let zone = cost_bucket_zone();
    let keys = window_keys(zone.date(now), TOKEN_ACTIVITY_DAYS);
    let cutoff = now - Duration::days(i64::from(TOKEN_ACTIVITY_DAYS));
    let mut totals: HashMap<String, u64> = keys.iter().map(|key| (key.clone(), 0)).collect();
    let mut seen: HashSet<String> = HashSet::new();
    let mut tracker_keys: HashSet<String> = HashSet::new();
    let mut tracker_rows: Vec<(Option<String>, Option<String>)> = Vec::new();
    let mut malformed_lines = 0u32;
    let mut aggregation_failures = 0u32;
    for file in files {
        if file.modified < cutoff {
            continue;
        }
        malformed_lines = malformed_lines.saturating_add(file.malformed_lines);
        for row in &file.rows {
            match row {
                OracleRow::Preliminary { key, timestamp, .. } => {
                    if timestamp.is_some_and(|at| at < cutoff) {
                        continue;
                    }
                    if let Some(key) = key
                        && !tracker_keys.insert(key.clone())
                    {
                        continue;
                    }
                    tracker_rows.push((key.clone(), timestamp.map(|at| oracle_day(zone, at))));
                }
                OracleRow::Usage {
                    key,
                    timestamp,
                    input,
                    output,
                    cache_create,
                    cache_read,
                    ..
                } => {
                    if timestamp.is_some_and(|at| at < cutoff) {
                        continue;
                    }
                    if let Some(key) = key
                        && !seen.insert(key.clone())
                    {
                        continue;
                    }
                    if let Some(at) = timestamp {
                        let day = oracle_day(zone, *at);
                        if let Some(slot) = totals.get_mut(&day) {
                            *slot += input + output + cache_read + cache_create;
                        }
                    }
                    if timestamp.is_none() {
                        aggregation_failures = aggregation_failures.saturating_add(1);
                    }
                }
            }
        }
    }
    let mut by_day: HashMap<String, u32> = HashMap::new();
    let mut report_total = 0u32;
    for (key, day) in tracker_rows {
        if key.as_ref().is_some_and(|key| seen.contains(key)) {
            continue;
        }
        report_total += 1;
        if let Some(day) = day {
            *by_day.entry(day).or_insert(0) += 1;
        }
    }
    let dated = by_day.values().sum::<u32>();
    let undated = report_total.saturating_sub(dated);
    let complete = malformed_lines == 0 && undated == 0 && aggregation_failures == 0;
    let incomplete_days: HashSet<String> = by_day.into_keys().collect();
    keys.iter()
        .map(|key| TokenActivityDay {
            day: key.clone(),
            total_tokens: (complete && !incomplete_days.contains(key))
                .then(|| totals.get(key).copied().unwrap_or(0)),
            is_scanned: complete,
        })
        .collect()
}

struct OracleTrend {
    daily: Vec<(String, Option<f64>)>,
    hourly: Vec<HourlyCostPoint>,
    complete: bool,
}

fn oracle_trend(
    files: &[OracleFile],
    now: DateTime<Utc>,
    period: CostReportingPeriod,
) -> OracleTrend {
    let zone = cost_bucket_zone();
    let days = period.sidecar_days(now);
    let cutoff = now - Duration::days(i64::from(days));
    let end = zone.date(now);
    let mut daily: HashMap<String, Option<f64>> = (0..days)
        .map(|days_ago| {
            let date = end - Duration::days(i64::from(days_ago));
            (date.format("%Y-%m-%d").to_string(), None)
        })
        .collect();
    let mut unknown_dates: HashSet<String> = HashSet::new();
    let mut hourly_slots: BTreeMap<DateTime<Utc>, (i32, Option<f64>)> = BTreeMap::new();
    let mut pricing = ClaudeScanPricingResolver::default();
    let mut seen: HashSet<String> = HashSet::new();
    let mut malformed_lines = 0u32;
    let mut incomplete_requests = 0u32;
    let mut aggregation_failures = 0u32;
    for file in files {
        if file.modified < cutoff {
            continue;
        }
        malformed_lines = malformed_lines.saturating_add(file.malformed_lines);
        for row in &file.rows {
            match row {
                OracleRow::Preliminary { .. } => {
                    incomplete_requests = incomplete_requests.saturating_add(1);
                }
                OracleRow::Usage {
                    key,
                    model,
                    timestamp,
                    input,
                    output,
                    cache_create,
                    cache_create_1h,
                    cache_read,
                } => {
                    if timestamp.is_some_and(|at| at < cutoff) {
                        continue;
                    }
                    if let Some(key) = key
                        && !seen.insert(key.clone())
                    {
                        continue;
                    }
                    let cost = pricing.cost_usd_with_cache_ttl(
                        model,
                        *timestamp,
                        *input,
                        *cache_create,
                        *cache_create_1h,
                        *cache_read,
                        *output,
                    );
                    let record_cost = cost.is_finite().then_some(cost);
                    let mut add_ok = true;
                    if let Some(at) = timestamp {
                        let day = oracle_day(zone, *at);
                        if daily.contains_key(&day) {
                            let (start, offset) = zone.hour_start(*at);
                            let slot = hourly_slots.entry(start).or_insert((offset, Some(0.0)));
                            slot.1 = match (slot.1, record_cost) {
                                (Some(total), Some(cost)) if cost.is_finite() && cost >= 0.0 => {
                                    Some(total + cost).filter(|sum| sum.is_finite())
                                }
                                _ => None,
                            };
                        }
                        if let Some(slot) = daily.get_mut(&day) {
                            if unknown_dates.contains(&day) {
                                add_ok = false;
                            } else {
                                match record_cost {
                                    None => {
                                        *slot = None;
                                        unknown_dates.insert(day);
                                        add_ok = false;
                                    }
                                    Some(cost) => {
                                        let sum = slot.unwrap_or(0.0) + cost;
                                        if sum.is_finite() {
                                            *slot = Some(sum);
                                        } else {
                                            *slot = None;
                                            unknown_dates.insert(day);
                                            add_ok = false;
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if !add_ok || timestamp.is_none() {
                        aggregation_failures = aggregation_failures.saturating_add(1);
                    }
                }
            }
        }
    }
    let complete = malformed_lines == 0 && incomplete_requests == 0 && aggregation_failures == 0;
    let hourly = if complete {
        for (day, cost) in &mut daily {
            if cost.is_none() && !unknown_dates.contains(day) {
                *cost = Some(0.0);
            }
        }
        hourly_slots
            .into_iter()
            .map(|(hour_start, (offset_minutes, cost_usd))| HourlyCostPoint {
                hour_start,
                offset_minutes,
                cost_usd,
            })
            .collect()
    } else {
        Vec::new()
    };
    let mut daily: Vec<(String, Option<f64>)> = daily.into_iter().collect();
    daily.sort_by(|left, right| left.0.cmp(&right.0));
    OracleTrend {
        daily,
        hourly,
        complete,
    }
}

fn assert_summary_matches(label: &str, actual: &CostSummary, expected: &OracleSummary) {
    assert_eq!(
        actual.total_cost_usd.to_bits(),
        expected.total_cost_usd.to_bits(),
        "{label}: total cost"
    );
    assert_eq!(
        actual.input_tokens, expected.input_tokens,
        "{label}: input tokens"
    );
    assert_eq!(
        actual.output_tokens, expected.output_tokens,
        "{label}: output tokens"
    );
    assert_eq!(
        actual.cached_tokens, expected.cached_tokens,
        "{label}: cached tokens"
    );
    assert_eq!(
        actual.reasoning_tokens, expected.reasoning_tokens,
        "{label}: reasoning tokens"
    );
    assert_eq!(
        actual.sessions_count, expected.sessions_count,
        "{label}: sessions"
    );
    assert_eq!(
        actual.unknown_models, expected.unknown_models,
        "{label}: unknown models"
    );
    assert_eq!(
        actual.history_coverage_established, expected.history_coverage_established,
        "{label}: coverage"
    );
    assert_eq!(
        actual.known_zero, expected.known_zero,
        "{label}: known zero"
    );
    assert_eq!(
        actual.incomplete_request_count, expected.incomplete_request_count,
        "{label}: incomplete requests"
    );
    assert_eq!(
        actual.incomplete_by_model, expected.incomplete_by_model,
        "{label}: incomplete by model"
    );
    assert_eq!(
        actual.by_model_tokens, expected.by_model_tokens,
        "{label}: by model tokens"
    );
    assert_eq!(
        actual.by_model.len(),
        expected.by_model.len(),
        "{label}: by model keys"
    );
    for (model, cost) in &expected.by_model {
        let actual_cost = actual
            .by_model
            .get(model)
            .unwrap_or_else(|| panic!("{label}: missing model cost for {model}"));
        assert_eq!(
            actual_cost.to_bits(),
            cost.to_bits(),
            "{label}: model cost {model}"
        );
    }
    assert_eq!(actual.unknown_token_rows, 0, "{label}: unknown token rows");
    assert!(!actual.claude_pi_merged, "{label}: pi merged");
}

fn assert_trend_matches(label: &str, actual: &ClaudeDailyAndHourlyCosts, expected: &OracleTrend) {
    assert_eq!(actual.2, expected.complete, "{label}: trend complete");
    assert_eq!(
        actual.0.len(),
        expected.daily.len(),
        "{label}: trend day count"
    );
    for ((actual_day, actual_cost), (expected_day, expected_cost)) in
        actual.0.iter().zip(&expected.daily)
    {
        assert_eq!(actual_day, expected_day, "{label}: trend day");
        assert_eq!(
            actual_cost.map(f64::to_bits),
            expected_cost.map(f64::to_bits),
            "{label}: trend day {actual_day} cost"
        );
    }
    assert_eq!(
        actual.1.len(),
        expected.hourly.len(),
        "{label}: trend hour count"
    );
    for (actual_point, expected_point) in actual.1.iter().zip(&expected.hourly) {
        assert_eq!(
            actual_point.hour_start, expected_point.hour_start,
            "{label}: hour start"
        );
        assert_eq!(
            actual_point.offset_minutes, expected_point.offset_minutes,
            "{label}: hour offset"
        );
        assert_eq!(
            actual_point.cost_usd.map(f64::to_bits),
            expected_point.cost_usd.map(f64::to_bits),
            "{label}: hour cost"
        );
    }
}

fn assert_oracle(
    label: &str,
    actual: &ClaudeSpendWindows,
    files: &[OracleFile],
    now: DateTime<Utc>,
    period: CostReportingPeriod,
) {
    let seven_cutoff = CostScanner::for_period(CostReportingPeriod::Rolling(7))
        .claude_window(now)
        .cutoff;
    let thirty_cutoff = CostScanner::for_period(CostReportingPeriod::Rolling(30))
        .claude_window(now)
        .cutoff;
    let seven = oracle_summary(files, seven_cutoff);
    let thirty = oracle_summary(files, thirty_cutoff);
    let selected = match period {
        CostReportingPeriod::Rolling(7) => seven.clone(),
        CostReportingPeriod::Rolling(30) => thirty.clone(),
        _ => oracle_summary(
            files,
            CostScanner::for_period(period).claude_window(now).cutoff,
        ),
    };
    assert_summary_matches(&format!("{label}: seven"), &actual.seven, &seven);
    assert_summary_matches(&format!("{label}: thirty"), &actual.thirty, &thirty);
    assert_summary_matches(&format!("{label}: selected"), &actual.selected, &selected);
    let activity = oracle_activity(files, now);
    assert_eq!(actual.activity, activity, "{label}: activity");
    let trend = oracle_trend(files, now, period);
    assert_trend_matches(&format!("{label}: trend"), &actual.trend, &trend);
}

#[test]
fn seeded_histories_match_separate_scans() {
    let now = fixed_now();
    for seed in 1..=SEEDS {
        let root = tempfile::tempdir().unwrap();
        let config = root.path().join("claude");
        let files = write_history(&config, seed, now);
        assert!((5..=40).contains(&files));
        let store = root.path().join("store");
        let scanner = scanner_at(&config, CostReportingPeriod::Rolling(45), &store);
        let oracle_files = collect_oracle_files(&config.join("projects"));

        // Each period, against its own separate scan and the plain-key model.
        for period in PERIODS {
            let shared = scan_claude_spend_windows_in(
                &CostScanner {
                    period,
                    ..scanner.clone()
                },
                now,
                false,
                None,
            )
            .0;
            let apart = separate(&config, period, now);
            let label = format!("seed {seed} {period:?}");
            assert_same(&label, &shared, &apart);
            assert_oracle(
                &format!("{label} shared"),
                &shared,
                &oracle_files,
                now,
                period,
            );
            assert_oracle(
                &format!("{label} separate"),
                &apart,
                &oracle_files,
                now,
                period,
            );
        }

        // Second open reads the same numbers from the cache.
        let first = scan_claude_spend_windows_in(&scanner, now, false, None).0;
        let second = scan_claude_spend_windows_in(&scanner, now, false, None).0;
        assert_same(&format!("seed {seed} second open"), &second, &first);

        // Forgetting the cache, with the saved store kept, gives the same numbers.
        forget_cached_transcripts(&config.join("projects"));
        let reopened = scan_claude_spend_windows_in(&scanner, now, false, None).0;
        assert_same(
            &format!("seed {seed} reopen"),
            &reopened,
            &separate(&config, CostReportingPeriod::Rolling(45), now),
        );

        // One appended row, then the same check again.
        let extra = config
            .join("projects")
            .join("alpha")
            .join(format!("extra-{seed}.jsonl"));
        let line = finished_row(
            Some(now - Duration::hours(2)),
            RowKey::Request {
                message_id: Some(&format!("append-{seed}")),
                request_id: &format!("request-append-{seed}"),
            },
            MODELS[0],
            77,
            10,
            Some(3),
            Some(5),
            true,
            &format!("s{seed}-append"),
        );
        write_log(&extra, &[line], now);
        let appended = scan_claude_spend_windows_in(&scanner, now, false, None).0;
        let appended_apart = separate(&config, CostReportingPeriod::Rolling(45), now);
        assert_same(&format!("seed {seed} appended"), &appended, &appended_apart);
        let appended_oracle = collect_oracle_files(&config.join("projects"));
        assert_oracle(
            &format!("seed {seed} appended shared"),
            &appended,
            &appended_oracle,
            now,
            CostReportingPeriod::Rolling(45),
        );
        assert_oracle(
            &format!("seed {seed} appended separate"),
            &appended_apart,
            &appended_oracle,
            now,
            CostReportingPeriod::Rolling(45),
        );
    }
}

#[test]
fn cancel_before_start_covers_nothing() {
    let now = fixed_now();
    let root = tempfile::tempdir().unwrap();
    let config = root.path().join("claude");
    write_history(&config, 99, now);
    let scanner = scanner_at(
        &config,
        CostReportingPeriod::Rolling(45),
        &root.path().join("store"),
    );
    let cancel = AtomicBool::new(true);
    let (windows, _) = scan_claude_spend_windows_in(&scanner, now, false, Some(&cancel));
    assert!(!windows.selected.history_coverage_established);
    assert!(!windows.seven.history_coverage_established);
    assert!(!windows.thirty.history_coverage_established);
}
