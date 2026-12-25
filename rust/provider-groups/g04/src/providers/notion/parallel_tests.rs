//! Needs a fourth argument `base: &str` on `NotionProvider::fetch_with_cookie` (`BASE_URL` in
//! the app) that the three request URLs start with. Register with `#[cfg(test)] mod parallel_tests;`.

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

const RATE_LIMIT: &str = include_str!("fixtures/get-credit-rate-limit-status-migrated.json");
const SPACES: &str = r#"{"u-test":{"notion_user":{"u-test":{"value":{"id":"u-test"}}},"space":{"s-test":{"value":{"id":"s-test","name":"Test Space","subscription_tier":"business"}}}}}"#;
const CREDITS: &str = r#"{"premiumCredits":{"totalCreditBalance":42}}"#;

type Answer = (&'static str, u64);

/// Answers (status, delay) for the rate limit and the credits.
async fn notion(rate_limit: Answer, credits: Answer) -> FakeServer {
    fake_server(move |_, path| match path {
        "/api/v3/getSpaces" => reply("200 OK", SPACES, 0),
        "/api/v3/getCreditRateLimitStatus" => reply(rate_limit.0, RATE_LIMIT, rate_limit.1),
        "/api/v3/getAIUsageEligibilityV2" => reply(credits.0, CREDITS, credits.1),
        _ => reply("404 Not Found", "{}", 0),
    })
    .await
}

async fn fetch(server: &FakeServer) -> Result<ProviderFetchResult, ProviderError> {
    let client = crate::core::credentialed_http_client_builder()
        .build()
        .unwrap();
    let ctx = FetchContext::default();
    NotionProvider::fetch_with_cookie(&ctx, &client, "token_v2=test", &server.base).await
}

fn rows(result: &ProviderFetchResult) -> Vec<(&str, &str)> {
    let rows = result.display_details().iter();
    rows.map(|row| (row.id(), row.value())).collect()
}

const STANDARD: (&str, &str) = ("notion-standard-remaining", "1,365.331 credits");
const SELECT: (&str, &str) = ("notion-select-remaining", "500 credits");

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn rate_limit_and_credits_load_together_and_credits_stay_last() {
    let server = notion(("200 OK", 300), ("200 OK", 200)).await;
    let result = fetch(&server).await.expect("usage");
    assert_eq!(server.peak.load(Ordering::SeqCst), 2);
    assert_eq!(rows(&result), [STANDARD, SELECT, ("notion-credits", "42")]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rate_limit_error_does_not_wait_for_the_credits() {
    let server = notion(("401 Unauthorized", 0), ("200 OK", 2500)).await;
    let start = std::time::Instant::now();
    let error = fetch(&server).await.unwrap_err();
    assert!(matches!(error, ProviderError::AuthRequired), "got: {error}");
    assert!(start.elapsed() < Wait::from_millis(2000));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_credits_only_omit_their_row() {
    let server = notion(("200 OK", 0), ("500 Internal Server Error", 0)).await;
    let result = fetch(&server).await.expect("usage");
    assert_eq!(rows(&result), [STANDARD, SELECT]);
}
