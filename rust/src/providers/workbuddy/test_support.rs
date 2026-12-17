//! Fixtures the `codexbar` app crate's tests reuse. Compiled for this crate's
//! own tests and for dependents that enable the `test-support` feature; kept
//! separate from `tests` so the feature build never sees dev-dependencies.

use std::io::{Read, Write};
use std::net::TcpListener;

use chrono::{DateTime, Utc};
use reqwest::Client;
use reqwest::redirect::Policy;

use super::{BrowserSessions, WorkBuddyProvider};
use crate::core::{FetchContext, Provider};

const NOW: i64 = 1_790_985_600;

fn fixture_now() -> DateTime<Utc> {
    DateTime::from_timestamp(NOW, 0).expect("fixture time")
}

fn no_chrome() -> Option<u32> {
    None
}

/// A local stand-in that answers every request with 401. The request head and
/// declared body are drained first so the client sees a clean response instead
/// of a reset connection.
fn serve_401() -> String {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind local test server");
    let address = listener.local_addr().expect("local server address");
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut data = Vec::new();
                let mut buffer = [0_u8; 4096];
                let header_end = loop {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => return,
                        Ok(read) => {
                            data.extend_from_slice(&buffer[..read]);
                            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                                break end + 4;
                            }
                        }
                    }
                };
                let head = String::from_utf8_lossy(&data[..header_end]).into_owned();
                let length = head
                    .split("\r\n")
                    .filter_map(|line| line.split_once(':'))
                    .find(|(key, _)| key.trim().eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                while data.len() < header_end + length {
                    match stream.read(&mut buffer) {
                        Ok(0) | Err(_) => break,
                        Ok(read) => data.extend_from_slice(&buffer[..read]),
                    }
                }
                stream
                    .write_all(
                        b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .unwrap_or_default();
            });
        }
    });
    format!("http://{address}/")
}

/// Runs the real `fetch_usage` for `ctx` with a counting browser-session
/// source and a local stand-in server, and returns how many times that source
/// was read. Callers assert only the read count.
pub async fn browser_session_reads(ctx: &FetchContext) -> usize {
    thread_local! {
        static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    fn counting_sessions() -> BrowserSessions {
        READS.with(|reads| reads.set(reads.get() + 1));
        BrowserSessions::default()
    }
    READS.with(|reads| reads.set(0));
    let base_url = serve_401();
    let client = Client::builder()
        .redirect(Policy::none())
        .build()
        .expect("test HTTP client");
    let provider =
        WorkBuddyProvider::with_parts(&base_url, client, no_chrome, fixture_now, counting_sessions);
    drop(provider.fetch_usage(ctx).await);
    READS.with(|reads| reads.get())
}
