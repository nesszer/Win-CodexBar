//! Cookie sign-in specs: which page a provider's sign-in window opens, and how
//! to tell from the page and its cookies that the user is signed in.
//!
//! This module only decides. The desktop shell owns the window, reads its
//! cookies and saves the header. The specs are in
//! [`crate::provider_config::cookie_sign_in`].

use std::fmt;

use reqwest::Url;

/// A provider's opt-in to the sign-in window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CookieSignInSpec {
    /// HTTPS page the window opens.
    pub login_url: &'static str,
    /// HTTPS page the provider is fetched from. Only cookies the browser would
    /// send there are read, and only while the window shows this host.
    pub cookie_url: &'static str,
    /// Session cookie names. Any one with a value means signed in.
    pub session_cookies: &'static [&'static str],
    /// The names in `session_cookies` that may also arrive split into
    /// `<name>.0`, `<name>.1`, ... (NextAuth / Auth.js).
    pub chunked_session_cookies: &'static [&'static str],
    /// Paths on the `cookie_url` host that still belong to the sign-in flow.
    pub signed_out_paths: &'static [&'static str],
}

/// The page a sign-in window shows. Holds no query or fragment, which can
/// carry one-time codes and tokens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInPage {
    host: String,
    path: String,
}

impl SignInPage {
    /// `None` for anything but an HTTPS page.
    pub fn from_url(url: &str) -> Option<Self> {
        let url = Url::parse(url).ok()?;
        if url.scheme() != "https" {
            return None;
        }
        Some(Self {
            host: url.host_str()?.to_ascii_lowercase(),
            path: url.path().to_ascii_lowercase(),
        })
    }

    /// The host without `www.`, which sites use interchangeably.
    fn site(&self) -> &str {
        self.host.strip_prefix("www.").unwrap_or(&self.host)
    }

    fn is_under(&self, path: &str) -> bool {
        self.path
            .strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }
}

/// One cookie read from the sign-in window.
#[derive(Clone, PartialEq, Eq)]
pub struct SignInCookie {
    pub name: String,
    pub value: String,
}

impl fmt::Debug for SignInCookie {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignInCookie")
            .field("name", &self.name)
            .field("value", &"<redacted>")
            .finish()
    }
}

impl CookieSignInSpec {
    /// Whether `page` is the provider's own site and past its sign-in pages.
    /// An identity provider's page never is, whatever cookies exist by then.
    pub fn is_signed_in_page(&self, page: &SignInPage) -> bool {
        SignInPage::from_url(self.cookie_url).is_some_and(|home| home.site() == page.site())
            && !self.signed_out_paths.iter().any(|path| page.is_under(path))
    }

    /// The `Cookie` header to save, holding only session cookies, or `None`
    /// while there is none.
    pub fn session_cookie_header(&self, cookies: &[SignInCookie]) -> Option<String> {
        let pairs: Vec<String> = self
            .session_cookies
            .iter()
            .flat_map(|name| self.cookies_for(name, cookies))
            .map(|cookie| format!("{}={}", cookie.name, cookie.value))
            .collect();
        (!pairs.is_empty()).then(|| pairs.join("; "))
    }

    /// The cookie called `name`, or else all of its chunks.
    fn cookies_for<'a>(&self, name: &str, cookies: &'a [SignInCookie]) -> Vec<&'a SignInCookie> {
        if let Some(whole) = find_usable(name, cookies) {
            return vec![whole];
        }
        if !self.chunked_session_cookies.contains(&name) {
            return Vec::new();
        }
        let chunks: Vec<_> = (0..cookies.len())
            .map_while(|index| find_usable(&format!("{name}.{index}"), cookies))
            .collect();
        // A chunk past the first gap means the site is still writing them.
        let total = cookies
            .iter()
            .filter(|cookie| is_chunk_of(&cookie.name, name))
            .count();
        if chunks.len() == total {
            chunks
        } else {
            Vec::new()
        }
    }
}

fn find_usable<'a>(name: &str, cookies: &'a [SignInCookie]) -> Option<&'a SignInCookie> {
    cookies
        .iter()
        .find(|cookie| cookie.name == name && is_usable_value(&cookie.value))
}

/// Not blank, and unable to break out of its place in a `Cookie` header.
fn is_usable_value(value: &str) -> bool {
    !value.trim().is_empty() && !value.chars().any(|c| c == ';' || c.is_control())
}

fn is_chunk_of(cookie_name: &str, name: &str) -> bool {
    cookie_name
        .strip_prefix(name)
        .and_then(|rest| rest.strip_prefix('.'))
        .is_some_and(|index| !index.is_empty() && index.bytes().all(|b| b.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::ProviderId;

    const SPEC: CookieSignInSpec = CookieSignInSpec {
        login_url: "https://example.com/signin",
        cookie_url: "https://example.com/settings",
        session_cookies: &["__Secure-token", "session"],
        chunked_session_cookies: &["__Secure-token"],
        signed_out_paths: &["/signin"],
    };

    fn cookies(pairs: &[(&str, &str)]) -> Vec<SignInCookie> {
        pairs
            .iter()
            .map(|(name, value)| SignInCookie {
                name: (*name).to_string(),
                value: (*value).to_string(),
            })
            .collect()
    }

    fn header(pairs: &[(&str, &str)]) -> Option<String> {
        SPEC.session_cookie_header(&cookies(pairs))
    }

    fn signed_in_page(url: &str) -> bool {
        SignInPage::from_url(url).is_some_and(|page| SPEC.is_signed_in_page(&page))
    }

    #[test]
    fn keeps_session_cookies_and_drops_the_rest() {
        assert_eq!(
            header(&[("_ga", "1"), ("session", "abc"), ("csrf", "x")]).as_deref(),
            Some("session=abc")
        );
        assert_eq!(header(&[("_ga", "1"), ("Session", "abc")]), None);
        assert_eq!(header(&[]), None);
    }

    #[test]
    fn keeps_every_session_cookie_that_is_set() {
        assert_eq!(
            header(&[("session", "b"), ("__Secure-token", "a")]).as_deref(),
            Some("__Secure-token=a; session=b")
        );
    }

    #[test]
    fn ignores_blank_values_and_values_that_would_break_the_header() {
        for value in ["", "  ", "a;b=c", "a\r\nX-Injected: 1", "a\0"] {
            assert_eq!(header(&[("session", value)]), None, "{value:?}");
        }
    }

    #[test]
    fn joins_chunks_in_order_only_when_none_is_missing() {
        assert_eq!(
            header(&[("__Secure-token.1", "b"), ("__Secure-token.0", "a")]).as_deref(),
            Some("__Secure-token.0=a; __Secure-token.1=b")
        );
        assert_eq!(
            header(&[("__Secure-token.0", "a"), ("__Secure-token.2", "c")]),
            None
        );
        assert_eq!(header(&[("__Secure-token.1", "b")]), None);
        assert_eq!(header(&[("__Secure-token.evil", "b")]), None);
        assert_eq!(header(&[("session.0", "not a chunked cookie")]), None);
    }

    #[test]
    fn only_the_providers_own_site_past_sign_in_counts() {
        assert!(signed_in_page("https://example.com/"));
        assert!(signed_in_page("https://www.example.com/settings"));
        assert!(signed_in_page("https://example.com/signing-keys"));
        assert!(!signed_in_page("https://example.com/signin"));
        assert!(!signed_in_page(
            "https://example.com/SignIn/callback?code=1"
        ));
        assert!(!signed_in_page("https://signin.example.com/"));
        assert!(!signed_in_page("https://example.com.evil.test/"));
        assert!(!signed_in_page("http://example.com/"));
        assert!(!signed_in_page("about:blank"));
    }

    #[test]
    fn a_page_forgets_its_query_and_a_cookie_hides_its_value() {
        let page = SignInPage::from_url("https://example.com/cb?code=canary#canary").unwrap();
        assert!(!format!("{page:?}").contains("canary"));
        let cookie = &cookies(&[("session", "canary")])[0];
        assert!(!format!("{cookie:?}").contains("canary"));
    }

    #[test]
    fn every_opted_in_provider_has_a_usable_spec() {
        for id in ProviderId::all() {
            let Some(spec) = id.cookie_sign_in() else {
                continue;
            };
            let name = id.cli_name();
            let home = SignInPage::from_url(spec.cookie_url).expect(name);
            assert!(SignInPage::from_url(spec.login_url).is_some(), "{name}");
            assert_eq!(Some(home.site()), id.cookie_domain(), "{name}");
            assert!(!spec.session_cookies.is_empty(), "{name}");
            for chunked in spec.chunked_session_cookies {
                assert!(spec.session_cookies.contains(chunked), "{name}: {chunked}");
            }
        }
    }

    #[test]
    fn only_providers_with_known_session_cookies_opt_in() {
        let opted_in: Vec<ProviderId> = ProviderId::all()
            .iter()
            .copied()
            .filter(|id| id.cookie_sign_in().is_some())
            .collect();
        // Muse (muse.ai) stays out until its session cookie name is known.
        assert_eq!(opted_in, [ProviderId::Ollama, ProviderId::Perplexity]);
    }

    #[test]
    fn ollama_waits_until_the_sign_in_redirects_are_over() {
        let spec = ProviderId::Ollama.cookie_sign_in().unwrap();
        let signed_in = |url| spec.is_signed_in_page(&SignInPage::from_url(url).unwrap());
        assert!(!signed_in("https://ollama.com/signin"));
        assert!(!signed_in("https://signin.ollama.com/?client_id=test"));
        assert!(!signed_in(
            "https://auth.workos.com/user_management/authorize"
        ));
        assert!(signed_in("https://ollama.com/settings"));
    }
}
