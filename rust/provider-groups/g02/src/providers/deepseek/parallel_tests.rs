//! Needs private `api_base: String` and `platform_base: String` fields on `DeepSeekProvider`
//! (the balance host and the platform host, set in `new`) and is registered with
//! `#[cfg(test)] mod parallel_tests;`.

use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration as Wait;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const BALANCE: &str = r#"{"is_available":true,"balance_infos":[{"currency":"CNY","total_balance":"42.25","granted_balance":"2.25","topped_up_balance":"40"}]}"#;
const AMOUNT: &str = r#"{"code":0,"data":{"biz_data":{"total":[{"model":"deepseek-chat","category":"PROMPT_CACHE_MISS_TOKEN","amount":"1200"},{"model":"deepseek-chat","category":"REQUEST","amount":"3"}],"days":[{"date":"2026-12-20","models":[{"model":"deepseek-chat","category":"PROMPT_CACHE_MISS_TOKEN","amount":"1200"},{"model":"deepseek-chat","category":"REQUEST","amount":"3"}]}]}}}"#;
const COST: &str = r#"{"code":0,"data":{"biz_data":{"currency":"CNY","total":[{"model":"deepseek-chat","category":"RESPONSE_TOKEN","cost":"1.25"},{"model":"deepseek-reasoner","category":"RESPONSE_TOKEN","cost":"0.75"},{"model":"deepseek-chat","category":"REQUEST","cost":"0"}],"days":[{"date":"2026-12-26","models":[{"model":"deepseek-chat","category":"RESPONSE_TOKEN","cost":"1.25"}]},{"date":"2026-12-27","models":[{"model":"deepseek-reasoner","category":"RESPONSE_TOKEN","cost":"0.75"}]}]}}}"#;
const BALANCE_PATH: &str = "/user/balance";
const AMOUNT_PATH: &str = "/api/v0/usage/amount";
const COST_PATH: &str = "/api/v0/usage/cost";

/// One scripted answer. An empty status closes the connection unanswered.
#[derive(Clone)]
struct Step {
    path: &'static str,
    status: &'static str,
    body: &'static str,
    delay_ms: u64,
}

fn step(path: &'static str, status: &'static str, body: &'static str, delay_ms: u64) -> Step {
    Step {
        path,
        status,
        body,
        delay_ms,
    }
}

/// The three requests, all answered with success at once.
fn all_ok() -> Vec<Step> {
    vec![
        step(BALANCE_PATH, "200 OK", BALANCE, 0),
        step(AMOUNT_PATH, "200 OK", AMOUNT, 0),
        step(COST_PATH, "200 OK", COST, 0),
    ]
}

struct Answer {
    status: &'static str,
    body: &'static str,
    delay_ms: u64,
}

/// What a request is answered with. A path missing from the script gets an empty 200 at once.
fn answer_for(script: &[Step], path: &str) -> Answer {
    match script.iter().find(|s| s.path == path) {
        Some(s) => Answer {
            status: s.status,
            body: s.body,
            delay_ms: s.delay_ms,
        },
        None => Answer {
            status: "200 OK",
            body: "{}",
            delay_ms: 0,
        },
    }
}

#[derive(Clone)]
struct Seen {
    host: &'static str,
    path: String,
    request: String,
    /// Answers released before this request arrived, plus one.
    round: usize,
}

/// Shared by both hosts: what arrived, and how many round trips it took.
#[derive(Default)]
struct Tally {
    seen: Mutex<Vec<Seen>>,
    released: AtomicUsize,
    largest: AtomicUsize,
    /// Holds every answer until this many requests arrived, or five seconds.
    together: Option<tokio::sync::Barrier>,
}

/// Starts one listener on 127.0.0.1:0 and returns its base URL.
async fn serve(host: &'static str, tally: Arc<Tally>, script: Arc<Vec<Step>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut sock, _)) = listener.accept().await {
            let (tally, script) = (tally.clone(), script.clone());
            tokio::spawn(async move {
                let request = read_request(&mut sock).await;
                let path = request.split_whitespace().nth(1).unwrap_or("/").to_string();
                let round = tally.released.load(Ordering::SeqCst) + 1;
                tally.largest.fetch_max(round, Ordering::SeqCst);
                tally.seen.lock().unwrap().push(Seen {
                    host,
                    path: path.clone(),
                    request,
                    round,
                });
                if let Some(barrier) = &tally.together {
                    tokio::time::timeout(Wait::from_secs(5), barrier.wait())
                        .await
                        .ok();
                }
                let answer = answer_for(&script, &path);
                tokio::time::sleep(Wait::from_millis(answer.delay_ms)).await;
                if answer.status.is_empty() {
                    return;
                }
                tally.released.fetch_add(1, Ordering::SeqCst);
                let text = format!(
                    "HTTP/1.1 {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    answer.status,
                    answer.body.len(),
                    answer.body
                );
                sock.write_all(text.as_bytes()).await.ok();
                sock.shutdown().await.ok();
            });
        }
    });
    base
}

/// A provider whose balance host and platform host are two fresh listeners.
async fn start(script: Vec<Step>) -> (DeepSeekProvider, Arc<Tally>) {
    start_with(Tally::default(), script).await
}

async fn start_with(tally: Tally, script: Vec<Step>) -> (DeepSeekProvider, Arc<Tally>) {
    let tally = Arc::new(tally);
    let script = Arc::new(script);
    let api_base = serve("api", tally.clone(), script.clone()).await;
    let platform_base = serve("platform", tally.clone(), script).await;
    let provider = DeepSeekProvider {
        api_base,
        platform_base,
        ..DeepSeekProvider::new()
    };
    (provider, tally)
}

/// The headers and the whole body, so closing the socket never resets it.
async fn read_request(sock: &mut tokio::net::TcpStream) -> String {
    let mut data = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        let text = String::from_utf8_lossy(&data).to_string();
        if let Some((head, body)) = text.split_once("\r\n\r\n") {
            let length: usize = header(head, "content-length")
                .and_then(|n| n.parse().ok())
                .unwrap_or(0);
            if body.len() >= length {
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

/// The sequential version: balance, then amount, then cost, one after another.
async fn sequential(
    provider: &DeepSeekProvider,
    key: &str,
) -> Result<ProviderFetchResult, ProviderError> {
    let balance: BalanceResponse = provider
        .client
        .get(format!("{}{BALANCE_PATH}", provider.api_base))
        .header("Authorization", format!("Bearer {key}"))
        .header("Accept", "application/json")
        .send()
        .await?
        .json()
        .await
        .map_err(|e| ProviderError::Parse(e.to_string()))?;
    let details = DeepSeekProvider::balance_display_details(&balance);
    let usage = DeepSeekProvider::snapshot_from_balance(balance);
    let amount: serde_json::Value = provider
        .fetch_usage_endpoint(AMOUNT_PATH, key, "amount")
        .await?;
    let cost: serde_json::Value = provider
        .fetch_usage_endpoint(COST_PATH, key, "cost")
        .await?;
    let summary = DeepSeekUsageSummary::from_wire(amount, cost)?;
    let usage = DeepSeekProvider::apply_usage_summary(usage, &summary);
    let mut result = ProviderFetchResult::new(usage, "api");
    if summary.month_cost != 0.0 || !summary.model_costs.is_empty() {
        let mut cost = CostSnapshot::new(
            summary.month_cost,
            &summary.currency,
            summary.period.label(),
        );
        if let Some(symbol) = currency_symbol_for_cost(&summary.currency) {
            cost = cost.with_currency_symbol(symbol);
        }
        result = result.with_cost(cost);
    }
    Ok(result.with_display_details(details))
}

fn rows(result: &ProviderFetchResult) -> Vec<(String, String)> {
    result
        .display_details
        .iter()
        .map(|d| (d.id().to_string(), d.value().to_string()))
        .collect()
}

fn strip_times(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("updated_at");
            for child in map.values_mut() {
                strip_times(child);
            }
        }
        serde_json::Value::Array(items) => {
            for child in items {
                strip_times(child);
            }
        }
        _ => {}
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn three_requests_take_one_round_trip() {
    let tally = Tally {
        together: Some(tokio::sync::Barrier::new(3)),
        ..Tally::default()
    };
    let (provider, tally) = start_with(tally, all_ok()).await;
    let result = provider.fetch_usage_with_api_key("test-key").await;
    assert!(result.is_ok(), "fetch should succeed");

    assert_eq!(
        tally.largest.load(Ordering::SeqCst),
        1,
        "the three requests should all go out before any answer comes back"
    );
    let seen = tally.seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 3, "exactly three requests");
    for s in &seen {
        assert_eq!(s.round, 1, "{} {}", s.host, s.path);
        assert!(s.request.starts_with("GET "), "{}", s.request);
        assert_eq!(
            header(&s.request, "authorization").as_deref(),
            Some("Bearer test-key")
        );
        assert_eq!(
            header(&s.request, "accept").as_deref(),
            Some("application/json")
        );
    }
    assert!(
        seen.iter()
            .any(|s| s.host == "api" && s.path == BALANCE_PATH)
    );
    assert!(
        seen.iter()
            .any(|s| s.host == "platform" && s.path == AMOUNT_PATH)
    );
    assert!(
        seen.iter()
            .any(|s| s.host == "platform" && s.path == COST_PATH)
    );

    let fresh = DeepSeekProvider::new();
    assert_eq!(fresh.api_base, "https://api.deepseek.com");
    assert_eq!(fresh.platform_base, "https://platform.deepseek.com");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_balance_error_returns_while_the_summary_hangs() {
    async fn balance_error(status: &'static str, body: &'static str) -> ProviderError {
        let (provider, _tally) = start(vec![
            step(BALANCE_PATH, status, body, 0),
            step(AMOUNT_PATH, "200 OK", AMOUNT, 60_000),
            step(COST_PATH, "200 OK", COST, 60_000),
        ])
        .await;
        let outcome = tokio::time::timeout(
            Wait::from_secs(10),
            provider.fetch_usage_with_api_key("test-key"),
        )
        .await
        .expect("a hanging summary must not hold back the balance error");
        match outcome {
            Ok(_) => panic!("a failed balance request should be an error"),
            Err(e) => e,
        }
    }

    assert!(matches!(
        balance_error("401 Unauthorized", "").await,
        ProviderError::AuthRequired
    ));
    match balance_error("503 Service Unavailable", "").await {
        ProviderError::Other(message) => {
            assert_eq!(
                message,
                "DeepSeek API returned status 503 Service Unavailable"
            )
        }
        _ => panic!("503 should be ProviderError::Other"),
    }
    match balance_error("200 OK", "not json").await {
        ProviderError::Parse(message) => assert!(
            message.starts_with("Failed to parse DeepSeek balance response: "),
            "{message}"
        ),
        _ => panic!("bad JSON should be ProviderError::Parse"),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_result_equals_the_sequential_version() {
    // Finish orders: balance last, amount last, cost last.
    let orders = [(120, 0, 60), (0, 120, 60), (0, 60, 120)];
    for (balance_ms, amount_ms, cost_ms) in orders {
        let script = vec![
            step(BALANCE_PATH, "200 OK", BALANCE, balance_ms),
            step(AMOUNT_PATH, "200 OK", AMOUNT, amount_ms),
            step(COST_PATH, "200 OK", COST, cost_ms),
        ];
        let (provider, _tally) = start(script).await;
        let parallel = provider
            .fetch_usage_with_api_key("test-key")
            .await
            .expect("parallel fetch");
        let expected = sequential(&provider, "test-key")
            .await
            .expect("sequential fetch");

        let mut left = serde_json::to_value(&parallel).unwrap();
        let mut right = serde_json::to_value(&expected).unwrap();
        strip_times(&mut left);
        strip_times(&mut right);
        assert_eq!(left, right);
        assert_eq!(rows(&parallel), rows(&expected));

        // Pinned literals.
        assert_eq!(parallel.source_label, "api");
        assert_eq!(
            parallel.usage.login_method.as_deref(),
            Some("CNY balance: ¥42.25")
        );
        assert_eq!(
            rows(&parallel),
            vec![
                ("deepseek-paid".to_string(), "¥40.00".to_string()),
                ("deepseek-granted".to_string(), "¥2.25".to_string()),
            ]
        );
        let cost = parallel.cost.as_ref().expect("cost snapshot");
        assert_eq!(cost.used, 2.0);
        assert_eq!(cost.currency_code, "CNY");
        assert_eq!(cost.currency_symbol.as_deref(), Some("¥"));
        for id in ["deepseek-model-cost-0", "deepseek-model-cost-1"] {
            assert!(
                parallel.usage.extra_rate_windows.iter().any(|w| w.id == id),
                "missing {id}"
            );
        }
        for (id, text) in [
            ("tokens-today", "1,200"),
            ("tokens-month", "1,200"),
            ("requests-today", "3"),
            ("requests-month", "3"),
        ] {
            let shown = parallel
                .usage
                .extra_rate_windows
                .iter()
                .find(|w| w.id == id)
                .and_then(|w| w.window.reset_description.as_deref());
            assert_eq!(shown, Some(text), "{id}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_failed_summary_request_leaves_the_balance_row() {
    let failing = [
        (AMOUNT_PATH, "500 Internal Server Error", ""),
        (COST_PATH, "500 Internal Server Error", ""),
        (AMOUNT_PATH, "401 Unauthorized", ""),
        (COST_PATH, "401 Unauthorized", ""),
        (COST_PATH, "200 OK", "not json"),
        (
            AMOUNT_PATH,
            "200 OK",
            r#"{"code":40003,"msg":"denied","data":null}"#,
        ),
    ];
    for (path, status, body) in failing {
        let script = vec![
            step(BALANCE_PATH, "200 OK", BALANCE, 0),
            step(path, status, body, 0),
            step(
                if path == AMOUNT_PATH {
                    COST_PATH
                } else {
                    AMOUNT_PATH
                },
                "200 OK",
                COST,
                0,
            ),
        ];
        let (provider, _tally) = start(script).await;
        let result = provider
            .fetch_usage_with_api_key("test-key")
            .await
            .unwrap_or_else(|_| panic!("{path} {status} should not fail the fetch"));
        assert_eq!(result.source_label, "api");
        assert_eq!(
            result.usage.login_method.as_deref(),
            Some("CNY balance: ¥42.25")
        );
        assert!(result.cost.is_none(), "{path} {status}");
        assert_eq!(rows(&result).len(), 2, "{path} {status}");
    }

    // The amount fails at once while the cost hangs: the fetch must still finish.
    let (provider, _tally) = start(vec![
        step(BALANCE_PATH, "200 OK", BALANCE, 0),
        step(AMOUNT_PATH, "500 Internal Server Error", "", 0),
        step(COST_PATH, "200 OK", COST, 60_000),
    ])
    .await;
    let result = tokio::time::timeout(
        Wait::from_secs(10),
        provider.fetch_usage_with_api_key("test-key"),
    )
    .await
    .expect("a hanging cost request must not hold the result")
    .unwrap_or_else(|_| panic!("a failed amount should not fail the fetch"));
    assert_eq!(
        result.usage.login_method.as_deref(),
        Some("CNY balance: ¥42.25")
    );
    assert_eq!(rows(&result).len(), 2);
}
