//! Session enrichment for the local estimate (upstream #4410 / #4445).
//!
//! Without an authoritative API result, Auto overlays Console quota from a
//! provided session or, when none is provided, from a browser session found
//! with the shared browser order. A missing, blocked, or rejected discovered
//! session keeps the local estimate. Cookie source Off (signalled by the shell
//! as `manual_cookie_missing`) never reads a browser.

use std::sync::Arc;

use super::transport::WebTransport;
use super::{OpenCodeGoProvider, RemoteOverlay, WebCookieSession};
use crate::core::{FetchContext, ProviderError, ProviderFetchResult, SourceMode};

pub(super) const LOCAL_WEB_SOURCE_LABEL: &str = "local+web";
/// Error text for an account that is signed in without a Go subscription.
pub(super) const NO_SUBSCRIPTION: &str = "No OpenCode Go subscription is available";
pub(super) const COOKIE_DOMAINS: &[&str] = &["opencode.ai"];

/// Where the web session for an overlay or Zen balance comes from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) enum SessionCookie {
    /// A stored manual cookie or a selected token account's cookie.
    Provided(String),
    /// No session was provided; the browsers may be read.
    Discover,
    /// The user turned cookies off; no browser may be read.
    Disabled,
}

impl SessionCookie {
    pub(super) fn for_context(ctx: &FetchContext) -> Self {
        match ctx
            .manual_cookie_header
            .as_deref()
            .map(str::trim)
            .filter(|header| !header.is_empty())
        {
            Some(header) => Self::Provided(header.to_string()),
            None if ctx.manual_cookie_missing => Self::Disabled,
            None => Self::Discover,
        }
    }

    /// The session whose Zen balance may sit beside an API-key quota.
    pub(super) fn for_api_quota(self, source_mode: SourceMode) -> Self {
        match self {
            Self::Discover if source_mode == SourceMode::Auto => Self::Disabled,
            session => session,
        }
    }

    /// Resolve to a header. `discover` runs only for [`Self::Discover`].
    pub(super) fn resolve(
        self,
        discover: impl FnOnce() -> Result<String, ProviderError>,
    ) -> Option<String> {
        match self {
            Self::Provided(header) => Some(header),
            Self::Disabled => None,
            Self::Discover => match discover() {
                Ok(header) if !header.trim().is_empty() => Some(header),
                Ok(_) => None,
                Err(error) => {
                    tracing::debug!("OpenCode Go browser session discovery found none: {error}");
                    None
                }
            },
        }
    }
}

pub(super) fn discover_browser_session() -> Result<String, ProviderError> {
    crate::providers::browser_cookie_header(COOKIE_DOMAINS)
}

impl OpenCodeGoProvider {
    /// Authoritative Console quota from the first usable session. A rejected
    /// session, or an account without a Go subscription, moves on to the next
    /// one; any other failure still tries the optional Zen balance with that
    /// session. With no quota anywhere, the first account without a
    /// subscription may still supply its Zen balance.
    pub(super) async fn sessions_quota<T: WebTransport>(
        ctx: &FetchContext,
        cookie_headers: impl Iterator<Item = String>,
        transport: Arc<T>,
    ) -> RemoteOverlay {
        let mut unsubscribed = None;
        for cookie_header in cookie_headers {
            match Self::fetch_with_transport(ctx, &cookie_header, Arc::clone(&transport)).await {
                Ok(mut web) => {
                    web.source_label = LOCAL_WEB_SOURCE_LABEL.to_string();
                    return RemoteOverlay::Quota(Box::new(web));
                }
                Err(ProviderError::AuthRequired | ProviderError::NoCookies) => continue,
                Err(ProviderError::Parse(message)) if message == NO_SUBSCRIPTION => {
                    unsubscribed.get_or_insert(cookie_header);
                }
                Err(error) => {
                    tracing::debug!(
                        "OpenCode Go session overlay unavailable; keeping estimate: {error}"
                    );
                    return RemoteOverlay::Estimate(if ctx.include_credits {
                        Self::session_zen_balance(ctx, &cookie_header, transport).await
                    } else {
                        None
                    });
                }
            }
        }
        match unsubscribed {
            Some(cookie_header) if ctx.include_credits => RemoteOverlay::Estimate(
                Self::session_zen_balance(ctx, &cookie_header, transport).await,
            ),
            _ => RemoteOverlay::Estimate(None),
        }
    }

    /// Authoritative Console quota from a session. Errors never escape: a
    /// rejected session adds nothing, and any other failure still tries the
    /// optional Zen balance with the same session.
    pub(super) async fn session_quota<T: WebTransport>(
        ctx: &FetchContext,
        cookie_header: Option<String>,
        transport: Arc<T>,
    ) -> RemoteOverlay {
        Self::sessions_quota(ctx, cookie_header.into_iter(), transport).await
    }

    pub(super) async fn session_zen_balance<T: WebTransport>(
        ctx: &FetchContext,
        cookie_header: &str,
        transport: Arc<T>,
    ) -> Option<f64> {
        let cookies = WebCookieSession::new(cookie_header);
        let (task, started) = Self::spawn_zen_balance_task(
            Arc::clone(&transport),
            &cookies,
            ctx.workspace_id.as_deref(),
            ctx.web_timeout,
        );
        Self::finish_zen_balance(
            transport,
            &cookies,
            task,
            started,
            ctx.requires_optional_usage_completeness,
        )
        .await
    }

    /// Attach an optional Zen balance without changing the result's source or
    /// pace authority.
    pub(super) fn with_session_balance(
        result: ProviderFetchResult,
        balance: Option<f64>,
    ) -> ProviderFetchResult {
        if balance.is_none() {
            return result;
        }
        let pace_authoritative = result.pace_authoritative;
        let quota_estimated = result.quota_estimated;
        let mut enriched = Self::with_zen_balance(result.usage, &result.source_label, balance);
        enriched.pace_authoritative = pace_authoritative;
        enriched.quota_estimated = quota_estimated;
        enriched
    }
}

#[cfg(test)]
mod tests {
    use super::super::{console, legacy};
    use super::*;
    use crate::core::{RateWindow, UsageSnapshot};
    use async_trait::async_trait;
    use std::cell::Cell;
    use std::sync::Mutex;
    use std::time::Duration;

    const CONSOLE_COOKIE: &str = "__Host-console_session=console";

    enum UsageOutcome {
        Quota(f64),
        QuotaExcept(&'static str, f64),
        UnsubscribedExcept(&'static str, f64),
        UnsubscribedThenRejected(&'static str, f64),
        Rejected,
        Unavailable,
    }

    struct FakeConsole {
        usage: UsageOutcome,
        balance: Option<f64>,
        usage_cookies: Mutex<Vec<String>>,
    }

    impl FakeConsole {
        fn new(usage: UsageOutcome, balance: Option<f64>) -> Arc<Self> {
            Arc::new(Self {
                usage,
                balance,
                usage_cookies: Mutex::new(Vec::new()),
            })
        }
    }

    #[async_trait]
    impl WebTransport for FakeConsole {
        type LegacySession = ();

        async fn fetch_workspace_id(
            &self,
            _cookie_header: &str,
            _timeout: Duration,
        ) -> Result<String, ProviderError> {
            Ok("wrk_discovered".to_string())
        }

        async fn fetch_console_usage(
            &self,
            _workspace_id: &str,
            cookie_header: &str,
            _timeout: Duration,
        ) -> Result<console::ConsoleUsage, ProviderError> {
            self.usage_cookies
                .lock()
                .unwrap()
                .push(cookie_header.to_string());
            match self.usage {
                UsageOutcome::Quota(percent) => Ok(console::ConsoleUsage::Snapshot(Box::new(
                    UsageSnapshot::new(RateWindow::with_details(percent, Some(300), None, None)),
                ))),
                UsageOutcome::QuotaExcept(stale, _) if cookie_header.contains(stale) => {
                    Err(ProviderError::AuthRequired)
                }
                UsageOutcome::QuotaExcept(_, percent) => Ok(console::ConsoleUsage::Snapshot(
                    Box::new(UsageSnapshot::new(RateWindow::with_details(
                        percent,
                        Some(300),
                        None,
                        None,
                    ))),
                )),
                UsageOutcome::UnsubscribedExcept(subscribed, percent)
                    if cookie_header.contains(subscribed) =>
                {
                    Ok(console::ConsoleUsage::Snapshot(Box::new(
                        UsageSnapshot::new(RateWindow::with_details(
                            percent,
                            Some(300),
                            None,
                            None,
                        )),
                    )))
                }
                UsageOutcome::UnsubscribedExcept(..) => Ok(console::ConsoleUsage::NoSubscription),
                UsageOutcome::UnsubscribedThenRejected(subscribed, percent)
                    if cookie_header.contains(subscribed) =>
                {
                    Ok(console::ConsoleUsage::Snapshot(Box::new(
                        UsageSnapshot::new(RateWindow::with_details(
                            percent,
                            Some(300),
                            None,
                            None,
                        )),
                    )))
                }
                UsageOutcome::UnsubscribedThenRejected(..) if cookie_header.contains("stale") => {
                    Err(ProviderError::AuthRequired)
                }
                UsageOutcome::UnsubscribedThenRejected(..) => {
                    Ok(console::ConsoleUsage::NoSubscription)
                }
                UsageOutcome::Rejected => Err(ProviderError::AuthRequired),
                UsageOutcome::Unavailable => {
                    Err(ProviderError::Other("console unavailable".to_string()))
                }
            }
        }

        async fn fetch_console_balance(
            &self,
            _workspace_id: &str,
            _cookie_header: &str,
            _timeout: Duration,
        ) -> Result<Option<f64>, ProviderError> {
            Ok(self.balance)
        }

        async fn resolve_legacy_session(
            &self,
            _cookies: &WebCookieSession,
        ) -> Result<Self::LegacySession, ProviderError> {
            panic!("console-only sessions never resolve a legacy session")
        }

        async fn fetch_legacy_usage(
            &self,
            _session: &Self::LegacySession,
        ) -> Result<legacy::LegacyUsage, ProviderError> {
            panic!("console-only sessions never fetch legacy usage")
        }

        async fn fetch_legacy_balance(
            &self,
            _session: &Self::LegacySession,
            _timeout: Duration,
        ) -> Result<Option<f64>, ProviderError> {
            panic!("console-only sessions never fetch a legacy balance")
        }
    }

    fn local_estimate() -> ProviderFetchResult {
        ProviderFetchResult::new(
            UsageSnapshot::new(RateWindow::with_details(10.0, Some(300), None, None)),
            super::super::LOCAL_ESTIMATE_SOURCE_LABEL,
        )
        .with_non_authoritative_pace()
        .with_estimated_quota()
    }

    fn completeness_ctx() -> FetchContext {
        FetchContext {
            web_timeout: 1,
            requires_optional_usage_completeness: true,
            ..FetchContext::default()
        }
    }

    #[test]
    fn provided_session_wins_over_discovery_and_off_never_discovers() {
        let discovered = Cell::new(0);
        let discover = || {
            discovered.set(discovered.get() + 1);
            Ok("from=browser".to_string())
        };

        let provided = FetchContext {
            manual_cookie_header: Some("  from=manual ".to_string()),
            manual_cookie_missing: true,
            ..FetchContext::default()
        };
        assert_eq!(
            SessionCookie::for_context(&provided),
            SessionCookie::Provided("from=manual".to_string())
        );
        assert_eq!(
            SessionCookie::for_context(&provided).resolve(discover),
            Some("from=manual".to_string())
        );

        let off = FetchContext {
            manual_cookie_header: Some("   ".to_string()),
            manual_cookie_missing: true,
            ..FetchContext::default()
        };
        assert_eq!(SessionCookie::for_context(&off), SessionCookie::Disabled);
        assert_eq!(SessionCookie::for_context(&off).resolve(discover), None);
        assert_eq!(discovered.get(), 0);

        let auto = FetchContext::default();
        assert_eq!(SessionCookie::for_context(&auto), SessionCookie::Discover);
        assert_eq!(
            SessionCookie::for_context(&auto).resolve(discover),
            Some("from=browser".to_string())
        );
        assert_eq!(discovered.get(), 1);
    }

    #[test]
    fn missing_or_blocked_browser_sessions_resolve_to_none() {
        assert_eq!(
            SessionCookie::Discover.resolve(|| Err(ProviderError::NoCookies)),
            None
        );
        assert_eq!(
            SessionCookie::Discover
                .resolve(|| Err(ProviderError::Other("App-Bound Encryption".to_string()))),
            None
        );
        assert_eq!(
            SessionCookie::Discover.resolve(|| Ok(" ".to_string())),
            None
        );
    }

    #[tokio::test]
    async fn discovered_session_overlays_authoritative_console_quota() {
        let transport = FakeConsole::new(UsageOutcome::Quota(42.0), Some(7.5));
        let result = OpenCodeGoProvider::session_quota(
            &completeness_ctx(),
            Some(CONSOLE_COOKIE.to_string()),
            Arc::clone(&transport),
        )
        .await
        .over(local_estimate());

        assert_eq!(result.source_label, LOCAL_WEB_SOURCE_LABEL);
        assert!(result.pace_authoritative);
        assert!(!result.quota_estimated, "Console quota is not an estimate");
        assert_eq!(result.usage.primary.used_percent, 42.0);
        assert_eq!(result.cost.unwrap().used, 7.5);
        assert_eq!(
            transport.usage_cookies.lock().unwrap().as_slice(),
            [CONSOLE_COOKIE]
        );
    }

    #[tokio::test]
    async fn rejected_session_keeps_the_local_estimate() {
        let transport = FakeConsole::new(UsageOutcome::Rejected, Some(7.5));
        let result = OpenCodeGoProvider::session_quota(
            &completeness_ctx(),
            Some(CONSOLE_COOKIE.to_string()),
            transport,
        )
        .await
        .over(local_estimate());

        assert_eq!(
            result.source_label,
            super::super::LOCAL_ESTIMATE_SOURCE_LABEL
        );
        assert!(!result.pace_authoritative);
        assert!(result.quota_estimated);
        assert_eq!(result.usage.primary.used_percent, 10.0);
        assert!(result.cost.is_none());
    }

    #[tokio::test]
    async fn unavailable_console_keeps_the_estimate_with_zen_balance() {
        let transport = FakeConsole::new(UsageOutcome::Unavailable, Some(7.5));
        let result = OpenCodeGoProvider::session_quota(
            &completeness_ctx(),
            Some(CONSOLE_COOKIE.to_string()),
            transport,
        )
        .await
        .over(local_estimate());

        assert_eq!(
            result.source_label,
            super::super::LOCAL_ESTIMATE_SOURCE_LABEL
        );
        assert!(!result.pace_authoritative, "estimate must stay estimated");
        assert!(
            result.quota_estimated,
            "the Zen balance keeps the estimate marker"
        );
        assert_eq!(result.usage.primary.used_percent, 10.0);
        assert_eq!(result.cost.unwrap().used, 7.5);
    }

    #[tokio::test]
    async fn stale_browser_session_moves_on_to_the_next_browser() {
        let transport = FakeConsole::new(UsageOutcome::QuotaExcept("stale", 42.0), Some(7.5));
        let stale = "__Host-console_session=stale";
        let result = OpenCodeGoProvider::sessions_quota(
            &completeness_ctx(),
            [stale.to_string(), CONSOLE_COOKIE.to_string()].into_iter(),
            Arc::clone(&transport),
        )
        .await
        .over(local_estimate());

        assert_eq!(result.source_label, LOCAL_WEB_SOURCE_LABEL);
        assert_eq!(result.usage.primary.used_percent, 42.0);
        assert_eq!(
            transport.usage_cookies.lock().unwrap().as_slice(),
            [stale, CONSOLE_COOKIE]
        );
    }

    #[tokio::test]
    async fn account_without_a_subscription_moves_on_to_the_next_browser() {
        let free = "__Host-console_session=free";
        for (sessions, percent, asked) in [
            (vec![free, CONSOLE_COOKIE], Some(42.0), 2),
            (vec![free], None, 1),
        ] {
            let transport = FakeConsole::new(
                UsageOutcome::UnsubscribedExcept("console_session=console", 42.0),
                Some(7.5),
            );
            let overlay = OpenCodeGoProvider::sessions_quota(
                &completeness_ctx(),
                sessions.into_iter().map(str::to_string),
                Arc::clone(&transport),
            )
            .await;

            match (percent, overlay) {
                (Some(percent), RemoteOverlay::Quota(result)) => {
                    assert_eq!(result.usage.primary.used_percent, percent);
                }
                (None, RemoteOverlay::Estimate(balance)) => assert_eq!(balance, Some(7.5)),
                _ => panic!("wrong overlay for {asked} session(s)"),
            }
            assert_eq!(transport.usage_cookies.lock().unwrap().len(), asked);
        }
    }

    #[tokio::test]
    async fn web_fetch_moves_past_an_account_without_a_subscription() {
        let free = "__Host-console_session=free";
        let ctx = FetchContext {
            workspace_id: Some("wrk_console".to_string()),
            web_timeout: 1,
            requires_optional_usage_completeness: true,
            ..FetchContext::default()
        };
        let transport = FakeConsole::new(
            UsageOutcome::UnsubscribedExcept("console_session=console", 42.0),
            Some(7.5),
        );
        let result = OpenCodeGoProvider::fetch_web_sessions(
            &ctx,
            [free.to_string(), CONSOLE_COOKIE.to_string()].into_iter(),
            Arc::clone(&transport),
        )
        .await
        .expect("the subscribed session answers");
        assert_eq!(result.usage.primary.used_percent, 42.0);
        assert_eq!(
            transport.usage_cookies.lock().unwrap().as_slice(),
            [free, CONSOLE_COOKIE]
        );

        let free_only = FakeConsole::new(
            UsageOutcome::UnsubscribedExcept("console_session=console", 42.0),
            Some(7.5),
        );
        let error =
            OpenCodeGoProvider::fetch_web_sessions(&ctx, [free.to_string()].into_iter(), free_only)
                .await
                .expect_err("no browser has a subscription");
        assert!(matches!(
            error,
            super::super::BrowserSessionMiss::Unsubscribed(ProviderError::Parse(message))
                if message == NO_SUBSCRIPTION
        ));

        let stale = "__Host-console_session=stale";
        let mixed = FakeConsole::new(
            UsageOutcome::UnsubscribedThenRejected("console_session=console", 42.0),
            Some(7.5),
        );
        let error = OpenCodeGoProvider::fetch_web_sessions(
            &ctx,
            [free.to_string(), stale.to_string()].into_iter(),
            Arc::clone(&mixed),
        )
        .await
        .expect_err("no browser has a subscription");
        assert!(matches!(
            error,
            super::super::BrowserSessionMiss::Unsubscribed(ProviderError::Parse(message))
                if message == NO_SUBSCRIPTION
        ));
        assert_eq!(
            mixed.usage_cookies.lock().unwrap().as_slice(),
            [free, stale]
        );

        let provided = FakeConsole::new(
            UsageOutcome::UnsubscribedExcept("console_session=console", 42.0),
            Some(7.5),
        );
        let error = OpenCodeGoProvider::fetch_with_transport(&ctx, free, Arc::clone(&provided))
            .await
            .expect_err("a provided cookie fails immediately");
        assert!(matches!(
            error,
            ProviderError::Parse(message) if message == NO_SUBSCRIPTION
        ));
        assert_eq!(provided.usage_cookies.lock().unwrap().as_slice(), [free]);
    }

    #[test]
    fn api_quota_never_uses_an_automatically_discovered_session() {
        assert_eq!(
            SessionCookie::Discover.for_api_quota(SourceMode::Auto),
            SessionCookie::Disabled
        );
        assert_eq!(
            SessionCookie::Discover.for_api_quota(SourceMode::Cli),
            SessionCookie::Discover
        );
        assert_eq!(
            SessionCookie::Provided("x".to_string()).for_api_quota(SourceMode::Auto),
            SessionCookie::Provided("x".to_string())
        );
        assert_eq!(
            SessionCookie::Disabled.for_api_quota(SourceMode::Auto),
            SessionCookie::Disabled
        );
    }

    #[tokio::test]
    async fn no_session_keeps_the_estimate_without_web_requests() {
        let transport = FakeConsole::new(UsageOutcome::Quota(42.0), Some(7.5));
        let result =
            OpenCodeGoProvider::session_quota(&completeness_ctx(), None, Arc::clone(&transport))
                .await
                .over(local_estimate());

        assert_eq!(
            result.source_label,
            super::super::LOCAL_ESTIMATE_SOURCE_LABEL
        );
        assert!(transport.usage_cookies.lock().unwrap().is_empty());
    }
}
