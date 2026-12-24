//! Provider fixture tests that assert on CLI rendering. They live beside the
//! CLI because they exercise `cli::usage` text output against real provider
//! fetches; the fixtures mirror the provider test modules they came from.

mod claudeplatform {
    use chrono::{DateTime, Utc};
    use mockito::{Matcher, Mock, Server, ServerGuard};

    use crate::browser::session_scan::test_support::FakeCookieStore;
    use crate::core::{FetchContext, ProviderError, ProviderFetchResult, ProviderId, SourceMode};
    use crate::providers::claudeplatform::{ClaudePlatformProvider, SUBSCRIPTION_PROGRAM};

    /// 2026-10-13T00:00:00Z.
    const NOW: i64 = 1_791_849_600;
    const CHAT_ORG: &str = "11111111-1111-4111-8111-111111111111";
    const API_ORG: &str = "22222222-2222-4222-8222-222222222222";
    const COOKIE_1: &str = "sessionKey=sk-ant-sid01-synthetic-1";
    const ERROR_BODY: &str =
        r#"{"type":"error","error":{"type":"permission_error","message":"Invalid authorization"}}"#;
    const SPEND: &str = r#"{"amount":4321,"resets_at":"2026-11-01T00:00:00Z"}"#;

    fn organizations() -> String {
        format!(
            r#"[{{"uuid":"{CHAT_ORG}","name":"Synthetic Chat Organization","capabilities":["chat","claude_max"]}},
 {{"uuid":"{API_ORG}","name":"Synthetic API Org","capabilities":["api","api_individual","customer_terms:standard"]}}]"#
        )
    }

    fn credits_with(exponent: i64, amount: i64, promo: &[String], tranches: &[String]) -> String {
        format!(
            r#"{{"amount":{amount},"currency":"USD","balance":{{"money":null,"credits":{{"amount_minor":{amount},"exponent":{exponent}}}}},"promo_tranches":[{}],"tranches":[{}]}}"#,
            promo.join(","),
            tranches.join(",")
        )
    }

    fn grant(
        name: Option<&str>,
        program: &str,
        remaining: i64,
        granted: i64,
        expires: Option<&str>,
    ) -> String {
        let name = name.map_or("null".to_owned(), |name| format!("\"{name}\""));
        let expires = expires.map_or("null".to_owned(), |date| format!("\"{date}\""));
        format!(
            r#"{{"remaining_amount_minor_units":{remaining},"granted_amount_minor_units":{granted},"currency":"USD","expires_at":{expires},"program_id":"{program}","name":{name}}}"#
        )
    }

    fn now() -> DateTime<Utc> {
        DateTime::from_timestamp(NOW, 0).unwrap()
    }

    fn manual(cookie: &str) -> FetchContext {
        FetchContext {
            source_mode: SourceMode::Auto,
            manual_cookie_header: Some(cookie.to_owned()),
            ..FetchContext::default()
        }
    }

    fn credits_path(org: &str) -> String {
        format!("/api/organizations/{org}/prepaid/credits")
    }

    fn spend_path(org: &str) -> String {
        format!("/api/organizations/{org}/current_spend")
    }

    async fn mock(server: &mut ServerGuard, path: &str, status: usize, body: &str) -> Mock {
        let body = if status == 200 { body } else { ERROR_BODY };
        server
            .mock("GET", path)
            .match_header("accept", "application/json")
            .match_header(
                "cookie",
                Matcher::Regex("sessionKey=sk-ant-sid01-synthetic-".into()),
            )
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .create_async()
            .await
    }

    /// The default upstream fixture: organizations, credits, spend.
    async fn console(server: &mut ServerGuard, credits: &str, spend: (usize, &str)) -> Vec<Mock> {
        vec![
            mock(server, "/api/organizations", 200, &organizations()).await,
            mock(server, &credits_path(API_ORG), 200, credits).await,
            mock(server, &spend_path(API_ORG), spend.0, spend.1).await,
        ]
    }

    async fn fetch(
        server: &ServerGuard,
        ctx: &FetchContext,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let store = FakeCookieStore::default();
        ClaudePlatformProvider::with_base_url(&server.url())
            .fetch_web(ctx, &store, now())
            .await
    }

    /// The CLI text a user sees for a fetched Claude Platform result.
    fn cli_text(result: &ProviderFetchResult) -> String {
        crate::cli::usage::render_text_with_status(
            ProviderId::ClaudePlatform,
            result,
            None,
            false,
            None,
        )
    }

    #[tokio::test]
    async fn no_subscription_lane_shows_the_balance_once_and_no_cost_line() {
        // No subscription grant: the balance is the hidden informational primary.
        let credits = credits_with(2, 18725, &[], &[]);
        let mut server = Server::new_async().await;
        let _mocks = console(&mut server, &credits, (200, SPEND)).await;
        let result = fetch(&server, &manual(COOKIE_1)).await.unwrap();

        assert!(result.cost.as_ref().unwrap().hides_cli_cost_line);
        let text = cli_text(&result);
        assert_eq!(text.matches("Balance: $187.25").count(), 1, "{text}");
        assert!(!text.contains("Cost:"), "{text}");
        assert!(!text.contains("Balance: $0.00"), "{text}");
    }

    #[tokio::test]
    async fn subscription_lane_keeps_its_lines_and_no_cost_line() {
        let credits = credits_with(
            2,
            18725,
            &[grant(
                Some("API credit (Max 20x)"),
                SUBSCRIPTION_PROGRAM,
                15000,
                20000,
                Some("2026-11-12T00:00:00Z"),
            )],
            &[grant(None, "api_credits", 2500, 5000, None)],
        );
        let mut server = Server::new_async().await;
        let _mocks = console(&mut server, &credits, (200, SPEND)).await;
        let result = fetch(&server, &manual(COOKIE_1)).await.unwrap();

        assert!(result.cost.as_ref().unwrap().hides_cli_cost_line);
        let text = cli_text(&result);
        assert!(text.contains("$150.00 of $200.00 left"), "{text}");
        assert!(text.contains("$25.00 of $50.00 left"), "{text}");
        assert!(!text.contains("Cost:"), "{text}");
    }
}

mod googledeveloper {
    use chrono::{DateTime, Utc};
    use mockito::{Matcher, Mock, Server, ServerGuard};
    use serde_json::{Value, json};

    use crate::browser::detection::BrowserType;
    use crate::browser::session_scan::test_support::FakeCookieStore;
    use crate::core::{FetchContext, ProviderError, ProviderFetchResult, ProviderId, SourceMode};
    use crate::providers::googledeveloper::{BENEFITS_PATH, GoogleDeveloperProvider, RPC_ID};

    const RPC_PATH: &str = "/_/GoogleDeveloperProfile/data/batchexecute";
    const SOMEONE: &str = "\"someone@example.com\"";
    const RPC_TOKEN: &str = "fixture-at-token:+/=";
    const RPC_REQUEST: &str = r#"[[["Ro0AYc","[]",null,"generic"]]]"#;

    fn page(email_literal: &str) -> String {
        format!(
            r#"<html><script>WIZ_global_data = {{"SNlM0e":"fixture-at-token:+/=","oPEP7c":{email_literal}}};</script></html>"#
        )
    }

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

    /// The RPC payload string for one account's benefit list.
    fn payload(benefits: &[Value]) -> String {
        json!([benefits]).to_string()
    }

    /// A chunked batchexecute body whose RPC entry carries `payload`.
    fn envelope(payload: Option<String>) -> String {
        let entry = json!(["wrb.fr", RPC_ID, payload, null, null, null, "generic"]);
        format!(")]}}'\n\n{}\n", json!([entry]))
    }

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

    async fn fetch_web_with(
        server: &ServerGuard,
        store: &FakeCookieStore,
    ) -> Result<ProviderFetchResult, ProviderError> {
        provider(server)
            .fetch_web(&FetchContext::default(), store)
            .await
    }

    fn single_browser_store(cookie: &'static str) -> FakeCookieStore {
        FakeCookieStore::default().host_cookies(
            BrowserType::Chrome,
            "google.com",
            &[(".google.com", "SID", cookie)],
        )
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
}

mod kiro {
    use crate::core::{ProviderFetchResult, ProviderId};
    use crate::providers::kiro::KiroProvider;

    fn parse(output: &str) -> crate::core::UsageSnapshot {
        KiroProvider::new()
            .parse_cli_output(output)
            .expect("Kiro CLI output should parse")
    }

    #[test]
    fn cli_brief_summary_reports_unavailable_instead_of_zero() {
        let result =
            ProviderFetchResult::new(parse("Plan: KIRO PRO MAX | 1 usage breakdowns\n"), "test");
        let brief = crate::cli::usage::render_brief_text(ProviderId::Kiro, &result);

        assert!(brief.contains("Session unavailable"));
        assert!(!brief.contains("Session 0%"));
        assert!(brief.contains("KIRO PRO MAX"));
    }
}

mod opendesign {
    use crate::core::{FetchContext, ProviderId, SourceMode};

    /// The CLI's populate step must not reach a browser for OpenDesign when the
    /// cookie source is Off or Manual with no saved cookie (fail-closed policy).
    #[test]
    fn cli_off_or_empty_manual_source_never_reaches_a_browser_read() {
        for source in ["off", "manual"] {
            let mut settings = crate::settings::Settings::default();
            settings.set_cookie_source(ProviderId::OpenDesign, source);
            let mut ctx = FetchContext {
                source_mode: SourceMode::Auto,
                ..FetchContext::default()
            };
            crate::cli::fetch_context::populate_saved_cookie(
                ProviderId::OpenDesign,
                &settings,
                crate::settings::ManualCookies::default,
                &mut ctx,
            );
            assert!(ctx.manual_cookie_header.is_none(), "{source}");
            assert!(ctx.manual_cookie_missing, "{source} must fail closed");
        }
    }
}

mod opencodego {
    use std::collections::HashMap;

    use crate::cli::cost_period::cost_totals_json;
    use crate::core::CostCliExtension;
    use crate::cost_scanner::{CostSummary, ModelTokenCounts};
    use crate::providers::opencodego::cost_cli::OPENCODEGO_COST_CLI;

    fn summary_with_unknown_glm() -> CostSummary {
        CostSummary {
            total_cost_usd: 1.5,
            input_tokens: 1000,
            output_tokens: 400,
            cached_tokens: 50,
            sessions_count: 3,
            by_model: HashMap::from([("kimi-k2".to_string(), 1.0), ("glm-5".to_string(), 0.5)]),
            by_model_tokens: HashMap::from([(
                "kimi-k2".to_string(),
                ModelTokenCounts {
                    input_tokens: 1000,
                    output_tokens: 400,
                    cached_tokens: 50,
                    reasoning_tokens: None,
                    ..ModelTokenCounts::default()
                },
            )]),
            unknown_token_rows: 2,
            unknown_token_rows_by_model: HashMap::from([("glm-5".to_string(), 2)]),
            ..CostSummary::default()
        }
    }

    #[test]
    fn totals_json_nulls_tokens_but_keeps_cost() {
        let summary = summary_with_unknown_glm();
        let totals = cost_totals_json("opencodego", &summary);
        assert!(totals["inputTokens"].is_null());
        assert!(totals["totalTokens"].is_null());
        assert_eq!(totals["totalCost"], 1.5);
    }

    #[test]
    fn known_tokens_keep_numeric_totals() {
        let summary = CostSummary {
            unknown_token_rows: 0,
            ..summary_with_unknown_glm()
        };
        let totals = cost_totals_json("opencodego", &summary);
        assert_eq!(totals["inputTokens"], 1000);
        assert_eq!(totals["totalTokens"], 1450);
        assert!(summary.tokens_known());
        assert_eq!(
            OPENCODEGO_COST_CLI.json_fields(&summary, false)[0].1["kimi-k2"]["totalTokens"],
            1450
        );
    }
}

mod siliconflow {
    use mockito::{Matcher, Server};

    use crate::core::{
        FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, SourceMode,
    };
    use crate::providers::siliconflow::{BALANCE_PATH, SiliconFlowProvider};

    const KEY: &str = "sf_fixture";
    const CN_CONTRACT: &str = r#"{"code":20000,"message":"OK","status":true,"data":{"totalBalance":"88.88","chargeBalance":"88.00","balance":"0.88","status":"normal","id":"user","email":"hidden@example.com"}}"#;

    fn context(region: Option<&str>) -> FetchContext {
        FetchContext {
            source_mode: SourceMode::Auto,
            api_key: Some(KEY.to_string()),
            api_region: region.map(str::to_string),
            ..FetchContext::default()
        }
    }

    async fn fetch_with(
        status: usize,
        body: &str,
        region: Option<&str>,
    ) -> Result<ProviderFetchResult, ProviderError> {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .match_header("authorization", format!("Bearer {KEY}").as_str())
            .match_header("accept", "application/json")
            .match_header("cookie", Matcher::Missing)
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let result = SiliconFlowProvider::with_base_url(&server.url())
            .fetch_usage(&context(region))
            .await;
        mock.assert_async().await;
        result
    }

    async fn fetch(body: &str, region: Option<&str>) -> ProviderFetchResult {
        match fetch_with(200, body, region).await {
            Ok(result) => result,
            Err(error) => panic!("fixture fetch failed: {error:?}"),
        }
    }

    #[tokio::test]
    async fn brief_cli_prints_the_balance_without_unavailable() {
        let result = fetch(CN_CONTRACT, None).await;
        let brief = crate::cli::usage::render_brief_text(ProviderId::SiliconFlow, &result);
        assert!(brief.contains("Balance CN¥88.88"), "{brief}");
        assert!(!brief.contains("unavailable"), "{brief}");
    }
}

mod tripo {
    use mockito::{Matcher, Server};

    use crate::core::{
        FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, SourceMode,
    };
    use crate::providers::tripo::{BALANCE_PATH, TripoProvider};

    const KEY: &str = "tripo_fixture";
    const CONTRACT: &str = r#"{"code":0,"data":{"balance":125.75,"frozen":20.25}}"#;

    fn context(source_mode: SourceMode) -> FetchContext {
        FetchContext {
            source_mode,
            api_key: Some(KEY.to_string()),
            ..FetchContext::default()
        }
    }

    async fn fetch_with(status: usize, body: &str) -> Result<ProviderFetchResult, ProviderError> {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .match_header("authorization", format!("Bearer {KEY}").as_str())
            .match_header("cookie", Matcher::Missing)
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let result = TripoProvider::with_base_url(&server.url())
            .fetch_usage(&context(SourceMode::Auto))
            .await;
        mock.assert_async().await;
        result
    }

    async fn fetch(body: &str) -> ProviderFetchResult {
        fetch_with(200, body).await.expect("fixture fetch succeeds")
    }

    #[tokio::test]
    async fn brief_line_shows_the_balance_as_the_headline_value() {
        let result = fetch(CONTRACT).await;
        let line = crate::cli::usage::render_brief_text(ProviderId::Tripo, &result);
        assert!(line.contains("Balance 125.75"), "{line}");
        assert!(!line.contains("unavailable"), "{line}");
    }

    #[tokio::test]
    async fn full_text_output_does_not_echo_the_credits_label() {
        let result = fetch(CONTRACT).await;
        let text = crate::cli::usage::render_text_with_status(
            ProviderId::Tripo,
            &result,
            None,
            false,
            None,
        );
        assert!(!text.contains("Credits: Credits"), "{text}");
        assert!(text.contains("Balance: 125.75"), "{text}");
    }
}

mod meshy {
    use mockito::{Matcher, Server};

    use crate::core::{
        FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, SourceMode,
    };
    use crate::providers::meshy::{BALANCE_PATH, MeshyProvider};

    const KEY: &str = "meshy_fixture";
    const CONTRACT: &str = r#"{"balance":1500,"extra":1}"#;

    fn context(source_mode: SourceMode) -> FetchContext {
        FetchContext {
            source_mode,
            api_key: Some(KEY.to_string()),
            ..FetchContext::default()
        }
    }

    async fn fetch_with(status: usize, body: &str) -> Result<ProviderFetchResult, ProviderError> {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .match_header("authorization", format!("Bearer {KEY}").as_str())
            .match_header("cookie", Matcher::Missing)
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let result = MeshyProvider::with_base_url(&server.url())
            .fetch_usage(&context(SourceMode::Auto))
            .await;
        mock.assert_async().await;
        result
    }

    async fn fetch(body: &str) -> ProviderFetchResult {
        fetch_with(200, body).await.expect("fixture fetch succeeds")
    }

    #[tokio::test]
    async fn brief_line_shows_the_balance_as_the_headline_value() {
        let result = fetch(CONTRACT).await;
        let line = crate::cli::usage::render_brief_text(ProviderId::Meshy, &result);
        assert!(line.contains("Balance 1,500"), "{line}");
        assert!(!line.contains("unavailable"), "{line}");
    }

    #[tokio::test]
    async fn full_text_output_does_not_echo_the_credits_label() {
        let result = fetch(CONTRACT).await;
        let text = crate::cli::usage::render_text_with_status(
            ProviderId::Meshy,
            &result,
            None,
            false,
            None,
        );
        assert!(!text.contains("Credits: Credits"), "{text}");
        assert!(text.contains("Balance: 1,500"), "{text}");
    }
}

mod higgsfield {
    use std::fs;

    use mockito::{Matcher, Server};
    use tempfile::tempdir;

    use crate::core::{
        FetchContext, Provider, ProviderError, ProviderFetchResult, ProviderId, SourceMode,
    };
    use crate::providers::higgsfield::{BALANCE_PATH, HiggsfieldProvider};

    const WORKSPACE: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    const TOKEN: &str = "higgsfield_fixture";
    const CONTRACT: &str = r#"{"credits":125.75,"subscription_plan_type":"Pro Plan"}"#;

    fn context(source_mode: SourceMode) -> FetchContext {
        FetchContext {
            source_mode,
            ..FetchContext::default()
        }
    }

    fn provider(server_url: &str) -> (HiggsfieldProvider, tempfile::TempDir) {
        let directory = tempdir().expect("tempdir");
        fs::write(
            directory.path().join("credentials.json"),
            format!(
                r#"{{"access_token":"{TOKEN}","token_type":"bearer","expires_at":4102444800}}"#
            ),
        )
        .expect("credentials");
        fs::write(
            directory.path().join("config.json"),
            format!(r#"{{"workspace_id":"{WORKSPACE}"}}"#),
        )
        .expect("config");
        (
            HiggsfieldProvider::with_parts(server_url, Some(directory.path().to_path_buf()), None),
            directory,
        )
    }

    async fn fetch_with(status: usize, body: &str) -> Result<ProviderFetchResult, ProviderError> {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .match_header("authorization", format!("Bearer {TOKEN}").as_str())
            .match_header("hf-workspace-id", WORKSPACE)
            .match_header("cookie", Matcher::Missing)
            .with_status(status)
            .with_header("content-type", "application/json")
            .with_body(body)
            .expect(1)
            .create_async()
            .await;
        let (provider, _directory) = provider(&server.url());
        let result = provider.fetch_usage(&context(SourceMode::Auto)).await;
        mock.assert_async().await;
        result
    }

    async fn fetch(body: &str) -> ProviderFetchResult {
        fetch_with(200, body).await.expect("fixture fetch succeeds")
    }

    #[tokio::test]
    async fn brief_line_shows_the_balance_as_the_headline_value() {
        let result = fetch(CONTRACT).await;
        let line = crate::cli::usage::render_brief_text(ProviderId::Higgsfield, &result);
        assert!(line.contains("Balance 125.75"), "{line}");
        assert!(!line.contains("unavailable"), "{line}");
    }

    #[tokio::test]
    async fn full_text_output_does_not_echo_the_credits_label() {
        let result = fetch(CONTRACT).await;
        let text = crate::cli::usage::render_text_with_status(
            ProviderId::Higgsfield,
            &result,
            None,
            false,
            None,
        );
        assert!(!text.contains("Credits: Credits"), "{text}");
        assert!(text.contains("Balance: 125.75"), "{text}");
    }
}

mod lumo {
    use mockito::{Matcher, Server};

    use crate::core::{FetchContext, Provider, ProviderFetchResult, ProviderId, SourceMode};
    use crate::providers::lumo::{BALANCE_PATH, LumoProvider};

    const COOKIE: &str = "AUTH-fixture-user=fixture-token";
    const CONTRACT: &str = r#"{"Code":1000,"Balance":"12.500","AutoTopUp":{"SpendingLimit":100}}"#;

    async fn fetch() -> ProviderFetchResult {
        let mut server = Server::new_async().await;
        let mock = server
            .mock("GET", BALANCE_PATH)
            .match_header("cookie", COOKIE)
            .match_header("authorization", Matcher::Missing)
            .with_status(200)
            .with_header("content-type", "application/json")
            .with_body(CONTRACT)
            .expect(1)
            .create_async()
            .await;
        let result = LumoProvider::with_base_url(&server.url())
            .fetch_usage(&FetchContext {
                source_mode: SourceMode::Auto,
                manual_cookie_header: Some(COOKIE.to_string()),
                ..FetchContext::default()
            })
            .await;
        mock.assert_async().await;
        result.expect("fixture fetch succeeds")
    }

    #[tokio::test]
    async fn brief_line_shows_the_balance_as_the_headline_value() {
        let result = fetch().await;
        let line = crate::cli::usage::render_brief_text(ProviderId::Lumo, &result);
        assert!(line.contains("Balance 12.5 credits"), "{line}");
        assert!(!line.contains("unavailable"), "{line}");
    }

    #[tokio::test]
    async fn full_text_output_shows_the_balance() {
        let result = fetch().await;
        let text = crate::cli::usage::render_text_with_status(
            ProviderId::Lumo,
            &result,
            None,
            false,
            None,
        );
        assert!(text.contains("Balance: 12.5 credits"), "{text}");
    }
}
