//! The Usage & Spend window's Codex periods come from one scan. They must equal
//! separate scans that each start with an empty cache.

use super::*;
use spend_windows::{CodexScanRoots, codex_windows_from_scan, scan_codex_spend_windows_in};
use std::collections::BTreeMap;
use token_activity::{codex_activity_scanner, codex_token_activity, window_keys};

const PERIODS: [CostReportingPeriod; 5] = [
    CostReportingPeriod::Rolling(1),
    CostReportingPeriod::Rolling(7),
    CostReportingPeriod::Rolling(45),
    CostReportingPeriod::MonthToDate,
    CostReportingPeriod::AllAvailable,
];

struct Logs {
    root: tempfile::TempDir,
    sessions: PathBuf,
    cache_root: PathBuf,
}

/// Noon of the local day `age` days ago; an hour ago for today.
fn time_of(age: i64) -> DateTime<Utc> {
    if age == 0 {
        return recent_codex_fixture_time();
    }
    (Local::now().date_naive() - Duration::days(age))
        .and_hms_opt(12, 0, 0)
        .unwrap()
        .and_local_timezone(Local)
        .earliest()
        .unwrap()
        .to_utc()
}

fn header(at: DateTime<Utc>, id: &str, parent: Option<&str>) -> String {
    let mut payload = serde_json::json!({"id": id, "timestamp": at.to_rfc3339(), "cwd": "/w"});
    if let Some(parent) = parent {
        payload["forked_from_id"] = parent.into();
    }
    let meta = serde_json::json!({
        "timestamp": at.to_rfc3339(), "type": "session_meta", "payload": payload,
    });
    format!("{meta}\n")
}

/// A running total, as Codex writes it after a request.
fn total(at: DateTime<Utc>, input: u64) -> String {
    let row = serde_json::json!({
        "timestamp": at.to_rfc3339(),
        "type": "event_msg",
        "payload": {"type": "token_count", "info": {
            "model": "gpt-5",
            "total_token_usage": {
                "input_tokens": input, "cached_input_tokens": input / 10, "output_tokens": 5,
            },
        }},
    });
    format!("{row}\n")
}

fn body(age: i64, id: &str, input: u64) -> String {
    header(time_of(age), id, None) + &total(time_of(age), input)
}

fn write_log(path: &Path, body: &str, at: DateTime<Utc>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at.into())
        .unwrap();
}

fn append(path: &Path, row: &str) {
    let mut file = File::options().append(true).open(path).unwrap();
    file.write_all(row.as_bytes()).unwrap();
}

impl Logs {
    fn new() -> Self {
        let (root, sessions, cache_root) = codex_scan_dirs();
        Self {
            root,
            sessions,
            cache_root,
        }
    }

    /// One log of `100 + age` tokens for each age.
    fn of_ages(ages: &[i64]) -> Self {
        let logs = Self::new();
        for &age in ages {
            logs.write(age, &format!("s{age}"), 100 + age.unsigned_abs());
        }
        logs
    }

    fn path(&self, age: i64, name: &str) -> PathBuf {
        let day = time_of(age).with_timezone(&Local).date_naive();
        partition_dir(&self.sessions, day).join(format!("rollout-{name}.jsonl"))
    }

    fn write(&self, age: i64, id: &str, input: u64) -> PathBuf {
        let path = self.path(age, id);
        write_log(&path, &body(age, id, input), time_of(age));
        path
    }

    fn dirs(&self) -> Vec<PathBuf> {
        vec![
            self.sessions.clone(),
            self.root.path().join("archived_sessions"),
        ]
    }

    fn open_with(
        &self,
        period: CostReportingPeriod,
        options: CostScanOptions,
        cancel: Option<&AtomicBool>,
    ) -> (CodexSpendWindows, CostScanStats) {
        let dirs = self.dirs();
        let roots = CodexScanRoots {
            cache_root: Some(&self.cache_root),
            sessions_dirs: Some(&dirs),
            trace_database: None,
        };
        scan_codex_spend_windows_in(period, options, roots, cancel)
    }

    fn open(
        &self,
        period: CostReportingPeriod,
        options: CostScanOptions,
    ) -> (CodexSpendWindows, CostScanStats) {
        self.open_with(period, options, None)
    }

    /// Four separate scans without limits, each with an empty cache.
    fn separate(&self, period: CostReportingPeriod, options: CostScanOptions) -> CodexSpendWindows {
        let caches = tempfile::tempdir().unwrap();
        let options = CostScanOptions {
            codex_candidate_limit: CostScanOptions::default().codex_candidate_limit,
            codex_max_scan_bytes_per_refresh: CostScanOptions::default()
                .codex_max_scan_bytes_per_refresh,
            ..options
        };
        let scan = |name: &str, period| {
            CostScanner::for_period(period)
                .with_options(options)
                .with_cache_root(caches.path().join(name))
                .with_sessions_dirs(self.dirs())
                .scan_codex()
        };
        CodexSpendWindows {
            seven: scan("seven", CostReportingPeriod::Rolling(7)),
            thirty: scan("thirty", CostReportingPeriod::Rolling(30)),
            selected: scan("selected", period),
            activity: codex_token_activity(
                codex_activity_scanner(TOKEN_ACTIVITY_DAYS, Some(&caches.path().join("activity")))
                    .with_sessions_dirs(self.dirs()),
                &window_keys(Local::now().date_naive(), TOKEN_ACTIVITY_DAYS),
            ),
        }
    }

    fn year_cache_root(&self) -> PathBuf {
        self.cache_root.join("token-activity")
    }

    /// Moves the last scans out of the debounce period.
    fn pass_debounce(&self) {
        for root in [self.cache_root.clone(), self.year_cache_root()] {
            let mut cache = JsonlScanner::load_cache(ProviderId::Codex, Some(&root));
            if cache.last_scan_unix_ms > 1 {
                cache.last_scan_unix_ms = 1;
                JsonlScanner::save_cache(ProviderId::Codex, &mut cache, Some(&root));
            }
        }
    }

    fn main_cache_exists(&self) -> bool {
        self.cache_root.join("cost-usage").exists()
    }
}

/// Every field, in a stable order. A new field must be added here.
fn fields(summary: &CostSummary) -> Vec<(&'static str, String)> {
    fn costs(costs: &HashMap<String, f64>) -> String {
        let sorted: BTreeMap<_, _> = costs.iter().map(|(k, v)| (k, format!("{v:.9}"))).collect();
        format!("{sorted:?}")
    }
    fn map<V: std::fmt::Debug>(map: &HashMap<String, V>) -> String {
        format!("{:?}", map.iter().collect::<BTreeMap<_, _>>())
    }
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
    let mut unknown: Vec<_> = unknown_models.iter().collect();
    unknown.sort();
    vec![
        ("cost", format!("{total_cost_usd:.9}")),
        (
            "tokens",
            format!("{input_tokens} {output_tokens} {cached_tokens} {reasoning_tokens:?}"),
        ),
        ("sessions", sessions_count.to_string()),
        ("by_model", costs(by_model)),
        ("by_model_tokens", map(by_model_tokens)),
        ("by_speed", costs(by_speed)),
        ("by_speed_tokens", map(by_speed_tokens)),
        ("unknown_models", format!("{unknown:?}")),
        ("pricing", format!("{model_pricing_completeness:?}")),
        ("covered", history_coverage_established.to_string()),
        ("known_zero", known_zero.to_string()),
        ("saved_report", format!("{saved_report_updated_at:?}")),
        ("incomplete", incomplete_request_count.to_string()),
        ("incomplete_by_model", map(incomplete_by_model)),
        ("unknown_rows", unknown_token_rows.to_string()),
        ("unknown_rows_by_model", map(unknown_token_rows_by_model)),
        ("recorded_cost_rows", recorded_cost_rows.to_string()),
        ("pi", format!("{pi_sessions:?} {pi_projects:?}")),
        (
            "claude",
            format!("{claude_sessions:?} {claude_projects:?} {claude_pi_merged}"),
        ),
        ("period", format!("{period_start:?} {period_end:?}")),
    ]
}

fn assert_same(label: &str, shared: &CodexSpendWindows, separate: &CodexSpendWindows) {
    for (part, shared, separate) in [
        ("seven", &shared.seven, &separate.seven),
        ("thirty", &shared.thirty, &separate.thirty),
        ("selected", &shared.selected, &separate.selected),
    ] {
        assert_eq!(fields(shared), fields(separate), "{label}: {part}");
    }
    assert_eq!(
        shared.activity.len(),
        TOKEN_ACTIVITY_DAYS as usize,
        "{label}"
    );
    assert_eq!(shared.activity, separate.activity, "{label}: activity");
}

#[test]
fn one_scan_equals_separate_scans_for_every_period() {
    let logs = Logs::of_ages(&[0, 3, 25, 40, 200, 364, 400]);
    std::fs::copy(logs.path(3, "s3"), logs.path(3, "s3-copy")).unwrap();
    write_log(
        &logs.dirs()[1].join("rollout-archived.jsonl"),
        &body(20, "archived", 700),
        time_of(20),
    );
    let parent_at = time_of(12);
    let child_at = parent_at + Duration::minutes(10);
    logs.write(12, "parent", 500);
    let child = header(child_at, "child", Some("parent"))
        + &total(child_at + Duration::seconds(10), 500)
        + &total(child_at + Duration::seconds(20), 640);
    write_log(&logs.path(12, "child"), &child, child_at);

    for options in [CostScanOptions::default(), CostScanOptions::app_driven()] {
        for include_pi_sessions in [true, false] {
            let options = CostScanOptions {
                include_pi_sessions,
                ..options
            };
            for period in PERIODS {
                let label = format!("{period:?}, {options:?}");
                let (shared, _) = logs.open(period, options);
                assert!(shared.selected.history_coverage_established, "{label}");
                assert_same(&label, &shared, &logs.separate(period, options));
            }
        }
    }
}

#[test]
fn an_unresolved_fork_before_the_year_leaves_the_activity_complete() {
    let logs = Logs::of_ages(&[0, 3, 25, 200]);
    let at = time_of(500);
    let orphan = header(at, "orphan", Some("gone")) + &total(at + Duration::seconds(10), 900);
    write_log(&logs.path(500, "orphan"), &orphan, at);

    let period = CostReportingPeriod::AllAvailable;
    for options in [CostScanOptions::default(), CostScanOptions::app_driven()] {
        let (shared, _) = logs.open(period, options);
        assert!(!shared.selected.history_coverage_established);
        assert!(shared.activity.iter().all(|day| day.is_scanned));
        assert_same("old orphan", &shared, &logs.separate(period, options));
    }
}

#[test]
fn an_older_archived_log_that_only_the_main_cache_knows_is_counted() {
    let logs = Logs::of_ages(&[0]);
    let at = time_of(500);
    let day = at.with_timezone(&Local).format("%Y-%m-%d");
    let archive = logs.dirs()[1].clone();
    let plain = archive.join(format!("rollout-{day}T12-00-00-old.jsonl"));
    write_log(&plain, &body(500, "old", 900), at);
    let packed = ruzstd::encoding::compress_to_vec(
        std::fs::read(&plain).unwrap().as_slice(),
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    std::fs::write(format!("{}.zst", plain.display()), packed).unwrap();
    std::fs::remove_file(&plain).unwrap();

    // An All Available scan of its own, as every one was before the shared scan.
    let period = CostReportingPeriod::AllAvailable;
    let main = CostScanner::for_period(period)
        .with_cache_root(&logs.cache_root)
        .with_sessions_dirs(logs.dirs())
        .scan_codex();
    assert_eq!(main.input_tokens, 1_000);

    // Without the folder no listing names the old day, only that scan's cache.
    std::fs::remove_dir_all(&archive).unwrap();
    logs.pass_debounce();
    let (shared, _) = logs.open(period, CostScanOptions::app_driven());
    assert_eq!(shared.selected.input_tokens, 1_000);
    assert!(!shared.selected.history_coverage_established);
    assert_eq!(shared.seven.input_tokens, 100);
}

#[test]
fn an_empty_history_is_a_known_zero_in_every_period() {
    let logs = Logs::new();
    std::fs::create_dir_all(&logs.sessions).unwrap();
    for period in PERIODS {
        let (shared, _) = logs.open(period, CostScanOptions::app_driven());
        assert!(shared.selected.known_zero, "{period:?}");
        assert_same(
            &format!("{period:?}"),
            &shared,
            &logs.separate(period, CostScanOptions::app_driven()),
        );
    }
}

#[test]
fn each_log_is_parsed_once_and_never_again() {
    for period in [
        CostReportingPeriod::Rolling(45),
        CostReportingPeriod::AllAvailable,
    ] {
        let logs = Logs::of_ages(&[0, 3, 25, 40, 200]);
        let (first, stats) = logs.open(period, CostScanOptions::default());
        assert_eq!(stats.files_parsed, 5, "{period:?}");
        let mut read = stats.codex_history_read_paths.clone();
        read.sort();
        read.dedup();
        assert_eq!(read.len(), stats.codex_history_read_paths.len());

        logs.pass_debounce();
        let (second, stats) = logs.open(period, CostScanOptions::default());
        assert!(!stats.used_cache_debounce);
        assert_eq!((stats.files_parsed, stats.codex_bytes_read), (0, 0));
        assert_same("second open", &second, &first);
        // All Available starts on January 1 of its oldest log's year. Early in a
        // year that is before the shared scan, and it needs a scan of its own.
        if period == CostReportingPeriod::Rolling(45) {
            assert!(!logs.main_cache_exists());
        }
    }
}

#[test]
fn a_forced_scan_sees_appended_added_and_deleted_logs() {
    let logs = Logs::of_ages(&[0, 2, 3, 25, 40]);
    let period = CostReportingPeriod::Rolling(45);
    logs.open(period, CostScanOptions::default());

    append(
        &logs.path(3, "s3"),
        &total(time_of(3) + Duration::minutes(1), 900),
    );
    logs.write(1, "added", 600);
    std::fs::remove_file(logs.path(2, "s2")).unwrap();

    let (forced, _) = logs.open(period, CostScanOptions::app_driven());
    assert_eq!(forced.seven.input_tokens, 100 + 900 + 600);
    assert_same(
        "after the changes",
        &forced,
        &logs.separate(period, CostScanOptions::app_driven()),
    );
}

#[test]
fn a_new_row_in_an_old_log_counts_in_the_last_seven_days() {
    let logs = Logs::of_ages(&[0, 40]);
    let period = CostReportingPeriod::Rolling(45);
    let (before, _) = logs.open(period, CostScanOptions::default());
    assert_eq!(before.seven.input_tokens, 100);

    append(&logs.path(40, "s40"), &total(time_of(0), 140 + 60));
    let (after, _) = logs.open(period, CostScanOptions::app_driven());
    assert_eq!(after.seven.input_tokens, 160);
    assert_eq!(after.seven.sessions_count, 2);
}

/// Opens the window until every period is complete. On the way a period may be
/// low only while it is not marked complete.
fn assert_converges(limit: impl Fn(&mut CostScanOptions), options: CostScanOptions) {
    let logs = Logs::of_ages(&[0, 3, 5, 25, 28, 40, 80, 200, 300]);
    let mut limited = options;
    limit(&mut limited);
    for period in [
        CostReportingPeriod::Rolling(90),
        CostReportingPeriod::AllAvailable,
    ] {
        let separate = logs.separate(period, options);
        let mut complete = false;
        for round in 0..20 {
            let label = format!("{period:?}, {limited:?}, round {round}");
            let (shared, _) = logs.open(period, limited);
            let parts = [
                (&shared.seven, &separate.seven),
                (&shared.thirty, &separate.thirty),
                (&shared.selected, &separate.selected),
            ];
            for (shared, separate) in parts {
                if shared.history_coverage_established {
                    assert_eq!(fields(shared), fields(separate), "{label}");
                }
            }
            for (shared, separate) in shared.activity.iter().zip(&separate.activity) {
                assert!(!shared.is_scanned || shared == separate, "{label}");
            }
            complete = parts.iter().all(|(s, _)| s.history_coverage_established)
                && shared.activity.iter().all(|day| day.is_scanned);
            if complete {
                assert_same(&label, &shared, &separate);
                break;
            }
            logs.pass_debounce();
        }
        assert!(complete, "{period:?}, {limited:?} never completes");
    }
}

#[test]
fn limited_scans_converge_without_a_wrong_complete_total() {
    let log = body(200, "s200", 300);
    let size = i64::try_from(log.len()).unwrap();
    for options in [CostScanOptions::default(), CostScanOptions::app_driven()] {
        assert_converges(|options| options.codex_candidate_limit = 3, options);
        assert_converges(
            |options| options.codex_max_scan_bytes_per_refresh = size * 3 + size / 2,
            options,
        );
    }
}

#[test]
fn a_cancelled_run_is_never_complete() {
    let logs = Logs::of_ages(&[0, 3, 40]);
    let period = CostReportingPeriod::Rolling(45);
    let cancel = AtomicBool::new(true);
    // First without a cache, then over the cache of a complete run.
    for _ in 0..2 {
        for options in [CostScanOptions::default(), CostScanOptions::app_driven()] {
            let (cancelled, _) = logs.open_with(period, options, Some(&cancel));
            for summary in [&cancelled.seven, &cancelled.thirty, &cancelled.selected] {
                assert!(!summary.history_coverage_established);
                assert!(!summary.known_zero);
            }
        }
        let options = CostScanOptions::app_driven();
        let (complete, _) = logs.open(period, options);
        assert_same("after a cancel", &complete, &logs.separate(period, options));
    }
}

#[test]
fn a_trimmed_cache_answers_no_period() {
    let logs = Logs::of_ages(&[0, 3, 40]);
    let dirs = logs.dirs();
    let roots = CodexScanRoots {
        cache_root: Some(&logs.cache_root),
        sessions_dirs: Some(&dirs),
        trace_database: None,
    };
    let period = CostReportingPeriod::Rolling(45);
    let options = CostScanOptions::app_driven();
    let (_, mut stats, mut cache) = CostScanner::new(TOKEN_ACTIVITY_DAYS)
        .with_options(options)
        .with_cache_root(logs.year_cache_root())
        .with_sessions_dirs(dirs.clone())
        .scan_codex_detailed_with_cache(None);
    // The rows the budget dropped.
    cache.days.clear();
    let windows = |stats: &CostScanStats| {
        codex_windows_from_scan(period, options, roots, Utc::now(), (stats, &cache), None)
    };
    assert_eq!(windows(&stats).seven.input_tokens, 0);
    assert!(!logs.main_cache_exists());

    stats.codex_cache_trimmed = true;
    let trimmed = windows(&stats);
    assert!(logs.main_cache_exists());
    let separate = logs.separate(period, options);
    assert_eq!(fields(&trimmed.seven), fields(&separate.seven));
    assert_eq!(fields(&trimmed.thirty), fields(&separate.thirty));
    assert_eq!(fields(&trimmed.selected), fields(&separate.selected));
}

#[test]
fn a_year_cache_from_the_activity_scan_is_accepted() {
    let logs = Logs::of_ages(&[0, 3, 40, 200]);
    let period = CostReportingPeriod::Rolling(45);
    let scanner = codex_activity_scanner(TOKEN_ACTIVITY_DAYS, Some(&logs.cache_root));
    let keys = window_keys(Local::now().date_naive(), TOKEN_ACTIVITY_DAYS);
    let activity = codex_token_activity(scanner.with_sessions_dirs(logs.dirs()), &keys);

    logs.pass_debounce();
    let (shared, stats) = logs.open(period, CostScanOptions::default());
    assert_eq!((stats.files_parsed, stats.codex_bytes_read), (0, 0));
    assert_eq!(shared.activity, activity);
    assert_same(
        "after the activity scan",
        &shared,
        &logs.separate(period, CostScanOptions::default()),
    );
}
