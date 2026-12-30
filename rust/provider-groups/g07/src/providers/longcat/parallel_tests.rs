//! Needs a `host: String` field on `LongCatProvider` (`HOST` in `new`) that `get_json` and
//! `post_json` use. Register with `#[cfg(test)] mod parallel_tests;`.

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

const ACCOUNT: &str = r#"{"code":0,"data":{"name":"Test Account"}}"#;
const NO_PACK: &str = r#"{"code":0,"data":{}}"#;
const PACK: &str =
    r#"{"code":0,"data":{"currentLot":{"status":"ACTIVE","totalToken":400,"consumedToken":100}}}"#;
const USAGE: &str = r#"{"code":0,"data":{"usage":{"totalToken":1000,"availableToken":250}}}"#;
const FAILED: &str = "500 Internal Server Error";
const REJECTED: &str = "401 Unauthorized";

type Answer = (&'static str, &'static str, u64);

/// Answers (status, body, delay) for account, token packs, tokenUsage and fuel.
async fn longcat(account: Answer, packs: Answer, usage: Answer, fuel: Answer) -> FakeServer {
    fake_server(move |_, path| {
        let (status, body, delay_ms) = match path {
            USER_CURRENT => account,
            TOKEN_PACKS_SUMMARY => packs,
            TOKEN_USAGE => usage,
            PENDING_FUEL => fuel,
            _ => ("404 Not Found", "{}", 0),
        };
        reply(status, body, delay_ms)
    })
    .await
}

async fn fetch(server: &FakeServer) -> Result<ProviderFetchResult, ProviderError> {
    let provider = LongCatProvider {
        host: server.base.clone(),
        ..LongCatProvider::new()
    };
    let ctx = FetchContext {
        manual_cookie_header: Some("session=test".to_string()),
        ..FetchContext::default()
    };
    provider.fetch_usage(&ctx).await
}

fn usage_requests(server: &FakeServer) -> usize {
    let seen = server.seen.lock().unwrap();
    seen.iter().filter(|r| r.contains(TOKEN_USAGE)).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_packs_and_fuel_load_together_then_token_usage() {
    let ok = |body| ("200 OK", body, 300);
    let server = longcat(ok(ACCOUNT), ok(NO_PACK), ok(USAGE), ok(NO_PACK)).await;
    let usage = fetch(&server).await.expect("usage").usage;
    assert_eq!(server.peak.load(Ordering::SeqCst), 3);
    assert_eq!(usage_requests(&server), 1);
    assert_eq!(usage.primary.reset_description.as_deref(), Some("750/1000"));
    assert_eq!(usage.account_organization.as_deref(), Some("Test Account"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_active_token_pack_skips_token_usage() {
    let ok = |body| ("200 OK", body, 0);
    let server = longcat(ok(ACCOUNT), ok(PACK), ok(USAGE), ok(NO_PACK)).await;
    let usage = fetch(&server).await.expect("usage").usage;
    assert_eq!(usage_requests(&server), 0);
    assert_eq!(usage.primary.reset_description.as_deref(), Some("100/400"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn errors_keep_the_order_account_quota_fuel() {
    let no = (REJECTED, "{}", 0);
    let ok = |body| ("200 OK", body, 0);
    // A slow account error still wins over faster ones.
    let server = longcat((FAILED, "{}", 300), no, no, no).await;
    let error = fetch(&server).await.unwrap_err().to_string();
    assert!(error.contains(USER_CURRENT), "got: {error}");
    assert!(error.contains("HTTP 500"), "got: {error}");
    // So does a tokenUsage error over a fuel one.
    let server = longcat(ok(ACCOUNT), ok(NO_PACK), (FAILED, "{}", 300), no).await;
    let error = fetch(&server).await.unwrap_err().to_string();
    assert!(error.contains(TOKEN_USAGE), "got: {error}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_session_is_auth_required_from_every_request() {
    let no = (REJECTED, "{}", 0);
    let ok = |body| ("200 OK", body, 0);
    let business_401 = ok(r#"{"code":401}"#);
    for server in [
        longcat(no, ok(NO_PACK), ok(USAGE), ok(NO_PACK)).await,
        longcat(business_401, ok(NO_PACK), ok(USAGE), ok(NO_PACK)).await,
        longcat(ok(ACCOUNT), no, ok(USAGE), ok(NO_PACK)).await,
        longcat(ok(ACCOUNT), ok(NO_PACK), no, ok(NO_PACK)).await,
        longcat(ok(ACCOUNT), ok(NO_PACK), ok(USAGE), no).await,
    ] {
        let error = fetch(&server).await.unwrap_err();
        assert!(matches!(error, ProviderError::AuthRequired), "got: {error}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_packs_and_fuel_are_left_out() {
    let failed = (FAILED, "{}", 0);
    let ok = |body| ("200 OK", body, 0);
    let server = longcat(ok(ACCOUNT), failed, ok(USAGE), failed).await;
    let usage = fetch(&server).await.expect("usage").usage;
    assert_eq!(usage.primary.reset_description.as_deref(), Some("750/1000"));
    assert!(usage.secondary.is_none());
}
