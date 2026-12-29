//! Needs a `base: String` field on `DeepgramProvider` (`DEEPGRAM_API_BASE` in `new`) that
//! `get_json` uses. Register with `#[cfg(test)] mod parallel_tests;`.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration as Wait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// One scripted answer. An empty status closes the connection unanswered.
struct Reply {
    status: &'static str,
    headers: &'static str,
    body: String,
    delay_ms: u64,
}

fn reply(status: &'static str, body: &str, delay_ms: u64) -> Reply {
    Reply {
        status,
        headers: "",
        body: body.to_string(),
        delay_ms,
    }
}

struct FakeServer {
    base: String,
    /// Every request as received, in arrival order.
    seen: Arc<Mutex<Vec<String>>>,
    /// Most requests that were waiting for an answer at the same time.
    peak: Arc<AtomicUsize>,
}

/// `route` gets the request number (from 0) and the request path.
async fn fake_server(route: impl Fn(usize, &str) -> Reply + Send + Sync + 'static) -> FakeServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let peak = Arc::new(AtomicUsize::new(0));
    let open = Arc::new(AtomicUsize::new(0));
    let route = Arc::new(route);
    let server = FakeServer {
        base,
        seen: seen.clone(),
        peak: peak.clone(),
    };
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (route, seen, peak, open) =
                (route.clone(), seen.clone(), peak.clone(), open.clone());
            tokio::spawn(async move {
                let request = read_request(&mut sock).await;
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let number = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(request);
                    seen.len() - 1
                };
                peak.fetch_max(open.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                let answer = route(number, &path);
                tokio::time::sleep(Wait::from_millis(answer.delay_ms)).await;
                // Before the answer leaves, so calls made one by one never count as two.
                open.fetch_sub(1, Ordering::SeqCst);
                if answer.status.is_empty() {
                    return;
                }
                let text = format!(
                    "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n{}",
                    answer.status,
                    answer.headers,
                    answer.body.len(),
                    answer.body
                );
                sock.write_all(text.as_bytes()).await.ok();
                sock.shutdown().await.ok();
            });
        }
    });
    server
}

/// The headers and the whole body, so closing the socket never resets it.
async fn read_request(sock: &mut tokio::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&data).to_string();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length = header(head, "content-length").and_then(|n| n.parse().ok());
            if body.len() >= length.unwrap_or(0) {
                return text;
            }
        }
        match sock.read(&mut chunk).await {
            Ok(n) if n > 0 => data.extend_from_slice(&chunk[..n]),
            _ => return text,
        }
    }
}

fn header(request: &str, name: &str) -> Option<String> {
    request.lines().find_map(|line| {
        let (key, value) = line.split_once(':')?;
        key.eq_ignore_ascii_case(name)
            .then(|| value.trim().to_string())
    })
}

const SIX: &str = r#"{"projects":[{"project_id":"p1"},{"project_id":"p2"},{"project_id":"p3"},{"project_id":"p4"},{"project_id":"p5"},{"project_id":"p6"}]}"#;

fn provider(server: &FakeServer) -> DeepgramProvider {
    DeepgramProvider {
        base: format!("{}/v1", server.base),
        ..DeepgramProvider::new()
    }
}

/// The number in `/v1/projects/p<number>/usage/breakdown`.
fn project_number(path: &str) -> u64 {
    let id = path.split('/').nth(3).expect("project id");
    id.trim_start_matches('p').parse().expect("project number")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn six_projects_load_together_at_most_four_at_once() {
    let server = fake_server(|_, path| {
        if path == "/v1/projects" {
            return reply("200 OK", SIX, 0);
        }
        let n = project_number(path);
        let body = format!(r#"{{"results":[{{"requests":{n},"hours":{n},"tokens_in":{n}}}]}}"#);
        reply("200 OK", &body, 300)
    })
    .await;
    let usage = provider(&server)
        .fetch_api("test-key")
        .await
        .expect("usage");
    let peak = server.peak.load(Ordering::SeqCst);
    assert!((2..=4).contains(&peak), "{peak} requests at once");
    assert_eq!(server.seen.lock().unwrap().len(), 7);
    assert_eq!(
        usage.primary.reset_description.as_deref(),
        Some("21 requests")
    );
    let hours = usage.secondary.and_then(|window| window.reset_description);
    assert_eq!(hours.as_deref(), Some("21 audio hours / 0 billable hours"));
    let tokens = usage.tertiary.and_then(|window| window.reset_description);
    assert_eq!(tokens.as_deref(), Some("21 tokens / 0 TTS chars"));
    assert_eq!(usage.login_method.as_deref(), Some("6 projects"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_first_error_in_project_order_wins() {
    let server = fake_server(|_, path| {
        if path == "/v1/projects" {
            return reply("200 OK", SIX, 0);
        }
        match project_number(path) {
            2 => reply("403 Forbidden", "{}", 400),
            3 => reply("401 Unauthorized", "{}", 0),
            _ => reply("200 OK", r#"{"results":[]}"#, 0),
        }
    })
    .await;
    let error = provider(&server).fetch_api("test-key").await.unwrap_err();
    assert_eq!(
        error.to_string(),
        ProviderError::Other("Deepgram API key cannot read usage for project p2.".into())
            .to_string()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_empty_project_list_is_an_error() {
    let server = fake_server(|_, _| reply("200 OK", r#"{"projects":[]}"#, 0)).await;
    let error = provider(&server).fetch_api("test-key").await.unwrap_err();
    assert!(error.to_string().contains("no projects"), "got: {error}");
}
