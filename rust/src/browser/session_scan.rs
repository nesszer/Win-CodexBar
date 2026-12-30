//! Lazy, one-browser-at-a-time cookie scan.
//!
//! Reading a browser's cookie store copies its SQLite database and, for
//! Chromium browsers, decrypts every matching value with DPAPI/AES-GCM. The
//! scan therefore reads the next browser only when the caller asks for another
//! candidate, so a caller that accepts the first browser's session never
//! touches the others. Callers that validate a session (an HTTP request) and
//! see it rejected simply ask for the next candidate instead of being stuck
//! with the first browser that holds any cookie for the domain.
//!
//! The scan is provider-agnostic: it knows browsers, domains and cookies, not
//! what a valid session looks like.

use super::cookies::{Cookie, CookieError, CookieExtractor, CookieRequestScope};
use super::detection::{BrowserDetector, BrowserType, DetectedBrowser};

/// Where browser installations and their cookies come from. The system store
/// reads real browser profiles; tests substitute an in-memory store.
pub trait BrowserCookieStore {
    /// Installed browsers in scan order. Must be cheap: it only discovers
    /// profile directories and never reads or decrypts cookies.
    fn detect_browsers(&self) -> Vec<DetectedBrowser>;

    /// Read (and decrypt) the cookies `browser` holds for `domain`.
    fn read_cookies(
        &self,
        browser: &DetectedBrowser,
        domain: &str,
    ) -> Result<Vec<Cookie>, CookieError>;
}

/// The real browser profiles on this machine (and the Windows host under WSL).
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemCookieStore;

impl BrowserCookieStore for SystemCookieStore {
    fn detect_browsers(&self) -> Vec<DetectedBrowser> {
        BrowserDetector::detect_all()
    }

    fn read_cookies(
        &self,
        browser: &DetectedBrowser,
        domain: &str,
    ) -> Result<Vec<Cookie>, CookieError> {
        CookieExtractor::extract_for_domain(browser, domain)
    }
}

/// One browser's cookies for one domain.
#[derive(Debug, Clone)]
pub struct BrowserCookieCandidate {
    pub browser: BrowserType,
    pub domain: String,
    pub cookies: Vec<Cookie>,
}

impl BrowserCookieCandidate {
    /// The `Cookie` request-header value for these cookies.
    pub fn header(&self) -> String {
        CookieExtractor::build_cookie_header(&self.cookies)
    }
}

/// How a multi-domain scan walks the browser × domain grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScanOrder {
    /// Every browser for the first domain, then every browser for the next.
    /// The first candidate is exactly the one the older first-match helpers
    /// returned.
    #[default]
    DomainMajor,
    /// Every domain for the first browser, then every domain for the next, so
    /// an earlier browser's session is always tried before a later browser's.
    BrowserMajor,
}

/// Iterator over browser cookie candidates for a list of domains.
///
/// Order is [`ScanOrder::DomainMajor`] unless [`BrowserCookieScan::browser_major`]
/// is used. Browsers follow `BrowserType::all()` order, or the explicit order
/// passed to [`BrowserCookieScan::with_browser_order`]. Browsers without
/// cookies for a domain, and browsers that fail to read, are skipped. A repeat
/// of the same header from the same browser under another domain is skipped
/// too, since it would only repeat a session the caller already tried.
pub struct BrowserCookieScan<S: BrowserCookieStore = SystemCookieStore> {
    store: S,
    domains: Vec<String>,
    browser_order: Option<Vec<BrowserType>>,
    request_scope: Option<CookieRequestScope>,
    browsers: Option<Vec<DetectedBrowser>>,
    order: ScanOrder,
    outer_index: usize,
    inner_index: usize,
    /// (browser, domain, header) of every candidate yielded so far.
    yielded: Vec<(BrowserType, String, String)>,
    /// A header repeated under another domain is a new session.
    per_domain_sessions: bool,
    /// Browsers App-Bound Encryption blocked, in scan order without repeats.
    app_bound_encryption_blocked: Vec<BrowserType>,
    /// Replace each browser with one entry per profile, so every candidate holds one profile's cookies.
    per_profile: bool,
}

impl BrowserCookieScan<SystemCookieStore> {
    /// Scan the real browser profiles for `domains`.
    pub fn new(domains: &[&str]) -> Self {
        Self::with_store(SystemCookieStore, domains)
    }
}

impl<S: BrowserCookieStore> BrowserCookieScan<S> {
    /// Scan `store` for `domains`. Nothing is read until the first `next()`.
    pub fn with_store(store: S, domains: &[&str]) -> Self {
        Self {
            store,
            domains: domains.iter().map(|domain| (*domain).to_string()).collect(),
            browser_order: None,
            request_scope: None,
            browsers: None,
            order: ScanOrder::DomainMajor,
            outer_index: 0,
            inner_index: 0,
            yielded: Vec::new(),
            per_domain_sessions: false,
            app_bound_encryption_blocked: Vec::new(),
            per_profile: false,
        }
    }

    /// Try every domain in one browser before moving to the next browser, for
    /// callers that validate each session and must prefer earlier browsers.
    pub fn browser_major(mut self) -> Self {
        self.order = ScanOrder::BrowserMajor;
        self
    }

    /// Yield a header again under another domain, for callers that send each
    /// domain's cookies to a different host. By default it is skipped.
    pub fn per_domain_sessions(mut self) -> Self {
        self.per_domain_sessions = true;
        self
    }

    /// Read each browser profile on its own, so every candidate holds one
    /// profile's cookies. For callers whose cookies are only valid as one
    /// profile's set. Off by default: a browser's profiles are merged.
    pub fn per_profile(mut self) -> Self {
        self.per_profile = true;
        self
    }

    /// Restrict the scan to `order` and try those browsers in that order, for
    /// callers that honor an explicit browser selection. Browsers absent from
    /// `order` are never read.
    pub fn with_browser_order(mut self, order: &[BrowserType]) -> Self {
        self.browser_order = Some(order.to_vec());
        self
    }

    /// Read `scope.scan_domain` and keep only the cookies a browser sends to
    /// `scope.host`. A browser left with no such cookie is skipped.
    pub fn for_request_scope(scope: CookieRequestScope, store: S) -> Self {
        let mut scan = Self::with_store(store, &[scope.scan_domain]);
        scan.request_scope = Some(scope);
        scan
    }

    /// The error that describes why the scan produced nothing (more): App-Bound
    /// Encryption naming every browser it blocked, `BrowserNotInstalled` when no
    /// browser was found, otherwise `NotFound` for the scanned domains.
    pub fn exhaustion_error(&self) -> CookieError {
        if !self.app_bound_encryption_blocked.is_empty() {
            CookieError::AppBoundEncryption {
                browsers: self.app_bound_encryption_blocked.clone(),
            }
        } else if self.browsers.as_ref().is_some_and(Vec::is_empty) {
            CookieError::BrowserNotInstalled
        } else {
            CookieError::NotFound(self.domains.join(", "))
        }
    }

    fn browsers(&mut self) -> &[DetectedBrowser] {
        if self.browsers.is_none() {
            let mut detected = self.store.detect_browsers();
            detected.retain(|browser| super::choice::allows(browser.browser_type));
            if let Some(order) = &self.browser_order {
                detected.retain(|browser| order.contains(&browser.browser_type));
                detected.sort_by_key(|browser| {
                    order
                        .iter()
                        .position(|selected| *selected == browser.browser_type)
                });
            }
            if self.per_profile {
                detected = detected
                    .into_iter()
                    .flat_map(|browser| {
                        browser
                            .profiles
                            .iter()
                            .cloned()
                            .map(|profile| DetectedBrowser {
                                browser_type: browser.browser_type,
                                user_data_dir: browser.user_data_dir.clone(),
                                profiles: vec![profile],
                            })
                            .collect::<Vec<_>>()
                    })
                    .collect();
            }
            self.browsers = Some(detected);
        }
        self.browsers.as_deref().unwrap_or_default()
    }
}

impl<S: BrowserCookieStore> Iterator for BrowserCookieScan<S> {
    type Item = BrowserCookieCandidate;

    fn next(&mut self) -> Option<Self::Item> {
        let browser_count = self.browsers().len();
        let domain_count = self.domains.len();
        let (outer_count, inner_count) = match self.order {
            ScanOrder::DomainMajor => (domain_count, browser_count),
            ScanOrder::BrowserMajor => (browser_count, domain_count),
        };
        while self.outer_index < outer_count {
            if self.inner_index >= inner_count {
                self.outer_index += 1;
                self.inner_index = 0;
                continue;
            }
            let (domain_index, browser_index) = match self.order {
                ScanOrder::DomainMajor => (self.outer_index, self.inner_index),
                ScanOrder::BrowserMajor => (self.inner_index, self.outer_index),
            };
            self.inner_index += 1;
            let browser = self.browsers()[browser_index].clone();
            let domain = self.domains[domain_index].clone();
            let browser_name = browser.browser_type.display_name();

            let read = self
                .store
                .read_cookies(&browser, &domain)
                .map(|mut cookies| {
                    if let Some(scope) = &self.request_scope {
                        scope.retain(&mut cookies);
                    }
                    cookies
                });
            match read {
                Ok(cookies) if !cookies.is_empty() => {
                    let candidate = BrowserCookieCandidate {
                        browser: browser.browser_type,
                        domain,
                        cookies,
                    };
                    let header = candidate.header();
                    if header.trim().is_empty()
                        || self.yielded.iter().any(|(seen, seen_domain, seen_header)| {
                            *seen == candidate.browser
                                && *seen_header == header
                                && (!self.per_domain_sessions || *seen_domain == candidate.domain)
                        })
                    {
                        continue;
                    }
                    tracing::debug!(
                        browser = browser_name,
                        domain = %candidate.domain,
                        count = candidate.cookies.len(),
                        "Found browser cookie candidate"
                    );
                    self.yielded
                        .push((candidate.browser, candidate.domain.clone(), header));
                    return Some(candidate);
                }
                Ok(_) => {}
                Err(CookieError::AppBoundEncryption { .. }) => {
                    tracing::warn!(
                        browser = browser_name,
                        "App-Bound Encryption prevents automatic cookie import; \
                         trying remaining browsers"
                    );
                    if !self
                        .app_bound_encryption_blocked
                        .contains(&browser.browser_type)
                    {
                        self.app_bound_encryption_blocked.push(browser.browser_type);
                    }
                }
                Err(error) => {
                    tracing::debug!(
                        browser = browser_name,
                        "Failed to get cookies from {browser_name}: {error}"
                    );
                }
            }
        }
        None
    }
}

/// Builds a provider's cookie header from one browser profile's cookies.
pub type CookieHeaderFn = fn(&[Cookie]) -> Option<String>;

/// Build a header from one browser profile at a time. Each profile is read on
/// its own, `scope` (when given) narrows its cookies, and `header` runs on
/// them; the first profile that yields a header wins. A profile whose read
/// fails is skipped. When no profile yields a header, the first App-Bound
/// Encryption error is returned so the caller can name the blocked browser.
/// Cookie values are never logged.
pub fn profile_session_header<S: BrowserCookieStore>(
    store: S,
    browser: &DetectedBrowser,
    scan_domain: &str,
    scope: Option<CookieRequestScope>,
    header: CookieHeaderFn,
) -> Result<Option<String>, CookieError> {
    let mut first_blocked: Option<CookieError> = None;
    for profile in &browser.profiles {
        let single = DetectedBrowser {
            browser_type: browser.browser_type,
            user_data_dir: browser.user_data_dir.clone(),
            profiles: vec![profile.clone()],
        };
        match store.read_cookies(&single, scan_domain) {
            Ok(mut cookies) => {
                if let Some(scope) = &scope {
                    scope.retain(&mut cookies);
                }
                if let Some(value) = header(&cookies) {
                    return Ok(Some(value));
                }
            }
            Err(error @ CookieError::AppBoundEncryption { .. }) => {
                first_blocked.get_or_insert(error);
            }
            Err(_) => {}
        }
    }
    match first_blocked {
        Some(error) => Err(error),
        None => Ok(None),
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod test_support {
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::path::PathBuf;

    use super::*;
    use crate::browser::detection::BrowserProfile;

    /// What a fake browser returns for a domain.
    #[derive(Clone)]
    pub enum FakeRead {
        Cookies(Vec<(&'static str, &'static str)>),
        /// `(host_key, name, value)` rows, for reads that span several hosts.
        HostCookies(Vec<(&'static str, &'static str, &'static str)>),
        AppBoundEncryption,
        Failure,
    }

    /// In-memory browsers that record every cookie read.
    #[derive(Default)]
    pub struct FakeCookieStore {
        browsers: Vec<BrowserType>,
        reads: HashMap<(BrowserType, String), FakeRead>,
        pub read_log: RefCell<Vec<(BrowserType, String)>>,
    }

    impl FakeCookieStore {
        pub fn browser(mut self, browser: BrowserType) -> Self {
            self.browsers.push(browser);
            self
        }

        pub fn with(mut self, browser: BrowserType, domain: &str, read: FakeRead) -> Self {
            if !self.browsers.contains(&browser) {
                self.browsers.push(browser);
            }
            self.reads.insert((browser, domain.to_string()), read);
            self
        }

        pub fn cookies(
            self,
            browser: BrowserType,
            domain: &str,
            cookies: &[(&'static str, &'static str)],
        ) -> Self {
            self.with(browser, domain, FakeRead::Cookies(cookies.to_vec()))
        }

        pub fn host_cookies(
            self,
            browser: BrowserType,
            domain: &str,
            cookies: &[(&'static str, &'static str, &'static str)],
        ) -> Self {
            self.with(browser, domain, FakeRead::HostCookies(cookies.to_vec()))
        }

        pub fn reads(&self) -> Vec<(BrowserType, String)> {
            self.read_log.borrow().clone()
        }
    }

    impl BrowserCookieStore for &FakeCookieStore {
        fn detect_browsers(&self) -> Vec<DetectedBrowser> {
            self.browsers
                .iter()
                .map(|browser_type| DetectedBrowser {
                    browser_type: *browser_type,
                    user_data_dir: PathBuf::from("fake"),
                    profiles: vec![BrowserProfile {
                        name: "Default".into(),
                        path: PathBuf::from("fake/Default"),
                        is_default: true,
                    }],
                })
                .collect()
        }

        fn read_cookies(
            &self,
            browser: &DetectedBrowser,
            domain: &str,
        ) -> Result<Vec<Cookie>, CookieError> {
            self.read_log
                .borrow_mut()
                .push((browser.browser_type, domain.to_string()));
            match self.reads.get(&(browser.browser_type, domain.to_string())) {
                None => Ok(Vec::new()),
                Some(FakeRead::Cookies(cookies)) => Ok(cookies
                    .iter()
                    .map(|(name, value)| Cookie {
                        name: (*name).to_string(),
                        value: (*value).to_string(),
                        domain: domain.to_string(),
                        path: "/".into(),
                        expires: None,
                        is_secure: true,
                        is_http_only: true,
                    })
                    .collect()),
                Some(FakeRead::HostCookies(cookies)) => Ok(cookies
                    .iter()
                    .map(|(host, name, value)| Cookie {
                        name: (*name).to_string(),
                        value: (*value).to_string(),
                        domain: (*host).to_string(),
                        path: "/".into(),
                        expires: None,
                        is_secure: true,
                        is_http_only: true,
                    })
                    .collect()),
                Some(FakeRead::AppBoundEncryption) => Err(CookieError::AppBoundEncryption {
                    browsers: vec![browser.browser_type],
                }),
                Some(FakeRead::Failure) => Err(CookieError::Decryption("fake".into())),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{FakeCookieStore, FakeRead};
    use super::*;

    fn headers<S: BrowserCookieStore>(scan: BrowserCookieScan<S>) -> Vec<(BrowserType, String)> {
        scan.map(|candidate| (candidate.browser, candidate.header()))
            .collect()
    }

    #[test]
    fn per_domain_sessions_keeps_a_header_repeated_under_another_domain() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "a.test", &[("s", "shared")])
            .cookies(BrowserType::Chrome, "b.test", &[("s", "shared")]);
        let domains = |scan: BrowserCookieScan<&FakeCookieStore>| {
            scan.map(|candidate| candidate.domain).collect::<Vec<_>>()
        };

        let default_scan = BrowserCookieScan::with_store(&store, &["a.test", "b.test"]);
        assert_eq!(domains(default_scan), ["a.test"]);
        let per_domain =
            BrowserCookieScan::with_store(&store, &["a.test", "b.test"]).per_domain_sessions();
        assert_eq!(domains(per_domain), ["a.test", "b.test"]);
    }

    #[test]
    fn reads_nothing_until_first_candidate_requested() {
        let store =
            FakeCookieStore::default().cookies(BrowserType::Chrome, "a.test", &[("s", "1")]);
        let _scan = BrowserCookieScan::with_store(&store, &["a.test"]);
        assert!(store.reads().is_empty());
    }

    #[test]
    fn accepting_first_browser_never_reads_later_browsers() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "a.test", &[("s", "chrome")])
            .cookies(BrowserType::Edge, "a.test", &[("s", "edge")])
            .cookies(BrowserType::Firefox, "a.test", &[("s", "firefox")]);
        let mut scan = BrowserCookieScan::with_store(&store, &["a.test"]);

        let first = scan.next().expect("first candidate");
        assert_eq!(first.browser, BrowserType::Chrome);
        assert_eq!(store.reads(), vec![(BrowserType::Chrome, "a.test".into())]);
    }

    #[test]
    fn stale_first_browser_moves_to_next_browser_with_cookies() {
        let store = FakeCookieStore::default()
            .browser(BrowserType::Chrome)
            .cookies(BrowserType::Edge, "a.test", &[("consent", "stale")])
            .cookies(BrowserType::Brave, "a.test", &[("session", "valid")]);
        let mut scan = BrowserCookieScan::with_store(&store, &["a.test"]);

        let first = scan.next().expect("stale candidate");
        assert_eq!(first.browser, BrowserType::Edge);
        // The caller rejected Edge's session; only now is Brave read.
        assert_eq!(store.reads().len(), 2);
        let second = scan.next().expect("valid candidate");
        assert_eq!(second.browser, BrowserType::Brave);
        assert_eq!(second.header(), "session=valid");
        assert!(scan.next().is_none());
    }

    #[test]
    fn explicit_browser_order_is_respected_and_excludes_unselected_browsers() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "a.test", &[("s", "chrome")])
            .cookies(BrowserType::Edge, "a.test", &[("s", "edge")])
            .cookies(BrowserType::Firefox, "a.test", &[("s", "firefox")]);
        let scan = BrowserCookieScan::with_store(&store, &["a.test"])
            .with_browser_order(&[BrowserType::Firefox, BrowserType::Edge]);

        assert_eq!(
            headers(scan),
            vec![
                (BrowserType::Firefox, "s=firefox".into()),
                (BrowserType::Edge, "s=edge".into()),
            ]
        );
        assert!(
            store
                .reads()
                .iter()
                .all(|(browser, _)| *browser != BrowserType::Chrome)
        );
    }

    #[test]
    fn domains_are_scanned_domain_major_and_same_browser_repeats_are_skipped() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "app.a.test", &[("s", "1")])
            .cookies(BrowserType::Chrome, "a.test", &[("s", "1")])
            .cookies(BrowserType::Firefox, "a.test", &[("s", "2")]);
        let scan = BrowserCookieScan::with_store(&store, &["app.a.test", "a.test"]);

        assert_eq!(
            headers(scan),
            vec![
                (BrowserType::Chrome, "s=1".into()),
                (BrowserType::Firefox, "s=2".into()),
            ]
        );
    }

    #[test]
    fn browser_major_tries_every_domain_of_an_earlier_browser_first() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "b.test", &[("s", "chrome")])
            .cookies(BrowserType::Firefox, "a.test", &[("s", "firefox")]);

        let domain_major = BrowserCookieScan::with_store(&store, &["a.test", "b.test"]);
        assert_eq!(
            headers(domain_major),
            vec![
                (BrowserType::Firefox, "s=firefox".into()),
                (BrowserType::Chrome, "s=chrome".into()),
            ]
        );

        let reads_before = store.reads().len();
        let mut browser_major =
            BrowserCookieScan::with_store(&store, &["a.test", "b.test"]).browser_major();
        let first = browser_major.next().expect("chrome candidate");
        assert_eq!(first.browser, BrowserType::Chrome);
        assert_eq!(first.domain, "b.test");
        // Firefox is not read until Chrome's session is rejected.
        assert_eq!(
            store.reads()[reads_before..],
            [
                (BrowserType::Chrome, "a.test".to_string()),
                (BrowserType::Chrome, "b.test".to_string()),
            ]
        );
        let second = browser_major.next().expect("firefox candidate");
        assert_eq!(second.browser, BrowserType::Firefox);
        assert!(browser_major.next().is_none());
    }

    #[test]
    fn request_scope_drops_sibling_host_cookies_and_skips_browsers_left_empty() {
        let store = FakeCookieStore::default()
            .host_cookies(
                BrowserType::Chrome,
                "a.test",
                &[("mail.a.test", "mail", "1"), ("other.a.test", "x", "2")],
            )
            .host_cookies(
                BrowserType::Edge,
                "a.test",
                &[
                    (".a.test", "sid", "edge"),
                    ("app.a.test", "app", "3"),
                    ("mail.a.test", "mail", "4"),
                ],
            );
        let scope = CookieRequestScope {
            scan_domain: "a.test",
            host: "app.a.test",
        };

        assert_eq!(
            headers(BrowserCookieScan::for_request_scope(scope, &store)),
            vec![(BrowserType::Edge, "sid=edge; app=3".into())]
        );
    }

    /// Every ABE-blocked browser is named once, in scan order, even when the
    /// same browser is blocked for several domains; ordinary read failures
    /// are not named.
    #[test]
    fn app_bound_encryption_names_each_blocked_browser_once_in_scan_order() {
        let store = FakeCookieStore::default()
            .with(BrowserType::Chrome, "a.test", FakeRead::AppBoundEncryption)
            .with(BrowserType::Edge, "a.test", FakeRead::AppBoundEncryption)
            .with(BrowserType::Firefox, "a.test", FakeRead::Failure)
            .with(BrowserType::Brave, "b.test", FakeRead::AppBoundEncryption)
            .with(BrowserType::Chrome, "b.test", FakeRead::AppBoundEncryption);
        let mut scan = BrowserCookieScan::with_store(&store, &["a.test", "b.test"]);

        assert!(scan.next().is_none());
        match scan.exhaustion_error() {
            CookieError::AppBoundEncryption { browsers } => assert_eq!(
                browsers,
                vec![BrowserType::Chrome, BrowserType::Edge, BrowserType::Brave]
            ),
            other => panic!("expected AppBoundEncryption, got {other:?}"),
        }
    }

    /// A working session from a later browser is still returned, so the
    /// blocked browsers before it never reach the caller as an error.
    #[test]
    fn working_session_from_another_browser_beats_app_bound_encryption() {
        let store = FakeCookieStore::default()
            .with(BrowserType::Chrome, "a.test", FakeRead::AppBoundEncryption)
            .cookies(BrowserType::Edge, "a.test", &[("session", "edge")]);
        let mut scan = BrowserCookieScan::with_store(&store, &["a.test"]);

        let candidate = scan.next().expect("edge candidate");
        assert_eq!(candidate.browser, BrowserType::Edge);
        assert_eq!(candidate.header(), "session=edge");
    }

    #[test]
    fn exhaustion_reports_missing_browsers_and_missing_cookies() {
        let none = FakeCookieStore::default();
        let mut scan = BrowserCookieScan::with_store(&none, &["a.test"]);
        assert!(scan.next().is_none());
        assert!(matches!(
            scan.exhaustion_error(),
            CookieError::BrowserNotInstalled
        ));

        let empty = FakeCookieStore::default().browser(BrowserType::Chrome);
        let mut scan = BrowserCookieScan::with_store(&empty, &["a.test", "b.test"]);
        assert!(scan.next().is_none());
        assert!(
            matches!(scan.exhaustion_error(), CookieError::NotFound(domains) if domains == "a.test, b.test")
        );
    }

    /// One Chrome browser with two profiles; each profile holds its own cookie.
    struct TwoProfileStore;

    impl TwoProfileStore {
        fn profile(name: &str) -> crate::browser::detection::BrowserProfile {
            crate::browser::detection::BrowserProfile {
                name: name.into(),
                path: std::path::PathBuf::from(format!("fake/{name}")),
                is_default: name == "A",
            }
        }
    }

    impl BrowserCookieStore for TwoProfileStore {
        fn detect_browsers(&self) -> Vec<DetectedBrowser> {
            vec![DetectedBrowser {
                browser_type: BrowserType::Chrome,
                user_data_dir: std::path::PathBuf::from("fake"),
                profiles: vec![Self::profile("A"), Self::profile("B")],
            }]
        }

        fn read_cookies(
            &self,
            browser: &DetectedBrowser,
            domain: &str,
        ) -> Result<Vec<Cookie>, CookieError> {
            Ok(browser
                .profiles
                .iter()
                .map(|profile| {
                    let value = if profile.name == "A" { "a" } else { "b" };
                    Cookie {
                        name: "s".into(),
                        value: value.into(),
                        domain: domain.to_string(),
                        path: "/".into(),
                        expires: None,
                        is_secure: true,
                        is_http_only: true,
                    }
                })
                .collect())
        }
    }

    #[test]
    fn per_profile_yields_one_candidate_per_profile() {
        let per_profile: Vec<BrowserCookieCandidate> =
            BrowserCookieScan::with_store(TwoProfileStore, &["a.test"])
                .per_profile()
                .collect();
        assert_eq!(per_profile.len(), 2);
        assert_eq!(per_profile[0].cookies[0].value, "a");
        assert_eq!(per_profile[1].cookies[0].value, "b");
        assert!(
            per_profile
                .iter()
                .all(|candidate| candidate.cookies.len() == 1)
        );
    }

    #[test]
    fn profiles_are_merged_without_per_profile() {
        let merged: Vec<BrowserCookieCandidate> =
            BrowserCookieScan::with_store(TwoProfileStore, &["a.test"]).collect();
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].cookies.len(), 2);
    }

    /// What one profile's read returns in `ProfileReadStore`.
    #[derive(Clone, Copy)]
    enum ProfileRead {
        Session(&'static str),
        NoSession,
        AppBoundEncryption,
        Failure,
    }

    /// One Chrome browser with profiles A and B; each profile's read is set by the test.
    struct ProfileReadStore {
        reads: [(&'static str, ProfileRead); 2],
    }

    impl BrowserCookieStore for ProfileReadStore {
        fn detect_browsers(&self) -> Vec<DetectedBrowser> {
            vec![DetectedBrowser {
                browser_type: BrowserType::Chrome,
                user_data_dir: std::path::PathBuf::from("fake"),
                profiles: vec![TwoProfileStore::profile("A"), TwoProfileStore::profile("B")],
            }]
        }

        fn read_cookies(
            &self,
            browser: &DetectedBrowser,
            domain: &str,
        ) -> Result<Vec<Cookie>, CookieError> {
            let profile = &browser.profiles[0];
            let read = self
                .reads
                .iter()
                .find(|(name, _)| *name == profile.name.as_str())
                .map(|(_, read)| *read)
                .expect("profile has a read");
            let cookie = |name: &str, value: &str| Cookie {
                name: name.into(),
                value: value.into(),
                domain: domain.to_string(),
                path: "/".into(),
                expires: None,
                is_secure: true,
                is_http_only: true,
            };
            match read {
                ProfileRead::Session(value) => Ok(vec![cookie("session", value)]),
                ProfileRead::NoSession => Ok(vec![cookie("theme", "dark")]),
                ProfileRead::AppBoundEncryption => Err(CookieError::AppBoundEncryption {
                    browsers: vec![browser.browser_type],
                }),
                ProfileRead::Failure => Err(CookieError::Decryption("fake".into())),
            }
        }
    }

    fn session_header(cookies: &[Cookie]) -> Option<String> {
        cookies
            .iter()
            .find(|cookie| cookie.name == "session")
            .map(|cookie| format!("session={}", cookie.value))
    }

    fn chrome_browser(store: &ProfileReadStore) -> DetectedBrowser {
        store.detect_browsers().remove(0)
    }

    #[test]
    fn profile_session_header_returns_the_header_of_the_profile_with_a_session() {
        let store = ProfileReadStore {
            reads: [
                ("A", ProfileRead::NoSession),
                ("B", ProfileRead::Session("b")),
            ],
        };
        let browser = chrome_browser(&store);
        let header = profile_session_header(store, &browser, "a.test", None, session_header);
        assert_eq!(header.expect("no error"), Some("session=b".to_string()));
    }

    #[test]
    fn profile_session_header_skips_a_profile_whose_read_fails() {
        let store = ProfileReadStore {
            reads: [
                ("A", ProfileRead::Failure),
                ("B", ProfileRead::Session("b")),
            ],
        };
        let browser = chrome_browser(&store);
        let header = profile_session_header(store, &browser, "a.test", None, session_header);
        assert_eq!(header.expect("no error"), Some("session=b".to_string()));
    }

    #[test]
    fn profile_session_header_without_a_session_anywhere_is_none() {
        let store = ProfileReadStore {
            reads: [("A", ProfileRead::NoSession), ("B", ProfileRead::NoSession)],
        };
        let browser = chrome_browser(&store);
        let header = profile_session_header(store, &browser, "a.test", None, session_header);
        assert_eq!(header.expect("no error"), None);
    }

    #[test]
    fn profile_session_header_returns_app_bound_encryption_when_every_profile_is_blocked() {
        let store = ProfileReadStore {
            reads: [
                ("A", ProfileRead::AppBoundEncryption),
                ("B", ProfileRead::AppBoundEncryption),
            ],
        };
        let browser = chrome_browser(&store);
        match profile_session_header(store, &browser, "a.test", None, session_header) {
            Err(CookieError::AppBoundEncryption { browsers }) => {
                assert_eq!(browsers, vec![BrowserType::Chrome])
            }
            other => panic!("expected AppBoundEncryption, got {other:?}"),
        }
    }
}
