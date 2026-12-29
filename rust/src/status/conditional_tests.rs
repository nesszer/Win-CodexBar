//! Needs `fetch_status_from(source: StatusSource, url: &str)` in `mod.rs`: the body of
//! `fetch_status` with the full feed URL passed in. Register with `#[cfg(test)] mod conditional_tests;`.

use super::*;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

/// One scripted answer. An empty status closes the connection unanswered.
struct Reply {
    status: &'static str,
    headers: &'static str,
    body: Vec<u8>,
}

fn reply(status: &'static str, body: &str) -> Reply {
    Reply {
        status,
        headers: "",
        body: body.as_bytes().to_vec(),
    }
}

struct FakeServer {
    base: String,
    /// Every request as received, in arrival order.
    seen: Arc<Mutex<Vec<String>>>,
}

/// `route` gets the request number (from 0) and the request path.
async fn fake_server(route: impl Fn(usize, &str) -> Reply + Send + Sync + 'static) -> FakeServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let route = Arc::new(route);
    let server = FakeServer {
        base,
        seen: seen.clone(),
    };
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (route, seen) = (route.clone(), seen.clone());
            tokio::spawn(async move {
                let request = read_request(&mut sock).await;
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let number = {
                    let mut seen = seen.lock().unwrap();
                    seen.push(request);
                    seen.len() - 1
                };
                let answer = route(number, &path);
                if answer.status.is_empty() {
                    return;
                }
                let head = format!(
                    "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    answer.status,
                    answer.headers,
                    answer.body.len(),
                );
                let message = [head.into_bytes(), answer.body].concat();
                sock.write_all(&message).await.ok();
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

const PRODUCT: &str = "npdyhgECDJ6tB66MxXyo";
const FIRST: &str = "Last-Modified: Fri, 25 Dec 2026 08:15:30 GMT\r\n";
const SECOND: &str = "Last-Modified: Sat, 26 Dec 2026 01:02:03 GMT\r\n";
/// The kept Google answer is shared by the whole process, so these tests take turns.
static GOOGLE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn outage(summary: &str) -> String {
    format!(
        r#"[{{"begin":"2026-09-12T09:00:00Z","end":null,"affected_products":[{{"id":"{PRODUCT}"}}],"most_recent_update":{{"when":"2026-09-12T10:00:00Z","status":"SERVICE_OUTAGE","text":"**Summary\n{summary}"}}}}]"#
    )
}

fn with_headers(headers: &'static str, answer: Reply) -> Reply {
    Reply { headers, ..answer }
}

fn asked_since(server: &FakeServer) -> Vec<Option<String>> {
    let seen = server.seen.lock().unwrap();
    seen.iter()
        .map(|request| header(request, "if-modified-since"))
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_304_returns_the_kept_status_and_follows_a_new_last_modified() {
    let _turn = GOOGLE.lock().await;
    let server = fake_server(|number, _| match number {
        0 => with_headers(FIRST, reply("200 OK", &outage("One"))),
        2 => with_headers(SECOND, reply("200 OK", &outage("Two"))),
        _ => reply("304 Not Modified", ""),
    })
    .await;
    let url = format!("{}/incidents.json", server.base);
    let mut got = Vec::new();
    for _ in 0..4 {
        let status = fetch_status_from(StatusSource::GoogleWorkspace(PRODUCT), &url).await;
        got.push(status.expect("status"));
    }
    assert_eq!(got[0].indicator, StatusIndicator::Critical);
    assert_eq!(got[0].description.as_deref(), Some("One"));
    assert!(got[0].updated_at.is_some());
    assert_eq!(got[1], got[0]);
    assert_eq!(got[2].description.as_deref(), Some("Two"));
    assert_eq!(got[3], got[2]);
    let asked = asked_since(&server);
    let (first, second) = (
        Some("Fri, 25 Dec 2026 08:15:30 GMT"),
        Some("Sat, 26 Dec 2026 01:02:03 GMT"),
    );
    assert_eq!(asked[1].as_deref(), first);
    assert_eq!(asked[2].as_deref(), first);
    assert_eq!(asked[3].as_deref(), second);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_errors_after_a_good_answer_are_never_the_kept_status() {
    let _turn = GOOGLE.lock().await;
    let server = fake_server(|number, _| match number {
        0 => with_headers(FIRST, reply("200 OK", &outage("One"))),
        1 => reply("500 Internal Server Error", "{}"),
        2 => with_headers(SECOND, reply("200 OK", "not json")),
        _ => reply("", ""),
    })
    .await;
    let url = format!("{}/incidents.json", server.base);
    let source = StatusSource::GoogleWorkspace(PRODUCT);
    fetch_status_from(source, &url).await.expect("good answer");
    for expected in ["HTTP 500", "invalid status feed", "request failed"] {
        let error = fetch_status_from(source, &url).await.unwrap_err();
        assert_eq!(error, expected);
    }
    // The broken body must not have replaced the last good answer's date.
    let asked = asked_since(&server);
    assert_ne!(asked[3].as_deref(), Some("Sat, 26 Dec 2026 01:02:03 GMT"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_feed_without_an_incident_is_operational() {
    let _turn = GOOGLE.lock().await;
    let server = fake_server(|_, _| reply("200 OK", "[]")).await;
    let url = format!("{}/incidents.json", server.base);
    let status = fetch_status_from(StatusSource::GoogleWorkspace(PRODUCT), &url)
        .await
        .expect("empty feed parses");
    assert_eq!(status.indicator, StatusIndicator::Operational);
    assert_eq!(status.description, None);
}

/// `outage("Zipped")`, compressed with gzip.
const ZIPPED_OUTAGE: &str = "\
    1f8b08000000000002ff5d8dc10a82401445ffe52d4361742134bb32898208d2223491c9799a90e3a06f4811ff\
    bdd905c15ddd03e764333cb16e1470f0991fb86ced7a7ec2d69c31bb141c4025812bf37e3b20aa0a4b4259e8be\
    93a6a4017836436339282da7571d85bb6340db20388df7a9832577a0ed062a7a2c515161b41484c067f8bcf02f\
    e9b15f722041c6ca218e2eb7431815e76bb2d94796108e64ffd52a366d2bfae9a1d2466b94b02cf917d3695313\
    cb000000";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn google_feed_is_asked_for_and_read_compressed() {
    let _turn = GOOGLE.lock().await;
    let body: Vec<u8> = (0..ZIPPED_OUTAGE.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&ZIPPED_OUTAGE[at..at + 2], 16).unwrap())
        .collect();
    let server = fake_server(move |number, _| match number {
        0 => Reply {
            status: "200 OK",
            headers: "Content-Encoding: gzip\r\nLast-Modified: Fri, 25 Dec 2026 08:15:30 GMT\r\n",
            body: body.clone(),
        },
        _ => reply("304 Not Modified", ""),
    })
    .await;
    let url = format!("{}/incidents.json", server.base);
    let source = StatusSource::GoogleWorkspace(PRODUCT);
    let status = fetch_status_from(source, &url).await.expect("status");
    assert_eq!(status.description.as_deref(), Some("Zipped"));
    assert_eq!(fetch_status_from(source, &url).await.unwrap(), status);

    let seen = server.seen.lock().unwrap().clone();
    assert_eq!(header(&seen[0], "accept-encoding").as_deref(), Some("gzip"));
    assert_eq!(
        header(&seen[1], "if-modified-since").as_deref(),
        Some("Fri, 25 Dec 2026 08:15:30 GMT")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn statuspage_requests_never_carry_if_modified_since() {
    let server = fake_server(|_, _| {
        let body = r#"{"status":{"indicator":"major","description":"Service unavailable"}}"#;
        with_headers(FIRST, reply("200 OK", body))
    })
    .await;
    let url = format!("{}/api/v2/status.json", server.base);
    for _ in 0..2 {
        let status = fetch_status_from(StatusSource::Statuspage("https://status.test"), &url)
            .await
            .expect("statuspage parses");
        assert_eq!(status.indicator, StatusIndicator::Major);
        assert_eq!(status.description.as_deref(), Some("Service unavailable"));
    }
    assert_eq!(asked_since(&server), [None, None]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn statuspage_errors_keep_their_text() {
    let server = fake_server(|number, _| match number {
        0 => reply("500 Internal Server Error", "{}"),
        _ => reply("200 OK", "not json"),
    })
    .await;
    let url = format!("{}/api/v2/status.json", server.base);
    for expected in ["HTTP 500", "invalid status feed"] {
        let source = StatusSource::Statuspage("https://status.test");
        assert_eq!(fetch_status_from(source, &url).await.unwrap_err(), expected);
    }
}
