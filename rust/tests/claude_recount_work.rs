//! The Usage & Spend Claude recount must not allocate much while it re-reads
//! transcripts it has already parsed. This test counts heap allocations of a
//! second scan over unchanged logs and keeps them under a fixed budget.
//!
//! The scan runs in a child process whose home, Codex home and cache live in a
//! temp folder, so no real log is ever read. Only Linux takes all of those
//! folders from the environment.
#![cfg(target_os = "linux")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::{self, File};
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{DateTime, Duration, Utc};
use codexbar_base::cost_reporting_period::CostReportingPeriod;
use codexbar_base::cost_scanner::{CostSummary, scan_claude_spend_windows};
use serde_json::json;

const CHILD: &str = "CODEXBAR_CLAUDE_RECOUNT_CHILD";
const FILES: usize = 40;
const ROWS_PER_FILE: usize = 500;
/// Three allocations per parsed row. The second scan must stay under this.
const BUDGET_PER_ROW: usize = 3;
const LIMIT: usize = FILES * ROWS_PER_FILE * BUDGET_PER_ROW;

struct Counting;

static ALLOCATIONS: AtomicUsize = AtomicUsize::new(0);

// SAFETY: Counting forwards every call to the system allocator unchanged and
// only adds a relaxed counter increment; it upholds GlobalAlloc's contract.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: alloc forwards the caller's valid layout to System.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: alloc_zeroed forwards the caller's valid layout to System.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.fetch_add(1, Ordering::Relaxed);
        // SAFETY: realloc forwards the caller's pointer, layout and new size to System.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: dealloc forwards the caller's pointer and layout to System.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

#[test]
fn second_claude_recount_stays_under_allocation_budget() {
    if std::env::var_os(CHILD).is_some() {
        child();
        return;
    }
    let home = tempfile::tempdir().unwrap();
    let output = Command::new(std::env::current_exe().unwrap())
        .env_clear()
        .env("PATH", std::env::var_os("PATH").unwrap_or_default())
        .env("HOME", home.path().join("home"))
        .env("CODEX_HOME", home.path().join("codex"))
        .env("XDG_CACHE_HOME", home.path().join("cache"))
        .env("XDG_CONFIG_HOME", home.path().join("config"))
        .env("TMPDIR", home.path().join("tmp"))
        .env("TZ", "UTC")
        .env(CHILD, "1")
        .args([
            "--exact",
            "second_claude_recount_stays_under_allocation_budget",
            "--nocapture",
            "--test-threads=1",
        ])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).to_string()
        + &String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "child failed:\n{text}");
}

fn child() {
    let now = Utc::now();
    let projects = Path::new(&std::env::var("HOME").unwrap()).join(".claude/projects");
    for file in 0..FILES {
        let lines: Vec<String> = (0..ROWS_PER_FILE)
            .map(|row| claude_row(now, file, row))
            .collect();
        let path = projects
            .join(format!("example-{file}"))
            .join(format!("session-{file}.jsonl"));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut out = File::create(&path).unwrap();
        out.write_all((lines.join("\n") + "\n").as_bytes()).unwrap();
        let age_days = 1 + i64::try_from(file % 5).unwrap();
        out.set_modified((now - Duration::days(age_days)).into())
            .unwrap();
    }

    // The first scan parses every row and fills the transcript cache.
    let first = scan_claude_spend_windows(CostReportingPeriod::Rolling(90), false);
    assert!(first.selected.history_coverage_established);

    ALLOCATIONS.store(0, Ordering::Relaxed);
    let second = scan_claude_spend_windows(CostReportingPeriod::Rolling(90), false);
    let allocations = ALLOCATIONS.load(Ordering::Relaxed);
    println!("second recount allocations: {allocations} (limit {LIMIT})");

    let files = u64::try_from(FILES).unwrap();
    let rows = u64::try_from(ROWS_PER_FILE).unwrap();
    let expected_input_tokens = files * (rows * 100 + rows * (rows - 1) / 2);
    for (label, first_window, second_window) in [
        ("seven", &first.seven, &second.seven),
        ("thirty", &first.thirty, &second.thirty),
        ("selected", &first.selected, &second.selected),
    ] {
        assert!(
            first_window.input_tokens > 0 && first_window.total_cost_usd > 0.0,
            "first {label} scan is empty: {first_window:?}"
        );
        assert!(
            second_window.input_tokens > 0 && second_window.total_cost_usd > 0.0,
            "second {label} scan is empty: {second_window:?}"
        );
        assert_eq!(first_window.input_tokens, expected_input_tokens);
        assert_eq!(second_window.input_tokens, expected_input_tokens);
        assert_same_summary(label, first_window, second_window);
    }
    assert!(
        allocations < LIMIT,
        "second recount made {allocations} allocations, limit is {LIMIT}"
    );
}

fn assert_same_summary(label: &str, first: &CostSummary, second: &CostSummary) {
    assert_eq!(
        first.sessions_count, second.sessions_count,
        "{label} sessions_count"
    );
    assert_eq!(
        first.input_tokens, second.input_tokens,
        "{label} input_tokens"
    );
    assert_eq!(
        first.output_tokens, second.output_tokens,
        "{label} output_tokens"
    );
    assert_eq!(
        first.cached_tokens, second.cached_tokens,
        "{label} cached_tokens"
    );
    assert_eq!(
        first.total_cost_usd, second.total_cost_usd,
        "{label} total_cost_usd"
    );
}

/// One assistant row a little under an hour old, so no row sits on a period's edge.
fn claude_row(now: DateTime<Utc>, file: usize, row: usize) -> String {
    let age_days = i64::try_from((file + row) % 6).unwrap();
    let at = now - Duration::days(age_days) - Duration::hours(1);
    json!({
        "type": "assistant",
        "timestamp": at.to_rfc3339(),
        "sessionId": format!("session-{file}"),
        "cwd": "/work/example",
        "requestId": format!("request-{file}-{row}"),
        "message": {
            "id": format!("message-{file}-{row}"),
            "model": "claude-sonnet-4-6",
            "stop_reason": "end_turn",
            "usage": {
                "input_tokens": 100 + u64::try_from(row).unwrap(),
                "output_tokens": 10,
                "cache_creation_input_tokens": 3,
                "cache_read_input_tokens": 5
            }
        }
    })
    .to_string()
}
