//! Owned Codex request records across cached append passes (upstream #4195).

use super::*;
use crate::core::{CostUsageDayRange, JsonlScanner};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

fn tokens(values: [i64; 4]) -> Value {
    json!({
        "input_tokens": values[0],
        "cached_input_tokens": values[1],
        "output_tokens": values[2],
        "reasoning_output_tokens": values[3],
    })
}

/// A fixture event time in the scanner's millisecond format.
fn stamp(time: DateTime<Utc>) -> String {
    time.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A fixture event time `seconds` after a recent base. Each call reads the
/// clock, so rows that must share a timestamp take one value.
fn at(seconds: i64) -> String {
    stamp(recent_codex_fixture_time() + Duration::seconds(seconds))
}

fn header() -> Vec<Value> {
    vec![
        json!({"type": "session_meta", "timestamp": at(0), "payload": {"id": "synthetic-thread"}}),
        json!({"type": "turn_context", "timestamp": at(0), "payload": {"turn_id": "synthetic-turn", "model": "gpt-5"}}),
    ]
}

fn typed(
    id: &str,
    timestamp: &str,
    usage: [i64; 4],
    thread_total: [i64; 4],
    turn_total: [i64; 4],
) -> Value {
    json!({
        "type": "token_usage_record",
        "timestamp": timestamp,
        "payload": {
            "thread_id": "synthetic-thread",
            "session_id": "synthetic-thread",
            "turn_id": "synthetic-turn",
            "response_id": id,
            "usage": tokens(usage),
            "thread_token_usage": tokens(thread_total),
            "turn_token_usage": tokens(turn_total),
        },
    })
}

fn counter(timestamp: &str, usage: [i64; 4], total: [i64; 4]) -> Value {
    json!({
        "type": "event_msg",
        "timestamp": timestamp,
        "payload": {
            "type": "token_count",
            "turn_id": "synthetic-turn",
            "info": {"last_token_usage": tokens(usage), "total_token_usage": tokens(total)},
        },
    })
}

/// Upstream's resumed-session fixture: the legacy counter resets after the
/// first request while typed records keep their identities. `typed_delay`
/// stamps each typed record that many seconds after its legacy twin; a
/// negative delay stamps it before.
fn reset_session(legacy_first: bool, typed_delay: i64) -> Vec<Value> {
    reset_requests(3, legacy_first, typed_delay)
}

/// The first `count` requests of the reset fixture. The fourth climbs the
/// legacy counter back over its old watermark, which clips its delta to 132.
fn reset_requests(count: usize, legacy_first: bool, typed_delay: i64) -> Vec<Value> {
    let requests = [
        (
            0,
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
            [1000, 200, 100, 40],
        ),
        (120, [60, 20, 6, 3], [60, 20, 6, 3], [1060, 220, 106, 43]),
        (125, [60, 20, 6, 3], [120, 40, 12, 6], [1120, 240, 112, 46]),
        (
            130,
            [1000, 200, 100, 40],
            [1120, 240, 112, 46],
            [2120, 440, 212, 86],
        ),
    ];
    // A typed row stamped before the base (negative `typed_delay`) would land on
    // the previous local day when the base snaps to midnight, so start later.
    let base = recent_codex_fixture_time() + Duration::seconds((-typed_delay).max(0));
    let mut lines = header();
    for (index, (seconds, usage, legacy_total, thread_total)) in
        requests.into_iter().take(count).enumerate()
    {
        let record = typed(
            &format!("response-{index}"),
            &stamp(base + Duration::seconds(seconds + typed_delay)),
            usage,
            thread_total,
            legacy_total,
        );
        let legacy = counter(
            &stamp(base + Duration::seconds(seconds)),
            usage,
            legacy_total,
        );
        if legacy_first {
            lines.extend([legacy, record]);
        } else {
            lines.extend([record, legacy]);
        }
    }
    lines
}

fn token_sum(summary: &CostSummary) -> u64 {
    summary.input_tokens + summary.output_tokens
}

/// How an append pass's totals differ from a one-shot scan's, if they do.
fn totals_mismatch(resumed: &CostSummary, one_shot: &CostSummary) -> Option<String> {
    let same = token_sum(resumed) == token_sum(one_shot)
        && resumed.cached_tokens == one_shot.cached_tokens
        && resumed.reasoning_tokens == one_shot.reasoning_tokens
        && resumed.by_model_tokens == one_shot.by_model_tokens
        && (resumed.total_cost_usd - one_shot.total_cost_usd).abs() < 1e-12;
    (!same).then(|| {
        format!(
            "tokens {} vs {}, cached {:?} vs {:?}, reasoning {:?} vs {:?}, by model {:?} vs {:?}, cost {} vs {}",
            token_sum(resumed),
            token_sum(one_shot),
            resumed.cached_tokens,
            one_shot.cached_tokens,
            resumed.reasoning_tokens,
            one_shot.reasoning_tokens,
            resumed.by_model_tokens,
            one_shot.by_model_tokens,
            resumed.total_cost_usd,
            one_shot.total_cost_usd
        )
    })
}

/// An append pass must reproduce every total a one-shot scan reports.
fn assert_same_totals(resumed: &CostSummary, one_shot: &CostSummary, context: &str) {
    if let Some(mismatch) = totals_mismatch(resumed, one_shot) {
        panic!("{context}: {mismatch}");
    }
}

fn fixture_lines(fixture: &[Value]) -> Vec<String> {
    fixture
        .iter()
        .map(|line| format!("{}\n", serde_json::to_string(line).unwrap()))
        .collect()
}

fn scan_once(lines: &[String]) -> CostSummary {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let day_dir = partition_dir(
        &sessions,
        recent_codex_fixture_time()
            .with_timezone(&Local)
            .date_naive(),
    );
    std::fs::create_dir_all(&day_dir).unwrap();
    std::fs::write(day_dir.join("one-shot.jsonl"), lines.concat()).unwrap();
    app_scanner(7, &cache_root, &sessions)
        .scan_codex_detailed(None)
        .0
}

/// Scan `lines[..split]`, append the rest, and scan again from the cache.
/// Returns the prefix summary, the appended summary, and whether the second
/// scan resumed the file.
fn scan_split(lines: &[String], split: usize) -> (CostSummary, CostSummary, bool) {
    let (mut scans, resumed) = scan_cuts(lines, &[split]);
    let appended = scans.pop().unwrap();
    (scans.pop().unwrap(), appended, resumed)
}

/// Scan `lines` up to each cut, appending the next slice before each later
/// scan, then append the rest and scan once more. Returns every scan's
/// summary and whether each scan after the first resumed the file.
fn scan_cuts(lines: &[String], cuts: &[usize]) -> (Vec<CostSummary>, bool) {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let day_dir = partition_dir(
        &sessions,
        recent_codex_fixture_time()
            .with_timezone(&Local)
            .date_naive(),
    );
    std::fs::create_dir_all(&day_dir).unwrap();
    let path = day_dir.join("split.jsonl");
    std::fs::write(&path, lines[..cuts[0]].concat()).unwrap();
    let mut scans = vec![
        app_scanner(7, &cache_root, &sessions)
            .scan_codex_detailed(None)
            .0,
    ];
    let mut resumed = true;
    let ends = cuts[1..].iter().copied().chain([lines.len()]);
    for (start, end) in cuts.iter().copied().zip(ends) {
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&path)
            .unwrap();
        file.write_all(lines[start..end].concat().as_bytes())
            .unwrap();
        drop(file);
        let (summary, stats) = app_scanner(7, &cache_root, &sessions).scan_codex_detailed(None);
        resumed &= stats.files_resumed == 1;
        scans.push(summary);
    }
    (scans, resumed)
}

/// Splitting the rollout after any token row and resuming from the cached
/// prefix must count exactly what a one-shot scan counts. Returns the one-shot
/// summary.
fn assert_resume_matches_one_shot(fixture: &[Value], expected: u64, case: &str) -> CostSummary {
    let lines = fixture_lines(fixture);
    let one_shot = scan_once(&lines);
    assert_eq!(token_sum(&one_shot), expected, "{case}");
    // The two header rows hold no tokens; every later split leaves a counted
    // prefix that the append pass must resume from.
    for split in 3..lines.len() {
        let (_, resumed, was_resumed) = scan_split(&lines, split);
        assert!(was_resumed, "{case} split={split}");
        assert_same_totals(&resumed, &one_shot, &format!("{case} split={split}"));
    }
    one_shot
}

#[test]
fn resumed_appends_count_typed_requests_once_at_every_split() {
    for legacy_first in [false, true] {
        for typed_delay in [0, 1] {
            assert_resume_matches_one_shot(
                &reset_session(legacy_first, typed_delay),
                1232,
                &format!("legacy_first={legacy_first} typed_delay={typed_delay}"),
            );
        }
    }
}

#[test]
fn resumed_appends_keep_legacy_only_requests_between_typed_requests() {
    let twin_time = at(0);
    let mut fixture = header();
    fixture.extend([
        typed(
            "one",
            &twin_time,
            [100, 20, 10, 4],
            [100, 20, 10, 4],
            [100, 20, 10, 4],
        ),
        counter(&twin_time, [100, 20, 10, 4], [100, 20, 10, 4]),
        counter(&at(120), [50, 10, 5, 2], [150, 30, 15, 6]),
        typed(
            "three",
            &at(125),
            [60, 20, 6, 3],
            [210, 50, 21, 9],
            [210, 50, 21, 9],
        ),
    ]);
    assert_resume_matches_one_shot(&fixture, 231, "legacy-only between typed");
}

/// A session recorded before Codex wrote typed records, then resumed: the
/// legacy counter continues from its last total while the typed thread total
/// restarts at zero, and each typed record lands a second before its legacy
/// twin. The legacy counter never resets, so the totals must stay what the
/// legacy rows alone count (measured on main: 3630 tokens, 42 reasoning).
#[test]
fn typed_records_after_a_legacy_baseline_count_each_request_once() {
    let mut fixture = header();
    for step in 1..=3 {
        fixture.push(counter(
            &at(step * 10),
            [1000, 200, 100, 10],
            [1000 * step, 200 * step, 100 * step, 10 * step],
        ));
    }
    let usage = [100, 20, 10, 4];
    for step in 1..=3 {
        let seconds = 100 + step * 60;
        let thread_total = [100 * step, 20 * step, 10 * step, 4 * step];
        fixture.push(typed(
            &format!("resumed-{step}"),
            &at(seconds),
            usage,
            thread_total,
            thread_total,
        ));
        fixture.push(counter(
            &at(seconds + 1),
            usage,
            [
                3000 + 100 * step,
                600 + 20 * step,
                300 + 10 * step,
                30 + 4 * step,
            ],
        ));
    }
    let one_shot = assert_resume_matches_one_shot(&fixture, 3630, "legacy baseline");
    assert_eq!(one_shot.reasoning_tokens, Some(42));
}

/// The cached prefix counted a typed record, and its legacy twin lands after
/// the boundary with a different delta and no shared key. A one-shot scan lets
/// the legacy row replace the typed record, so the append pass must too, on
/// the typed record's own model bucket.
#[test]
fn resumed_appends_replace_a_cached_typed_record_with_its_legacy_twin() {
    let usage = [100, 20, 10, 4];
    let cases = [
        (
            "larger legacy delta",
            None,
            [150, 30, 15, 6],
            [150, 30, 15, 6],
            165,
        ),
        (
            "smaller legacy delta",
            None,
            [50, 10, 5, 2],
            [50, 10, 5, 2],
            55,
        ),
        (
            "equal usage, distinct totals",
            None,
            usage,
            [200, 40, 20, 8],
            220,
        ),
        (
            "typed model differs",
            Some("gpt-5-mini"),
            [150, 30, 15, 6],
            [150, 30, 15, 6],
            165,
        ),
    ];
    for (case, model, legacy_usage, legacy_total, expected) in cases {
        let mut record = typed("first", &at(0), usage, usage, usage);
        if let Some(model) = model {
            record["payload"]["model"] = json!(model);
        }
        let mut fixture = header();
        fixture.extend([record, counter(&at(60), legacy_usage, legacy_total)]);
        assert_resume_matches_one_shot(&fixture, expected, case);
    }
}

/// The mirror image: the cached prefix counted a legacy row, and the typed
/// record keyed to it lands after the boundary. The legacy delta differs from
/// the typed usage. A counted legacy row stands, so the typed twin adds
/// nothing and retracts nothing, before and after the append.
#[test]
fn resumed_appends_keep_a_cached_legacy_row_when_its_typed_twin_follows() {
    let usage = [100, 20, 10, 4];
    // Two `at` calls can straddle a millisecond, and these twins pair only
    // on an equal timestamp, so both rows take one.
    let twin_time = at(0);
    let mut fixture = header();
    fixture.extend([
        counter(&twin_time, usage, [150, 30, 15, 6]),
        typed("first", &twin_time, usage, usage, usage),
    ]);
    let (prefix, appended, _) = scan_split(&fixture_lines(&fixture), 3);
    assert_eq!(token_sum(&prefix), 165, "prefix");
    assert_eq!(token_sum(&appended), 165, "after the typed twin");
    assert_resume_matches_one_shot(&fixture, 165, "legacy first");
}

/// One reviewer scenario of the request rule in `request_ledger.rs`.
struct Scenario {
    name: String,
    lines: Vec<Value>,
    /// The total the rule gives.
    expected: u64,
    /// Why the total may differ from the same lines with typed rows stripped;
    /// `None` when every typed record is covered by a counted legacy row and
    /// nothing replays, so the total must equal the legacy rows alone (main).
    parity_exception: Option<&'static str>,
    /// An open range gap: its label and the pinned (one day alone, full
    /// scan) cells in day order.
    range_open: Option<(&'static str, Vec<(i64, i64)>)>,
}

impl Scenario {
    /// Pin an open range gap at its measured cells.
    fn range_open(mut self, label: &'static str, cells: Vec<(i64, i64)>) -> Self {
        self.range_open = Some((label, cells));
        self
    }
}

fn scenario(
    name: impl Into<String>,
    lines: Vec<Value>,
    expected: u64,
    parity_exception: Option<&'static str>,
) -> Scenario {
    Scenario {
        name: name.into(),
        lines,
        expected,
        parity_exception,
        range_open: None,
    }
}

fn with_header(rows: impl IntoIterator<Item = Value>) -> Vec<Value> {
    let mut lines = header();
    lines.extend(rows);
    lines
}

/// A typed record whose turn total is its thread total.
fn record(id: &str, timestamp: &str, usage: [i64; 4], total: [i64; 4]) -> Value {
    typed(id, timestamp, usage, total, total)
}

/// `row` without one of its `info` usage fields.
fn without(mut row: Value, field: &str) -> Value {
    row["payload"]["info"]
        .as_object_mut()
        .expect("info object")
        .remove(field);
    row
}

fn in_turn(mut row: Value, turn: &str) -> Value {
    row["payload"]["turn_id"] = json!(turn);
    row
}

/// Every reviewer scenario so far, with the total the rule gives.
fn rule_scenarios() -> Vec<Scenario> {
    const RESET: Option<&str> =
        Some("counter reset: typed records count what the legacy rows zero");
    const TYPED_ONLY: Option<&str> = Some("typed records with no legacy row");
    const REPLAY: Option<&str> = Some("replay: a replayed identity counts nothing");
    const CLIMB: Option<&str> = Some(
        "known limit: the request that climbs back over the old watermark counts only the part above it, as on main",
    );
    const LEGACY_CLIMB: Option<&str> = Some(
        "known limit: legacy row first, the climbing legacy row covers the previous typed request and its own typed twin counts too",
    );
    let base = recent_codex_fixture_time();
    let t = |seconds: i64| stamp(base + Duration::seconds(seconds));
    let (a, b, c) = (t(0), t(120), t(125));
    let u = [100, 20, 10, 4];
    let mut rows = Vec::new();

    for legacy_first in [false, true] {
        for typed_delay in [0, 1] {
            rows.push(scenario(
                format!("reset 1232 legacy_first={legacy_first} typed_delay={typed_delay}"),
                reset_session(legacy_first, typed_delay),
                1232,
                RESET,
            ));
        }
    }
    for legacy_first in [false, true] {
        for typed_delay in [0, 1] {
            rows.push(scenario(
                format!(
                    "reset, then a climb over the old watermark (true 2332), legacy_first={legacy_first} typed_delay={typed_delay}"
                ),
                reset_requests(4, legacy_first, typed_delay),
                if legacy_first { 2398 } else { 1364 },
                if legacy_first { LEGACY_CLIMB } else { CLIMB },
            ));
        }
    }
    // The shape Codex writes: the typed record comes first in the file and is
    // stamped about a second before its legacy twin.
    rows.push(scenario(
        "real shape: reset, typed row first and a second earlier",
        reset_session(false, -1),
        1232,
        RESET,
    ));
    rows.push(scenario(
        "real shape: reset, then a climb over the old watermark (true 2332)",
        reset_requests(4, false, -1),
        1364,
        CLIMB,
    ));
    rows.push(scenario(
        "legacy-only request between typed requests",
        with_header([
            record("one", &a, u, u),
            counter(&a, u, u),
            counter(&b, [50, 10, 5, 2], [150, 30, 15, 6]),
            record("three", &c, [60, 20, 6, 3], [210, 50, 21, 9]),
        ]),
        231,
        Some("typed `three` has no legacy row"),
    ));
    let mut baseline = header();
    for step in 1..=3 {
        baseline.push(counter(
            &t(step * 10),
            [1000, 200, 100, 10],
            [1000 * step, 200 * step, 100 * step, 10 * step],
        ));
    }
    for step in 1..=3 {
        let seconds = 100 + step * 60;
        let thread_total = [100 * step, 20 * step, 10 * step, 4 * step];
        baseline.push(record(
            &format!("resumed-{step}"),
            &t(seconds),
            u,
            thread_total,
        ));
        baseline.push(counter(
            &t(seconds + 1),
            u,
            [
                3000 + 100 * step,
                600 + 20 * step,
                300 + 10 * step,
                30 + 4 * step,
            ],
        ));
    }
    rows.push(scenario("legacy baseline 3630", baseline, 3630, None));
    for (name, model, legacy_usage, legacy_total, expected) in [
        (
            "typed then larger legacy delta",
            None,
            [150, 30, 15, 6],
            [150, 30, 15, 6],
            165,
        ),
        (
            "typed then smaller legacy delta",
            None,
            [50, 10, 5, 2],
            [50, 10, 5, 2],
            55,
        ),
        (
            "typed then equal usage, distinct totals",
            None,
            u,
            [200, 40, 20, 8],
            220,
        ),
        (
            "typed model differs",
            Some("gpt-5-mini"),
            [150, 30, 15, 6],
            [150, 30, 15, 6],
            165,
        ),
    ] {
        let mut first = record("first", &a, u, u);
        if let Some(model) = model {
            first["payload"]["model"] = json!(model);
        }
        rows.push(scenario(
            name,
            with_header([first, counter(&t(60), legacy_usage, legacy_total)]),
            expected,
            None,
        ));
    }
    rows.push(scenario(
        "reverse pair, legacy row first",
        with_header([counter(&a, u, [150, 30, 15, 6]), record("first", &a, u, u)]),
        165,
        None,
    ));
    rows.push(scenario(
        "reverse pair, typed row first",
        with_header([record("first", &a, u, u), counter(&a, u, [150, 30, 15, 6])]),
        165,
        None,
    ));
    rows.push(scenario(
        "known limit: legacy row first, 1 ms apart, no shared key",
        with_header([
            counter(&a, u, [150, 30, 15, 6]),
            record("first", &stamp(base + Duration::milliseconds(1)), u, u),
        ]),
        275,
        Some("known limit: a legacy row first with no shared key"),
    ));
    rows.push(scenario(
        "twin timestamps differ by a second",
        with_header([counter(&a, u, u), record("one", &t(1), u, u)]),
        110,
        None,
    ));
    rows.push(scenario(
        "replayed identity, typed only",
        with_header([
            record("one", &a, u, u),
            record("one", &a, u, [200, 40, 20, 8]),
            record("two", &a, u, [300, 60, 30, 12]),
        ]),
        220,
        TYPED_ONLY,
    ));
    for legacy_first in [false, true] {
        let replay = record("one", &a, u, [200, 40, 20, 8]);
        let mirror = counter(&b, u, [200, 40, 20, 8]);
        let mut lines = with_header([record("one", &a, u, u), counter(&a, u, u)]);
        if legacy_first {
            lines.extend([mirror, replay]);
        } else {
            lines.extend([replay, mirror]);
        }
        rows.push(scenario(
            format!("replayed mirror with changed counters, legacy_first={legacy_first}"),
            lines,
            110,
            REPLAY,
        ));
    }
    let mut copied = record("copied", &a, [1000, 200, 100, 40], [1000, 200, 100, 40]);
    copied["payload"]["thread_id"] = json!("parent");
    copied["payload"]["session_id"] = json!("parent");
    rows.push(scenario(
        "copied parent record",
        with_header([
            copied,
            record("owned", &a, [60, 20, 6, 3], [1060, 220, 106, 43]),
        ]),
        66,
        TYPED_ONLY,
    ));
    rows.push(scenario(
        "legacy prefix, then typed records after a reset",
        with_header([
            counter(&a, [1000, 200, 100, 40], [1000, 200, 100, 40]),
            record("new", &b, [60, 20, 6, 3], [1060, 220, 106, 43]),
            counter(&b, [60, 20, 6, 3], [60, 20, 6, 3]),
        ]),
        1166,
        RESET,
    ));
    rows.push(scenario(
        "totals-only legacy row after a mirror",
        with_header([
            record("one", &a, u, u),
            counter(&a, u, u),
            json!({
                "type": "event_msg",
                "timestamp": b,
                "payload": {"type": "token_count", "info": {"total_token_usage": tokens([150, 30, 15, 6])}},
            }),
        ]),
        165,
        None,
    ));
    let mut invalid = record("invalid", &a, u, u);
    invalid["payload"]["usage"] =
        json!({"input_tokens": true, "cached_input_tokens": 20, "output_tokens": 10});
    rows.push(scenario(
        "invalid typed record",
        with_header([invalid, counter(&a, u, u)]),
        110,
        None,
    ));
    let mut session_lines = header();
    session_lines[0]["payload"] =
        json!({"id": "synthetic-thread", "session_id": "execution-session"});
    let mut owned = record("owned", &a, [60, 20, 6, 3], [60, 20, 6, 3]);
    owned["payload"]["session_id"] = json!("execution-session");
    let mut wrong_session = owned.clone();
    wrong_session["payload"]["response_id"] = json!("wrong-session");
    wrong_session["payload"]["session_id"] = json!("another-execution");
    session_lines.extend([owned, wrong_session]);
    rows.push(scenario(
        "execution-session ownership",
        session_lines,
        66,
        TYPED_ONLY,
    ));
    for legacy_first in [false, true] {
        let first = record("one", &a, u, [1100, 220, 110, 44]);
        let twin = counter(&a, u, u);
        let mut lines = header();
        if legacy_first {
            lines.extend([twin, first]);
        } else {
            lines.extend([first, twin]);
        }
        lines.extend([
            counter(&b, u, [200, 40, 20, 8]),
            record("two", &c, [60, 20, 6, 3], [1260, 260, 126, 51]),
        ]);
        rows.push(scenario(
            format!("distinct cumulative domains 286, legacy_first={legacy_first}"),
            lines,
            286,
            Some("typed `two` has no legacy row"),
        ));
    }
    rows.push(scenario(
        "repeated counter tuples",
        with_header([
            counter(&a, u, u),
            json!({"type": "turn_context", "timestamp": b, "payload": {"turn_id": "synthetic-turn", "model": "gpt-5"}}),
            typed("after-reset", &b, u, [200, 40, 20, 8], u),
            counter(&b, u, u),
        ]),
        220,
        Some("the typed record's legacy twin counts zero"),
    ));
    rows.push(scenario(
        "equal usage, no shared key, typed first",
        with_header([record("first", &a, u, u), counter(&b, u, [200, 40, 20, 8])]),
        220,
        None,
    ));
    rows.push(scenario(
        "equal usage, no shared key, legacy first",
        with_header([counter(&a, u, u), record("second", &b, u, [200, 40, 20, 8])]),
        220,
        Some("the typed record follows the last legacy row"),
    ));
    for legacy_first in [false, true] {
        for field in ["total_token_usage", "last_token_usage"] {
            let twin = without(counter(&a, u, u), field);
            let first = record("partial", &a, u, u);
            let lines = if legacy_first {
                with_header([twin, first])
            } else {
                with_header([first, twin])
            };
            rows.push(scenario(
                format!("partial legacy row without {field}, legacy_first={legacy_first}"),
                lines,
                110,
                None,
            ));
        }
    }
    let monotonic = [
        (a.clone(), u, u),
        (b.clone(), [50, 10, 5, 2], [150, 30, 15, 6]),
        (c.clone(), [70, 30, 7, 1], [220, 60, 22, 7]),
    ];
    for legacy_first in [false, true] {
        let mut lines = header();
        for (index, (timestamp, usage, total)) in monotonic.iter().enumerate() {
            let first = record(&format!("response-{index}"), timestamp, *usage, *total);
            let twin = counter(timestamp, *usage, *total);
            if legacy_first {
                lines.extend([twin, first]);
            } else {
                lines.extend([first, twin]);
            }
        }
        rows.push(scenario(
            format!("monotonic twins 242, legacy_first={legacy_first}"),
            lines,
            242,
            None,
        ));
    }
    // CodeRabbit …706: twins on either side of a bucket-day boundary.
    let zone = cost_bucket_zone();
    let midnight = zone.start_of_day_utc(zone.date(Utc::now()));
    let (before, after) = (stamp(midnight - Duration::seconds(1)), stamp(midnight));
    // A one-day scan never sees a legacy row outside its window, so it
    // cannot know the row covers or stands over a typed twin there.
    const MIDNIGHT: &str = "known limit, new in this PR (main counts 0 on that day): a one-day scan cannot see the legacy twin across midnight";
    rows.push(
        scenario(
            "across midnight, legacy row first",
            with_header([counter(&before, u, u), record("first", &after, u, u)]),
            110,
            None,
        )
        .range_open(MIDNIGHT, vec![(110, 110), (110, 0)]),
    );
    rows.push(
        scenario(
            "across midnight, typed row first, stamped after its legacy twin",
            with_header([record("first", &after, u, u), counter(&before, u, u)]),
            110,
            None,
        )
        .range_open(MIDNIGHT, vec![(110, 110), (110, 0)]),
    );
    rows.push(
        scenario(
            "across midnight, typed row first and earlier",
            with_header([record("first", &before, u, u), counter(&after, u, u)]),
            110,
            None,
        )
        .range_open(MIDNIGHT, vec![(110, 0), (110, 110)]),
    );
    // Main counts a one-day scan's first legacy row from its whole
    // cumulative total, so legacy rows alone already miss range consistency.
    rows.push(
        scenario(
            "across midnight, legacy rows only",
            with_header([counter(&before, u, u), counter(&after, u, [200, 40, 20, 8])]),
            220,
            None,
        )
        .range_open(
            "open on main: a one-day scan counts the first legacy row's whole total",
            vec![(110, 110), (220, 110)],
        ),
    );
    // CodeRabbit …713: a typed request in turn A, a legacy row in turn B.
    let turn_b = json!({"type": "event_msg", "timestamp": t(60), "payload": {"type": "task_started", "turn_id": "turn-b"}});
    rows.push(scenario(
        "cross-turn, last-only turn-B legacy row",
        with_header([
            record("turn-a", &a, u, u),
            turn_b.clone(),
            without(
                in_turn(
                    counter(&t(120), [200, 40, 20, 8], [200, 40, 20, 8]),
                    "turn-b",
                ),
                "total_token_usage",
            ),
        ]),
        330,
        Some("a last-only legacy row covers no earlier request"),
    ));
    rows.push(scenario(
        "cross-turn, turn-B legacy total includes turn A",
        with_header([
            record("turn-a", &a, u, u),
            turn_b,
            in_turn(
                counter(&t(120), [200, 40, 20, 8], [300, 60, 30, 12]),
                "turn-b",
            ),
        ]),
        330,
        None,
    ));
    rows.push(scenario(
        "two typed records, then one cumulative legacy row",
        two_typed_one_legacy(),
        1320,
        None,
    ));
    // A forked-from header on an independent subagent parses in Standard
    // mode (`uses_parent_baseline` is false). It counts 242, as the stripped
    // rows and the unforked monotonic twins do, so the header neither
    // double-counts nor zeroes the twins. The ledger gives 242 on or off
    // here, so this row does not show that the ledger is on.
    let mut forked = header();
    forked[0]["payload"] = json!({
        "id": "synthetic-thread",
        "forked_from_id": "parent-thread",
        "history_mode": "paginated",
        "multi_agent_version": "v2",
        "thread_source": "subagent",
    });
    for (index, (timestamp, usage, total)) in monotonic.iter().enumerate() {
        forked.extend([
            record(&format!("response-{index}"), timestamp, *usage, *total),
            counter(timestamp, *usage, *total),
        ]);
    }
    rows.push(scenario(
        "forked-from header, Standard mode",
        forked,
        242,
        None,
    ));
    rows
}

/// A legacy row, two typed records, then a cumulative legacy row covering both.
fn two_typed_one_legacy() -> Vec<Value> {
    let base = recent_codex_fixture_time();
    let t = |seconds: i64| stamp(base + Duration::seconds(seconds));
    let u = [100, 20, 10, 4];
    with_header([
        counter(&t(0), [1000, 200, 100, 40], [1000, 200, 100, 40]),
        record("first", &t(60), u, u),
        record("second", &t(120), u, [200, 40, 20, 8]),
        counter(&t(180), u, [1200, 240, 120, 48]),
    ])
}

/// The cache cuts after each typed record, so the pending typed records
/// cross two saves before the legacy row covers them.
#[test]
fn a_cumulative_legacy_row_covers_typed_records_across_two_cuts() {
    let lines = fixture_lines(&two_typed_one_legacy());
    let one_shot = scan_once(&lines);
    assert_eq!(token_sum(&one_shot), 1320);
    let (scans, resumed) = scan_cuts(&lines, &[4, 5]);
    assert!(resumed);
    let totals: Vec<u64> = scans.iter().map(token_sum).collect();
    println!("TWO-CUTS|scans={totals:?}");
    assert_same_totals(scans.last().unwrap(), &one_shot, "two cuts");
}

/// Tokens per bucket day of a parser pass over `lines` limited to the days
/// `since..=until`.
fn parsed_day_tokens(
    lines: &[String],
    since: NaiveDate,
    until: NaiveDate,
) -> BTreeMap<String, i64> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ranged.jsonl");
    std::fs::write(&path, lines.concat()).unwrap();
    let range = CostUsageDayRange::new(since, until);
    let mut days = BTreeMap::new();
    for (record, _) in JsonlScanner::parse_codex_file(&path, &range, 0, None, None)
        .unwrap()
        .records
    {
        *days.entry(record.day_key).or_default() += record.input + record.output;
    }
    days
}

/// For each bucket day a token row falls on: the day, the tokens a scan of
/// that day alone counts, and the tokens a full scan counts on it.
fn ranged_days(fixture: &[Value], lines: &[String]) -> Vec<(String, i64, i64)> {
    let zone = cost_bucket_zone();
    let days: BTreeSet<NaiveDate> = fixture
        .iter()
        .filter(|line| {
            line["type"] == "token_usage_record" || line["payload"]["type"] == "token_count"
        })
        .filter_map(|line| line["timestamp"].as_str())
        .filter_map(|timestamp| DateTime::parse_from_rfc3339(timestamp).ok())
        .map(|timestamp| zone.date(timestamp.with_timezone(&Utc)))
        .collect();
    let (Some(first), Some(last)) = (days.first(), days.last()) else {
        return Vec::new();
    };
    let full = parsed_day_tokens(lines, first.pred_opt().unwrap(), last.succ_opt().unwrap());
    days.iter()
        .map(|day| {
            let key = day.format("%Y-%m-%d").to_string();
            let alone = parsed_day_tokens(lines, *day, *day)
                .get(&key)
                .copied()
                .unwrap_or(0);
            let whole = full.get(&key).copied().unwrap_or(0);
            (key, alone, whole)
        })
        .collect()
}

/// The rule table: every reviewer scenario through the rule's total, main
/// parity, range consistency, and the every-split resume harness. All rows
/// run before the test fails, so the printed `RULE|` lines are the decision
/// record.
#[test]
fn codex_request_rule_table() {
    let mut failures = Vec::new();
    for scenario in rule_scenarios() {
        let lines = fixture_lines(&scenario.lines);
        let one_shot = scan_once(&lines);
        let stripped_rows: Vec<Value> = scenario
            .lines
            .iter()
            .filter(|line| line["type"] != "token_usage_record")
            .cloned()
            .collect();
        let stripped = token_sum(&scan_once(&fixture_lines(&stripped_rows)));
        let total = token_sum(&one_shot);
        let mut problems = Vec::new();
        if total != scenario.expected {
            problems.push(format!("total {total}, rule {}", scenario.expected));
        }
        if scenario.parity_exception.is_none() && total != stripped {
            problems.push(format!("main parity {total} vs stripped {stripped}"));
        }
        let mut resumed = BTreeSet::new();
        for split in 3..lines.len() {
            let (_, appended, was_resumed) = scan_split(&lines, split);
            resumed.insert(token_sum(&appended));
            if !was_resumed {
                problems.push(format!("split {split} did not resume (harness)"));
            }
            if let Some(mismatch) = totals_mismatch(&appended, &one_shot) {
                problems.push(format!("split {split}: {mismatch}"));
            }
        }
        let ranged = ranged_days(&scenario.lines, &lines);
        let cells: Vec<(i64, i64)> = ranged
            .iter()
            .map(|(_, alone, whole)| (*alone, *whole))
            .collect();
        match &scenario.range_open {
            Some((_, pinned)) if *pinned != cells => {
                problems.push(format!("open range cells {cells:?}, pinned {pinned:?}"));
            }
            Some(_) => {}
            None => {
                for (day, alone, whole) in &ranged {
                    if alone != whole {
                        problems.push(format!("range {day}: alone {alone}, full {whole}"));
                    }
                }
            }
        }
        // The legacy-only floor: what a one-day scan of the stripped lines counts.
        let floors: BTreeMap<String, i64> =
            ranged_days(&stripped_rows, &fixture_lines(&stripped_rows))
                .into_iter()
                .map(|(day, alone, _)| (day, alone))
                .collect();
        let ranged: Vec<String> = ranged
            .iter()
            .map(|(day, alone, whole)| {
                let floor = floors.get(day).copied().unwrap_or(0);
                format!("{day} {alone}/{whole} (stripped alone {floor})")
            })
            .collect();
        println!(
            "RULE|{}|rule={}|stripped={stripped}|one_shot={total}|resumed={resumed:?}|ranged={}|parity={}|range={}|{}",
            scenario.name,
            scenario.expected,
            ranged.join(","),
            scenario.parity_exception.unwrap_or("holds"),
            scenario
                .range_open
                .as_ref()
                .map_or("holds", |(label, _)| label),
            if problems.is_empty() { "ok" } else { "FAIL" },
        );
        if !problems.is_empty() {
            failures.push(format!("{}: {}", scenario.name, problems.join("; ")));
        }
    }
    assert!(failures.is_empty(), "rule table:\n{}", failures.join("\n"));
}
