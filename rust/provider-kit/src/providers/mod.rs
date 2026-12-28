//! Shared provider helpers: bounded response reads, browser-cookie
//! sessions, API-key resolution, URL validation, and small text extractors.

#![allow(
    dead_code,
    reason = "provider traits and helpers are shared across modules; not all are consumed in every build"
)]

pub use crate::core::{BoundedBodyError, read_bounded_response};

pub mod format;
pub mod http_util;
pub mod json;
#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// True for hosts where plain HTTP is acceptable for a self-hosted gateway:
/// `localhost`, `*.localhost`, and loopback, private or link-local IP literals.
pub fn is_private_network_host(host: &str) -> bool {
    use std::net::IpAddr;

    if host.eq_ignore_ascii_case("localhost") || host.ends_with(".localhost") {
        return true;
    }
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let Ok(ip) = host.parse::<IpAddr>() else {
        return false;
    };
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => {
            ip.is_loopback() || ip.is_unique_local() || (ip.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

pub fn browser_cookie_header(domains: &[&str]) -> Result<String, crate::core::ProviderError> {
    crate::browser::cookies::get_cookie_header_for_domains(domains)
        .map_err(map_browser_cookie_error)
}

/// Browser `Cookie` headers for `domains`, read one browser at a time.
///
/// A provider tries each header and asks for the next one only after the site
/// rejects the previous session, so a browser holding stale cookies no longer
/// hides a later browser's valid login, and browsers after an accepted session
/// are never read. Yields nothing when the cookie source forbids browser
/// import (`FetchContext::manual_cookie_missing`: an empty Manual source or
/// Off). Callers handle a pasted `manual_cookie_header` themselves first.
pub fn browser_cookie_sessions(
    ctx: &crate::core::FetchContext,
    domains: &[&str],
) -> BrowserCookieSessions {
    browser_cookie_sessions_from(
        crate::browser::session_scan::SystemCookieStore,
        ctx,
        domains,
    )
}

/// [`browser_cookie_sessions`] for a path that has no `FetchContext` because
/// its caller already decided that browser import is allowed.
pub fn unscoped_browser_cookie_sessions(domains: &[&str]) -> BrowserCookieSessions {
    BrowserCookieSessions {
        scan: Some(crate::browser::session_scan::BrowserCookieScan::new(domains).browser_major()),
    }
}

pub fn browser_cookie_sessions_from<S: crate::browser::session_scan::BrowserCookieStore>(
    store: S,
    ctx: &crate::core::FetchContext,
    domains: &[&str],
) -> BrowserCookieSessions<S> {
    BrowserCookieSessions {
        scan: (!ctx.manual_cookie_missing).then(|| {
            crate::browser::session_scan::BrowserCookieScan::with_store(store, domains)
                .browser_major()
        }),
    }
}

/// [`browser_cookie_sessions_from`] for the cookies a browser sends to one
/// request host (see [`crate::browser::cookies::CookieRequestScope`]). The
/// same `FetchContext::manual_cookie_missing` gate applies.
pub fn browser_cookie_request_sessions_from<S: crate::browser::session_scan::BrowserCookieStore>(
    store: S,
    ctx: &crate::core::FetchContext,
    scope: crate::browser::cookies::CookieRequestScope,
) -> BrowserCookieSessions<S> {
    BrowserCookieSessions {
        scan: (!ctx.manual_cookie_missing).then(|| {
            crate::browser::session_scan::BrowserCookieScan::for_request_scope(scope, store)
        }),
    }
}

pub struct BrowserCookieSessions<
    S: crate::browser::session_scan::BrowserCookieStore =
        crate::browser::session_scan::SystemCookieStore,
> {
    scan: Option<crate::browser::session_scan::BrowserCookieScan<S>>,
}

impl<S: crate::browser::session_scan::BrowserCookieStore> BrowserCookieSessions<S> {
    /// Why no (further) browser session is available: `NoCookies` when no
    /// browser holds cookies or import is disabled, otherwise a read error
    /// such as App-Bound Encryption.
    pub fn exhaustion_error(&self) -> crate::core::ProviderError {
        self.scan
            .as_ref()
            .map_or(crate::core::ProviderError::NoCookies, |scan| {
                map_browser_cookie_error(scan.exhaustion_error())
            })
    }
}

impl<S: crate::browser::session_scan::BrowserCookieStore> Iterator for BrowserCookieSessions<S> {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        self.scan
            .as_mut()?
            .next()
            .map(|candidate| candidate.header())
    }
}

pub fn browser_cookie_headers_for_domain(
    domain: &str,
) -> Result<Vec<(String, String)>, crate::core::ProviderError> {
    crate::browser::cookies::get_cookie_headers_for_domain(domain)
        .map(|candidates| {
            candidates
                .into_iter()
                .map(|(browser, header)| (browser.display_name().to_string(), header))
                .collect()
        })
        .map_err(map_browser_cookie_error)
}

pub fn browser_cookie_candidates_for_domain(
    domain: &str,
) -> Result<
    Vec<(
        crate::browser::detection::BrowserType,
        Vec<crate::browser::cookies::Cookie>,
    )>,
    crate::core::ProviderError,
> {
    crate::browser::cookies::get_cookies_by_browser_for_domain(domain)
        .map_err(map_browser_cookie_error)
}

/// All non-empty values for one cookie name in a `Cookie:` header, in order.
/// Returns every value so callers can reject duplicates instead of silently
/// picking the first.
pub fn cookie_values<'a>(cookie_header: &'a str, name: &str) -> Vec<&'a str> {
    cookie_header
        .split(';')
        .filter_map(|part| {
            let (key, value) = part.trim().split_once('=')?;
            (key.trim() == name)
                .then_some(value.trim())
                .filter(|value| !value.is_empty())
        })
        .collect()
}

/// Normalize a user-supplied `Cookie` header value at the shared provider boundary.
///
/// Accepts either the raw header value or a full, case-insensitive `Cookie:` line.
/// Empty values and control characters are rejected before the value reaches an
/// HTTP client.
pub fn normalize_cookie_header(raw: &str) -> Option<String> {
    let value = strip_cookie_prefix(raw.trim());
    (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_string())
}

/// Drops a leading, case-insensitive `Cookie:` label and the whitespace after
/// it. Input without the label is returned unchanged.
pub fn strip_cookie_prefix(header: &str) -> &str {
    match header.get(.."cookie:".len()) {
        Some(prefix) if prefix.eq_ignore_ascii_case("cookie:") => header["cookie:".len()..].trim(),
        _ => header,
    }
}

/// The cookies of a pasted cURL capture: each non-empty `Cookie` header or,
/// without any `Cookie` header, the `-b` / `--cookie` values as one header.
/// Like curl, an empty `Cookie:` header turns those options off too. Text
/// without a cURL gives only its `-H` lines, so plain cookie text gives nothing.
pub fn curl_cookie_headers(raw: &str) -> Vec<String> {
    let mut args = crate::core::curl_arguments(raw);
    // Options after `--next` belong to another request.
    if let Some(next) = args.iter().position(|arg| arg == "--next" || arg == "-:") {
        args.truncate(next);
    }
    let mut headers: Vec<String> = crate::core::curl_option_values(&args, 'H', "header")
        .iter()
        .filter_map(|field| split_header(field))
        .filter(|(name, _)| name.eq_ignore_ascii_case("cookie"))
        .map(|(_, value)| strip_cookie_prefix(value).trim().to_string())
        .collect();
    if headers.is_empty() && crate::core::looks_like_curl_capture(raw) {
        // curl sends repeated options as one header, and reads a value without
        // `=` as a cookie file name.
        let options = crate::core::curl_option_values(&args, 'b', "cookie")
            .iter()
            .filter_map(|value| normalize_cookie_header(value))
            .filter(|header| header.contains('='))
            .collect::<Vec<_>>()
            .join("; ");
        headers.push(options);
    }
    headers.retain(|header| !header.is_empty());
    headers
}

/// Splits a `Name: value` header field of a pasted cURL. Like curl, a bare
/// `Name;` field is an empty header.
fn split_header(field: &str) -> Option<(&str, &str)> {
    // Pastes written as `-H='Name: value'` were always accepted.
    let field = field.strip_prefix('=').unwrap_or(field);
    if let Some(colon) = field.find(':') {
        return Some((field[..colon].trim(), field[colon + 1..].trim()));
    }
    field.trim().strip_suffix(';').map(|name| (name.trim(), ""))
}

/// Rebuilds a cookie header from its `name=value` pairs, trimming both sides
/// and dropping chunks with no `=`, an empty name or an empty value. `None`
/// when no pair remains.
pub fn normalize_cookie_pairs(header: &str) -> Option<String> {
    let pairs = header
        .split(';')
        .filter_map(|chunk| {
            let (name, value) = chunk.trim().split_once('=')?;
            let name = name.trim();
            let value = value.trim();
            (!name.is_empty() && !value.is_empty()).then(|| format!("{name}={value}"))
        })
        .collect::<Vec<_>>();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

pub fn browser_cookies_for_domain(
    domain: &str,
) -> Result<Vec<crate::browser::cookies::Cookie>, crate::core::ProviderError> {
    crate::browser::cookies::get_cookies_for_domain(domain).map_err(map_browser_cookie_error)
}

pub fn map_browser_cookie_error(
    error: crate::browser::cookies::CookieError,
) -> crate::core::ProviderError {
    match error {
        crate::browser::cookies::CookieError::BrowserNotInstalled
        | crate::browser::cookies::CookieError::NotFound(_) => {
            crate::core::ProviderError::NoCookies
        }
        _ => crate::core::ProviderError::Other(format!("Failed to read browser cookies: {error}")),
    }
}

/// Text that always means the Alibaba console session is gone.
const SIGNED_OUT_MARKERS: &[&str] = &[
    "log in",
    "needlogin",
    "need login",
    "please login",
    "login required",
    "login expired",
    "notlogin",
    "not login",
    "tokenerror",
    "sessionexpired",
    "request has expired",
    "refresh page",
    "请求已经过期",
];

/// Words that turn a bare "login" into a report about the login service itself.
const LOGIN_OUTAGE_MARKERS: &[&str] = &[
    "unavailable",
    "backend",
    "timeout",
    "timed out",
    "server error",
    "service error",
    "internal error",
];

/// True when an Alibaba console error text (code or message) says the user is
/// signed out. A bare "login" counts too, unless the text describes an outage
/// of the login service ("login backend unavailable").
pub fn is_signed_out_message(text: &str) -> bool {
    let lower = text.to_lowercase();
    let has = |markers: &[&str]| markers.iter().any(|marker| lower.contains(marker));
    has(SIGNED_OUT_MARKERS) || (lower.contains("login") && !has(LOGIN_OUTAGE_MARKERS))
}

/// True when `status` is a redirect whose `Location` lands on one of
/// `login_hosts` (exact host match) over HTTPS with no userinfo and the
/// default port. Any other host, scheme, port or credential is not a login
/// redirect. `Location` is joined against `request_url`, so relative values
/// resolve to the request host and are never login redirects.
pub fn is_login_redirect_target(
    status: u16,
    location: Option<&str>,
    request_url: &reqwest::Url,
    login_hosts: &[&str],
) -> bool {
    if !matches!(status, 301 | 302 | 303 | 307 | 308) {
        return false;
    }
    let Some(location) = location else {
        return false;
    };
    let Ok(target) = request_url.join(location) else {
        return false;
    };
    if target.scheme() != "https"
        || !target.username().is_empty()
        || target.password().is_some()
        || target.port_or_known_default() != Some(443)
    {
        return false;
    }
    let (Some(host), Some(request_host)) = (target.host_str(), request_url.host_str()) else {
        return false;
    };
    host != request_host && login_hosts.contains(&host)
}

/// [`is_login_redirect_target`] for a live response: the status, `Location`
/// header and final request URL come from `response`.
pub fn is_login_redirect(response: &reqwest::Response, login_hosts: &[&str]) -> bool {
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|value| value.to_str().ok());
    is_login_redirect_target(
        response.status().as_u16(),
        location,
        response.url(),
        login_hosts,
    )
}

/// Whether a browser cookie is still valid at `now_unix_secs`. `expires` is
/// stored in one of three units: Chromium microseconds since 1601, Unix
/// milliseconds or Unix seconds, told apart by magnitude. `None` and values
/// <= 0 (session cookies) never expire here.
pub fn cookie_is_unexpired(expires: Option<i64>, now_unix_secs: i64) -> bool {
    let Some(raw) = expires.filter(|value| *value > 0) else {
        return true;
    };
    let secs = if raw >= 1_000_000_000_000_000 {
        raw / 1_000_000 - 11_644_473_600
    } else if raw >= 100_000_000_000 {
        raw / 1_000
    } else {
        raw
    };
    secs > now_unix_secs
}

/// Reads browser sessions for `scan_domain` one browser profile at a time, in
/// browser order, and returns the first profile where `pick` accepts its
/// cookies. When none is accepted, the error says why (App-Bound Encryption,
/// browser not installed, or no cookies) through `map_browser_cookie_error`.
pub fn first_browser_session<S, T>(
    store: S,
    scan_domain: &str,
    pick: impl Fn(&[crate::browser::cookies::Cookie]) -> Option<T>,
) -> Result<T, crate::core::ProviderError>
where
    S: crate::browser::session_scan::BrowserCookieStore,
{
    let mut scan =
        crate::browser::session_scan::BrowserCookieScan::with_store(store, &[scan_domain])
            .browser_major()
            .per_profile();
    for candidate in scan.by_ref() {
        if let Some(found) = pick(&candidate.cookies) {
            return Ok(found);
        }
    }
    Err(map_browser_cookie_error(scan.exhaustion_error()))
}

/// Trims a setting and strips one matched quote pair. Empty text gives None.
pub fn clean_setting(raw: &str) -> Option<String> {
    let mut value = raw.trim();
    if value.is_empty() {
        return None;
    }
    if (value.starts_with('"') && value.ends_with('"'))
        || (value.starts_with('\'') && value.ends_with('\''))
    {
        value = value.get(1..value.len() - 1).unwrap_or_default().trim();
    }
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Trims an API key and strips one quote pair and a Bearer prefix. Empty text gives None.
pub fn clean_api_key(raw: &str) -> Option<String> {
    let mut value = raw.trim().to_string();
    if (value.starts_with('"') && value.ends_with('"'))
        || (value.starts_with('\'') && value.ends_with('\''))
    {
        // A lone quote character unwraps to nothing, like upstream.
        value = value
            .get(1..value.len() - 1)
            .unwrap_or_default()
            .trim()
            .to_string();
    }
    if let Some(stripped) = value
        .strip_prefix("Bearer ")
        .or_else(|| value.strip_prefix("bearer "))
    {
        value = stripped.trim().to_string();
    }
    (!value.is_empty()).then_some(value)
}

pub fn resolve_api_key(
    explicit: Option<&str>,
    credential_target: &str,
    env_names: &[&str],
) -> Result<String, crate::core::ProviderError> {
    if let Some(key) = explicit
        && !key.trim().is_empty()
    {
        return Ok(key.trim().to_string());
    }
    if let Ok(entry) = keyring::Entry::new(credential_target, "api_key")
        && let Ok(key) = entry.get_password()
        && !key.trim().is_empty()
    {
        return Ok(key);
    }
    if let Some(key) = env_api_key(env_names, |name| std::env::var(name).ok()) {
        return Ok(key);
    }
    Err(crate::core::ProviderError::NotInstalled(format!(
        "API key not found. Set {} in Preferences or environment.",
        env_names.join(" / ")
    )))
}

/// The first of `env_names` that holds a value, trimmed and without one pair of wrapping quotes.
pub fn env_api_key(env_names: &[&str], lookup: impl Fn(&str) -> Option<String>) -> Option<String> {
    env_names
        .iter()
        .find_map(|name| clean_setting(&lookup(name)?))
}

pub use crate::provider_config::endpoint_policy::{
    validated_https_or_private_http_url, validated_https_url,
};

/// Extract the first semver-like substring (`\d+(?:\.\d+)+`) from `s`.
pub fn extract_semver(s: &str) -> Option<String> {
    let re = regex_lite::Regex::new(r"(\d+(?:\.\d+)+)").ok()?;
    re.find(s).map(|m| m.as_str().to_string())
}

/// Extract the first capture group of `pattern` from `text` as an `f64`.
pub fn extract_number(pattern: &str, text: &str) -> Option<f64> {
    let re = regex_lite::Regex::new(pattern).ok()?;
    re.captures(text)?.get(1)?.as_str().parse().ok()
}

/// Extract a `renewAt`/`renew_at` timestamp from a JS/JSON-ish payload.
///
/// Accepts either a numeric epoch (seconds or milliseconds) or an RFC 3339
/// date string. Returns the parsed instant in UTC.
pub fn extract_renewal(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    let re = regex_lite::Regex::new(
        r#"(?:"renewAt"|"renew_at"|renewAt|renew_at)\s*[:=]\s*"?([^",}\s]+)"?"#,
    )
    .ok()?;
    let raw = re.captures(text)?.get(1)?.as_str().trim();
    if raw.is_empty() {
        return None;
    }
    if let Ok(number) = raw.parse::<f64>()
        && number.is_finite()
        && number > 0.0
    {
        let seconds = if number > 10_000_000_000.0 {
            number / 1000.0
        } else {
            number
        };
        // Epoch seconds; the sub-second fraction is below timestamp resolution.
        #[expect(
            clippy::cast_possible_truncation,
            reason = "epoch seconds; sub-second fraction below timestamp resolution"
        )]
        let whole_seconds = seconds as i64;
        return chrono::DateTime::<chrono::Utc>::from_timestamp(whole_seconds, 0);
    }
    chrono::DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&chrono::Utc))
}

#[cfg(test)]
mod tests {
    use super::{
        browser_cookie_sessions_from, clean_api_key, clean_setting, cookie_is_unexpired,
        curl_cookie_headers, env_api_key, first_browser_session, is_login_redirect_target,
        is_signed_out_message, normalize_cookie_header, normalize_cookie_pairs,
        strip_cookie_prefix,
    };
    use crate::browser::detection::BrowserType;
    use crate::browser::session_scan::test_support::FakeCookieStore;
    use crate::core::{FetchContext, ProviderError};

    #[test]
    fn clean_api_key_treats_a_lone_quote_as_empty() {
        for raw in ["\"", "'", " \" ", "\"\"", "''"] {
            assert_eq!(clean_api_key(raw), None, "{raw:?}");
        }
        assert_eq!(clean_api_key("\"Bearer key\"").as_deref(), Some("key"));
    }

    #[test]
    fn a_setting_that_is_a_lone_quote_is_empty() {
        for raw in ["\"", "'", " \" ", " ' "] {
            assert_eq!(clean_setting(raw), None, "{raw:?}");
            let key = env_api_key(&["FIRST", "SECOND"], |name| {
                Some(if name == "FIRST" { raw } else { "sk-second" }.to_string())
            });
            assert_eq!(key.as_deref(), Some("sk-second"), "{raw:?}");
        }
    }

    #[test]
    fn the_cookie_of_a_pasted_curl_is_its_header_or_its_cookie_options() {
        for (raw, expected) in [
            ("curl 'https://a.test' -H 'Cookie: h=1'", Some("h=1")),
            ("curl 'https://a.test' -b 'a=b; c=d'", Some("a=b; c=d")),
            ("curl 'https://a.test' --cookie 'a=b'", Some("a=b")),
            (
                "curl 'https://a.test' -b 'a=b' -H 'cookie: h=1'",
                Some("h=1"),
            ),
            ("curl 'https://a.test' -H 'Cookie:' -b 'a=b'", None),
            ("curl 'https://a.test' -H 'Cookie;' -b 'a=b'", None),
            ("curl 'https://a.test' -H 'cookie;' --cookie 'a=b'", None),
            ("curl 'https://a.test' -H 'X-Empty;' -b 'a=b'", Some("a=b")),
            ("curl 'https://a.test' -H 'Cookie' -b 'a=b'", Some("a=b")),
            (
                "curl 'https://a.test' -b 'a=b' --cookie 'c=d'",
                Some("a=b; c=d"),
            ),
            ("curl 'https://a.test' -b cookies.txt", None),
            ("curl 'https://a.test' -b cookies.txt -b 'a=b'", Some("a=b")),
            (
                r#"curl 'https://a.test' --data-raw "text -b x=y -H 'Cookie: x=y'""#,
                None,
            ),
            ("curl 'https://a.test' # -b 'x=y'", None),
            (
                "curl 'https://a.test' --next 'https://b.test' -b 'x=y'",
                None,
            ),
            (
                "curl 'https://a.test' -b 'a=b' -: 'https://b.test' -H 'Cookie: x=y'",
                Some("a=b"),
            ),
            (
                "curl 'https://a.test'; curl 'https://b.test' -b 'x=y'",
                None,
            ),
            (
                "curl 'https://a.test' && curl 'https://b.test' -b 'x=y'",
                None,
            ),
            (
                "curl ^\"https://a.test/?x=1^&y=2^\" ^\r\n  -H ^\"Cookie: h=^%^7B1^\" ^\r\n  --compressed",
                Some("h=%7B1"),
            ),
            (
                "curl ^\"https://a.test/?x=1^&y=2^\" ^\r\n  -b ^\"a=^%^7Bb^\" ^\r\n  --compressed",
                Some("a=%7Bb"),
            ),
            ("a=b", None),
        ] {
            assert_eq!(
                curl_cookie_headers(raw).into_iter().next().as_deref(),
                expected,
                "{raw}"
            );
        }
    }

    #[test]
    fn env_api_key_strips_outer_spaces_and_one_quote_pair() {
        for (raw, expected) in [
            ("\"sk-test\"", "sk-test"),
            ("'sk-test'", "sk-test"),
            ("  sk-test  ", "sk-test"),
            ("sk-test", "sk-test"),
            ("sk-\"te'st", "sk-\"te'st"),
        ] {
            let key = env_api_key(&["FIRST"], |_| Some(raw.to_string()));
            assert_eq!(key.as_deref(), Some(expected), "{raw:?}");
        }
    }

    #[test]
    fn env_api_key_skips_unset_and_empty_variables() {
        for first in [None, Some(""), Some("  "), Some("\"\""), Some("''")] {
            let lookup = |name: &str| match name {
                "FIRST" => first.map(str::to_string),
                _ => Some("sk-second".to_string()),
            };
            let key = env_api_key(&["FIRST", "SECOND"], lookup);
            assert_eq!(key.as_deref(), Some("sk-second"), "{first:?}");
            let key = env_api_key(&["FIRST", "SECOND"], |_| first.map(str::to_string));
            assert_eq!(key, None, "{first:?}");
        }
    }

    #[test]
    fn signed_out_messages_exclude_login_service_outages() {
        for text in [
            "ConsoleNeedLogin",
            "BailianGateway.Login.NotLogined",
            "PostonlyOrTokenError",
            "login",
            "login expired",
            "Please log in",
            "Please login: backend session is gone",
            "Your request has expired. Please refresh page.",
        ] {
            assert!(is_signed_out_message(text), "{text}");
        }
        for text in [
            "login backend unavailable",
            "Login service timeout",
            "Login.ServiceUnavailable",
            "internal error",
            "",
        ] {
            assert!(!is_signed_out_message(text), "{text}");
        }
    }

    #[test]
    fn browser_sessions_never_read_a_browser_when_import_is_disabled() {
        let store =
            FakeCookieStore::default().cookies(BrowserType::Chrome, "a.test", &[("s", "1")]);
        let ctx = FetchContext {
            manual_cookie_missing: true,
            ..FetchContext::default()
        };
        let mut sessions = browser_cookie_sessions_from(&store, &ctx, &["a.test"]);
        assert_eq!(sessions.next(), None);
        assert!(matches!(
            sessions.exhaustion_error(),
            ProviderError::NoCookies
        ));
        assert!(store.reads().is_empty());
    }

    #[test]
    fn browser_sessions_yield_headers_lazily_in_browser_order() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Edge, "a.test", &[("s", "stale")])
            .cookies(BrowserType::Firefox, "a.test", &[("s", "valid")]);
        let ctx = FetchContext::default();
        let mut sessions = browser_cookie_sessions_from(&store, &ctx, &["a.test"]);
        assert_eq!(sessions.next().as_deref(), Some("s=stale"));
        assert_eq!(store.reads().len(), 1);
        assert_eq!(sessions.next().as_deref(), Some("s=valid"));
        assert_eq!(sessions.next(), None);
        assert!(matches!(
            sessions.exhaustion_error(),
            ProviderError::NoCookies
        ));
    }

    #[test]
    fn normalizes_raw_and_prefixed_cookie_headers() {
        assert_eq!(
            normalize_cookie_header("  session=abc; user=42  ").as_deref(),
            Some("session=abc; user=42")
        );
        assert_eq!(
            normalize_cookie_header(" Cookie: session=abc ").as_deref(),
            Some("session=abc")
        );
        assert_eq!(
            normalize_cookie_header("cOoKiE: session=abc").as_deref(),
            Some("session=abc")
        );
    }

    #[test]
    fn rejects_empty_and_control_character_cookie_headers() {
        assert_eq!(normalize_cookie_header("  "), None);
        assert_eq!(normalize_cookie_header("Cookie:  "), None);
        assert_eq!(
            normalize_cookie_header("session=abc\r\nInjected: true"),
            None
        );
    }

    #[test]
    fn strip_cookie_prefix_drops_only_a_leading_label() {
        assert_eq!(strip_cookie_prefix("COOKIE:  a=1"), "a=1");
        assert_eq!(strip_cookie_prefix("a=1; Cookie: b=2"), "a=1; Cookie: b=2");
        assert_eq!(strip_cookie_prefix(" a=1 "), " a=1 ");
        assert_eq!(strip_cookie_prefix("é"), "é");
    }

    #[test]
    fn normalize_cookie_pairs_keeps_complete_pairs() {
        assert_eq!(
            normalize_cookie_pairs(" a = 1 ;b=;=c; junk ; d=2"),
            Some("a=1; d=2".to_string())
        );
        assert_eq!(normalize_cookie_pairs("junk; b="), None);
    }

    fn minimax_alibaba_url(url: &str) -> reqwest::Url {
        reqwest::Url::parse(url).expect("test URL parses")
    }

    #[test]
    fn minimax_alibaba_login_redirect_matches_only_exact_login_host() {
        let request = minimax_alibaba_url("https://www.minimax.io/api/cookie");
        let hosts = [
            "account.minimax.cn",
            "account.minimax.io",
            "account.minimaxi.com",
        ];
        assert!(is_login_redirect_target(
            302,
            Some("https://account.minimax.cn/login"),
            &request,
            &hosts
        ));
        assert!(!is_login_redirect_target(
            302,
            Some("https://account.minimax.io.example.org/login"),
            &request,
            &hosts
        ));
        assert!(!is_login_redirect_target(
            200,
            Some("https://account.minimax.cn/login"),
            &request,
            &hosts
        ));
        assert!(!is_login_redirect_target(
            302,
            Some("https://account.minimax.cn/login"),
            &request,
            &["account.minimax.io"]
        ));
    }

    #[test]
    fn minimax_alibaba_login_redirect_rejects_http_userinfo_and_port() {
        let request = minimax_alibaba_url("https://www.minimax.io/api/cookie");
        let hosts = ["account.minimax.cn"];
        assert!(!is_login_redirect_target(
            302,
            Some("http://account.minimax.cn/login"),
            &request,
            &hosts
        ));
        assert!(!is_login_redirect_target(
            302,
            Some("https://user:secret@account.minimax.cn/login"),
            &request,
            &hosts
        ));
        assert!(!is_login_redirect_target(
            302,
            Some("https://account.minimax.cn:8443/login"),
            &request,
            &hosts
        ));
        assert!(!is_login_redirect_target(302, None, &request, &hosts));
    }

    #[test]
    fn minimax_alibaba_cookie_expiry_reads_all_three_units() {
        let now = 1_800_000_000_i64;
        // Unix seconds.
        assert!(cookie_is_unexpired(Some(1_800_000_100), now));
        assert!(!cookie_is_unexpired(Some(1_700_000_000), now));
        // Unix milliseconds.
        assert!(cookie_is_unexpired(Some(1_800_000_100_000), now));
        assert!(!cookie_is_unexpired(Some(1_700_000_000_000), now));
        // Chromium microseconds since 1601.
        let chromium = |unix_secs: i64| (unix_secs + 11_644_473_600) * 1_000_000;
        assert!(cookie_is_unexpired(Some(chromium(1_800_000_100)), now));
        assert!(!cookie_is_unexpired(Some(chromium(1_700_000_000)), now));
        // Session cookies never expire here.
        assert!(cookie_is_unexpired(None, now));
        assert!(cookie_is_unexpired(Some(0), now));
        assert!(cookie_is_unexpired(Some(-1), now));
    }

    #[test]
    fn minimax_alibaba_first_browser_session_returns_first_accepted_profile() {
        let store = FakeCookieStore::default()
            .cookies(BrowserType::Chrome, "a.test", &[("s", "1")])
            .cookies(BrowserType::Edge, "a.test", &[("t", "2"), ("u", "3")]);
        let found = first_browser_session(&store, "a.test", |cookies| {
            (cookies.len() == 2).then_some(cookies.len())
        });
        assert_eq!(found.ok(), Some(2));

        let missing = first_browser_session(&store, "a.test", |_| None::<usize>);
        assert!(matches!(missing, Err(ProviderError::NoCookies)));
    }
}
