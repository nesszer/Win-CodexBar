//! Fixture tests for the Google Developer Program walk. Every fetch runs
//! against a local mock of me.developers.google.com, so no test reads a real
//! browser or account.

use super::*;
use crate::browser::detection::BrowserType;
use crate::browser::session_scan::test_support::FakeCookieStore;
use mockito::{Matcher, Mock, Server, ServerGuard};
use serde_json::json;

const COOKIE: &str = "SID=synthetic-1";
const RPC_PATH: &str = "/_/GoogleDeveloperProfile/data/batchexecute";
const SOMEONE: &str = "\"someone@example.com\"";
const RPC_TOKEN: &str = "fixture-at-token:+/=";
const RPC_REQUEST: &str = r#"[[["Ro0AYc","[]",null,"generic"]]]"#;

fn page(email_literal: &str) -> String {
    format!(
        r#"<html><script>WIZ_global_data = {{"SNlM0e":"fixture-at-token:+/=","oPEP7c":{email_literal}}};</script></html>"#
    )
}

const SIGNED_OUT: &str = "<html>Sign in to continue</html>";

fn offer(expires: Value, billing: Value) -> Value {
    let mut offer = vec![Value::Null; 17];
    offer[1] = expires;
    offer[6] = billing;
    offer[16] = json!([1_794_052_800, 0]);
    Value::Array(offer)
}

fn applied_billing() -> Value {
    json!([
        ["USD", 100],
        ["USD", 81, 700000000],
        "billingAccounts/000000-AAAAAA-BBBBBB"
    ])
}

fn credit(offer: Value) -> Value {
    json!([19, 2, null, null, null, null, null, null, [1], offer])
}

fn applied() -> Value {
    credit(offer(json!([1_825_588_800, 0]), applied_billing()))
}

fn unapplied() -> Value {
    json!([
        19,
        2,
        null,
        null,
        null,
        null,
        null,
        null,
        [1],
        [null, null, 0, 2]
    ])
}

fn other() -> Value {
    json!([3, 1, null, null, null, null, null, null, [2]])
}

/// The RPC payload string for one account's benefit list.
fn payload(benefits: &[Value]) -> String {
    json!([benefits]).to_string()
}

/// A chunked batchexecute body whose RPC entry carries `payload`.
fn envelope(payload: Option<String>) -> String {
    let entry = json!(["wrb.fr", RPC_ID, payload, null, null, null, "generic"]);
    format!(")]}}'\n\n{}\n", json!([entry]))
}

async fn page_mock(
    server: &mut ServerGuard,
    authuser: u32,
    status: usize,
    body: &str,
    hits: usize,
) -> Mock {
    server
        .mock("GET", BENEFITS_PATH)
        .match_query(Matcher::UrlEncoded("authuser".into(), authuser.to_string()))
        .match_header("cookie", COOKIE)
        .with_status(status)
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

async fn rpc_mock(
    server: &mut ServerGuard,
    authuser: u32,
    status: usize,
    body: &str,
    hits: usize,
) -> Mock {
    rpc_mock_with(server, COOKIE, authuser, status, body, hits).await
}

/// A page mock for one cookie header. `page_mock` is the `COOKIE` case.
async fn page_mock_with(
    server: &mut ServerGuard,
    cookie: &str,
    authuser: u32,
    status: usize,
    body: &str,
    hits: usize,
) -> Mock {
    server
        .mock("GET", BENEFITS_PATH)
        .match_query(Matcher::UrlEncoded("authuser".into(), authuser.to_string()))
        .match_header("cookie", cookie)
        .with_status(status)
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

async fn rpc_mock_with(
    server: &mut ServerGuard,
    cookie: &str,
    authuser: u32,
    status: usize,
    body: &str,
    hits: usize,
) -> Mock {
    server
        .mock("POST", RPC_PATH)
        .match_query(Matcher::AllOf(vec![
            Matcher::UrlEncoded("rpcids".into(), RPC_ID.into()),
            Matcher::UrlEncoded("source-path".into(), "/benefits".into()),
            Matcher::UrlEncoded("hl".into(), "en".into()),
            Matcher::UrlEncoded("authuser".into(), authuser.to_string()),
            Matcher::UrlEncoded("rt".into(), "c".into()),
        ]))
        .match_header("cookie", cookie)
        .match_header("origin", "https://me.developers.google.com")
        .match_header("referer", "https://me.developers.google.com/benefits")
        .match_body(Matcher::AllOf(vec![
            Matcher::UrlEncoded("f.req".into(), RPC_REQUEST.into()),
            Matcher::UrlEncoded("at".into(), RPC_TOKEN.into()),
        ]))
        .with_status(status)
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

/// Chrome and Edge each hold one Google session cookie.
fn two_browser_store(first: &'static str, second: &'static str) -> FakeCookieStore {
    FakeCookieStore::default()
        .host_cookies(
            BrowserType::Chrome,
            "google.com",
            &[(".google.com", "SID", first)],
        )
        .host_cookies(
            BrowserType::Edge,
            "google.com",
            &[(".google.com", "SID", second)],
        )
}

async fn fetch_web_with(
    server: &ServerGuard,
    store: &FakeCookieStore,
) -> Result<ProviderFetchResult, ProviderError> {
    provider(server)
        .fetch_web(&FetchContext::default(), store)
        .await
}

/// Fixed test clock, 2026-12-15 12:00 UTC. It must stay before the fixture
/// grant expiries (2027-11-07 and later) and after the [1, 0] lapsed ones.
fn fixed_now() -> DateTime<Utc> {
    DateTime::from_timestamp(1797336000, 0).unwrap()
}

fn provider(server: &ServerGuard) -> GoogleDeveloperProvider {
    let mut provider = GoogleDeveloperProvider::with_base_url(&server.url());
    provider.clock = fixed_now;
    provider
}

async fn walk(server: &ServerGuard) -> Result<ProviderFetchResult, ProviderError> {
    match provider(server).fetch_session(COOKIE).await? {
        SessionOutcome::Usage(result) => Ok(*result),
        SessionOutcome::Rejected => Err(session_expired()),
    }
}

fn message(error: ProviderError) -> String {
    match error {
        ProviderError::Other(message) => message,
        other => panic!("unexpected error: {other:?}"),
    }
}

fn row<'a>(result: &'a ProviderFetchResult, title: &str) -> Option<&'a ProviderDisplayDetail> {
    result
        .display_details
        .iter()
        .find(|detail| detail.title() == title)
}

#[tokio::test]
async fn applied_credit_builds_balance_billing_and_details() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            0,
            200,
            &envelope(Some(payload(&[applied()]))),
            1,
        )
        .await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }

    assert!((result.usage.primary.used_percent - 18.3).abs() < 1e-6);
    assert!(result.usage.primary.description_is_detail);
    assert!(!result.usage.primary.is_informational);
    let expiry = day(DateTime::from_timestamp(1_825_588_800, 0).unwrap());
    let detail = format!("$81.70 of $100.00 left · Expires {expiry}");
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some(detail.as_str())
    );
    assert_eq!(
        result.usage.account_email.as_deref(),
        Some("someone@example.com")
    );
    assert_eq!(
        result.usage.login_method.as_deref(),
        Some("Browser session")
    );
    let cost = result.cost.as_ref().expect("monthly cost");
    assert_eq!(cost.balance, Some(81.7));
    assert!(
        (cost.used - 18.3).abs() < 1e-9,
        "used is the consumed part: {}",
        cost.used
    );
    assert_eq!(cost.currency_code, "USD");
    assert_eq!(cost.period, "Monthly credits");
    assert_eq!(cost.card_title_key, Some(LocaleKey::CreditsTitle));
    let billing = row(&result, "Billing account").unwrap();
    assert_eq!(billing.value(), "000000-AAAAAA-BBBBBB");
    assert_eq!(billing.section_title(), Some("Billing"));
    assert_eq!(
        row(&result, "Granted").unwrap().section_title(),
        Some("Billing")
    );
    assert_eq!(
        row(&result, "Granted").unwrap().value(),
        day(DateTime::from_timestamp(1_794_052_800, 0).unwrap())
    );
}

#[tokio::test]
async fn first_applied_account_wins_after_rpc_error_and_unapplied_account() {
    let mut server = Server::new_async().await;
    let escaped = r#""third\u0040example.com""#;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 200, &envelope(None), 1).await,
        page_mock(&mut server, 1, 200, &page("\"second@example.com\""), 1).await,
        rpc_mock(
            &mut server,
            1,
            200,
            &envelope(Some(payload(&[unapplied()]))),
            1,
        )
        .await,
        page_mock(&mut server, 2, 200, &page(escaped), 1).await,
        rpc_mock(
            &mut server,
            2,
            200,
            &envelope(Some(payload(&[applied()]))),
            1,
        )
        .await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(
        result.usage.account_email.as_deref(),
        Some("third@example.com")
    );
    assert_eq!(result.cost.as_ref().unwrap().balance, Some(81.7));
}

#[tokio::test]
async fn unapplied_credit_reports_status_and_stops_the_profile() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[other()]))), 1).await,
        page_mock(&mut server, 1, 200, &page("\"second@example.com\""), 1).await,
        rpc_mock(
            &mut server,
            1,
            200,
            &envelope(Some(payload(&[unapplied()]))),
            1,
        )
        .await,
        page_mock(&mut server, 2, 302, "", 1).await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!(result.cost.is_none());
    assert_eq!(
        result.usage.account_email.as_deref(),
        Some("second@example.com")
    );
    let primary = &result.usage.primary;
    assert!(primary.is_informational);
    assert!(primary.is_placeholder);
    assert!(primary.hidden_on_card);
    assert!(primary.description_is_detail);
    assert_eq!(primary.reset_description.as_deref(), Some("Not applied"));
    let status = row(&result, "Status").expect("status row");
    assert_eq!(status.section_title(), Some("Cloud credits"));
    assert_eq!(status.value(), "Not applied");
    assert_eq!(
        status.secondary_value(),
        Some("me.developers.google.com/benefits")
    );
}

#[tokio::test]
async fn granted_credit_without_remaining_amount_is_not_applied() {
    let mut server = Server::new_async().await;
    // Google sends the granted amount with a null remaining amount and an empty billing account.
    let billing = json!([["USD", 100], null, ""]);
    let benefit = credit(offer(Value::Null, billing));
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[benefit]))), 1).await,
        page_mock(&mut server, 1, 302, "", 1).await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!(result.cost.is_none());
    let primary = &result.usage.primary;
    assert!(primary.is_informational);
    assert!(primary.is_placeholder);
    assert!(primary.hidden_on_card);
    assert_eq!(primary.reset_description.as_deref(), Some("Not applied"));
    let status = row(&result, "Status").expect("status row");
    assert_eq!(status.value(), "Not applied");
    assert_eq!(
        status.secondary_value(),
        Some("me.developers.google.com/benefits")
    );
}

#[tokio::test]
async fn signed_in_without_a_credit_is_a_visible_error() {
    // An empty or null benefit list is no credit, not a parse failure, so the
    // walk reaches the next account (upstream `array(list ?? [])`).
    for benefits in [payload(&[other()]), "[]".to_owned(), "[null]".to_owned()] {
        let mut server = Server::new_async().await;
        let mocks = vec![
            page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
            rpc_mock(&mut server, 0, 200, &envelope(Some(benefits.clone())), 1).await,
            page_mock(&mut server, 1, 302, "", 1).await,
        ];
        let error = walk(&server).await.unwrap_err();
        for mock in &mocks {
            mock.assert_async().await;
        }
        assert_eq!(message(error), NO_CREDIT, "{benefits}");
    }
}

#[tokio::test]
async fn account_walk_is_capped_at_eight_accounts() {
    let mut server = Server::new_async().await;
    let mut mocks = Vec::new();
    for authuser in 0..8 {
        let email = format!("\"user{authuser}@example.com\"");
        mocks.push(page_mock(&mut server, authuser, 200, &page(&email), 1).await);
        mocks.push(
            rpc_mock(
                &mut server,
                authuser,
                200,
                &envelope(Some(payload(&[other()]))),
                1,
            )
            .await,
        );
    }
    mocks.push(page_mock(&mut server, 8, 200, &page("\"user8@example.com\""), 0).await);
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(message(error), NO_CREDIT);
}

#[tokio::test]
async fn repeated_email_stops_the_walk() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[other()]))), 1).await,
        page_mock(&mut server, 1, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            1,
            200,
            &envelope(Some(payload(&[applied()]))),
            0,
        )
        .await,
    ];
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(message(error), NO_CREDIT);
}

#[tokio::test]
async fn signed_out_sessions_are_rejected_so_the_next_browser_can_try() {
    let cases: Vec<(usize, &str)> = vec![(302, ""), (401, ""), (200, SIGNED_OUT)];
    for (status, body) in cases {
        let mut server = Server::new_async().await;
        let _page = page_mock(&mut server, 0, status, body, 1).await;
        let outcome = provider(&server).fetch_session(COOKIE).await.unwrap();
        assert!(
            matches!(outcome, SessionOutcome::Rejected),
            "status {status}"
        );
    }
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 403, "", 1).await,
    ];
    let outcome = provider(&server).fetch_session(COOKIE).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!(matches!(outcome, SessionOutcome::Rejected));
}

#[tokio::test]
async fn request_failures_keep_the_session() {
    let cases = [
        (429, true, RATE_LIMITED),
        (500, false, UNAVAILABLE),
        (400, false, UNAVAILABLE),
    ];
    for (status, on_page, expected) in cases {
        let mut server = Server::new_async().await;
        let mocks = if on_page {
            vec![page_mock(&mut server, 0, status, "", 1).await]
        } else {
            vec![
                page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
                rpc_mock(&mut server, 0, status, "", 1).await,
            ]
        };
        let error = walk(&server).await.unwrap_err();
        for mock in &mocks {
            mock.assert_async().await;
        }
        assert_eq!(message(error), expected, "status {status}");
    }
}

#[tokio::test]
async fn unrecognized_envelopes_fail_closed() {
    for body in ["\n\n18\n[[\"di\",42]]\n", ")]}'\n\n[not-json\n"] {
        let mut server = Server::new_async().await;
        let mocks = vec![
            page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
            rpc_mock(&mut server, 0, 200, body, 1).await,
        ];
        let error = walk(&server).await.unwrap_err();
        for mock in &mocks {
            mock.assert_async().await;
        }
        assert!(matches!(error, ProviderError::Parse(_)), "{body:?}");
    }
}

#[tokio::test]
async fn malformed_applied_credits_fail_closed() {
    let id = "billingAccounts/000000-AAAAAA-BBBBBB";
    let billings = [
        json!([["USD", "100"], ["USD", 87], id]),
        json!([["usd", 100], ["usd", 87], id]),
        json!([["USD", 0], ["USD", 0], id]),
        json!([["USD", 100], ["EUR", 90], id]),
        json!({"granted": 100}),
    ];
    for billing in billings {
        let mut server = Server::new_async().await;
        let benefit = credit(offer(json!([1_825_588_800, 0]), billing.clone()));
        let mocks = vec![
            page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
            rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[benefit]))), 1).await,
        ];
        let error = walk(&server).await.unwrap_err();
        for mock in &mocks {
            mock.assert_async().await;
        }
        assert!(matches!(error, ProviderError::Parse(_)), "{billing}");
    }
}

#[tokio::test]
async fn exhausted_grant_reports_full_usage() {
    let mut server = Server::new_async().await;
    let billing = json!([
        ["TRY", 4983, 710000000],
        ["TRY"],
        "billingAccounts/000000-AAAAAA-BBBBBB"
    ]);
    let benefit = credit(offer(Value::Null, billing));
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[benefit]))), 1).await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!((result.usage.primary.used_percent - 100.0).abs() < 1e-6);
    assert!(
        result
            .usage
            .primary
            .reset_description
            .as_deref()
            .unwrap()
            .ends_with(" left")
    );
    let cost = result.cost.as_ref().unwrap();
    assert_eq!(cost.balance, Some(0.0));
    assert_eq!(cost.currency_code, "TRY");
}

#[tokio::test]
async fn cookie_policy_fails_closed_without_a_browser_read() {
    let provider = GoogleDeveloperProvider::new();
    let off = FetchContext {
        source_mode: SourceMode::Cli,
        ..FetchContext::default()
    };
    assert_eq!(
        message(provider.fetch_usage(&off).await.unwrap_err()),
        COOKIES_OFF
    );

    // Google cookies are present, so a browser read would find a session.
    let store = FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "google.com",
        &[(".google.com", "SID", "synthetic-1")],
    );
    let empty = FetchContext {
        source_mode: SourceMode::Auto,
        manual_cookie_missing: true,
        ..FetchContext::default()
    };
    let error = provider.fetch_web(&empty, &store).await.unwrap_err();
    assert!(matches!(
        &error,
        ProviderError::BrowserSignInRequired { sign_in_url, .. } if sign_in_url == SIGN_IN_URL
    ));
    assert!(store.reads().is_empty(), "no browser may be read");
    assert_eq!(
        provider.manual_empty_cookie_policy(),
        ManualEmptyCookiePolicy::FailClosedWeb
    );
}

#[tokio::test]
async fn denied_account_after_a_signed_in_one_keeps_the_no_credit_result() {
    for status in [403, 401] {
        let mut server = Server::new_async().await;
        let mocks = vec![
            page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
            rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[other()]))), 1).await,
            page_mock(&mut server, 1, 200, &page("\"second@example.com\""), 1).await,
            rpc_mock(&mut server, 1, status, "", 1).await,
        ];
        let error = walk(&server).await.unwrap_err();
        for mock in &mocks {
            mock.assert_async().await;
        }
        assert_eq!(message(error), NO_CREDIT, "status {status}");
    }
}

#[tokio::test]
async fn denied_account_after_an_unapplied_one_keeps_the_status_row() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            0,
            200,
            &envelope(Some(payload(&[unapplied()]))),
            1,
        )
        .await,
        page_mock(&mut server, 1, 200, &page("\"second@example.com\""), 1).await,
        rpc_mock(&mut server, 1, 403, "", 1).await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(
        result.usage.account_email.as_deref(),
        Some("someone@example.com")
    );
    assert_eq!(
        row(&result, "Status").expect("status row").value(),
        "Not applied"
    );
}

#[tokio::test]
async fn monthly_renewals_sum_applied_grants_and_expire_the_spendable_balance() {
    let mut server = Server::new_async().await;
    // The used-up grant comes first and expires sooner. It adds neither balance
    // nor expiry, and its billing account still appears in the list.
    let spent = credit(offer(
        json!([1_825_588_800, 0]),
        json!([
            ["USD", 100],
            ["USD", 0],
            "billingAccounts/000000-AAAAAA-BBBBBB"
        ]),
    ));
    let renewal = credit(offer(
        json!([1_827_835_200, 0]),
        json!([
            ["USD", 100],
            ["USD", 57],
            "billingAccounts/000000-CCCCCC-DDDDDD"
        ]),
    ));
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            0,
            200,
            &envelope(Some(payload(&[spent, renewal]))),
            1,
        )
        .await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!((result.usage.primary.used_percent - 71.5).abs() < 1e-6);
    let expiry = day(DateTime::from_timestamp(1_827_835_200, 0).unwrap());
    let detail = format!("$57.00 of $200.00 left · Expires {expiry}");
    assert_eq!(
        result.usage.primary.reset_description.as_deref(),
        Some(detail.as_str())
    );
    let cost = result.cost.as_ref().expect("monthly cost");
    assert_eq!(cost.balance, Some(57.0));
    assert!((cost.used - 143.0).abs() < 1e-9, "used: {}", cost.used);
    assert_eq!(
        row(&result, "Billing account").unwrap().value(),
        "000000-AAAAAA-BBBBBB, 000000-CCCCCC-DDDDDD"
    );
}

#[tokio::test]
async fn expired_and_unapplied_grants_do_not_mask_or_add_to_spendable_credit() {
    let mut server = Server::new_async().await;
    // The unapplied grant and the expired grant come before the spendable one.
    let expired = credit(offer(
        json!([1, 0]),
        json!([
            ["USD", 100],
            ["USD", 90],
            "billingAccounts/000000-CCCCCC-DDDDDD"
        ]),
    ));
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            0,
            200,
            &envelope(Some(payload(&[unapplied(), expired, applied()]))),
            1,
        )
        .await,
    ];
    let result = walk(&server).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!((result.usage.primary.used_percent - 18.3).abs() < 1e-6);
    assert!(!result.usage.primary.is_informational);
    assert_eq!(result.cost.as_ref().unwrap().balance, Some(81.7));
    assert!(row(&result, "Status").is_none());
    assert_eq!(
        row(&result, "Billing account").unwrap().value(),
        "000000-AAAAAA-BBBBBB"
    );
}

#[tokio::test]
async fn lapsed_grants_keep_the_no_credit_error_and_hide_the_status_row() {
    // Account 0 holds an unapplied grant. Account 1 holds only an expired one,
    // so the walk ends with no spendable credit and no "Not applied" status.
    let expired = credit(offer(json!([1, 0]), applied_billing()));
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            0,
            200,
            &envelope(Some(payload(&[unapplied()]))),
            1,
        )
        .await,
        page_mock(&mut server, 1, 200, &page("\"second@example.com\""), 1).await,
        rpc_mock(&mut server, 1, 200, &envelope(Some(payload(&[expired]))), 1).await,
        page_mock(&mut server, 2, 302, "", 1).await,
    ];
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(message(error), NO_CREDIT);
}

#[tokio::test]
async fn grants_in_different_currencies_fail_closed() {
    let mut server = Server::new_async().await;
    let eur = credit(offer(
        json!([1_825_588_800, 0]),
        json!([
            ["EUR", 90],
            ["EUR", 10],
            "billingAccounts/000000-AAAAAA-BBBBBB"
        ]),
    ));
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(
            &mut server,
            0,
            200,
            &envelope(Some(payload(&[applied(), eur]))),
            1,
        )
        .await,
    ];
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!(matches!(error, ProviderError::Parse(_)));
}

#[tokio::test]
async fn drifted_benefit_shapes_fail_closed() {
    let string_offer = json!([19, 2, null, null, null, null, null, null, [1], "drift"]);
    let payloads = [
        payload(&[string_offer]),
        payload(&[other(), json!("drift")]),
        json!([["drift"]]).to_string(),
        json!({"benefits": []}).to_string(),
        json!("drift").to_string(),
    ];
    for payload_text in payloads {
        let mut server = Server::new_async().await;
        let mocks = vec![
            page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
            rpc_mock(
                &mut server,
                0,
                200,
                &envelope(Some(payload_text.clone())),
                1,
            )
            .await,
        ];
        let error = walk(&server).await.unwrap_err();
        for mock in &mocks {
            mock.assert_async().await;
        }
        assert!(matches!(error, ProviderError::Parse(_)), "{payload_text}");
    }
}

#[tokio::test]
async fn fetch_web_moves_past_a_signed_out_profile() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock_with(&mut server, "SID=synthetic-1", 0, 302, "", 1).await,
        page_mock_with(&mut server, "SID=synthetic-2", 0, 200, &page(SOMEONE), 1).await,
        rpc_mock_with(
            &mut server,
            "SID=synthetic-2",
            0,
            200,
            &envelope(Some(payload(&[applied()]))),
            1,
        )
        .await,
    ];
    let store = two_browser_store("synthetic-1", "synthetic-2");
    let result = fetch_web_with(&server, &store).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(result.cost.as_ref().unwrap().balance, Some(81.7));
    assert_eq!(store.reads().len(), 2);
}

#[tokio::test]
async fn fetch_web_reports_expired_only_after_every_profile_is_rejected() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock_with(&mut server, "SID=synthetic-1", 0, 302, "", 1).await,
        page_mock_with(&mut server, "SID=synthetic-2", 0, 401, "", 1).await,
    ];
    let store = two_browser_store("synthetic-1", "synthetic-2");
    let subject = provider(&server);
    let error = subject
        .fetch_web(&FetchContext::default(), &store)
        .await
        .unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!(matches!(
        subject.error_state_kind(&error),
        ProviderStateKind::ExpiredSession
    ));
    assert_eq!(message(error), SESSION_EXPIRED);
    assert_eq!(store.reads().len(), 2);
}

#[tokio::test]
async fn fetch_web_stops_at_the_first_profile_with_no_credit() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock_with(&mut server, "SID=synthetic-1", 0, 200, &page(SOMEONE), 1).await,
        rpc_mock_with(
            &mut server,
            "SID=synthetic-1",
            0,
            200,
            &envelope(Some(payload(&[other()]))),
            1,
        )
        .await,
        page_mock_with(&mut server, "SID=synthetic-1", 1, 302, "", 1).await,
        page_mock_with(&mut server, "SID=synthetic-2", 0, 200, &page(SOMEONE), 0).await,
    ];
    let store = two_browser_store("synthetic-1", "synthetic-2");
    let error = fetch_web_with(&server, &store).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(message(error), NO_CREDIT);
    assert_eq!(store.reads().len(), 1);
}

#[tokio::test]
async fn missing_email_on_a_later_account_ends_the_walk() {
    let mut server = Server::new_async().await;
    let no_email =
        r#"<html><script>WIZ_global_data = {"SNlM0e":"fixture-at-token:+/="};</script></html>"#;
    let mocks = vec![
        page_mock(&mut server, 0, 200, &page(SOMEONE), 1).await,
        rpc_mock(&mut server, 0, 200, &envelope(Some(payload(&[other()]))), 1).await,
        page_mock(&mut server, 1, 200, no_email, 1).await,
    ];
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(message(error), NO_CREDIT);
}

#[tokio::test]
async fn undecodable_page_literal_is_a_parse_failure() {
    let mut server = Server::new_async().await;
    let html = r#"<html>"SNlM0e":"bad\q","oPEP7c":"someone@example.com"</html>"#;
    let mocks = vec![page_mock(&mut server, 0, 200, html, 1).await];
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert!(matches!(error, ProviderError::Parse(_)), "{error:?}");
}

#[tokio::test]
async fn unclosed_page_marker_is_signed_out() {
    let mut server = Server::new_async().await;
    // The oPEP7c literal never closes, so the page has no usable email and the
    // account counts as signed out, not as a parse failure.
    let html = r#"<html><script>WIZ_global_data = {"SNlM0e":"fixture-at-token:+/=","oPEP7c":"someone@example.com</script></html>"#;
    let mocks = vec![page_mock(&mut server, 0, 200, html, 1).await];
    let error = walk(&server).await.unwrap_err();
    for mock in &mocks {
        mock.assert_async().await;
    }
    assert_eq!(message(error), SESSION_EXPIRED);
}

/// The CLI's populate step must not reach a browser for Google Developer when
/// the cookie source is Off or Manual with no saved cookie (fail-closed policy).
#[test]
fn cli_off_or_empty_manual_source_never_reaches_a_browser_read() {
    for source in ["off", "manual"] {
        let mut settings = crate::settings::Settings::default();
        settings.set_cookie_source(ProviderId::GoogleDeveloper, source);
        let mut ctx = FetchContext {
            source_mode: SourceMode::Auto,
            ..FetchContext::default()
        };
        crate::cli::fetch_context::populate_saved_cookie(
            ProviderId::GoogleDeveloper,
            &settings,
            crate::settings::ManualCookies::default,
            &mut ctx,
        );
        assert!(ctx.manual_cookie_header.is_none(), "{source}");
        assert!(ctx.manual_cookie_missing, "{source} must fail closed");
    }
}

/// Automatic is the CLI default and, like the app, may read browser cookies,
/// so the fail-closed gate must not trip for it.
#[test]
fn cli_automatic_source_leaves_the_browser_read_allowed() {
    let mut settings = crate::settings::Settings::default();
    settings.set_cookie_source(ProviderId::GoogleDeveloper, "auto");
    let mut ctx = FetchContext {
        source_mode: SourceMode::Auto,
        ..FetchContext::default()
    };
    crate::cli::fetch_context::populate_saved_cookie(
        ProviderId::GoogleDeveloper,
        &settings,
        crate::settings::ManualCookies::default,
        &mut ctx,
    );
    assert!(ctx.manual_cookie_header.is_none());
    assert!(!ctx.manual_cookie_missing, "Automatic may read browsers");
}

fn single_browser_store(cookie: &'static str) -> FakeCookieStore {
    FakeCookieStore::default().host_cookies(
        BrowserType::Chrome,
        "google.com",
        &[(".google.com", "SID", cookie)],
    )
}

#[tokio::test]
async fn brief_cli_prints_the_unapplied_credit_without_unavailable() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock_with(&mut server, "SID=synthetic-1", 0, 200, &page(SOMEONE), 1).await,
        rpc_mock_with(
            &mut server,
            "SID=synthetic-1",
            0,
            200,
            &envelope(Some(payload(&[unapplied()]))),
            1,
        )
        .await,
    ];
    let mut mocks = mocks;
    mocks.push(page_mock_with(&mut server, "SID=synthetic-1", 1, 302, "", 1).await);
    let store = single_browser_store("synthetic-1");
    let result = fetch_web_with(&server, &store).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    let brief = crate::cli::usage::render_brief_text(ProviderId::GoogleDeveloper, &result);
    assert_eq!(
        brief,
        "Google Developer Program: Cloud credits Not applied, resets n/a, Browser session"
    );
    assert!(!brief.contains("unavailable"), "{brief}");
}

#[tokio::test]
async fn brief_cli_applied_credit_has_no_unavailable() {
    let mut server = Server::new_async().await;
    let mocks = vec![
        page_mock_with(&mut server, "SID=synthetic-1", 0, 200, &page(SOMEONE), 1).await,
        rpc_mock_with(
            &mut server,
            "SID=synthetic-1",
            0,
            200,
            &envelope(Some(payload(&[applied()]))),
            1,
        )
        .await,
    ];
    let store = single_browser_store("synthetic-1");
    let result = fetch_web_with(&server, &store).await.unwrap();
    for mock in &mocks {
        mock.assert_async().await;
    }
    let brief = crate::cli::usage::render_brief_text(ProviderId::GoogleDeveloper, &result);
    assert_eq!(
        brief,
        "Google Developer Program: Cloud credits 18%, resets n/a, Browser session"
    );
    assert!(!brief.contains("unavailable"), "{brief}");
}

#[test]
fn billing_ids_past_the_row_limit_keep_the_leading_ids() {
    let ids: Vec<String> = (0..24).map(|i| format!("0123456789ABCDEF{i:04}")).collect();
    let joined = super::bounded_billing_ids(&ids);
    assert!(joined.chars().count() <= 512, "{}", joined.len());
    assert!(joined.starts_with(&ids[0]));
    assert!(!joined.ends_with(", "));
    assert_eq!(joined.split(", ").count(), 23);
    assert_eq!(
        super::bounded_billing_ids(&ids[..2]),
        format!("{}, {}", ids[0], ids[1])
    );
}
