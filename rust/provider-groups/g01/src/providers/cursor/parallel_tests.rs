//! Parallel Cursor refresh: the usage pass and the token-cost events request
//! run together for one cookie header, on the manual cookie path and on the
//! app-session path.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};

use super::*;

const SUMMARY: &str = r#"{
    "billingCycleStart": "2026-03-01T00:00:00Z",
    "billingCycleEnd": "2026-04-01T00:00:00Z",
    "membershipType": "pro",
    "individualUsage": {
        "plan": { "used": 1500, "limit": 5000, "totalPercentUsed": 30.0 }
    }
}"#;
const COOKIE_A: &str = "WorkosCursorSessionToken=user-a%3A%3Atoken-a";
const COOKIE_B: &str = "WorkosCursorSessionToken=user-b%3A%3Atoken-b";
const EVENTS_PATH: &str = "/api/dashboard/get-filtered-usage-events";
const EMPTY_EVENTS: &str = r#"{"usageEventsDisplay":[],"totalUsageEventsCount":0}"#;
const WAIT: Duration = Duration::from_secs(5);
const SUMMARY_PATH: &str = "/api/usage-summary";
/// Lets the client finish reading an answer that was just sent.
const SETTLE: Duration = Duration::from_millis(300);

/// One-shot signal shared between a mock handler and the test body.
#[derive(Clone, Default)]
struct Gate(Arc<(Mutex<bool>, Condvar)>);

impl Gate {
    fn open(&self) {
        let (lock, signal) = &*self.0;
        *lock.lock().unwrap_or_else(PoisonError::into_inner) = true;
        signal.notify_all();
    }

    /// Blocks the calling mock thread until opened or the timeout passes.
    fn wait(&self, timeout: Duration) -> bool {
        let (lock, signal) = &*self.0;
        let guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
        let (guard, _) = signal
            .wait_timeout_while(guard, timeout, |open| !*open)
            .unwrap_or_else(PoisonError::into_inner);
        *guard
    }
}

/// Mock server whose handler may hold back the whole answer, status line
/// included; mockito sends the status before a held body. One thread per
/// connection, so a held answer never blocks another one.
fn held_server(answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let answer = Arc::clone(&answer);
            // The client may drop a request it no longer needs.
            std::thread::spawn(move || answer_one(stream, &*answer).ok());
        }
    });
    url
}

fn answer_one(
    mut stream: TcpStream,
    answer: &dyn Fn(&str) -> (u16, String),
) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let path = line.split(' ').nth(1).unwrap_or_default().to_string();
    let mut length = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line)? == 0 || line == "\r\n" {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap_or(0);
        }
    }
    reader.read_exact(&mut vec![0; length])?;
    let (status, body) = answer(&path);
    write!(
        stream,
        "HTTP/1.1 {status} Mock\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn provider_at(url: &str, offset: Arc<AtomicU64>) -> CursorProvider {
    let base = Instant::now();
    CursorProvider::for_test(
        url,
        Arc::new(CostCooldown::default()),
        Arc::new(move || base + Duration::from_secs(offset.load(Ordering::SeqCst))),
    )
}

fn provider_for(url: &str) -> CursorProvider {
    provider_at(url, Arc::new(AtomicU64::new(0)))
}

fn advance(offset: &AtomicU64, by: Duration) {
    offset.fetch_add(by.as_secs(), Ordering::SeqCst);
}

/// Profile and sand endpoints that never change the outcome under test.
async fn quiet_mocks(server: &mut mockito::ServerGuard) -> (mockito::Mock, mockito::Mock) {
    let me = server
        .mock("GET", "/api/auth/me")
        .with_status(200)
        .with_body("{}")
        .create_async()
        .await;
    let sand = server
        .mock("POST", "/api/dashboard/get-sand-usage-status")
        .with_status(500)
        .create_async()
        .await;
    (me, sand)
}

fn event(index: i64, model: &str) -> Value {
    let now_ms = chrono::Utc::now().timestamp_millis();
    json!({
        "timestamp": now_ms - index * 1000,
        "model": model,
        "chargedCents": 2.5,
        "tokenUsage": {
            "inputTokens": 100,
            "outputTokens": 50,
            "cacheWriteTokens": 0,
            "cacheReadTokens": 0,
            "totalCents": 2.5
        }
    })
}

/// Page 1 is full (200 events); page 2 holds the last event of 201.
fn page_bodies() -> (String, String) {
    let first: Vec<Value> = (0..200)
        .map(|i| event(i, if i < 120 { "claude-4-sonnet" } else { "gpt-5" }))
        .collect();
    let second = vec![event(200, "gpt-5")];
    let page1 = json!({"usageEventsDisplay": first, "totalUsageEventsCount": 201});
    let page2 = json!({"usageEventsDisplay": second, "totalUsageEventsCount": 201});
    (page1.to_string(), page2.to_string())
}

async fn events_for_page(
    server: &mut mockito::ServerGuard,
    cookie: &str,
    page: u64,
    status: usize,
    body: String,
    hits: usize,
) -> mockito::Mock {
    let origin = server.url();
    server
        .mock("POST", EVENTS_PATH)
        .match_header("cookie", cookie)
        .match_header("origin", origin.as_str())
        .match_body(mockito::Matcher::PartialJson(json!({"page": page})))
        .with_status(status)
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

async fn summary_for(
    server: &mut mockito::ServerGuard,
    cookie: &str,
    status: usize,
    hits: usize,
) -> mockito::Mock {
    server
        .mock("GET", "/api/usage-summary")
        .match_header("cookie", cookie)
        .with_status(status)
        .with_body(SUMMARY)
        .expect(hits)
        .create_async()
        .await
}

/// Usage summary that is held until the events request arrives. The flag
/// records whether the gate opened inside the wait window.
async fn gated_summary(
    server: &mut mockito::ServerGuard,
    cookie: &str,
    events_started: Gate,
    waited: Arc<AtomicBool>,
) -> mockito::Mock {
    server
        .mock("GET", "/api/usage-summary")
        .match_header("cookie", cookie)
        .with_chunked_body(move |w: &mut dyn Write| {
            waited.store(events_started.wait(WAIT), Ordering::SeqCst);
            w.write_all(SUMMARY.as_bytes())
        })
        .expect(1)
        .create_async()
        .await
}

/// Events request that opens the gate as soon as it arrives.
async fn signalling_events(
    server: &mut mockito::ServerGuard,
    cookie: &str,
    events_started: Gate,
) -> mockito::Mock {
    let origin = server.url();
    server
        .mock("POST", EVENTS_PATH)
        .match_header("cookie", cookie)
        .match_header("origin", origin.as_str())
        .with_chunked_body(move |w: &mut dyn Write| {
            events_started.open();
            w.write_all(EMPTY_EVENTS.as_bytes())
        })
        .expect(1)
        .create_async()
        .await
}

#[tokio::test]
async fn manual_path_starts_events_while_usage_pass_is_pending() {
    let mut server = mockito::Server::new_async().await;
    let events_started = Gate::default();
    let waited = Arc::new(AtomicBool::new(false));
    let summary = gated_summary(
        &mut server,
        COOKIE_A,
        events_started.clone(),
        Arc::clone(&waited),
    )
    .await;
    let _quiet = quiet_mocks(&mut server).await;
    let events = signalling_events(&mut server, COOKIE_A, events_started.clone()).await;
    let provider = provider_for(&server.url());

    let (usage, report) = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("usage must succeed");

    summary.assert_async().await;
    events.assert_async().await;
    assert!(
        waited.load(Ordering::SeqCst),
        "the events request must start before the usage pass completes"
    );
    assert!((usage.primary.used_percent - 30.0).abs() < 0.01);
    assert!(report.is_some());
}

#[tokio::test]
async fn usage_auth_failure_returns_while_events_hang() {
    let started = Gate::default();
    let release = Gate::default();
    let released_by_test = Arc::new(AtomicBool::new(false));
    let (gate, hang, flag) = (started.clone(), release.clone(), released_by_test.clone());
    let url = held_server(move |path| match path {
        SUMMARY_PATH => {
            let overlapped = gate.wait(WAIT);
            (if overlapped { 401 } else { 500 }, "{}".to_string())
        }
        EVENTS_PATH => {
            gate.open();
            flag.store(hang.wait(WAIT * 2), Ordering::SeqCst);
            (200, EMPTY_EVENTS.to_string())
        }
        _ => (500, String::new()),
    });
    let provider = provider_for(&url);

    let result = tokio::time::timeout(WAIT, provider.fetch_usage_and_token_report(COOKIE_A))
        .await
        .expect("a rejected usage pass must not wait for the events answer");

    assert!(
        !released_by_test.load(Ordering::SeqCst),
        "events must still hang"
    );
    release.open();
    let err = result.expect_err("a rejected usage pass must fail");
    assert!(matches!(err, ProviderError::AuthRequired), "got {err:?}");
}

/// Every usage field as text, with the cost's update time blanked.
fn without_update_time(mut usage: api::CursorUsageResult) -> String {
    if let Some(cost) = usage.cost.as_mut() {
        cost.updated_at = chrono::DateTime::UNIX_EPOCH;
    }
    format!("{usage:?}")
}

#[tokio::test]
async fn parallel_refresh_matches_sequential_fields_for_paged_events_and_a_503() {
    let mut server = mockito::Server::new_async().await;
    let (page1, page2) = page_bodies();
    let _quiet = quiet_mocks(&mut server).await;
    let summary_a = summary_for(&mut server, COOKIE_A, 200, 2).await;
    let summary_b = summary_for(&mut server, COOKIE_B, 200, 1).await;
    let events_a1 = events_for_page(&mut server, COOKIE_A, 1, 200, page1, 2).await;
    let events_a2 = events_for_page(&mut server, COOKIE_A, 2, 200, page2, 2).await;
    let events_b = events_for_page(&mut server, COOKIE_B, 1, 503, "{}".to_string(), 1).await;
    let provider = provider_for(&server.url());

    let (usage_a, report_a) = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("paged events must not fail the usage fetch");
    // What the sequential code returned: the usage pass, then the report.
    let sequential_usage = provider
        .api
        .fetch_usage_with_cookie_header(COOKIE_A)
        .await
        .expect("sequential usage");
    let sequential_report = token_cost::fetch_token_cost_report(
        provider.api.client(),
        provider.api.base_url(),
        COOKIE_A,
        Some(token_cost::default_since()),
        Some(chrono::Utc::now()),
    )
    .await
    .expect("sequential report");
    let (usage_b, report_b) = provider
        .fetch_usage_and_token_report(COOKIE_B)
        .await
        .expect("a 503 on events must not fail the usage fetch");

    summary_a.assert_async().await;
    summary_b.assert_async().await;
    events_a1.assert_async().await;
    events_a2.assert_async().await;
    events_b.assert_async().await;
    assert!((usage_a.primary.used_percent - 30.0).abs() < 0.01);
    let expected_usage = without_update_time(sequential_usage);
    assert_eq!(without_update_time(usage_a), expected_usage);
    assert_eq!(without_update_time(usage_b), expected_usage);
    let report_a = report_a.expect("paged report must be present");
    assert_eq!(format!("{report_a:?}"), format!("{sequential_report:?}"));
    let mut titles: Vec<String> = report_a
        .to_extra_windows()
        .into_iter()
        .map(|window| window.title)
        .collect();
    titles.sort();
    assert_eq!(
        titles,
        vec!["claude-4-sonnet".to_string(), "gpt-5".to_string()]
    );
    assert!(report_b.is_none(), "a 503 leaves no token report");
}

/// The events answer (`status`) is fully received before usage is rejected;
/// the same credential must then send events again and show its report.
#[tokio::test]
async fn rejected_usage_with_a_received_403_starts_no_cooldown() {
    let answered = Gate::default();
    let rejected = Arc::new(AtomicBool::new(true));
    let hits = Arc::new(AtomicUsize::new(0));
    let (gate, reject, count) = (answered.clone(), rejected.clone(), hits.clone());
    let url = held_server(move |path| match (path, reject.load(Ordering::SeqCst)) {
        (SUMMARY_PATH, true) => {
            gate.wait(WAIT);
            std::thread::sleep(SETTLE);
            (401, "{}".to_string())
        }
        (SUMMARY_PATH, false) => (200, SUMMARY.to_string()),
        (EVENTS_PATH, reject) => {
            count.fetch_add(1, Ordering::SeqCst);
            gate.open();
            (if reject { 403 } else { 200 }, EMPTY_EVENTS.to_string())
        }
        _ => (500, String::new()),
    });
    let provider = provider_for(&url);

    let err = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect_err("rejected session");
    assert!(matches!(err, ProviderError::AuthRequired), "got {err:?}");
    assert_eq!(hits.load(Ordering::SeqCst), 1, "events were in flight");

    rejected.store(false, Ordering::SeqCst);
    let (_usage, report) = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("the same credential works once accepted");
    assert_eq!(hits.load(Ordering::SeqCst), 2, "no cooldown was left");
    assert!(report.is_some());
}

/// Another refresh starts a cooldown while this one's events request is in
/// flight; a good events answer must not end it when usage is rejected.
#[tokio::test]
async fn rejected_usage_with_received_events_ends_no_cooldown() {
    let started = Gate::default();
    let answered = Gate::default();
    let recorded = Gate::default();
    let (begun, done, go) = (started.clone(), answered.clone(), recorded.clone());
    let url = held_server(move |path| match path {
        SUMMARY_PATH => {
            done.wait(WAIT);
            std::thread::sleep(SETTLE);
            (401, "{}".to_string())
        }
        EVENTS_PATH => {
            begun.open();
            go.wait(WAIT);
            done.open();
            (200, EMPTY_EVENTS.to_string())
        }
        _ => (500, String::new()),
    });
    let provider = provider_for(&url);
    let cooldown = Arc::clone(&provider.cost_cooldown);
    let credential = credential_fingerprint(COOKIE_A);
    let key = credential.clone();
    let recorder = std::thread::spawn(move || {
        let in_flight = started.wait(WAIT);
        cooldown.record_forbidden(&key, Instant::now());
        recorded.open();
        in_flight
    });

    let result = provider.fetch_usage_and_token_report(COOKIE_A).await;

    assert!(recorder.join().expect("recorder"), "events were in flight");
    assert!(matches!(result, Err(ProviderError::AuthRequired)));
    assert!(
        provider
            .cost_cooldown
            .is_cooling_down(&credential, Instant::now())
    );
}

#[tokio::test]
async fn a_403_before_the_usage_answer_starts_the_cooldown() {
    let answered = Gate::default();
    let hits = Arc::new(AtomicUsize::new(0));
    let overlapped = Arc::new(AtomicBool::new(false));
    let (gate, count, flag) = (answered.clone(), hits.clone(), overlapped.clone());
    let url = held_server(move |path| match path {
        SUMMARY_PATH => {
            // Stays open after the first refresh, so the second never waits.
            if gate.wait(WAIT) {
                flag.store(true, Ordering::SeqCst);
            }
            std::thread::sleep(SETTLE);
            (200, SUMMARY.to_string())
        }
        EVENTS_PATH => {
            count.fetch_add(1, Ordering::SeqCst);
            gate.open();
            (403, "{}".to_string())
        }
        _ => (500, String::new()),
    });
    let provider = provider_for(&url);

    for _ in 0..2 {
        let (_usage, report) = provider
            .fetch_usage_and_token_report(COOKIE_A)
            .await
            .expect("usage must not depend on the cost request");
        assert!(report.is_none());
        assert!(overlapped.load(Ordering::SeqCst), "403 must come first");
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        1,
        "second refresh skips events"
    );
}

#[tokio::test]
async fn forbidden_events_on_the_parallel_path_skip_the_next_request() {
    let mut server = mockito::Server::new_async().await;
    let summary = summary_for(&mut server, COOKIE_A, 200, 2).await;
    let _quiet = quiet_mocks(&mut server).await;
    let events = events_for_page(&mut server, COOKIE_A, 1, 403, "{}".to_string(), 1).await;
    let provider = provider_for(&server.url());

    let (first, first_report) = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("usage must not depend on the cost request");
    let (second, second_report) = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("usage must not depend on the cost request");

    summary.assert_async().await;
    events.assert_async().await;
    assert!(first_report.is_none() && second_report.is_none());
    assert_eq!(first.primary.used_percent, second.primary.used_percent);
}

#[tokio::test]
async fn forbidden_events_are_retried_exactly_after_six_hours() {
    let mut server = mockito::Server::new_async().await;
    let summary = summary_for(&mut server, COOKIE_A, 200, 3).await;
    let _quiet = quiet_mocks(&mut server).await;
    let events = events_for_page(&mut server, COOKIE_A, 1, 403, "{}".to_string(), 2).await;
    let offset = Arc::new(AtomicU64::new(0));
    let provider = provider_at(&server.url(), Arc::clone(&offset));

    provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("first refresh");
    advance(
        &offset,
        cost_cooldown::FORBIDDEN_COST_COOLDOWN - Duration::from_secs(1),
    );
    provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("second refresh, still cooling down");
    advance(&offset, Duration::from_secs(1));
    provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("third refresh, after the window");

    summary.assert_async().await;
    events.assert_async().await;
}

#[tokio::test]
async fn parallel_refresh_takes_the_slower_request_not_both() {
    let mut server = mockito::Server::new_async().await;
    let _quiet = quiet_mocks(&mut server).await;
    let summary = server
        .mock("GET", "/api/usage-summary")
        .match_header("cookie", COOKIE_A)
        .with_chunked_body(|w: &mut dyn Write| {
            std::thread::sleep(Duration::from_millis(1500));
            w.write_all(SUMMARY.as_bytes())
        })
        .expect(1)
        .create_async()
        .await;
    let origin = server.url();
    let events = server
        .mock("POST", EVENTS_PATH)
        .match_header("cookie", COOKIE_A)
        .match_header("origin", origin.as_str())
        .with_chunked_body(|w: &mut dyn Write| {
            std::thread::sleep(Duration::from_millis(1500));
            w.write_all(EMPTY_EVENTS.as_bytes())
        })
        .expect(1)
        .create_async()
        .await;
    let provider = provider_for(&server.url());

    let started = Instant::now();
    let (usage, report) = provider
        .fetch_usage_and_token_report(COOKIE_A)
        .await
        .expect("usage must succeed");
    let elapsed = started.elapsed().as_millis();
    println!("Cursor refresh, usage 1500 ms and events 1500 ms: {elapsed} ms");

    summary.assert_async().await;
    events.assert_async().await;
    assert!((usage.primary.used_percent - 30.0).abs() < 0.01);
    assert!(report.is_some());
    assert!(
        elapsed < 2800,
        "usage and events should overlap; took {elapsed} ms"
    );
}

/// The app session is read from XDG paths, so the body runs in a child process
/// whose environment points them at a temporary root.
#[cfg(target_os = "linux")]
mod app_session {
    use super::*;

    const APP_TOKEN: &str = "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiJ1c2VyLWFwcCJ9.sig";
    const CHILD_MARKER: &str = "CURSOR_PARALLEL_APP_CHILD";
    const CHILD_DONE: &str = "CURSOR_PARALLEL_APP_DONE";

    #[tokio::test]
    async fn app_session_overlaps_and_is_stored_only_after_usage_succeeds() {
        if std::env::var_os(CHILD_MARKER).is_some() {
            child().await;
            println!("{CHILD_DONE}");
            return;
        }
        let root = tempfile::tempdir().expect("temp root");
        let config = root.path().join("config");
        let data = root.path().join("data");
        let storage = config.join("Cursor").join("User").join("globalStorage");
        std::fs::create_dir_all(&storage).expect("app storage dir");
        std::fs::create_dir_all(&data).expect("data dir");
        let conn = rusqlite::Connection::open(storage.join("state.vscdb")).expect("app db");
        conn.execute(
            "CREATE TABLE ItemTable (key TEXT PRIMARY KEY, value BLOB)",
            [],
        )
        .expect("schema");
        conn.execute(
            "INSERT INTO ItemTable (key, value) VALUES (?1, ?2)",
            rusqlite::params!["cursorAuth/accessToken", APP_TOKEN],
        )
        .expect("token row");
        drop(conn);

        let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
            .args([
                "app_session_overlaps_and_is_stored_only_after_usage_succeeds",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD_MARKER, "1")
            .env("XDG_CONFIG_HOME", &config)
            .env("XDG_DATA_HOME", &data)
            .output()
            .expect("child run");
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains(CHILD_DONE),
            "child failed: {stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Summary answers `status` once the events request arrived (500 if it
    /// never does); events hang until `release` opens.
    fn app_server(status: u16, release: &Gate) -> String {
        let started = Gate::default();
        let release = release.clone();
        held_server(move |path| match path {
            SUMMARY_PATH if started.wait(WAIT) => (status, SUMMARY.to_string()),
            EVENTS_PATH => {
                started.open();
                release.wait(WAIT * 2);
                (200, EMPTY_EVENTS.to_string())
            }
            _ => (500, String::new()),
        })
    }

    async fn child() {
        let stored = dirs::data_local_dir()
            .expect("data dir")
            .join("CodexBar")
            .join("cursor-cookie.json");

        let release = Gate::default();
        let provider = provider_for(&app_server(401, &release));
        let rejected = tokio::time::timeout(WAIT, provider.fetch_via_app_session())
            .await
            .expect("a rejected app session must not wait for events");
        release.open();
        assert!(rejected.is_none());
        assert!(!stored.exists(), "a rejected app session is never stored");

        let release = Gate::default();
        let provider = provider_for(&app_server(200, &release));
        let watch = async {
            let deadline = Instant::now() + WAIT;
            while !stored.exists() && Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            let early = stored.exists();
            release.open();
            early
        };
        let (accepted, stored_early) = tokio::join!(provider.fetch_via_app_session(), watch);
        let (usage, report) = accepted.expect("usage must overlap events and be accepted");
        assert!(stored_early, "stored before the slow token report ended");
        assert!((usage.primary.used_percent - 30.0).abs() < 0.01);
        assert!(report.is_some());
    }
}
