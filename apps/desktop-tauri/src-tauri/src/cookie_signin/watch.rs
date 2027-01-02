//! Waits for a sign-in window to hold a session cookie.

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use codexbar::core::{CookieSignInSpec, SignInPage};
use tokio::sync::Notify;
use tokio::time::Instant;

use super::host::SignInHost;

/// Catches a sign-in that finishes without loading a new page.
const POLL_INTERVAL: Duration = Duration::from_millis(750);

/// How long the session cookie must stay the same before it is saved, so a
/// site that writes it in several parts can finish.
const SETTLE_INTERVAL: Duration = Duration::from_millis(400);

/// WebView2 normally answers a cookie read within milliseconds.
const READ_TIMEOUT: Duration = Duration::from_secs(10);

/// How a sign-in ended. No `Debug`: the header is a secret.
pub(crate) enum SignInResult {
    SignedIn { cookie_header: String },
    Cancelled,
    TimedOut,
}

/// What the window's callbacks report to [`until_signed_in`].
///
/// The callbacks only store a value and return. Reading cookies inside a
/// WebView2 callback deadlocks (wry#583).
#[derive(Default)]
pub(crate) struct SignInSignals {
    page: Mutex<Option<SignInPage>>,
    stopped: AtomicBool,
    changed: Notify,
}

impl SignInSignals {
    /// The window finished loading `url`.
    #[cfg_attr(
        not(any(windows, test)),
        expect(dead_code, reason = "only the Windows host reports pages")
    )]
    pub(crate) fn page_loaded(&self, url: &str) {
        *self.page.lock().unwrap_or_else(PoisonError::into_inner) = SignInPage::from_url(url);
        self.changed.notify_one();
    }

    /// The user closed the window or cancelled.
    pub(crate) fn stop(&self) {
        self.stopped.store(true, Ordering::Release);
        self.changed.notify_one();
    }

    pub(crate) fn is_stopped(&self) -> bool {
        self.stopped.load(Ordering::Acquire)
    }

    fn page(&self) -> Option<SignInPage> {
        self.page
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Reads the window's cookies until two reads in a row, taken
/// [`SETTLE_INTERVAL`] apart, give the same session cookie.
pub(super) async fn until_signed_in<H: SignInHost>(
    spec: &CookieSignInSpec,
    signals: &SignInSignals,
    window: &H,
    timeout: Duration,
) -> Result<SignInResult, String> {
    let deadline = Instant::now() + timeout;
    let mut last_seen: Option<String> = None;
    loop {
        if signals.is_stopped() {
            return Ok(SignInResult::Cancelled);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(SignInResult::TimedOut);
        }
        let seen = session_cookie(spec, signals, window).await?;
        // The user may have closed the window while its cookies were read.
        if signals.is_stopped() {
            return Ok(SignInResult::Cancelled);
        }
        match seen {
            Some(cookie_header) if last_seen.as_ref() == Some(&cookie_header) => {
                return Ok(SignInResult::SignedIn { cookie_header });
            }
            Some(cookie_header) => {
                last_seen = Some(cookie_header);
                tokio::time::sleep(SETTLE_INTERVAL).await;
            }
            None => {
                last_seen = None;
                wait_for_change(signals, POLL_INTERVAL.min(remaining)).await;
            }
        }
    }
}

async fn session_cookie<H: SignInHost>(
    spec: &CookieSignInSpec,
    signals: &SignInSignals,
    window: &H,
) -> Result<Option<String>, String> {
    if !signals
        .page()
        .is_some_and(|page| spec.is_signed_in_page(&page))
    {
        return Ok(None);
    }
    // A read that never returns ends the sign-in instead of being retried: a
    // second read on top of it could deadlock the window.
    let cookies = bounded(window.read_cookies(spec.cookie_url)).await?;
    Ok(spec.session_cookie_header(&cookies))
}

async fn bounded<T>(read: impl Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::time::timeout(READ_TIMEOUT, read)
        .await
        .map_err(|_| "The sign-in window stopped responding".to_string())?
}

async fn wait_for_change(signals: &SignInSignals, limit: Duration) {
    // Reaching the limit is the normal poll tick.
    let _ = tokio::time::timeout(limit, signals.changed.notified()).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::core::SignInCookie;
    use std::collections::VecDeque;

    const SPEC: CookieSignInSpec = CookieSignInSpec {
        login_url: "https://example.com/signin",
        cookie_url: "https://example.com/",
        session_cookies: &["session"],
        chunked_session_cookies: &["session"],
        signed_out_paths: &["/signin"],
    };
    const LONG: Duration = Duration::from_secs(30);

    /// Answers each read with the next cookie jar and then keeps the last one.
    struct FakeWindow {
        jars: Mutex<VecDeque<Vec<SignInCookie>>>,
        reads: Mutex<usize>,
        stop_on_read: Option<std::sync::Arc<SignInSignals>>,
    }

    impl FakeWindow {
        fn new(jars: &[&[(&str, &str)]]) -> Self {
            let jar = |pairs: &&[(&str, &str)]| {
                pairs
                    .iter()
                    .map(|(name, value)| SignInCookie {
                        name: (*name).to_string(),
                        value: (*value).to_string(),
                    })
                    .collect()
            };
            Self {
                jars: Mutex::new(jars.iter().map(jar).collect()),
                reads: Mutex::new(0),
                stop_on_read: None,
            }
        }

        fn reads(&self) -> usize {
            *self.reads.lock().unwrap()
        }
    }

    impl SignInHost for FakeWindow {
        async fn read_cookies(&self, url: &str) -> Result<Vec<SignInCookie>, String> {
            assert_eq!(url, SPEC.cookie_url);
            *self.reads.lock().unwrap() += 1;
            if let Some(signals) = &self.stop_on_read {
                signals.stop();
            }
            let mut jars = self.jars.lock().unwrap();
            if jars.len() > 1 {
                return Ok(jars.pop_front().unwrap());
            }
            Ok(jars.front().cloned().unwrap_or_default())
        }

        async fn close(self) {}
    }

    fn block_on<T>(future: impl Future<Output = T>) -> T {
        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn run(signals: &SignInSignals, window: &FakeWindow, timeout: Duration) -> SignInResult {
        match block_on(until_signed_in(&SPEC, signals, window, timeout)) {
            Ok(result) => result,
            Err(error) => panic!("{error}"),
        }
    }

    #[test]
    fn returns_only_the_session_cookie_once_the_user_is_signed_in() {
        let signals = SignInSignals::default();
        signals.page_loaded("https://example.com/home");
        let window = FakeWindow::new(&[&[("_ga", "1")], &[("_ga", "1"), ("session", "abc")]]);
        let SignInResult::SignedIn { cookie_header } = run(&signals, &window, LONG) else {
            panic!("expected a session");
        };
        assert_eq!(cookie_header, "session=abc");
    }

    #[test]
    fn waits_for_a_cookie_that_is_still_being_written() {
        let signals = SignInSignals::default();
        signals.page_loaded("https://example.com/home");
        let window = FakeWindow::new(&[
            &[("session.0", "a")],
            &[("session.0", "a"), ("session.1", "b")],
        ]);
        let SignInResult::SignedIn { cookie_header } = run(&signals, &window, LONG) else {
            panic!("expected a session");
        };
        assert_eq!(cookie_header, "session.0=a; session.1=b");
        assert_eq!(window.reads(), 3);
    }

    #[test]
    fn never_reads_cookies_before_the_providers_own_signed_in_page() {
        for page in [
            None,
            Some("https://example.com/signin"),
            Some("https://login.example.net/"),
        ] {
            let signals = SignInSignals::default();
            if let Some(page) = page {
                signals.page_loaded(page);
            }
            let window = FakeWindow::new(&[&[("session", "abc")]]);
            let result = run(&signals, &window, Duration::from_millis(50));
            assert!(matches!(result, SignInResult::TimedOut), "{page:?}");
            assert_eq!(window.reads(), 0, "{page:?}");
        }
    }

    #[test]
    fn stopping_wins_over_a_session_cookie_read_at_the_same_moment() {
        let signals = std::sync::Arc::new(SignInSignals::default());
        signals.page_loaded("https://example.com/home");
        let mut window = FakeWindow::new(&[&[("session", "abc")]]);
        window.stop_on_read = Some(std::sync::Arc::clone(&signals));
        let result = run(&signals, &window, LONG);
        assert!(matches!(result, SignInResult::Cancelled));
        assert_eq!(window.reads(), 1);
    }

    #[test]
    fn stopping_ends_the_wait_without_a_poll_tick() {
        let signals = SignInSignals::default();
        signals.stop();
        let window = FakeWindow::new(&[]);
        let result = run(&signals, &window, LONG);
        assert!(matches!(result, SignInResult::Cancelled));
        assert_eq!(window.reads(), 0);
    }
}
