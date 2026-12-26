#![cfg(unix)]

//! Fan-out checks for the `codexbar` CLI. A local fake provider server counts how many
//! provider requests are open at the same time and how many arrive. The real binary runs
//! against it with a fake home folder.

use std::fmt::Write as _;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

const IDS: [&str; 8] = [
    "llmproxy",
    "litellm",
    "codebuddy",
    "bifrost",
    "sub2api",
    "aixy",
    "llmman",
    "chatbox",
];
const WANT_PEAK: usize = 8;
const WANT_REQUESTS: usize = 9;
const HOLD: Duration = Duration::from_secs(3);
const RUN_LIMIT: Duration = Duration::from_secs(60);
const TEXT_LIMIT: Duration = Duration::from_secs(15);

#[derive(Default)]
struct Gate {
    open: usize,
    peak: usize,
    reached: bool,
    requests: usize,
}

type Shared = Arc<(Mutex<Gate>, Condvar)>;

struct FakeServer {
    port: u16,
    shared: Shared,
}

impl FakeServer {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind the fake provider server");
        let port = listener.local_addr().expect("local address").port();
        let shared: Shared = Arc::new((Mutex::new(Gate::default()), Condvar::new()));
        let accepting = Arc::clone(&shared);
        thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let shared = Arc::clone(&accepting);
                thread::spawn(move || serve_connection(stream, &shared));
            }
        });
        FakeServer { port, shared }
    }

    /// (peak requests open at once, requests received)
    fn counts(&self) -> (usize, usize) {
        let gate = self.shared.0.lock().unwrap();
        (gate.peak, gate.requests)
    }
}

fn serve_connection(mut stream: TcpStream, shared: &Shared) {
    stream.set_read_timeout(Some(Duration::from_secs(10))).ok();
    if read_request(&mut stream).is_err() {
        return;
    }
    let (lock, ready) = &**shared;
    let started = Instant::now();
    let mut gate = lock.lock().unwrap();
    gate.requests += 1;
    gate.open += 1;
    gate.peak = gate.peak.max(gate.open);
    if gate.open >= WANT_PEAK {
        gate.reached = true;
        ready.notify_all();
    }
    while !gate.reached {
        let Some(left) = HOLD.checked_sub(started.elapsed()) else {
            break;
        };
        gate = ready.wait_timeout(gate, left).unwrap().0;
    }
    drop(gate);

    let response = "HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
    stream.write_all(response.as_bytes()).ok();
    stream.flush().ok();
    lock.lock().unwrap().open -= 1;
}

/// Reads the request line, the headers and the body, so the client sees a full exchange.
fn read_request(stream: &mut TcpStream) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut content_length = 0usize;
    let mut line = String::new();
    reader.read_line(&mut line)?;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? == 0 {
            break;
        }
        if header == "\r\n" || header == "\n" {
            break;
        }
        let lower = header.to_ascii_lowercase();
        if let Some(value) = lower.strip_prefix("content-length:") {
            content_length = value.trim().parse().unwrap_or(0);
        }
    }
    let mut body = vec![0u8; content_length];
    reader.read_exact(&mut body)?;
    Ok(())
}

struct Fixture {
    dir: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Fixture {
            dir: tempfile::tempdir().expect("create a temp folder"),
        }
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn settings_path(&self) -> PathBuf {
        self.path().join("settings.json")
    }
}

fn write_json(path: &Path, value: &Value) {
    fs::write(path, serde_json::to_vec_pretty(value).unwrap()).expect("write a fixture file");
}

/// Eight enabled providers, each with a saved key and cookie, in the saved order.
fn write_fan_out_files(fixture: &Fixture) {
    write_json(
        &fixture.settings_path(),
        &json!({
            "enabled_providers": IDS,
            "provider_order": IDS,
            "http_proxy_enabled": false,
        }),
    );
    let mut keys = Map::new();
    let mut cookies = Map::new();
    for id in IDS {
        keys.insert(
            id.to_string(),
            json!({"api_key": format!("sk-test-{id}"), "saved_at": "2026-12-01 00:00"}),
        );
        cookies.insert(
            id.to_string(),
            json!({"cookie_header": "session=x", "saved_at": "2026-12-01 00:00"}),
        );
    }
    write_json(
        &fixture.path().join("api_keys.json"),
        &json!({"keys": keys}),
    );
    write_json(
        &fixture.path().join("manual_cookies.json"),
        &json!({"cookies": cookies}),
    );
}

fn write_provider_list_settings(fixture: &Fixture) {
    write_json(
        &fixture.settings_path(),
        &json!({
            "enabled_providers": ["codex", "kimik2"],
            "provider_order": ["codex", "kimik2"],
            "http_proxy_enabled": false,
        }),
    );
}

/// A child with an empty environment, whose folders all live in the fixture.
fn cli(fixture: &Fixture, args: &[&str]) -> Command {
    let dir = fixture.path();
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_codexbar"));
    cmd.env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("HOME", dir)
        .env("TMPDIR", dir)
        .env("XDG_CONFIG_HOME", dir)
        .env("XDG_CACHE_HOME", dir)
        .env("XDG_DATA_HOME", dir)
        .env("CODEXBAR_CONFIG", fixture.settings_path())
        .args(args);
    cmd
}

fn point_at_fake_server(cmd: &mut Command, port: u16) {
    let base = format!("http://127.0.0.1:{port}");
    for name in [
        "LLM_PROXY_BASE_URL",
        "LITELLM_BASE_URL",
        "CB_API_URL",
        "BIFROST_BASE_URL",
        "SUB2API_BASE_URL",
        "AIXY_BASE_URL",
        "LLMMAN_HOST",
        "CHATBOX_BASE_URL",
    ] {
        cmd.env(name, &base);
    }
}

struct Finished {
    status: ExitStatus,
    stdout: String,
    stderr: String,
}

fn drain<R: Read + Send + 'static>(mut pipe: R) -> thread::JoinHandle<String> {
    thread::spawn(move || {
        let mut bytes = Vec::new();
        pipe.read_to_end(&mut bytes).ok();
        String::from_utf8_lossy(&bytes).into_owned()
    })
}

/// Runs the command. Kills it and fails the test when it runs past `limit`.
fn run(mut cmd: Command, limit: Duration) -> Finished {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("start the codexbar binary");
    let stdout = drain(child.stdout.take().expect("child stdout"));
    let stderr = drain(child.stderr.take().expect("child stderr"));
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().expect("poll the codexbar binary") {
            break status;
        }
        if started.elapsed() > limit {
            child.kill().ok();
            child.wait().ok();
            panic!("codexbar did not finish within {limit:?} and was killed");
        }
        thread::sleep(Duration::from_millis(10));
    };
    Finished {
        status,
        stdout: stdout.join().expect("stdout reader"),
        stderr: stderr.join().expect("stderr reader"),
    }
}

fn tail(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(20)..].join("\n")
}

fn parse_json(text: &str) -> Value {
    serde_json::from_str(text).expect("stdout is JSON")
}

fn provider_list_text(fixture: &Fixture) -> Finished {
    run(cli(fixture, &["config", "providers"]), TEXT_LIMIT)
}

#[test]
fn diagnose_fetches_providers_side_by_side() {
    let server = FakeServer::start();
    let fixture = Fixture::new();
    write_fan_out_files(&fixture);
    let mut cmd = cli(&fixture, &["diagnose"]);
    point_at_fake_server(&mut cmd, server.port);
    let out = run(cmd, RUN_LIMIT);

    assert_eq!(
        out.status.code(),
        Some(0),
        "diagnose exit code; stderr tail:\n{}",
        tail(&out.stderr)
    );
    let (peak, requests) = server.counts();
    assert_eq!(
        peak, WANT_PEAK,
        "provider requests open at once; the fetches did not run side by side"
    );
    assert_eq!(requests, WANT_REQUESTS, "requests sent to providers");

    let value = parse_json(&out.stdout);
    let providers: Vec<&str> = value["diagnostics"]
        .as_array()
        .expect("diagnostics array")
        .iter()
        .map(|row| row["provider"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(providers, IDS, "diagnostics rows in saved provider order");
}

#[test]
fn usage_fetches_providers_side_by_side() {
    let server = FakeServer::start();
    let fixture = Fixture::new();
    write_fan_out_files(&fixture);
    let mut cmd = cli(&fixture, &["usage", "--json"]);
    point_at_fake_server(&mut cmd, server.port);
    let out = run(cmd, RUN_LIMIT);

    assert_eq!(
        out.status.code(),
        Some(0),
        "usage exit code; stderr tail:\n{}",
        tail(&out.stderr)
    );
    let (peak, requests) = server.counts();
    assert_eq!(
        peak, WANT_PEAK,
        "provider requests open at once; the fetches did not run side by side"
    );
    assert_eq!(requests, WANT_REQUESTS, "requests sent to providers");

    let value = parse_json(&out.stdout);
    let rows = value.as_array().expect("usage --json prints an array");
    let providers: Vec<&str> = rows
        .iter()
        .map(|row| row["provider"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(providers, IDS, "usage rows in saved provider order");

    let llmproxy = rows
        .iter()
        .find(|row| row["provider"] == "llmproxy")
        .expect("llmproxy row");
    assert_eq!(
        llmproxy["error"].as_str(),
        Some("LLM Proxy quota-stats returned status 502 Bad Gateway")
    );
}

#[test]
fn text_provider_list_builds_no_provider() {
    let fixture = Fixture::new();
    write_provider_list_settings(&fixture);

    let json_run = run(cli(&fixture, &["config", "providers", "--json"]), RUN_LIMIT);
    assert_eq!(
        json_run.status.code(),
        Some(0),
        "config providers --json exit code; stderr tail:\n{}",
        tail(&json_run.stderr)
    );
    let mut expected = String::new();
    for row in parse_json(&json_run.stdout).as_array().expect("rows") {
        let provider = row["provider"].as_str().expect("provider");
        let state = if row["enabled"] == true {
            "enabled"
        } else {
            "disabled"
        };
        let default = if row["defaultEnabled"] == true {
            " default"
        } else {
            ""
        };
        let name = row["displayName"].as_str().expect("displayName");
        writeln!(expected, "{provider}: {state}{default} ({name})").unwrap();
    }

    // A FIFO with no writer blocks any open of it. The text list must not open it.
    let fifo = fixture.path().join("ca-certs.fifo");
    let made = Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .expect("run mkfifo");
    assert!(made.success(), "mkfifo failed");

    let mut cmd = cli(&fixture, &["config", "providers"]);
    cmd.env("SSL_CERT_FILE", &fifo);
    let out = run(cmd, TEXT_LIMIT);
    assert_eq!(
        out.status.code(),
        Some(0),
        "config providers exit code; stderr tail:\n{}",
        tail(&out.stderr)
    );
    assert_eq!(out.stdout, expected, "config providers text output");
}

#[test]
fn provider_list_keeps_retired_providers_hidden() {
    let fixture = Fixture::new();
    let default_run = provider_list_text(&fixture);
    assert_eq!(
        default_run.status.code(),
        Some(0),
        "config providers exit code with default settings; stderr tail:\n{}",
        tail(&default_run.stderr)
    );
    assert!(
        !default_run
            .stdout
            .lines()
            .any(|line| line.starts_with("kimik2:")),
        "kimik2 is listed with default settings"
    );

    write_provider_list_settings(&fixture);
    let enabled_run = provider_list_text(&fixture);
    assert_eq!(
        enabled_run.status.code(),
        Some(0),
        "config providers exit code with kimik2 enabled; stderr tail:\n{}",
        tail(&enabled_run.stderr)
    );
    let kimik2_lines = enabled_run
        .stdout
        .lines()
        .filter(|line| line.starts_with("kimik2:"))
        .count();
    assert_eq!(kimik2_lines, 1, "kimik2 line with kimik2 enabled");
}
