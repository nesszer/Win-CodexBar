//! Spend-window scans: forced rounds match independent scans, and a repeated
//! round over unchanged logs parses nothing in any window.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::time::SystemTime;

use super::support::{codex_scan_dirs, partition_dir};
use super::*;
use crate::cost_reporting_period::CostReportingPeriod;
use crate::cost_scanner::CodexSpendWindows;
use crate::cost_scanner::codex_spend_windows::scan_codex_spend_windows_with;
use chrono::{DateTime, Duration, Local, NaiveDate, TimeZone, Utc};

type Window = (CostSummary, CostScanStats);

const SPREAD_DAYS: i64 = 80;
/// Forced rounds run before e2 compares the windows with the independent scans.
const CONVERGENCE_ROUNDS: usize = 4;
const WINDOW_NAMES: [&str; 3] = ["7-day", "30-day", "selected"];

/// Local noon of `day`, in UTC.
fn local_noon(day: NaiveDate) -> DateTime<Utc> {
    Local
        .from_local_datetime(&day.and_hms_opt(12, 0, 0).unwrap())
        .earliest()
        .unwrap()
        .with_timezone(&Utc)
}

/// One token_count line on local noon of `day`.
fn token_line(day: NaiveDate, input_tokens: u64) -> String {
    let ts = local_noon(day).format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    format!(
        r#"{{"timestamp":"{ts}","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{input_tokens},"cached_input_tokens":0,"output_tokens":5}}}}}}}}
"#
    )
}

/// One session file per day for the last `SPREAD_DAYS` days; index 0 is today.
/// Each file's mtime is its day's local noon, capped at now, so newer days are newer.
fn write_spread(sessions: &Path) -> Vec<PathBuf> {
    let today = Local::now().date_naive();
    (0..SPREAD_DAYS)
        .map(|offset| {
            let day = today - Duration::days(offset);
            let dir = partition_dir(sessions, day);
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join(format!("s-{offset}.jsonl"));
            let mut file = std::fs::File::create(&path).unwrap();
            file.write_all(token_line(day, (100 + offset) as u64).as_bytes())
                .unwrap();
            file.set_modified(SystemTime::from(local_noon(day).min(Utc::now())))
                .unwrap();
            path
        })
        .collect()
}

fn append_line(path: &Path, line: &str) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(line.as_bytes())
        .unwrap();
}

fn scan_window(
    window: CostReportingPeriod,
    options: CostScanOptions,
    cache: &Path,
    sessions: &Path,
) -> Window {
    CostScanner::for_period(window)
        .with_options(options)
        .with_cache_root(cache)
        .with_sessions_dirs(vec![sessions.to_path_buf()])
        .scan_codex_detailed(None)
}

/// The order the Codex thread used before the shared helper: 7, 30, then selected.
fn todays_order(
    period: CostReportingPeriod,
    options: CostScanOptions,
    cache: &Path,
    sessions: &Path,
) -> CodexSpendWindows<Window> {
    let seven = scan_window(CostReportingPeriod::Rolling(7), options, cache, sessions);
    let thirty = scan_window(CostReportingPeriod::Rolling(30), options, cache, sessions);
    let selected = match period {
        CostReportingPeriod::Rolling(7) => seven.clone(),
        CostReportingPeriod::Rolling(30) => thirty.clone(),
        _ => scan_window(period, options, cache, sessions),
    };
    CodexSpendWindows {
        seven,
        thirty,
        selected,
    }
}

fn spend_windows(
    period: CostReportingPeriod,
    options: CostScanOptions,
    cache: &Path,
    sessions: &Path,
) -> CodexSpendWindows<Window> {
    scan_codex_spend_windows_with(
        period,
        options,
        |window, window_options| scan_window(window, window_options, cache, sessions),
        |window: &Window| window.0.history_coverage_established,
    )
}

/// Each window scanned alone with its own fresh cache.
fn independent_windows(
    period: CostReportingPeriod,
    root: &Path,
    sessions: &Path,
) -> CodexSpendWindows<Window> {
    let options = CostScanOptions::app_driven();
    CodexSpendWindows {
        seven: scan_window(
            CostReportingPeriod::Rolling(7),
            options,
            &root.join("oracle-7"),
            sessions,
        ),
        thirty: scan_window(
            CostReportingPeriod::Rolling(30),
            options,
            &root.join("oracle-30"),
            sessions,
        ),
        selected: scan_window(period, options, &root.join("oracle-selected"), sessions),
    }
}

/// A deterministic text form of every field a Usage & Spend view reads.
fn summary_key(summary: &CostSummary) -> String {
    let by_model: BTreeMap<_, _> = summary
        .by_model
        .iter()
        .map(|(model, cost)| (model, format!("{cost:.12}")))
        .collect();
    let by_model_tokens: BTreeMap<_, _> = summary.by_model_tokens.iter().collect();
    let by_speed: BTreeMap<_, _> = summary
        .by_speed
        .iter()
        .map(|(speed, cost)| (speed, format!("{cost:.12}")))
        .collect();
    let by_speed_tokens: BTreeMap<_, _> = summary.by_speed_tokens.iter().collect();
    let unknown_models: BTreeSet<_> = summary.unknown_models.iter().collect();
    let incomplete_by_model: BTreeMap<_, _> = summary.incomplete_by_model.iter().collect();
    let unknown_rows_by_model: BTreeMap<_, _> =
        summary.unknown_token_rows_by_model.iter().collect();
    format!(
        "cost={:.12} input={} output={} cached={} reasoning={:?} sessions={} \
         by_model={by_model:?} by_model_tokens={by_model_tokens:?} \
         by_speed={by_speed:?} by_speed_tokens={by_speed_tokens:?} \
         unknown_models={unknown_models:?} pricing={:?} coverage={} known_zero={} \
         incomplete={} incomplete_by_model={incomplete_by_model:?} \
         unknown_rows={} unknown_rows_by_model={unknown_rows_by_model:?} \
         recorded_cost_rows={} period={:?}..{:?}",
        summary.total_cost_usd,
        summary.input_tokens,
        summary.output_tokens,
        summary.cached_tokens,
        summary.reasoning_tokens,
        summary.sessions_count,
        summary.model_pricing_completeness,
        summary.history_coverage_established,
        summary.known_zero,
        summary.incomplete_request_count,
        summary.unknown_token_rows,
        summary.recorded_cost_rows,
        summary.period_start,
        summary.period_end,
    )
}

fn assert_same_windows(
    actual: &CodexSpendWindows<Window>,
    expected: &CodexSpendWindows<Window>,
    label: &str,
) {
    for (name, (a, e)) in WINDOW_NAMES.iter().zip(window_pairs(actual, expected)) {
        assert_eq!(
            summary_key(&a.0),
            summary_key(&e.0),
            "{label}: {name} window differs from its independent scan"
        );
    }
}

fn window_pairs<'a>(
    actual: &'a CodexSpendWindows<Window>,
    expected: &'a CodexSpendWindows<Window>,
) -> [(&'a Window, &'a Window); 3] {
    [
        (&actual.seven, &expected.seven),
        (&actual.thirty, &expected.thirty),
        (&actual.selected, &expected.selected),
    ]
}

fn input_totals(windows: &CodexSpendWindows<Window>) -> [u64; 3] {
    [
        windows.seven.0.input_tokens,
        windows.thirty.0.input_tokens,
        windows.selected.0.input_tokens,
    ]
}

fn assert_nothing_parsed(windows: &CodexSpendWindows<Window>, label: &str) {
    let stats = [&windows.seven.1, &windows.thirty.1, &windows.selected.1];
    for (name, stats) in WINDOW_NAMES.iter().zip(stats) {
        assert_eq!(
            stats.files_parsed, 0,
            "{label}: {name} window parsed files on a repeat round"
        );
    }
}

fn assert_second_round_parses_nothing(period: CostReportingPeriod) {
    let (_root, sessions, cache) = codex_scan_dirs();
    write_spread(&sessions);
    let options = CostScanOptions::app_driven();
    let _first = spend_windows(period, options, &cache, &sessions);
    let second = spend_windows(period, options, &cache, &sessions);
    assert_nothing_parsed(&second, &format!("{period:?}"));
}

#[test]
fn forced_rounds_match_independent_scans_over_80_days() {
    let (root, sessions, cache) = codex_scan_dirs();
    write_spread(&sessions);
    let period = CostReportingPeriod::Rolling(90);
    let options = CostScanOptions::app_driven();
    let oracle = independent_windows(period, root.path(), &sessions);
    let first = spend_windows(period, options, &cache, &sessions);
    assert_same_windows(&first, &oracle, "first forced round");
    let second = spend_windows(period, options, &cache, &sessions);
    assert_same_windows(&second, &oracle, "second forced round");
}

#[test]
fn second_round_parses_nothing_for_90_day_period() {
    assert_second_round_parses_nothing(CostReportingPeriod::Rolling(90));
}

#[test]
fn second_round_parses_nothing_for_7_day_period() {
    assert_second_round_parses_nothing(CostReportingPeriod::Rolling(7));
}

#[test]
fn second_round_parses_nothing_for_30_day_period() {
    assert_second_round_parses_nothing(CostReportingPeriod::Rolling(30));
}

#[test]
fn second_round_parses_nothing_for_today_period() {
    assert_second_round_parses_nothing(CostReportingPeriod::Rolling(1));
}

#[test]
fn second_round_parses_nothing_for_all_available_period() {
    assert_second_round_parses_nothing(CostReportingPeriod::AllAvailable);
}

#[test]
fn appended_line_reaches_every_window_of_a_forced_round() {
    let (root, sessions, cache) = codex_scan_dirs();
    let files = write_spread(&sessions);
    let period = CostReportingPeriod::Rolling(90);
    let options = CostScanOptions::app_driven();
    let before = spend_windows(period, options, &cache, &sessions);
    append_line(&files[0], &token_line(Local::now().date_naive(), 1000));
    let after = spend_windows(period, options, &cache, &sessions);
    let oracle = independent_windows(period, root.path(), &sessions);
    assert_same_windows(&after, &oracle, "after append");
    let (old, new) = (input_totals(&before), input_totals(&after));
    for (i, name) in WINDOW_NAMES.iter().enumerate() {
        assert!(new[i] > old[i], "{name} window missed the appended line");
    }
}

/// Runs the helper with a fake scan that records each call's window and
/// refresh debounce. `established(call)` decides the coverage each call reports;
/// calls are numbered from 1 in the order they run.
fn recorded_scan(
    period: CostReportingPeriod,
    options: CostScanOptions,
    established: impl Fn(usize) -> bool,
) -> (CodexSpendWindows<usize>, Vec<(CostReportingPeriod, u64)>) {
    let calls = RefCell::new(Vec::new());
    let windows = scan_codex_spend_windows_with(
        period,
        options,
        |window, window_options| {
            let mut calls = calls.borrow_mut();
            calls.push((window, window_options.refresh_min_interval_secs));
            calls.len()
        },
        |call: &usize| established(*call),
    );
    (windows, calls.into_inner())
}

#[test]
fn incomplete_widest_scan_keeps_every_window_at_least_todays_order() {
    for limit in [1, 2, 4] {
        let (root, sessions, cache) = codex_scan_dirs();
        write_spread(&sessions);
        let period = CostReportingPeriod::Rolling(90);
        let options = CostScanOptions {
            codex_candidate_limit: limit,
            ..CostScanOptions::app_driven()
        };
        let spend = spend_windows(period, options, &cache, &sessions);
        let todays = todays_order(
            period,
            options,
            &root.path().join("cache-todays"),
            &sessions,
        );
        for (name, (actual, expected)) in WINDOW_NAMES.iter().zip(window_pairs(&spend, &todays)) {
            assert!(
                actual.0.sessions_count >= expected.0.sessions_count,
                "limit {limit}: {name} window has fewer sessions than todays_order"
            );
            assert!(
                actual.0.input_tokens >= expected.0.input_tokens,
                "limit {limit}: {name} window has fewer input tokens than todays_order"
            );
        }
    }
}

#[test]
fn incomplete_widest_scan_converges_to_independent_windows() {
    let (root, sessions, cache) = codex_scan_dirs();
    write_spread(&sessions);
    let period = CostReportingPeriod::Rolling(90);
    let options = CostScanOptions {
        codex_candidate_limit: 2,
        ..CostScanOptions::app_driven()
    };
    let oracle = independent_windows(period, root.path(), &sessions);
    let mut converged = None;
    for _ in 0..CONVERGENCE_ROUNDS {
        converged = Some(spend_windows(period, options, &cache, &sessions));
    }
    assert_same_windows(&converged.unwrap(), &oracle, "after the convergence rounds");
    let repeat = spend_windows(period, options, &cache, &sessions);
    assert_same_windows(&repeat, &oracle, "one more round");
    assert_nothing_parsed(&repeat, "one more round");

}

#[test]
fn complete_widest_scan_debounces_the_other_windows() {
    let caller = CostScanOptions::app_driven();
    let debounce = CostScanOptions::default().refresh_min_interval_secs;
    let (windows, calls) = recorded_scan(CostReportingPeriod::Rolling(90), caller, |_| true);
    assert_eq!(
        calls,
        vec![
            (CostReportingPeriod::Rolling(90), 0),
            (CostReportingPeriod::Rolling(7), debounce),
            (CostReportingPeriod::Rolling(30), debounce),
        ]
    );
    assert_eq!((windows.seven, windows.thirty, windows.selected), (2, 3, 1));
}

#[test]
fn complete_narrow_selected_window_is_debounced_too() {
    let caller = CostScanOptions::app_driven();
    let debounce = CostScanOptions::default().refresh_min_interval_secs;
    let (windows, calls) = recorded_scan(CostReportingPeriod::Rolling(20), caller, |_| true);
    assert_eq!(
        calls,
        vec![
            (CostReportingPeriod::Rolling(30), 0),
            (CostReportingPeriod::Rolling(7), debounce),
            (CostReportingPeriod::Rolling(20), debounce),
        ]
    );
    assert_eq!((windows.seven, windows.thirty, windows.selected), (2, 1, 3));
}

#[test]
fn incomplete_widest_scan_rescans_the_widest_window_last() {
    let caller = CostScanOptions::app_driven();
    let (windows, calls) = recorded_scan(CostReportingPeriod::Rolling(90), caller, |_| false);
    assert_eq!(
        calls,
        vec![
            (CostReportingPeriod::Rolling(90), 0),
            (CostReportingPeriod::Rolling(7), 0),
            (CostReportingPeriod::Rolling(30), 0),
            (CostReportingPeriod::Rolling(90), 0),
        ]
    );
    assert_eq!((windows.seven, windows.thirty, windows.selected), (2, 3, 4));

    let (windows, calls) = recorded_scan(CostReportingPeriod::Rolling(30), caller, |_| false);
    assert_eq!(
        calls,
        vec![
            (CostReportingPeriod::Rolling(30), 0),
            (CostReportingPeriod::Rolling(7), 0),
            (CostReportingPeriod::Rolling(30), 0),
        ]
    );
    assert_eq!((windows.seven, windows.thirty, windows.selected), (2, 3, 3));

    let (windows, calls) = recorded_scan(CostReportingPeriod::Rolling(20), caller, |_| false);
    assert_eq!(
        calls,
        vec![
            (CostReportingPeriod::Rolling(30), 0),
            (CostReportingPeriod::Rolling(7), 0),
            (CostReportingPeriod::Rolling(20), 0),
            (CostReportingPeriod::Rolling(30), 0),
        ]
    );
    assert_eq!((windows.seven, windows.thirty, windows.selected), (2, 4, 3));
}

#[test]
fn incomplete_then_established_keeps_caller_options_for_the_rest() {
    let caller = CostScanOptions::app_driven();
    // Only the first widest scan (call 1) reports incomplete; the rescan is established.
    let (windows, calls) =
        recorded_scan(CostReportingPeriod::Rolling(90), caller, |call| call != 1);
    assert_eq!(
        calls,
        vec![
            (CostReportingPeriod::Rolling(90), 0),
            (CostReportingPeriod::Rolling(7), 0),
            (CostReportingPeriod::Rolling(30), 0),
            (CostReportingPeriod::Rolling(90), 0),
        ]
    );
    assert_eq!((windows.seven, windows.thirty, windows.selected), (2, 3, 4));
}

#[test]
fn deleted_log_leaves_every_window_of_a_forced_round() {
    let (root, sessions, cache) = codex_scan_dirs();
    let files = write_spread(&sessions);
    let period = CostReportingPeriod::Rolling(90);
    let options = CostScanOptions::app_driven();
    let before = spend_windows(period, options, &cache, &sessions);
    std::fs::remove_file(&files[3]).unwrap();
    let after = spend_windows(period, options, &cache, &sessions);
    let oracle = independent_windows(period, root.path(), &sessions);
    assert_same_windows(&after, &oracle, "after delete");
    let (old, new) = (input_totals(&before), input_totals(&after));
    for (i, name) in WINDOW_NAMES.iter().enumerate() {
        assert!(new[i] < old[i], "{name} window kept the deleted log");
    }
}
