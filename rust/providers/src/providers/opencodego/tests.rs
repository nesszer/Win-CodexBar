use super::*;
use crate::opencodego_local::LocalUsageSnapshot;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};

#[test]
fn local_fetch_result_keeps_estimate_source_and_reset_windows() {
    let result = super::local_fetch_result(&LocalUsageSnapshot {
        rolling_usage_percent: 12.0,
        weekly_usage_percent: 23.0,
        monthly_usage_percent: 34.0,
        rolling_reset_in_sec: 300,
        weekly_reset_in_sec: 1_000,
        monthly_reset_in_sec: 2_000,
    });

    assert_eq!(result.source_label, super::LOCAL_ESTIMATE_SOURCE_LABEL);
    assert!(result.quota_estimated);
    assert!(!result.pace_authoritative);
    assert_eq!(result.usage.primary.used_percent, 12.0);
    assert_eq!(result.usage.secondary.as_ref().unwrap().used_percent, 23.0);
    assert_eq!(result.usage.tertiary.as_ref().unwrap().used_percent, 34.0);
    assert!(result.usage.primary.resets_at.is_some());
    assert!(result.usage.secondary.as_ref().unwrap().resets_at.is_some());
    assert!(result.usage.tertiary.as_ref().unwrap().resets_at.is_some());
}

#[test]
fn local_fetch_result_pins_window_minutes_and_reset_offsets() {
    let before = Utc::now();
    let result = super::local_fetch_result(&LocalUsageSnapshot {
        rolling_usage_percent: 12.0,
        weekly_usage_percent: 23.0,
        monthly_usage_percent: 34.0,
        rolling_reset_in_sec: 300,
        weekly_reset_in_sec: 1_000,
        monthly_reset_in_sec: 2_000,
    });
    let after = Utc::now();
    let usage = &result.usage;
    assert_eq!(usage.login_method.as_deref(), Some("OpenCode Go"));
    let windows = [
        (&usage.primary, 300, Some(300)),
        (usage.secondary.as_ref().unwrap(), 1_000, Some(10080)),
        (usage.tertiary.as_ref().unwrap(), 2_000, None),
    ];
    for (window, reset_in, minutes) in windows {
        let resets_at = window.resets_at.unwrap();
        assert!(resets_at >= before + chrono::Duration::seconds(reset_in));
        assert!(resets_at <= after + chrono::Duration::seconds(reset_in));
        let expected = minutes.or(RateWindow::monthly_window_minutes(Some(resets_at)));
        assert_eq!(window.window_minutes, expected);
        assert!(window.reset_description.is_none());
    }
    assert!(usage.extra_rate_windows.is_empty());
}

#[test]
fn selected_api_account_uses_api_in_auto_and_rejects_explicit_other_sources() {
    let auto = FetchContext {
        source_mode: SourceMode::Auto,
        token_account_kind: Some(crate::core::TokenAccountKind::ApiKey),
        token_account_isolated: true,
        api_key: Some("selected-key".into()),
        ..FetchContext::default()
    };
    assert!(selected_api_account_requires_api_route(&auto).unwrap());
    assert_eq!(
        usage_api::selected_account_api_key(&auto).as_deref(),
        Some("selected-key")
    );

    for source in [SourceMode::Web, SourceMode::Cli] {
        let context = FetchContext {
            source_mode: source,
            ..auto.clone()
        };
        let error = selected_api_account_requires_api_route(&context).unwrap_err();
        assert!(matches!(error, ProviderError::Other(_)));
        assert!(error.to_string().contains(&format!("{source:?}")));
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct FakeLegacySession {
    workspace_id: String,
}

struct FakeWebTransport {
    console_failures: tokio::sync::Barrier,
    resolver_calls: AtomicUsize,
    console_timeouts: Mutex<Vec<Duration>>,
    usage_sessions: Mutex<Vec<String>>,
    balance_sessions: Mutex<Vec<String>>,
    legacy_balance_timeouts: Mutex<Vec<Duration>>,
    fail_legacy_resolution: bool,
}

impl FakeWebTransport {
    fn new(fail_legacy_resolution: bool) -> Arc<Self> {
        Arc::new(Self {
            console_failures: tokio::sync::Barrier::new(2),
            resolver_calls: AtomicUsize::new(0),
            console_timeouts: Mutex::new(Vec::new()),
            usage_sessions: Mutex::new(Vec::new()),
            balance_sessions: Mutex::new(Vec::new()),
            legacy_balance_timeouts: Mutex::new(Vec::new()),
            fail_legacy_resolution,
        })
    }
}

#[async_trait]
impl WebTransport for FakeWebTransport {
    type LegacySession = FakeLegacySession;

    async fn fetch_workspace_id(
        &self,
        _cookie_header: &str,
        _timeout: Duration,
    ) -> Result<String, ProviderError> {
        panic!("workspace override should bypass discovery")
    }

    async fn fetch_console_usage(
        &self,
        _workspace_id: &str,
        _cookie_header: &str,
        timeout: Duration,
    ) -> Result<console::ConsoleUsage, ProviderError> {
        self.console_timeouts.lock().unwrap().push(timeout);
        self.console_failures.wait().await;
        Err(ProviderError::Other(
            "console usage unavailable".to_string(),
        ))
    }

    async fn fetch_console_balance(
        &self,
        _workspace_id: &str,
        _cookie_header: &str,
        timeout: Duration,
    ) -> Result<Option<f64>, ProviderError> {
        self.console_timeouts.lock().unwrap().push(timeout);
        self.console_failures.wait().await;
        Err(ProviderError::Other(
            "console balance unavailable".to_string(),
        ))
    }

    async fn resolve_legacy_session(
        &self,
        _cookies: &WebCookieSession,
    ) -> Result<Self::LegacySession, ProviderError> {
        self.resolver_calls.fetch_add(1, Ordering::SeqCst);
        if self.fail_legacy_resolution {
            return Err(ProviderError::AuthRequired);
        }
        Ok(FakeLegacySession {
            workspace_id: "wrk_legacy".to_string(),
        })
    }

    async fn fetch_legacy_usage(
        &self,
        session: &Self::LegacySession,
    ) -> Result<legacy::LegacyUsage, ProviderError> {
        self.usage_sessions
            .lock()
            .unwrap()
            .push(session.workspace_id.clone());
        Ok(legacy::LegacyUsage {
            usage: UsageSnapshot::new(RateWindow::with_details(25.0, None, None, None)),
            embedded_balance: None,
        })
    }

    async fn fetch_legacy_balance(
        &self,
        session: &Self::LegacySession,
        timeout: Duration,
    ) -> Result<Option<f64>, ProviderError> {
        self.legacy_balance_timeouts.lock().unwrap().push(timeout);
        self.balance_sessions
            .lock()
            .unwrap()
            .push(session.workspace_id.clone());
        Ok(Some(42.5))
    }
}

#[test]
fn cookie_session_classifies_transport_capabilities_once() {
    let both = WebCookieSession::new("auth=legacy; __Host-console_session=console");
    assert_eq!(
        both.capabilities,
        CookieCapabilities {
            console: true,
            legacy: true,
        }
    );
    assert_eq!(
        WebCookieSession::new("__Host-console_session=console").capabilities,
        CookieCapabilities {
            console: true,
            legacy: false,
        }
    );
    assert_eq!(
        WebCookieSession::new("auth=; __Host-console_session=").capabilities,
        CookieCapabilities {
            console: false,
            legacy: false,
        }
    );
}

#[test]
fn legacy_recovery_and_error_precedence_follow_cookie_capabilities() {
    let both = WebCookieSession::new("auth=legacy; __Host-console_session=console");
    assert!(both.can_recover_with_legacy(&ProviderError::AuthRequired));
    assert!(
        !WebCookieSession::new("__Host-console_session=console")
            .can_recover_with_legacy(&ProviderError::AuthRequired)
    );
    assert!(!both.can_recover_with_legacy(&ProviderError::NotInstalled("terminal".to_string())));

    let error = both
        .select_legacy_result::<()>(
            ProviderError::Other("console unavailable".to_string()),
            Err(ProviderError::AuthRequired),
        )
        .unwrap_err();
    assert!(matches!(error, ProviderError::Other(message) if message == "console unavailable"));

    let error = both
        .select_legacy_result::<()>(
            ProviderError::AuthRequired,
            Err(ProviderError::Parse("legacy payload missing".to_string())),
        )
        .unwrap_err();
    assert!(matches!(error, ProviderError::Parse(message) if message == "legacy payload missing"));
}

#[test]
fn uses_context_workspace_id_before_discovery() {
    assert_eq!(
        OpenCodeGoProvider::workspace_id_from_context(Some("wrk_override")),
        Some("wrk_override".to_string())
    );
    assert_eq!(
        OpenCodeGoProvider::workspace_id_from_context(Some("")),
        None
    );
}

#[test]
fn selected_token_auth_failure_does_not_fall_back_to_local_estimate() {
    let mut selected = FetchContext {
        auto_prefer_web: true,
        ..FetchContext::default()
    };
    assert!(!OpenCodeGoProvider::web_error_allows_local_fallback(
        &selected,
        &ProviderError::AuthRequired
    ));

    selected.auto_prefer_web = false;
    selected.workspace_id = Some("wrk_example".to_string());
    assert!(OpenCodeGoProvider::web_error_allows_local_fallback(
        &selected,
        &ProviderError::AuthRequired
    ));
}

// ── F15: bounded optional Zen balance wait (upstream #2583) ───

#[test]
fn zen_join_budget_grace_vs_completeness() {
    let started = std::time::Instant::now();
    // Background/UI reads keep the short join grace.
    assert_eq!(
        zen_balance_join_budget(started, false),
        Duration::from_millis(250)
    );
    // Completeness reads get the remainder of the 5 s optional-balance
    // budget measured from task creation.
    let budget = zen_balance_join_budget(started, true);
    assert!(budget <= ZEN_BALANCE_TIMEOUT, "{budget:?}");
    assert!(budget > Duration::from_secs(4), "{budget:?}");
    // An already-exhausted budget joins immediately.
    let stale = std::time::Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap();
    assert_eq!(zen_balance_join_budget(stale, true), Duration::ZERO);
}

#[tokio::test]
async fn slow_zen_task_is_abandoned_within_grace() {
    let started = std::time::Instant::now();
    let task = tokio::spawn(async {
        tokio::time::sleep(Duration::from_secs(30)).await;
        OptionalZenBalance::Resolved(Some(42.5))
    });
    // UI grace (250 ms) never waits out a 30 s balance fetch.
    let balance = OpenCodeGoProvider::join_zen_balance(task, started, false).await;
    assert_eq!(balance, None);
}

#[tokio::test]
async fn fast_zen_task_lands_in_completeness_budget() {
    let started = std::time::Instant::now();
    let task = tokio::spawn(async {
        tokio::time::sleep(Duration::from_millis(10)).await;
        OptionalZenBalance::Resolved(Some(42.5))
    });
    let balance = OpenCodeGoProvider::join_zen_balance(task, started, true).await;
    assert_eq!(balance, Some(OptionalZenBalance::Resolved(Some(42.5))));
}

#[tokio::test]
async fn simultaneous_console_failures_resolve_one_legacy_session() {
    let transport = FakeWebTransport::new(false);
    let ctx = FetchContext {
        workspace_id: Some("wrk_console".to_string()),
        web_timeout: 1,
        requires_optional_usage_completeness: true,
        ..FetchContext::default()
    };

    let result = OpenCodeGoProvider::fetch_with_transport(
        &ctx,
        "auth=legacy; __Host-console_session=console",
        Arc::clone(&transport),
    )
    .await
    .unwrap();

    assert_eq!(transport.resolver_calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        transport.usage_sessions.lock().unwrap().as_slice(),
        ["wrk_legacy"]
    );
    assert_eq!(
        transport.balance_sessions.lock().unwrap().as_slice(),
        ["wrk_legacy"]
    );
    assert_eq!(
        transport.console_timeouts.lock().unwrap().as_slice(),
        [Duration::from_secs(1), Duration::from_secs(1)]
    );
    assert_eq!(
        transport.legacy_balance_timeouts.lock().unwrap().as_slice(),
        [Duration::from_secs(1)]
    );
    assert_eq!(result.cost.unwrap().used, 42.5);
}

#[tokio::test]
async fn production_fallback_preserves_console_error_precedence() {
    let transport = FakeWebTransport::new(true);
    let ctx = FetchContext {
        workspace_id: Some("wrk_console".to_string()),
        web_timeout: 1,
        requires_optional_usage_completeness: true,
        ..FetchContext::default()
    };

    let error = OpenCodeGoProvider::fetch_with_transport(
        &ctx,
        "auth=legacy; __Host-console_session=console",
        Arc::clone(&transport),
    )
    .await
    .unwrap_err();

    assert!(matches!(
        error,
        ProviderError::Other(message) if message == "console usage unavailable"
    ));
    assert_eq!(transport.resolver_calls.load(Ordering::SeqCst), 1);
    assert!(transport.usage_sessions.lock().unwrap().is_empty());
    assert!(transport.balance_sessions.lock().unwrap().is_empty());
}

/// Context built the way the shell builds it: manual cookie source with a
/// stored cookie and the given configured usage source.
fn manual_cookie_context(usage_source: &str) -> FetchContext {
    let mut settings = crate::settings::Settings::default();
    settings.set_cookie_source(ProviderId::OpenCodeGo, "manual");
    settings.set_usage_source(ProviderId::OpenCodeGo, usage_source);
    let mut cookies = crate::settings::ManualCookies::default();
    cookies.set(ProviderId::OpenCodeGo.cli_name(), "auth=fixture");
    crate::providers::build_fetch_context(
        ProviderId::OpenCodeGo,
        &settings,
        &cookies,
        &crate::settings::ApiKeys::default(),
        None,
    )
}

#[test]
fn manual_cookie_keeps_the_configured_opencode_go_source() {
    for (configured, expected) in [
        ("cli", SourceMode::Cli),
        ("web", SourceMode::Web),
        ("auto", SourceMode::Auto),
    ] {
        let ctx = manual_cookie_context(configured);
        assert_eq!(ctx.source_mode, expected, "configured {configured}");
        assert_eq!(
            ctx.manual_cookie_header.as_deref(),
            Some("auth=fixture"),
            "configured {configured} keeps the cookie"
        );
    }
    // Auto with a manual cookie stays web-first, as before.
    assert!(manual_cookie_context("auto").auto_prefer_web);

    // Providers that do not opt in keep routing a manual cookie to Web.
    let mut settings = crate::settings::Settings::default();
    settings.set_cookie_source(ProviderId::Cursor, "manual");
    settings.set_usage_source(ProviderId::Cursor, "auto");
    let mut cookies = crate::settings::ManualCookies::default();
    cookies.set(
        ProviderId::Cursor.cli_name(),
        "WorkosCursorSessionToken=fixture",
    );
    let cursor = crate::providers::build_fetch_context(
        ProviderId::Cursor,
        &settings,
        &cookies,
        &crate::settings::ApiKeys::default(),
        None,
    );
    assert_eq!(cursor.source_mode, SourceMode::Web);
}

/// Manual is the default cookie source. Without a cookie it names no account,
/// so Auto must still reach the API key or the OpenCode CLI login.
#[test]
fn default_settings_let_auto_use_the_api_key_or_cli_login() {
    let build = |usage_source: &str, api_key: Option<&str>| {
        let mut settings = crate::settings::Settings::default();
        settings.set_usage_source(ProviderId::OpenCodeGo, usage_source);
        let mut keys = crate::settings::ApiKeys::default();
        if let Some(key) = api_key {
            keys.set(ProviderId::OpenCodeGo.cli_name(), key, None);
        }
        crate::providers::build_fetch_context(
            ProviderId::OpenCodeGo,
            &settings,
            &crate::settings::ManualCookies::default(),
            &keys,
            None,
        )
    };

    for api_key in [None, Some("go-test")] {
        let ctx = build("auto", api_key);
        assert_eq!(ctx.source_mode, SourceMode::Auto, "key {api_key:?}");
        assert!(!OpenCodeGoProvider::auto_prefers_web_first(&ctx));
        assert!(!usage_api::is_explicitly_scoped(&ctx));
        assert_eq!(ctx.api_key.as_deref(), api_key);
    }
    for (configured, expected) in [("cli", SourceMode::Cli), ("web", SourceMode::Web)] {
        assert_eq!(build(configured, None).source_mode, expected);
    }
}

/// Other providers read `auto_prefer_web` too: for Grok it blocks the browser
/// fallback, so an empty manual source must keep setting it there.
#[test]
fn empty_manual_cookie_source_still_scopes_other_providers() {
    for id in [ProviderId::Grok, ProviderId::AlibabaTokenPlan] {
        let mut settings = crate::settings::Settings::default();
        settings.set_cookie_source(id, "manual");
        let ctx = crate::providers::build_fetch_context(
            id,
            &settings,
            &crate::settings::ManualCookies::default(),
            &crate::settings::ApiKeys::default(),
            None,
        );
        assert!(ctx.auto_prefer_web, "{id:?}");
    }
}

fn local_history_snapshot() -> local::LocalUsageSnapshot {
    local::LocalUsageSnapshot {
        rolling_usage_percent: 25.0,
        weekly_usage_percent: 10.0,
        monthly_usage_percent: 5.0,
        rolling_reset_in_sec: 3600,
        weekly_reset_in_sec: 86_400,
        monthly_reset_in_sec: 864_000,
    }
}

/// A local scan that finishes only after `release`, then reports on `finished`.
fn gated_local_scan() -> (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
    LocalScan,
) {
    let (release, gate) = tokio::sync::oneshot::channel::<()>();
    let (done, finished) = tokio::sync::oneshot::channel::<()>();
    let scan = tokio::spawn(async move {
        gate.await.ok();
        done.send(()).ok();
        Ok(local_history_snapshot())
    });
    (release, finished, scan)
}

fn cli_quota() -> ProviderFetchResult {
    let rolling = (40.0, Utc::now() + chrono::Duration::hours(1));
    ProviderFetchResult::new(go_snapshot(rolling, None, None), LOCAL_CLI_SOURCE_LABEL)
}

const JOIN_LIMIT: Duration = Duration::from_millis(500);

#[tokio::test]
async fn late_local_history_does_not_hold_back_remote_quota() {
    let (release, finished, scan) = gated_local_scan();

    let result = tokio::time::timeout(
        JOIN_LIMIT,
        join_local_estimate(scan, Duration::ZERO, async {
            RemoteOverlay::Quota(Box::new(cli_quota()))
        }),
    )
    .await
    .expect("Auto must not wait past the budget for local history")
    .unwrap();

    assert_eq!(result.source_label, "cli");
    assert_eq!(result.usage.primary.used_percent, 40.0);
    assert!(!result.quota_estimated);

    release.send(()).unwrap();
    tokio::time::timeout(JOIN_LIMIT, finished)
        .await
        .expect("the late scan keeps running to warm the scan cache")
        .unwrap();
}

#[tokio::test]
async fn without_remote_quota_auto_waits_for_the_same_scan() {
    let (release, _finished, scan) = gated_local_scan();

    let result = tokio::time::timeout(
        JOIN_LIMIT,
        join_local_estimate(scan, Duration::ZERO, async move {
            release.send(()).unwrap();
            RemoteOverlay::Estimate(None)
        }),
    )
    .await
    .expect("remote quota must be tried before late local history finishes")
    .unwrap();

    assert_eq!(result.source_label, LOCAL_ESTIMATE_SOURCE_LABEL);
    assert!(result.quota_estimated);
    assert_eq!(result.usage.primary.used_percent, 25.0);
}

#[tokio::test]
async fn local_history_within_the_budget_keeps_the_combined_source() {
    assert_eq!(LOCAL_HISTORY_SCAN_BUDGET, Duration::from_secs(5));
    let scan = tokio::spawn(async { Ok(local_history_snapshot()) });

    let result = join_local_estimate(scan, LOCAL_HISTORY_SCAN_BUDGET, async {
        RemoteOverlay::Quota(Box::new(cli_quota()))
    })
    .await
    .unwrap();

    assert_eq!(result.source_label, LOCAL_CLI_SOURCE_LABEL);
    assert_eq!(result.usage.primary.used_percent, 40.0);
}

#[tokio::test]
async fn local_history_failure_within_the_budget_skips_remote_quota() {
    let remote_ran = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let scan = tokio::spawn(async { Err(ProviderError::NotInstalled("no OpenCode".into())) });

    let flag = Arc::clone(&remote_ran);
    let result = join_local_estimate(scan, LOCAL_HISTORY_SCAN_BUDGET, async move {
        flag.store(true, Ordering::SeqCst);
        RemoteOverlay::Estimate(None)
    })
    .await;

    assert!(matches!(result, Err(ProviderError::NotInstalled(_))));
    assert!(!remote_ran.load(Ordering::SeqCst));
}
