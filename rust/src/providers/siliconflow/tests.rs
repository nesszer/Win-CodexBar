//! Fixture tests ported from upstream `TestsPlugin/SiliconFlowPluginTests.swift`
//! and `Tests/CodexBarTests/SiliconFlowProviderTests.swift`. Fetches use an
//! injected API key and a local mock server, so no test reads the keyring, the
//! environment, or the real SiliconFlow API.

use super::*;
use mockito::{Matcher, Server};

const KEY: &str = "sf_fixture";
const PRIVATE_MARKER: &str = "private-response-marker";
const CN_CONTRACT: &str = r#"{"code":20000,"message":"OK","status":true,"data":{"totalBalance":"88.88","chargeBalance":"88.00","balance":"0.88","status":"normal","id":"user","email":"hidden@example.com"}}"#;
const GLOBAL_OVERDUE: &str = r#"{"code":20000,"message":"OK","status":true,"data":{"totalBalance":"-1.50","chargeBalance":"0.00","balance":"0.00","status":"overdue"}}"#;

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

fn error_of(result: Result<ProviderFetchResult, ProviderError>) -> ProviderError {
    match result {
        Ok(_) => panic!("expected the fetch to fail"),
        Err(error) => error,
    }
}

fn detail(result: &ProviderFetchResult, title: &str) -> Option<String> {
    result
        .display_details()
        .iter()
        .find(|detail| detail.title() == title)
        .map(|detail| {
            assert_eq!(detail.section_title(), Some(SECTION));
            detail.value().to_string()
        })
}

#[test]
fn metadata_matches_the_upstream_descriptor() {
    let provider = SiliconFlowProvider::new();
    assert_eq!(provider.id(), ProviderId::SiliconFlow);
    let metadata = provider.metadata();
    assert_eq!(metadata.display_name, "SiliconFlow");
    assert_eq!(metadata.session_label, "Balance");
    assert_eq!(metadata.weekly_label, "Balance");
    assert_eq!(metadata.dashboard_url, Some("https://cloud.siliconflow.cn"));
    assert_eq!(metadata.status_page_url, None);
    assert_eq!(ProviderId::SiliconFlow.cookie_domain(), None);
    assert_eq!(
        ProviderId::from_cli_name("siliconflow"),
        Some(ProviderId::SiliconFlow)
    );
    assert_eq!(
        ProviderId::SiliconFlow.balance_display_detail_ids(),
        &["balance"]
    );
}

#[tokio::test]
async fn china_contract_maps_balance_rows_and_hides_identity() {
    let result = fetch(CN_CONTRACT, None).await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("CN¥88.88"));
    assert_eq!(detail(&result, "Purchased").as_deref(), Some("CN¥88.00"));
    assert_eq!(detail(&result, "Bonus").as_deref(), Some("CN¥0.88"));
    assert_eq!(detail(&result, "Status"), None);
    for row in result.display_details() {
        assert!(!row.value().contains("hidden@example.com"));
    }
}

#[tokio::test]
async fn balance_amount_is_the_primary_detail_line() {
    let result = fetch(CN_CONTRACT, None).await;
    let primary = &result.usage.primary;
    assert!(primary.description_is_detail);
    assert_eq!(primary.reset_description.as_deref(), Some("CN¥88.88"));
}

#[tokio::test]
async fn brief_cli_prints_the_balance_without_unavailable() {
    let result = fetch(CN_CONTRACT, None).await;
    let brief = crate::cli::usage::render_brief_text(ProviderId::SiliconFlow, &result);
    assert!(brief.contains("Balance CN¥88.88"), "{brief}");
    assert!(!brief.contains("unavailable"), "{brief}");
}

#[tokio::test]
async fn global_region_reports_usd_and_a_non_normal_status() {
    let result = fetch(GLOBAL_OVERDUE, Some("global")).await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("-$1.50"));
    assert_eq!(detail(&result, "Purchased").as_deref(), Some("$0.00"));
    assert_eq!(detail(&result, "Bonus").as_deref(), Some("$0.00"));
    assert_eq!(detail(&result, "Status").as_deref(), Some("overdue"));
}

#[tokio::test]
async fn malformed_success_bodies_fail_closed() {
    let bodies = [
        "not-json",
        "[]",
        "{}",
        r#"{"code":1,"status":true,"data":{"totalBalance":"1"}}"#,
        r#"{"code":20000,"status":false,"data":{"totalBalance":"1"}}"#,
        r#"{"code":20000,"status":true}"#,
        r#"{"code":20000,"status":true,"data":{}}"#,
        r#"{"code":20000,"status":true,"data":{"totalBalance":"88.88.1"}}"#,
        r#"{"code":20000,"status":true,"data":{"totalBalance":"1e2"}}"#,
        r#"{"code":20000,"status":true,"data":{"totalBalance":"1","chargeBalance":"abc"}}"#,
        r#"{"code":20000,"status":true,"data":{"totalBalance":"1","status":"bad status!"}}"#,
    ];
    for body in bodies {
        let error = error_of(fetch_with(200, body, None).await);
        assert!(
            matches!(error, ProviderError::Parse(_)),
            "{body}: {error:?}"
        );
    }
}

#[tokio::test]
async fn non_finite_string_amounts_fail_closed() {
    // 400 nines pass the plain-decimal check but parse to infinity.
    let huge = "9".repeat(400);
    let bodies = [
        format!(r#"{{"code":20000,"status":true,"data":{{"totalBalance":"{huge}"}}}}"#),
        format!(
            r#"{{"code":20000,"status":true,"data":{{"totalBalance":"1","chargeBalance":"{huge}"}}}}"#
        ),
    ];
    for body in bodies {
        let error = error_of(fetch_with(200, &body, None).await);
        assert!(matches!(error, ProviderError::Parse(_)), "{error:?}");
    }
}

#[tokio::test]
async fn error_statuses_map_to_fixed_messages_without_echoing_the_body() {
    let cases: [(usize, &str, &str); 8] = [
        (401, PRIVATE_MARKER, CHECK_KEY),
        (403, "{}", CHECK_KEY),
        (200, r#"{"code":30014,"status":false,"data":{}}"#, CHECK_KEY),
        (429, PRIVATE_MARKER, RATE_LIMITED),
        (410, PRIVATE_MARKER, RETIRED),
        (200, r#"{"code":20092,"status":false}"#, RETIRED),
        (500, PRIVATE_MARKER, REQUEST_FAILED),
        (404, PRIVATE_MARKER, REQUEST_FAILED),
    ];
    for (status, body, expected) in cases {
        match error_of(fetch_with(status, body, None).await) {
            ProviderError::Other(message) => {
                assert_eq!(message, expected, "status {status}");
                assert!(!message.contains(PRIVATE_MARKER), "status {status}");
            }
            other => panic!("status {status}: {other:?}"),
        }
    }
}

#[test]
fn unsaved_region_uses_the_first_declared_option_and_the_china_origin() {
    let settings = crate::settings::Settings::default();
    // Nothing saved: the setting is empty, and every consumer reads "" as China.
    assert_eq!(settings.api_region(ProviderId::SiliconFlow), "");
    let provider = SiliconFlowProvider::new();
    // The picker's effective region is the first declared option.
    assert_eq!(
        provider
            .api_region_options()
            .first()
            .map(|option| option.value),
        Some("cn")
    );
    assert_eq!(
        dashboard_url_for_region(Some(settings.api_region(ProviderId::SiliconFlow))),
        "https://cloud.siliconflow.cn"
    );
    // The fetch path with nothing saved and no environment origin uses the .cn origin.
    assert_eq!(resolve_origin(None, Some("")).unwrap(), Region::China);
    assert_eq!(Region::from_setting(Some("")).origin(), ORIGIN_CN);
}

#[test]
fn api_region_options_list_china_first_then_global() {
    let values: Vec<_> = SiliconFlowProvider::new()
        .api_region_options()
        .iter()
        .map(|option| option.value)
        .collect();
    assert_eq!(values, ["cn", "global"]);
}

#[tokio::test]
async fn rejected_key_is_an_expired_session_and_rate_limits_stay_unknown() {
    let provider = SiliconFlowProvider::new();
    let rejected = error_of(fetch_with(401, PRIVATE_MARKER, None).await);
    assert_eq!(
        provider.error_state_kind(&rejected),
        ProviderStateKind::ExpiredSession
    );
    let code_rejected = error_of(fetch_with(200, r#"{"code":30014,"status":false}"#, None).await);
    assert_eq!(
        provider.error_state_kind(&code_rejected),
        ProviderStateKind::ExpiredSession
    );
    // No rate-limited state exists, so a 429 keeps the generic Unknown state.
    let limited = error_of(fetch_with(429, PRIVATE_MARKER, None).await);
    assert_eq!(
        provider.error_state_kind(&limited),
        ProviderStateKind::Unknown
    );
    // A missing key still asks for sign-in through the default mapping.
    assert_eq!(
        provider.error_state_kind(&ProviderError::NotInstalled(CHECK_KEY.into())),
        ProviderStateKind::NeedsAuthentication
    );
}

#[test]
fn dashboard_hook_follows_the_region() {
    let provider = SiliconFlowProvider::new();
    assert_eq!(
        provider.dashboard_url_for_region("cn").as_deref(),
        Some("https://cloud.siliconflow.cn")
    );
    assert_eq!(
        provider.dashboard_url_for_region("global").as_deref(),
        Some("https://cloud.siliconflow.com")
    );
}

#[test]
fn invalid_env_origin_is_rejected_before_any_request() {
    match resolve_origin(Some("https://evil.example"), None) {
        Err(ProviderError::Other(message)) => assert_eq!(message, ORIGIN_INVALID),
        other => panic!("unexpected result: {other:?}"),
    }
}

#[tokio::test]
async fn invalid_env_origin_fails_in_the_production_fetch_path() {
    // No mock server: the origin check must fail before any request is sent.
    let result = SiliconFlowProvider::new()
        .fetch_api(&context(None), Some("https://evil.example"))
        .await;
    match error_of(result) {
        ProviderError::Other(message) => assert_eq!(message, ORIGIN_INVALID),
        other => panic!("unexpected error: {other:?}"),
    }
}

#[test]
fn saved_region_is_used_even_when_the_env_origin_is_invalid() {
    // A saved region skips the env origin, so the invalid value is never parsed.
    assert_eq!(
        resolve_origin(Some("https://evil.example"), Some("global")).unwrap(),
        Region::Global
    );
}

#[test]
fn dashboard_follows_the_stored_region() {
    assert_eq!(
        dashboard_url_for_region(None),
        "https://cloud.siliconflow.cn"
    );
    assert_eq!(
        dashboard_url_for_region(Some("cn")),
        "https://cloud.siliconflow.cn"
    );
    assert_eq!(
        dashboard_url_for_region(Some("global")),
        "https://cloud.siliconflow.com"
    );
}

#[test]
fn region_setting_selects_the_regional_origin() {
    assert_eq!(Region::from_setting(Some("global")).origin(), ORIGIN_GLOBAL);
    assert_eq!(Region::from_setting(Some("intl")).origin(), ORIGIN_GLOBAL);
    assert_eq!(Region::from_setting(None).origin(), ORIGIN_CN);
    assert_eq!(Region::from_setting(Some("unknown")).origin(), ORIGIN_CN);
}

#[tokio::test]
async fn integer_valued_float_success_code_is_accepted() {
    let body = r#"{"code":20000.0,"status":true,"data":{"totalBalance":"1.00"}}"#;
    let result = fetch(body, None).await;
    assert_eq!(detail(&result, "Balance").as_deref(), Some("CN¥1.00"));
}

#[test]
fn origin_accepts_only_the_two_hosts_with_root_or_v1_paths() {
    assert_eq!(parse_origin("api.siliconflow.cn/v1"), Some(Region::China));
    assert_eq!(
        parse_origin("https://api.siliconflow.com/v1/"),
        Some(Region::Global)
    );
    assert_eq!(
        parse_origin("https://api.siliconflow.cn"),
        Some(Region::China)
    );
    // Upstream trims every "/" from the path before comparing it with "v1".
    assert_eq!(
        parse_origin("https://api.siliconflow.cn//v1//"),
        Some(Region::China)
    );
    assert_eq!(
        parse_origin("https://api.siliconflow.com/"),
        Some(Region::Global)
    );
    for raw in [
        "http://api.siliconflow.cn",
        "https://user@api.siliconflow.cn",
        "https://api.siliconflow.cn.evil.com",
        "https://api.siliconflow.cn/v1/user/info",
        "https://api.siliconflow.cn?x=1",
        "https://api.siliconflow.cn/v1#frag",
        "https://api.siliconflow.cn:443",
        "https://example.com",
        "https://evil.example",
    ] {
        assert_eq!(parse_origin(raw), None, "{raw}");
    }
}

#[test]
fn saved_region_beats_the_environment_origin() {
    assert_eq!(
        resolve_origin(Some("https://api.siliconflow.com/v1/"), Some("cn")).unwrap(),
        Region::China
    );
    assert_eq!(
        resolve_origin(Some("https://api.siliconflow.cn"), Some("global")).unwrap(),
        Region::Global
    );
    assert_eq!(
        resolve_origin(Some("https://api.siliconflow.com/v1/"), Some("  ")).unwrap(),
        Region::Global
    );
}

#[test]
fn environment_origin_applies_when_no_region_is_saved() {
    assert_eq!(
        resolve_origin(Some("https://api.siliconflow.com/v1/"), None).unwrap(),
        Region::Global
    );
    assert_eq!(
        resolve_origin(Some("   "), Some("")).unwrap(),
        Region::China
    );
    assert_eq!(resolve_origin(None, None).unwrap(), Region::China);
}

#[tokio::test]
async fn web_and_cli_sources_are_unsupported() {
    for mode in [SourceMode::Web, SourceMode::Cli] {
        let ctx = FetchContext {
            source_mode: mode,
            ..context(None)
        };
        assert!(matches!(
            error_of(SiliconFlowProvider::new().fetch_usage(&ctx).await),
            ProviderError::UnsupportedSource(_)
        ));
    }
    assert_eq!(SiliconFlowProvider::new().available_sources().len(), 2);
}

static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Restores `SILICONFLOW_BASE_URL` on drop, also after a panic. Create it while `ENV_LOCK` is held.
struct BaseUrlEnvGuard(Option<std::ffi::OsString>);

impl Drop for BaseUrlEnvGuard {
    fn drop(&mut self) {
        // SAFETY: the caller holds ENV_LOCK for the guard's lifetime.
        unsafe {
            match &self.0 {
                Some(value) => std::env::set_var(BASE_URL_ENV, value),
                None => std::env::remove_var(BASE_URL_ENV),
            }
        }
    }
}

/// Runs `body` with `SILICONFLOW_BASE_URL` set to `value`, or unset for `None`.
fn with_base_url_env<T>(value: Option<&str>, body: impl FnOnce() -> T) -> T {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _restore = BaseUrlEnvGuard(std::env::var_os(BASE_URL_ENV));
    // SAFETY: ENV_LOCK is held, and only these tests change SILICONFLOW_BASE_URL.
    unsafe {
        match value {
            Some(value) => std::env::set_var(BASE_URL_ENV, value),
            None => std::env::remove_var(BASE_URL_ENV),
        }
    }
    body()
}

#[test]
fn unsaved_region_follows_a_valid_environment_origin() {
    with_base_url_env(Some("https://api.siliconflow.com/v1/"), || {
        let provider = SiliconFlowProvider::new();
        assert_eq!(provider.default_api_region(), Some("global"));
        assert_eq!(
            provider.dashboard_url_for_region("").as_deref(),
            Some("https://cloud.siliconflow.com")
        );
    });
}

#[test]
fn unsaved_region_uses_china_for_an_invalid_environment_origin() {
    with_base_url_env(Some("https://evil.example"), || {
        let provider = SiliconFlowProvider::new();
        assert_eq!(provider.default_api_region(), None);
        assert_eq!(
            provider.dashboard_url_for_region("").as_deref(),
            Some("https://cloud.siliconflow.cn")
        );
    });
}

#[test]
fn saved_region_keeps_the_dashboard_on_its_own_host_over_the_environment() {
    with_base_url_env(Some("https://api.siliconflow.com"), || {
        let provider = SiliconFlowProvider::new();
        assert_eq!(
            provider.dashboard_url_for_region("cn").as_deref(),
            Some("https://cloud.siliconflow.cn")
        );
        assert_eq!(
            resolve_origin(Some("https://api.siliconflow.com"), Some("cn")).unwrap(),
            Region::China
        );
    });
}
