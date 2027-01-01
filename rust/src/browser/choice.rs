//! Per-provider browser choice for automatic cookie imports.
//!
//! Upstream scopes the chosen browser to the provider fetch
//! (`BrowserCookieSelection`). The Windows shell wraps each provider fetch in a
//! task-local scope carrying that provider's saved browser key; an empty key
//! means Automatic. A chosen browser that is missing is an error, never a
//! fallback to another browser.

use std::future::Future;

use super::cookie_cache::CookieHeaderCache;
use super::detection::{BrowserDetector, BrowserType};
use crate::core::ProviderId;
use crate::locale::{LocaleKey, format_locale, get_text};
use crate::settings::{Language, Settings};

tokio::task_local! {
    static CHOICE: String;
}

/// The choice of a fetch whose cookie source is Off. It matches no browser,
/// and no cached cookie is stored under it by an allowed browser read.
pub(super) const OFF: &str = "off";

/// The browser chosen for the automatic cookie import running on this task.
/// `None` outside a scope; `Some("")` means Automatic.
pub fn current() -> Option<String> {
    CHOICE.try_with(|choice| choice.clone()).ok()
}

/// Run `future` with `browser_id` as the chosen browser (`""` = Automatic).
pub async fn scoped<F: Future>(browser_id: String, future: F) -> F::Output {
    CHOICE.scope(browser_id, future).await
}

/// Run `f` with `browser_id` as the chosen browser, for synchronous callers.
pub fn sync_scoped<T>(browser_id: String, f: impl FnOnce() -> T) -> T {
    CHOICE.sync_scope(browser_id, f)
}

/// Run `f` on a blocking worker thread under the choice scoped on this task.
///
/// A plain `tokio::task::spawn_blocking` loses the task-local, so a settings
/// change made while a fetch runs could switch it to another browser.
pub fn spawn_blocking<T: Send + 'static>(
    f: impl FnOnce() -> T + Send + 'static,
) -> tokio::task::JoinHandle<T> {
    let choice = current();
    tokio::task::spawn_blocking(move || match choice {
        Some(browser_id) => sync_scoped(browser_id, f),
        None => f(),
    })
}

/// Run `future` with the saved browser choice for `id`.
///
/// Cookies Off allows no browser.
pub async fn scoped_for<F: Future>(id: ProviderId, future: F) -> F::Output {
    scoped(saved_choice(&Settings::load(), id), future).await
}

/// The saved choice for `id`: [`OFF`] when the cookie source is Off, else the
/// saved browser key (`""` = Automatic).
fn saved_choice(settings: &Settings, id: ProviderId) -> String {
    if settings.cookie_source(id) == "off" {
        OFF.to_string()
    } else {
        settings.browser_id(id).to_string()
    }
}

/// Whether the current choice allows reading `browser_type`.
///
/// The Claude desktop app's cookie store is an explicit account opt-in, not a
/// generic browser candidate, so it is always allowed except under Off, which
/// allows no browser.
pub fn allows(browser_type: BrowserType) -> bool {
    match current() {
        None => true,
        Some(choice) if choice.is_empty() => true,
        Some(choice) if choice == OFF => false,
        Some(_) if browser_type == BrowserType::ClaudeDesktop => true,
        Some(choice) => browser_type.key() == choice,
    }
}

/// The first non-empty browser choice saved for a provider whose cookie domain
/// is `domain`, or `""` when none is set.
pub fn for_domain(settings: &Settings, domain: &str) -> String {
    let want = domain.strip_prefix("www.").unwrap_or(domain);
    for &id in ProviderId::all() {
        if id
            .cookie_domain()
            .map(|d| d.strip_prefix("www.").unwrap_or(d))
            == Some(want)
        {
            let choice = settings.browser_id(id);
            if !choice.is_empty() {
                return choice.to_string();
            }
        }
    }
    String::new()
}

/// Change a provider's browser choice, calling `clear` only when it changes.
pub fn set_browser_id_with(
    settings: &mut Settings,
    id: ProviderId,
    value: &str,
    clear: impl FnOnce(ProviderId),
) -> bool {
    if settings.browser_id(id) == value {
        return false;
    }
    settings.set_browser_id(id, value);
    clear(id);
    true
}

/// Change a provider's browser choice and clear its cached cookie header. The
/// clear only tidies up: the cache itself ignores entries of another choice.
pub fn set_browser_id(settings: &mut Settings, id: ProviderId, value: &str) -> bool {
    set_browser_id_with(settings, id, value, CookieHeaderCache::clear)
}

/// Installed browsers in detection order, without repeats.
pub fn installed_browsers() -> Vec<BrowserType> {
    let mut browsers = Vec::new();
    for detected in BrowserDetector::detect_all() {
        if !browsers.contains(&detected.browser_type) {
            browsers.push(detected.browser_type);
        }
    }
    browsers
}

/// Picker rows `(value, label)` for a provider's browser choice.
///
/// Empty when only one browser is installed and the saved choice is installed
/// too, since there is nothing to choose. A saved browser that is missing from
/// the machine stays selectable as unavailable instead of silently falling
/// back to another browser.
pub fn picker_options(
    lang: Language,
    installed: &[BrowserType],
    saved: &str,
) -> Vec<(String, String)> {
    let unavailable = !saved.is_empty() && !installed.iter().any(|browser| browser.key() == saved);
    if installed.len() <= 1 && !unavailable {
        return Vec::new();
    }
    let mut options = vec![(String::new(), get_text(lang, LocaleKey::Automatic))];
    for browser in installed {
        options.push((
            browser.key().to_string(),
            browser.display_name().to_string(),
        ));
    }
    if unavailable {
        let name = BrowserType::from_key(saved)
            .map(|browser| browser.display_name().to_string())
            .unwrap_or_else(|| saved.to_string());
        options.push((
            saved.to_string(),
            format_locale(
                lang,
                LocaleKey::ProviderCookieBrowserUnavailable,
                &[name.as_str()],
            ),
        ));
    }
    options
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::browser::cookies::CookieError;
    use crate::browser::session_scan::BrowserCookieScan;
    use crate::browser::session_scan::test_support::FakeCookieStore;

    #[tokio::test]
    async fn scoped_choice_is_visible_across_awaits_and_ends_with_the_scope() {
        let seen = scoped("brave".to_string(), async {
            tokio::task::yield_now().await;
            current()
        })
        .await;
        assert_eq!(seen.as_deref(), Some("brave"));
        assert_eq!(current(), None);
    }

    #[tokio::test]
    async fn blocking_worker_keeps_the_choice_of_the_fetch_that_started_it() {
        let seen = scoped("brave".to_string(), async {
            spawn_blocking(current).await.unwrap()
        })
        .await;
        assert_eq!(seen.as_deref(), Some("brave"));
        assert_eq!(spawn_blocking(current).await.unwrap(), None);
    }

    #[test]
    fn chosen_browser_is_the_only_browser_read() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "a.test", &[("s", "chrome")])
            .cookies(BrowserType::Edge, "a.test", &[("s", "edge")])
            .cookies(BrowserType::Brave, "a.test", &[("s", "brave")]);
        let headers = sync_scoped("brave".to_string(), || {
            BrowserCookieScan::with_store(&store, &["a.test"])
                .map(|candidate| (candidate.browser, candidate.header()))
                .collect::<Vec<_>>()
        });
        assert_eq!(headers, vec![(BrowserType::Brave, "s=brave".to_string())]);
        assert_eq!(
            store.reads(),
            vec![(BrowserType::Brave, "a.test".to_string())]
        );
    }

    #[test]
    fn chosen_missing_browser_reads_nothing_and_reports_not_installed() {
        let store =
            FakeCookieStore::default().cookies(BrowserType::Chrome, "a.test", &[("s", "chrome")]);
        let (candidates, error) = sync_scoped("brave".to_string(), || {
            let mut scan = BrowserCookieScan::with_store(&store, &["a.test"]);
            let candidates = scan.by_ref().count();
            (candidates, scan.exhaustion_error())
        });
        assert_eq!(candidates, 0);
        assert!(matches!(error, CookieError::BrowserNotInstalled));
        assert!(store.reads().is_empty());
    }

    #[test]
    fn cookies_off_reads_no_browser() {
        let mut settings = Settings::default();
        settings.set_browser_id(ProviderId::Grok, "brave");
        settings.set_cookie_source(ProviderId::Grok, "off");
        assert_eq!(saved_choice(&settings, ProviderId::Grok), OFF);

        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "a.test", &[("s", "chrome")])
            .cookies(BrowserType::Brave, "a.test", &[("s", "brave")]);
        let (candidates, claude_desktop_allowed) =
            sync_scoped(saved_choice(&settings, ProviderId::Grok), || {
                let candidates = BrowserCookieScan::with_store(&store, &["a.test"]).count();
                (candidates, allows(BrowserType::ClaudeDesktop))
            });
        assert_eq!(candidates, 0);
        assert!(store.reads().is_empty());
        assert!(!claude_desktop_allowed);

        settings.set_cookie_source(ProviderId::Grok, "auto");
        assert_eq!(saved_choice(&settings, ProviderId::Grok), "brave");
    }

    #[test]
    fn claude_desktop_stays_allowed_under_another_browser_choice() {
        sync_scoped("chrome".to_string(), || {
            assert!(allows(BrowserType::ClaudeDesktop));
            assert!(allows(BrowserType::Chrome));
            assert!(!allows(BrowserType::Edge));
        });
        sync_scoped(String::new(), || {
            assert!(allows(BrowserType::Chrome));
            assert!(allows(BrowserType::Edge));
            assert!(allows(BrowserType::ClaudeDesktop));
        });
        assert!(allows(BrowserType::Chrome));
        assert!(allows(BrowserType::ClaudeDesktop));
    }

    #[test]
    fn changing_the_browser_clears_once_and_same_value_does_not() {
        let mut settings = Settings::default();
        let cleared = Cell::new(None);
        let changed = set_browser_id_with(&mut settings, ProviderId::Gemini, "brave", |id| {
            cleared.set(Some(id));
        });
        assert!(changed);
        assert_eq!(cleared.get(), Some(ProviderId::Gemini));
        assert_eq!(settings.browser_id(ProviderId::Gemini), "brave");

        cleared.set(None);
        let changed = set_browser_id_with(&mut settings, ProviderId::Gemini, "brave", |id| {
            cleared.set(Some(id));
        });
        assert!(!changed);
        assert_eq!(cleared.get(), None);

        let changed = set_browser_id_with(&mut settings, ProviderId::Gemini, "", |id| {
            cleared.set(Some(id));
        });
        assert!(changed);
        assert_eq!(cleared.get(), Some(ProviderId::Gemini));
        assert_eq!(settings.browser_id(ProviderId::Gemini), "");
    }

    #[test]
    fn browser_choice_survives_a_settings_round_trip() {
        let mut settings = Settings::default();
        settings.set_browser_id(ProviderId::Gemini, "brave");
        settings.set_browser_id(ProviderId::Muse, "firefox");
        let json = serde_json::to_string(&settings).expect("serialize");
        let decoded: Settings = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded.browser_id(ProviderId::Gemini), "brave");
        assert_eq!(decoded.browser_id(ProviderId::Muse), "firefox");
        assert_eq!(decoded.browser_id(ProviderId::Cursor), "");
    }

    #[test]
    fn picker_is_empty_for_a_single_installed_browser() {
        assert!(picker_options(Language::English, &[BrowserType::Chrome], "").is_empty());
        assert!(picker_options(Language::English, &[BrowserType::Chrome], "chrome").is_empty());
        assert!(picker_options(Language::English, &[], "").is_empty());
    }

    #[test]
    fn picker_lists_automatic_installed_and_an_unavailable_saved_browser() {
        let options = picker_options(
            Language::English,
            &[BrowserType::Chrome, BrowserType::Edge],
            "brave",
        );
        assert_eq!(
            options,
            vec![
                (String::new(), "Automatic".to_string()),
                ("chrome".to_string(), "Google Chrome".to_string()),
                ("edge".to_string(), "Microsoft Edge".to_string()),
                ("brave".to_string(), "Brave (unavailable)".to_string()),
            ]
        );

        let single = picker_options(Language::English, &[BrowserType::Chrome], "brave");
        assert_eq!(
            single,
            vec![
                (String::new(), "Automatic".to_string()),
                ("chrome".to_string(), "Google Chrome".to_string()),
                ("brave".to_string(), "Brave (unavailable)".to_string()),
            ]
        );
    }

    #[test]
    fn for_domain_finds_the_provider_choice_for_a_shared_cookie_domain() {
        let mut settings = Settings::default();
        assert_eq!(for_domain(&settings, "dev.meta.ai"), "");
        settings.set_browser_id(ProviderId::Muse, "brave");
        assert_eq!(for_domain(&settings, "dev.meta.ai"), "brave");
        assert_eq!(for_domain(&settings, "claude.ai"), "");
        settings.set_browser_id(ProviderId::Raycast, "brave");
        assert_eq!(for_domain(&settings, "raycast.com"), "brave");
    }
}
