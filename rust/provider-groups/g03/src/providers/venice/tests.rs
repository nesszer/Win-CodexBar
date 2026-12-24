use super::*;

fn web_claims() -> serde_json::Map<String, Value> {
    serde_json::from_value(serde_json::json!({
        "exp": 1_900_000_000,
        "userType": "paid",
        "bundledCredits": 80,
        "veniceCredits": 120,
        "bundledCreditsUsage": {
            "usedThisCycle": 12,
            "monthlyRefillCredits": 100,
            "availableCredits": 88,
            "tierCap": 200,
            "nextRefillAt": 1_900_000_000_000i64
        }
    }))
    .unwrap()
}

#[test]
fn venice_snapshot_uses_diem_allocation() {
    let snapshot = snapshot_from_balance(&VeniceBalanceResponse {
        can_consume: true,
        consumption_currency: Some("DIEM".into()),
        balances: VeniceBalances {
            diem: Some(25.0),
            usd: None,
        },
        diem_epoch_allocation: Some(100.0),
    });
    assert_eq!(snapshot.primary.used_percent, 75.0);
}

fn balance_snapshot(body: &str) -> UsageSnapshot {
    snapshot_from_balance(&serde_json::from_str(body).unwrap())
}

#[test]
fn blocked_api_calls_keep_the_known_balance_as_a_detail() {
    let cases = [
        (
            r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"diem":null,"usd":100.0},"diemEpochAllocation":null}"#,
            "$100.00",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"diem":null,"usd":0.09549}}"#,
            "$0.10",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"usd":0.09549,"diem":3},"diemEpochAllocation":100}"#,
            "$0.10",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"usd":-0.25,"diem":3},"diemEpochAllocation":100}"#,
            "-$0.25",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"DIEM","balances":{"usd":0.5,"diem":0},"diemEpochAllocation":100}"#,
            "DIEM 0.00",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"DIEM","balances":{"usd":0.5,"diem":-2},"diemEpochAllocation":100}"#,
            "DIEM -2.00",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"DIEM","balances":{"usd":0.5,"diem":null},"diemEpochAllocation":100}"#,
            "$0.50",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"usd":null,"diem":3},"diemEpochAllocation":100}"#,
            "DIEM 3.00",
        ),
        (
            r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"usd":null,"diem":null},"diemEpochAllocation":100}"#,
            "Balance unavailable for API calls",
        ),
    ];
    for (body, expected) in cases {
        let primary = balance_snapshot(body).primary;
        assert_eq!(primary.used_percent, 100.0, "{body}");
        assert_eq!(
            primary.reset_description.as_deref(),
            Some(expected),
            "{body}"
        );
        assert!(primary.description_is_detail, "{body}");
    }
}

#[test]
fn consumable_balance_text_is_a_detail_not_reset_wording() {
    let primary = balance_snapshot(
        r#"{"canConsume":true,"consumptionCurrency":"USD","balances":{"diem":null,"usd":25.75},"diemEpochAllocation":null}"#,
    )
    .primary;
    assert_eq!(primary.used_percent, 0.0);
    assert_eq!(
        primary.reset_description.as_deref(),
        Some("$25.75 USD remaining")
    );
    assert!(primary.description_is_detail);
}

fn legacy(value: &str) -> Option<VeniceSessionCredential> {
    Some(VeniceSessionCredential::Legacy(value.to_string()))
}

fn clerk(value: &str) -> Option<VeniceSessionCredential> {
    Some(VeniceSessionCredential::Clerk(value.to_string()))
}

fn browser_cookie(name: &str, domain: &str) -> crate::browser::cookies::Cookie {
    crate::browser::cookies::Cookie {
        name: name.to_string(),
        value: "synthetic-session".to_string(),
        domain: domain.to_string(),
        path: "/".to_string(),
        expires: None,
        is_secure: true,
        is_http_only: false,
    }
}

#[test]
fn session_cookie_prefers_exact_and_reassembles_contiguous_chunks() {
    assert_eq!(
        session_credential_from_header(
            "other=x; __venice-auth.session-token.0=ab; __venice-auth.session-token.1=cd"
        ),
        legacy("abcd")
    );
    assert_eq!(
        session_credential_from_header(
            "__venice-auth.session-token.0=ab; __venice-auth.session-token.2=cd"
        ),
        None
    );
    assert_eq!(
        session_credential_from_header(
            "__venice-auth.session-token=exact; __venice-auth.session-token.0=chunk"
        ),
        legacy("exact")
    );
    assert_eq!(
        session_credential_from_header("__venice-auth.session-token.0=a\nsecret"),
        None
    );
    assert_eq!(
        session_credential_from_header(
            "__venice-auth.session-token=one; __venice-auth.session-token=two"
        ),
        None
    );
    assert_eq!(
        session_credential_from_header("__venice-auth.session-token.not-a-chunk=value"),
        None
    );
    assert_eq!(
        session_credential_from_header("Cookie: __session=pasted; other=x"),
        clerk("pasted")
    );
    assert_eq!(
        session_credential_from_header("cookie: __venice-auth.session-token=legacy"),
        legacy("legacy")
    );
    let oversized = format!(
        "__venice-auth.session-token={}",
        "x".repeat(MAX_VENICE_COOKIE_VALUE_LEN + 1)
    );
    assert_eq!(session_credential_from_header(&oversized), None);
}

#[test]
fn clerk_session_family_is_accepted_and_sent_only_as_bearer() {
    for name in ["__session", "__session_synthetic"] {
        assert!(is_clerk_session_cookie_name(name));
        let raw = format!(
            "__client_uat=123; {name}=synthetic-session; __client=private; clerk_active_synthetic=1"
        );
        let credential = session_credential_from_header(&raw).unwrap();
        assert_eq!(
            credential,
            VeniceSessionCredential::Clerk("synthetic-session".into())
        );

        let client = Client::new();
        let request = credential
            .apply(client.get(VENICE_SESSION_URL))
            .header("Accept", "application/json")
            .build()
            .unwrap();
        assert_eq!(request.method(), reqwest::Method::GET);
        assert_eq!(request.url().as_str(), VENICE_SESSION_URL);
        assert_eq!(
            request.headers().get("Authorization").unwrap(),
            "Bearer synthetic-session"
        );
        assert!(request.headers().get("Cookie").is_none());
    }
}

#[test]
fn legacy_session_is_sent_as_cookie_without_authorization() {
    let client = Client::new();
    let request = legacy("legacy")
        .unwrap()
        .apply(client.get(VENICE_SESSION_URL))
        .build()
        .unwrap();
    assert_eq!(
        request.headers().get("Cookie").unwrap(),
        "__venice-auth.session-token=legacy"
    );
    assert!(request.headers().get("Authorization").is_none());
}

#[test]
fn legacy_session_retains_priority_over_clerk_including_numbered_chunks() {
    assert_eq!(
        session_credential_from_header("__session=clerk; __venice-auth.session-token=legacy"),
        legacy("legacy")
    );
    assert_eq!(
        session_credential_from_header(
            "__session=clerk; __venice-auth.session-token.1=b; __venice-auth.session-token.0=a"
        ),
        legacy("ab")
    );
    assert_eq!(
        session_credential_from_header("__session_synthetic=secondary; __session=primary"),
        clerk("primary")
    );
    assert_eq!(
        session_credential_from_header("__session=primary; __session_synthetic=secondary"),
        clerk("primary")
    );
    assert_eq!(
        session_credential_from_header("__session_a=first; __session_b=second"),
        clerk("first")
    );
    // A repeated `__session` keeps the last value, as upstream does.
    assert_eq!(
        session_credential_from_header("__session=stale; __session=fresh"),
        clerk("fresh")
    );
    // A partial legacy chunk set cannot be reassembled, so Clerk is used.
    assert_eq!(
        session_credential_from_header("__venice-auth.session-token.1=b; __session=clerk"),
        clerk("clerk")
    );
}

#[test]
fn browser_session_cookies_are_restricted_to_the_exact_venice_site() {
    for (domain, accepted) in [
        ("venice.ai", true),
        (".venice.ai", true),
        (".Venice.AI", true),
        ("clerk.venice.ai", false),
        (".clerk.venice.ai", false),
        ("outerface.venice.ai", false),
        ("notvenice.ai", false),
    ] {
        let cookies = [browser_cookie("__session", domain)];
        assert_eq!(
            session_credential_from_browser_cookies(&cookies),
            accepted.then(|| VeniceSessionCredential::Clerk("synthetic-session".into())),
            "{domain}"
        );
    }
    let cookies = [
        browser_cookie("__client", "clerk.venice.ai"),
        browser_cookie("__session", "clerk.venice.ai"),
        browser_cookie("__venice-auth.session-token", "venice.ai"),
    ];
    assert_eq!(
        session_credential_from_browser_cookies(&cookies),
        legacy("synthetic-session")
    );
}

#[test]
fn non_session_clerk_and_authjs_cookies_cannot_authenticate() {
    for name in [
        "__client",
        "__client_uat",
        "__client_uat_synthetic",
        "clerk_active_synthetic",
        "__session_",
        "__sessionevil",
        "__Host-authjs.csrf-token",
        "__Secure-authjs.callback-url",
    ] {
        assert!(!is_clerk_session_cookie_name(name), "{name}");
        assert_eq!(
            session_credential_from_header(&format!("{name}=synthetic")),
            None,
            "{name}"
        );
    }
}

#[test]
fn recovery_messages_explain_active_tab_and_missing_cookie_names() {
    let missing = VENICE_MISSING_CREDENTIALS_MESSAGE;
    assert!(missing.contains("__session"));
    assert!(missing.contains("__venice-auth.session-token"));
    assert!(VENICE_INVALID_SESSION_MESSAGE.contains("tab"));

    let provider = VeniceProvider::new();
    assert_eq!(
        provider.error_state_kind(&ProviderError::Other(missing.into())),
        crate::core::ProviderStateKind::NeedsAuthentication
    );
    assert_eq!(
        provider.error_state_kind(&invalid_session_error()),
        crate::core::ProviderStateKind::ExpiredSession
    );
    assert_eq!(
        provider.error_state_kind(&ProviderError::Other("other".into())),
        crate::core::ProviderStateKind::Unknown
    );
}

#[test]
fn web_claims_produce_display_details_without_quota_math() {
    let result = snapshot_from_web_claims(
        &web_claims(),
        DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap(),
    )
    .unwrap();

    assert!(result.usage.primary.is_informational);
    let details: Vec<_> = result.display_details().iter().collect();
    assert_eq!(details.len(), 6);
    assert_eq!(details[0].value(), "88");
    assert_eq!(
        details[2].progress().map(|progress| progress.total()),
        Some(100.0)
    );
}

#[test]
fn epoch_value_accepts_seconds_milliseconds_and_rejects_outliers() {
    let seconds = serde_json::json!(1_900_000_000u64);
    let millis = serde_json::json!(1_900_000_000_000i64);
    assert_eq!(
        epoch_value_to_datetime(Some(&seconds)),
        DateTime::<Utc>::from_timestamp(1_900_000_000, 0)
    );
    assert_eq!(
        epoch_value_to_datetime(Some(&millis)),
        DateTime::<Utc>::from_timestamp(1_900_000_000, 0)
    );
    assert_eq!(epoch_value_to_datetime(None), None);
    assert_eq!(epoch_value_to_datetime(Some(&serde_json::json!(42))), None);
    assert_eq!(
        epoch_value_to_datetime(Some(&serde_json::json!("1900000000"))),
        DateTime::<Utc>::from_timestamp(1_900_000_000, 0)
    );
}

#[test]
fn web_claims_reject_expired_anonymous_and_missing_usage() {
    let now = DateTime::<Utc>::from_timestamp(1_900_000_000, 0).unwrap();
    let mut expired = web_claims();
    expired.insert("exp".into(), Value::from(1_800_000_000));
    let expired_error = snapshot_from_web_claims(&expired, now)
        .unwrap_err()
        .into_provider_error();
    assert!(matches!(
        expired_error,
        ProviderError::Other(message) if message == VENICE_INVALID_SESSION_MESSAGE
    ));

    let mut anonymous = web_claims();
    anonymous.insert("userType".into(), Value::from("anonymous"));
    let anonymous_error = snapshot_from_web_claims(&anonymous, now)
        .unwrap_err()
        .into_provider_error();
    assert!(matches!(anonymous_error, ProviderError::AuthRequired));

    let mut missing = web_claims();
    missing.remove("bundledCreditsUsage");
    let missing_error = snapshot_from_web_claims(&missing, now)
        .unwrap_err()
        .into_provider_error();
    assert!(matches!(missing_error, ProviderError::Parse(_)));
}

fn test_candidates() -> Vec<(
    crate::browser::detection::BrowserType,
    VeniceSessionCredential,
)> {
    use crate::browser::detection::BrowserType;

    vec![
        (
            BrowserType::Chrome,
            VeniceSessionCredential::Clerk("first".into()),
        ),
        (
            BrowserType::Edge,
            VeniceSessionCredential::Legacy("second".into()),
        ),
    ]
}

fn credential_value(credential: &VeniceSessionCredential) -> &str {
    match credential {
        VeniceSessionCredential::Legacy(value) | VeniceSessionCredential::Clerk(value) => value,
    }
}

fn test_result(source: &str) -> ProviderFetchResult {
    ProviderFetchResult::new(
        UsageSnapshot::new(RateWindow::informational("synthetic")),
        source,
    )
}

#[tokio::test]
async fn unusable_browser_sessions_fall_through_to_the_next_candidate() {
    use std::cell::RefCell;

    let failures = [
        VeniceWebFailure::InvalidSession,
        VeniceWebFailure::Anonymous,
        VeniceWebFailure::MissingQuota(ProviderError::Parse("missing quota".into())),
    ];
    for failure in failures {
        let calls = RefCell::new(Vec::new());
        let first_failure = RefCell::new(Some(failure));
        let result = fetch_web_sessions(test_candidates(), |credential| {
            let value = credential_value(&credential).to_string();
            calls.borrow_mut().push(value.clone());
            let outcome = if value == "first" {
                Err(first_failure.borrow_mut().take().unwrap())
            } else {
                Ok(test_result("second"))
            };
            async move { outcome }
        })
        .await;

        assert_eq!(*calls.borrow(), ["first", "second"]);
        assert_eq!(result.unwrap().source_label, "second");
    }
}

#[tokio::test]
async fn other_browser_failures_stop_without_trying_the_next_candidate() {
    use std::cell::RefCell;

    let cases = [
        (false, "network failure"),
        (true, "JWT parse failure"),
        (
            false,
            "Venice web session returned status 500 Internal Server Error",
        ),
    ];
    for (parse, message) in cases {
        let calls = RefCell::new(Vec::new());
        let (failure, expected) = if parse {
            (
                VeniceWebFailure::Other(ProviderError::Parse(message.into())),
                ProviderError::Parse(message.into()),
            )
        } else {
            (
                VeniceWebFailure::Other(ProviderError::Other(message.into())),
                ProviderError::Other(message.into()),
            )
        };
        let actual = RefCell::new(Some(failure));
        let result = fetch_web_sessions(test_candidates(), |credential| {
            calls
                .borrow_mut()
                .push(credential_value(&credential).to_string());
            let failure = actual.borrow_mut().take().unwrap();
            async move { Err(failure) }
        })
        .await;

        assert_eq!(calls.borrow().as_slice(), ["first"]);
        match (result.unwrap_err(), expected) {
            (ProviderError::Other(actual), ProviderError::Other(expected))
            | (ProviderError::Parse(actual), ProviderError::Parse(expected)) => {
                assert_eq!(actual, expected);
            }
            errors => panic!("unexpected errors: {errors:?}"),
        }
    }
}

#[tokio::test]
async fn all_unusable_candidates_return_the_last_error() {
    let result = fetch_web_sessions(test_candidates(), |credential| async move {
        let failure = if credential_value(&credential) == "first" {
            VeniceWebFailure::InvalidSession
        } else {
            VeniceWebFailure::MissingQuota(ProviderError::Parse("last quota error".into()))
        };
        Err(failure)
    })
    .await;

    assert!(matches!(
        result,
        Err(ProviderError::Parse(message)) if message == "last quota error"
    ));
}

#[tokio::test]
async fn empty_browser_candidates_return_missing_credentials() {
    let result = fetch_web_sessions(Vec::new(), |_| async {
        panic!("the loader must not run for an empty candidate list")
    })
    .await;

    assert!(matches!(
        result,
        Err(ProviderError::Other(message)) if message == VENICE_MISSING_CREDENTIALS_MESSAGE
    ));
}

#[tokio::test]
async fn browser_candidates_without_session_credentials_are_skipped_in_order() {
    use crate::browser::detection::BrowserType;
    use std::cell::RefCell;

    let mut edge_cookie = browser_cookie("__session", "venice.ai");
    edge_cookie.value = "edge-session".into();
    let mut firefox_cookie = browser_cookie(VENICE_SESSION_COOKIE, "venice.ai");
    firefox_cookie.value = "firefox-session".into();
    let credentials = browser_session_candidates(vec![
        (
            BrowserType::Chrome,
            vec![browser_cookie("__client", "venice.ai")],
        ),
        (BrowserType::Edge, vec![edge_cookie]),
        (BrowserType::Firefox, vec![firefox_cookie]),
    ]);
    assert_eq!(
        credentials
            .iter()
            .map(|(browser, _)| *browser)
            .collect::<Vec<_>>(),
        [BrowserType::Edge, BrowserType::Firefox]
    );
    assert_eq!(
        credentials
            .iter()
            .map(|(_, credential)| credential_value(credential))
            .collect::<Vec<_>>(),
        ["edge-session", "firefox-session"]
    );

    let calls = RefCell::new(0);
    let result = fetch_web_sessions(credentials, |_| {
        *calls.borrow_mut() += 1;
        async { Err(VeniceWebFailure::InvalidSession) }
    })
    .await;
    assert_eq!(*calls.borrow(), 2);
    assert!(
        matches!(result, Err(ProviderError::Other(message)) if message == VENICE_INVALID_SESSION_MESSAGE)
    );

    let no_credentials = browser_session_candidates(vec![(
        BrowserType::Chrome,
        vec![browser_cookie("__client", "venice.ai")],
    )]);
    let called = RefCell::new(false);
    let result = fetch_web_sessions(no_credentials, |_| {
        *called.borrow_mut() = true;
        async { Err(VeniceWebFailure::InvalidSession) }
    })
    .await;
    assert!(!*called.borrow());
    assert!(
        matches!(result, Err(ProviderError::Other(message)) if message == VENICE_MISSING_CREDENTIALS_MESSAGE)
    );
}

#[test]
fn session_body_without_a_usable_token_is_invalid_credentials() {
    for body in [
        r#"{}"#,
        r#"{"token":null}"#,
        r#"{"token":""}"#,
        r#"{"token":"   "}"#,
        r#"{"token":42}"#,
        r#"{"token":{"jwt":"x"}}"#,
    ] {
        assert_eq!(
            session_token_from_body(body.as_bytes()),
            Err(SessionTokenError::Invalid),
            "{body}"
        );
    }
}

#[test]
fn session_body_that_is_not_an_object_is_malformed() {
    for body in ["", "not json", "[]", "\"token\"", "null"] {
        assert!(
            matches!(
                session_token_from_body(body.as_bytes()),
                Err(SessionTokenError::Malformed(_))
            ),
            "{body}"
        );
    }
}

#[test]
fn session_body_with_a_token_returns_it() {
    assert_eq!(
        session_token_from_body(br#"{"token":"a.b.c","extra":1}"#),
        Ok("a.b.c".to_string())
    );
}

fn session_body_for(claims: &serde_json::Map<String, Value>) -> Vec<u8> {
    use base64::Engine as _;
    let payload = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(serde_json::to_vec(claims).unwrap());
    serde_json::to_vec(&serde_json::json!({ "token": format!("eyJhbGciOiJub25lIn0.{payload}.") }))
        .unwrap()
}

fn session_now() -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(1_800_000_000, 0).unwrap()
}

#[test]
fn session_body_without_a_token_is_an_invalid_session_not_a_parse_error() {
    for body in [br#"{}"#.as_slice(), br#"{"token":null}"#, br#"{"token":7}"#] {
        let error = snapshot_from_session_body(body, session_now()).unwrap_err();
        assert!(matches!(error, VeniceWebFailure::InvalidSession));
        assert!(matches!(
            error.into_provider_error(),
            ProviderError::Other(message) if message == VENICE_INVALID_SESSION_MESSAGE
        ));
    }
    let malformed = snapshot_from_session_body(b"[]", session_now()).unwrap_err();
    assert!(matches!(
        malformed,
        VeniceWebFailure::Other(ProviderError::Parse(_))
    ));
    let not_jwt = snapshot_from_session_body(br#"{"token":"opaque"}"#, session_now()).unwrap_err();
    assert!(matches!(
        not_jwt,
        VeniceWebFailure::Other(ProviderError::Parse(_))
    ));
}

#[tokio::test]
async fn empty_session_reply_falls_through_to_the_next_browser() {
    use std::cell::RefCell;

    let live = session_body_for(&web_claims());
    for stale in [br#"{}"#.to_vec(), br#"{"token":null}"#.to_vec()] {
        let calls = RefCell::new(Vec::new());
        let result = fetch_web_sessions(test_candidates(), |credential| {
            let value = credential_value(&credential).to_string();
            calls.borrow_mut().push(value.clone());
            let body = if value == "first" {
                stale.clone()
            } else {
                live.clone()
            };
            async move { snapshot_from_session_body(&body, session_now()) }
        })
        .await;

        assert_eq!(*calls.borrow(), ["first", "second"]);
        assert!(result.is_ok());
    }
}

#[tokio::test]
async fn empty_session_reply_on_the_last_browser_reports_an_expired_session() {
    let result = fetch_web_sessions(test_candidates(), |_| async {
        snapshot_from_session_body(br#"{"token":null}"#, session_now())
    })
    .await;
    assert!(matches!(
        result,
        Err(ProviderError::Other(message)) if message == VENICE_INVALID_SESSION_MESSAGE
    ));
}

#[test]
fn anonymous_user_types_match_upstream_case_insensitively() {
    for value in [
        "anonymous",
        "ANON",
        "Guest",
        "unauthenticated",
        "Logged_Out",
    ] {
        assert!(is_anonymous_user_type(value), "{value}");
    }
    for value in ["paid", "free", "user", "", "anonymous2"] {
        assert!(!is_anonymous_user_type(value), "{value}");
    }

    for value in ["guest", "anon", "unauthenticated", "logged_out"] {
        let mut claims = web_claims();
        claims.insert("userType".into(), Value::from(value));
        let error = snapshot_from_web_claims(&claims, session_now()).unwrap_err();
        assert!(matches!(error, VeniceWebFailure::Anonymous), "{value}");
        assert!(matches!(
            error.into_provider_error(),
            ProviderError::AuthRequired
        ));
    }
}

#[tokio::test]
async fn guest_session_with_quota_claims_falls_through_to_the_next_browser() {
    use std::cell::RefCell;

    let mut guest_claims = web_claims();
    guest_claims.insert("userType".into(), Value::from("guest"));
    let guest = session_body_for(&guest_claims);
    let live = session_body_for(&web_claims());
    let calls = RefCell::new(Vec::new());
    let result = fetch_web_sessions(test_candidates(), |credential| {
        let value = credential_value(&credential).to_string();
        calls.borrow_mut().push(value.clone());
        let body = if value == "first" {
            guest.clone()
        } else {
            live.clone()
        };
        async move { snapshot_from_session_body(&body, session_now()) }
    })
    .await;
    assert_eq!(*calls.borrow(), ["first", "second"]);
    assert!(result.is_ok());

    let only_guest = fetch_web_sessions(test_candidates(), |_| async {
        snapshot_from_session_body(&guest, session_now())
    })
    .await;
    assert!(matches!(only_guest, Err(ProviderError::AuthRequired)));
}

fn rate_limits_balance(
    status: reqwest::StatusCode,
    body: &str,
) -> Result<VeniceBalanceResponse, ProviderError> {
    balance_from_rate_limits(status, body.as_bytes())
}

#[test]
fn inference_key_fallback_infers_diem_while_diem_is_positive() {
    let balance = rate_limits_balance(
        reqwest::StatusCode::OK,
        r#"{"data":{"accessPermitted":true,"balances":{"DIEM":25.0,"USD":3.0}}}"#,
    )
    .expect("inference-key rate limits should parse");
    assert!(balance.can_consume);
    assert_eq!(balance.consumption_currency.as_deref(), Some("DIEM"));
    let primary = snapshot_from_balance(&balance).primary;
    assert_eq!(primary.used_percent, 0.0);
    assert_eq!(
        primary.reset_description.as_deref(),
        Some("DIEM 25.00 remaining")
    );
}

#[test]
fn inference_key_fallback_infers_usd_when_diem_is_zero_or_missing() {
    let cases = [
        (
            r#"{"data":{"accessPermitted":true,"balances":{"DIEM":0,"USD":3.5}}}"#,
            "$3.50 USD remaining",
        ),
        (
            r#"{"data":{"accessPermitted":true,"balances":{"DIEM":null,"USD":3.5}}}"#,
            "$3.50 USD remaining",
        ),
    ];
    for (body, expected) in cases {
        let balance = rate_limits_balance(reqwest::StatusCode::OK, body)
            .expect("inference-key rate limits should parse");
        assert_eq!(
            balance.consumption_currency.as_deref(),
            Some("USD"),
            "{body}"
        );
        let primary = snapshot_from_balance(&balance).primary;
        assert_eq!(
            primary.reset_description.as_deref(),
            Some(expected),
            "{body}"
        );
    }
}

#[test]
fn inference_key_fallback_with_negative_usd_keeps_usd_and_blocks_calls() {
    let balance = rate_limits_balance(
        reqwest::StatusCode::OK,
        r#"{"data":{"accessPermitted":false,"balances":{"DIEM":0,"USD":-0.25}}}"#,
    )
    .expect("inference-key rate limits should parse");
    assert!(!balance.can_consume);
    assert_eq!(balance.consumption_currency.as_deref(), Some("USD"));
    let primary = snapshot_from_balance(&balance).primary;
    assert_eq!(primary.used_percent, 100.0);
    assert_eq!(primary.reset_description.as_deref(), Some("-$0.25"));
}

#[test]
fn inference_key_fallback_without_any_balance_has_no_currency() {
    let balance = rate_limits_balance(
        reqwest::StatusCode::OK,
        r#"{"data":{"accessPermitted":true,"balances":{"DIEM":null,"USD":null}}}"#,
    )
    .expect("inference-key rate limits should parse");
    assert!(balance.consumption_currency.is_none());
    let primary = snapshot_from_balance(&balance).primary;
    assert_eq!(primary.used_percent, 100.0);
    assert_eq!(
        primary.reset_description.as_deref(),
        Some("No Venice API balance available")
    );
}

#[test]
fn rate_limits_rejection_requires_authentication() {
    use reqwest::StatusCode;
    for fallback in [StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN] {
        assert!(
            matches!(
                balance_from_rate_limits(fallback, b"{}"),
                Err(ProviderError::AuthRequired)
            ),
            "a key rejected by both endpoints must ask to sign in again"
        );
    }
}

#[tokio::test]
async fn fetch_api_reads_the_key_balance_only_after_a_billing_rejection() {
    let mut server = mockito::Server::new_async().await;
    let billing = server
        .mock("GET", "/billing/balance")
        .match_header("authorization", "Bearer venice-test")
        .with_status(403)
        .expect(1)
        .create_async()
        .await;
    let rate_limits = server
        .mock("GET", "/rate_limits")
        .match_header("authorization", "Bearer venice-test")
        .with_status(200)
        .with_body(r#"{"data":{"accessPermitted":true,"balances":{"USD":0,"DIEM":3.5}}}"#)
        .expect(1)
        .create_async()
        .await;
    let provider = VeniceProvider::with_urls(
        &format!("{}/billing/balance", server.url()),
        &format!("{}/rate_limits", server.url()),
    );

    let usage = provider
        .fetch_api("venice-test")
        .await
        .expect("a rejected billing call should fall back to the key balance");

    billing.assert_async().await;
    rate_limits.assert_async().await;
    assert_eq!(usage.primary.used_percent, 0.0);
}

#[tokio::test]
async fn fetch_api_rejected_fallback_requires_authentication() {
    let mut server = mockito::Server::new_async().await;
    let billing = server
        .mock("GET", "/billing/balance")
        .with_status(401)
        .expect(1)
        .create_async()
        .await;
    let rate_limits = server
        .mock("GET", "/rate_limits")
        .with_status(403)
        .expect(1)
        .create_async()
        .await;
    let provider = VeniceProvider::with_urls(
        &format!("{}/billing/balance", server.url()),
        &format!("{}/rate_limits", server.url()),
    );

    let result = provider.fetch_api("venice-test").await;

    billing.assert_async().await;
    rate_limits.assert_async().await;
    assert!(
        matches!(result, Err(ProviderError::AuthRequired)),
        "a key rejected by both endpoints must ask to sign in again"
    );
}

/// The fallback rejects the key but its body ends early. The rejection is
/// reported before the body is read, so the truncated body cannot turn it into
/// a network error.
#[tokio::test]
async fn fetch_api_rejected_fallback_with_a_truncated_body_requires_authentication() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let server = tokio::spawn(async move {
        for status in ["401 Unauthorized", "403 Forbidden"] {
            let (mut socket, _) = listener.accept().await.expect("accept");
            // Read the whole request head first: closing with unread bytes
            // can reset the connection on Windows instead of ending the body.
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let read = socket.read(&mut chunk).await.expect("read");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
            }
            // Content-Length promises more than is sent before the close.
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: 64\r\nconnection: close\r\n\r\n{{\"err"
            );
            socket.write_all(reply.as_bytes()).await.expect("write");
            socket.shutdown().await.ok();
        }
    });
    // A direct client keeps this loopback test independent of the app proxy
    // that `with_urls` reads from the saved settings.
    let provider = VeniceProvider {
        client: Client::builder()
            .no_proxy()
            .timeout(std::time::Duration::from_secs(15))
            .build()
            .expect("client"),
        balance_url: format!("http://127.0.0.1:{port}/billing/balance"),
        rate_limits_url: format!("http://127.0.0.1:{port}/rate_limits"),
    };
    let result = provider.fetch_api("venice-test").await;

    // A request that never reached the mock (for example through a saved
    // proxy) must fail the test, not leave it waiting in `accept`.
    let served = tokio::time::timeout(std::time::Duration::from_secs(5), server).await;
    assert!(
        matches!(result, Err(ProviderError::AuthRequired)),
        "a truncated rejection body must still ask to sign in again: {result:?}"
    );
    assert!(
        matches!(served, Ok(Ok(()))),
        "the mock must serve both requests"
    );
}

#[tokio::test]
async fn fetch_api_billing_server_errors_do_not_fall_back() {
    let mut server = mockito::Server::new_async().await;
    let billing = server
        .mock("GET", "/billing/balance")
        .with_status(500)
        .expect(1)
        .create_async()
        .await;
    let rate_limits = server
        .mock("GET", "/rate_limits")
        .with_status(200)
        .expect(0)
        .create_async()
        .await;
    let provider = VeniceProvider::with_urls(
        &format!("{}/billing/balance", server.url()),
        &format!("{}/rate_limits", server.url()),
    );

    let Err(ProviderError::Other(message)) = provider.fetch_api("venice-test").await else {
        panic!("a billing server error must not fall back");
    };

    billing.assert_async().await;
    rate_limits.assert_async().await;
    assert!(message.contains("returned status 500"), "{message}");
}

#[test]
fn rate_limits_other_failures_do_not_fall_back_to_auth() {
    for status in [
        reqwest::StatusCode::TOO_MANY_REQUESTS,
        reqwest::StatusCode::SERVICE_UNAVAILABLE,
    ] {
        assert!(matches!(
            rate_limits_balance(status, r#"{"data":{}}"#),
            Err(ProviderError::Other(_))
        ));
    }
}

#[test]
fn rate_limits_malformed_success_body_is_a_parse_error() {
    assert!(matches!(
        rate_limits_balance(
            reqwest::StatusCode::OK,
            r#"{"data":{"accessPermitted":true}}"#
        ),
        Err(ProviderError::Parse(_))
    ));
}

#[test]
fn blank_currency_amount_is_missing_not_zero() {
    let primary = balance_snapshot(
        r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"usd":"  ","diem":3}}"#,
    )
    .primary;
    assert_eq!(primary.used_percent, 100.0);
    assert_eq!(primary.reset_description.as_deref(), Some("DIEM 3.00"));
}

#[test]
fn numeric_string_currency_amount_is_a_value() {
    let primary = balance_snapshot(
        r#"{"canConsume":false,"consumptionCurrency":"USD","balances":{"usd":"0","diem":3}}"#,
    )
    .primary;
    assert_eq!(primary.used_percent, 100.0);
    assert_eq!(primary.reset_description.as_deref(), Some("$0.00"));
}

#[test]
fn rate_limits_blank_diem_infers_usd_from_usd_balance() {
    let balance = rate_limits_balance(
        reqwest::StatusCode::OK,
        r#"{"data":{"accessPermitted":true,"balances":{"DIEM":"  ","USD":3.5}}}"#,
    )
    .unwrap();
    let primary = snapshot_from_balance(&balance).primary;
    assert_eq!(primary.used_percent, 0.0);
    assert_eq!(
        primary.reset_description.as_deref(),
        Some("$3.50 USD remaining")
    );
}
