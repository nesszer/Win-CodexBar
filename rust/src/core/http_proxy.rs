//! Global HTTP(S)/SOCKS5 proxy configuration for provider / app network traffic.
//!
//! Issue #235 — opt-in settings proxy (not CLIProxyAPI, not LLM Proxy provider).
//! Password may live in local settings.json (same trust boundary as other local secrets).

use reqwest::{ClientBuilder, NoProxy, Proxy, Url};

/// Destinations that always connect directly, never through a proxy.
const LOCAL: &str = "localhost,127.0.0.0/8,::1,169.254.0.0/16,fe80::/10,local";

const INVALID: &str =
    "Invalid proxy. Use http://host:port, https://host:port or socks5://host:port.";

/// Snapshot of proxy-related settings used when building HTTP clients.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct HttpProxySettings {
    pub enabled: bool,
    pub url: String,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for HttpProxySettings {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let url = if self.url.contains('@') {
            "<redacted>"
        } else {
            self.url.as_str()
        };
        let username = if self.username.is_empty() {
            ""
        } else {
            "<redacted>"
        };
        let password = if self.password.is_empty() {
            ""
        } else {
            "<redacted>"
        };
        f.debug_struct("HttpProxySettings")
            .field("enabled", &self.enabled)
            .field("url", &url)
            .field("username", &username)
            .field("password", &password)
            .finish()
    }
}

impl HttpProxySettings {
    pub fn from_parts(
        enabled: bool,
        url: impl Into<String>,
        username: impl Into<String>,
        password: impl Into<String>,
    ) -> Self {
        Self {
            enabled,
            url: url.into(),
            username: username.into(),
            password: password.into(),
        }
    }

    /// Load from persisted app settings (no-op if settings fail to load).
    pub fn from_app_settings() -> Self {
        let settings = crate::settings::Settings::load();
        Self {
            enabled: settings.http_proxy_enabled,
            url: settings.http_proxy_url.clone(),
            username: settings.http_proxy_username.clone(),
            password: settings.http_proxy_password.clone(),
        }
    }
}

/// Parse a proxy URL. Every failure returns [`INVALID`] and never echoes the
/// input (it may contain credentials) or a parser error.
fn parse_proxy_url(raw: &str) -> Result<Url, String> {
    let trimmed = raw.trim();
    let candidate = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    let mut parsed = Url::parse(&candidate).map_err(|_| INVALID.to_string())?;
    let scheme = parsed.scheme().to_ascii_lowercase();
    if scheme != "http" && scheme != "https" && scheme != "socks5" && scheme != "socks5h" {
        return Err(INVALID.to_string());
    }
    if parsed.host_str().is_none_or(|host| host.is_empty()) {
        return Err(INVALID.to_string());
    }
    if parsed.port() == Some(0) {
        return Err(INVALID.to_string());
    }
    let path = parsed.path();
    if !path.is_empty() && path != "/" {
        return Err(INVALID.to_string());
    }
    if parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(INVALID.to_string());
    }
    if scheme == "socks5" {
        parsed
            .set_scheme("socks5h")
            .map_err(|_| INVALID.to_string())?;
    }
    Ok(parsed)
}

fn blocked_proxy() -> Proxy {
    Proxy::all("http://127.0.0.1:0")
        .expect("blocked proxy URL is valid")
        .no_proxy(NoProxy::from_string(LOCAL))
}

/// Resolve a reqwest [`Proxy`] from settings.
///
/// - Disabled → `Ok(None)`; see [`apply_proxy_to_builder`] for the environment
///   and system proxies that apply then.
/// - Empty or invalid URL when enabled → `Err(...)`.
/// - Supports `http`, `https`, `socks5` and `socks5h` proxy schemes.
/// - Local destinations ([`LOCAL`]) always connect directly.
pub fn resolve_proxy(settings: &HttpProxySettings) -> Result<Option<Proxy>, String> {
    if !settings.enabled {
        return Ok(None);
    }
    let raw = settings.url.trim();
    if raw.is_empty() {
        return Err("Proxy URL is required when the proxy is enabled.".into());
    }

    let parsed = parse_proxy_url(raw)?;
    let mut proxy = Proxy::all(parsed.as_str()).map_err(|_| INVALID.to_string())?;

    // Prefer explicit username/password fields. If the URL already embeds
    // credentials, do not call basic_auth again (would double-apply).
    let url_has_user = !parsed.username().is_empty();
    let user = settings.username.trim();
    let pass = settings.password.as_str();
    if !user.is_empty() && !url_has_user {
        proxy = proxy.basic_auth(user, pass);
    }

    proxy = proxy.no_proxy(NoProxy::from_string(LOCAL));
    Ok(Some(proxy))
}

/// The Windows system proxy as `(ProxyServer, ProxyOverride)`, or `None` when
/// the system proxy is disabled or unset.
#[cfg(windows)]
fn windows_system_proxy() -> Option<(String, String)> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = hkcu
        .open_subkey(r"Software\Microsoft\Windows\CurrentVersion\Internet Settings")
        .ok()?;
    let enabled = key.get_value::<u32, _>("ProxyEnable").ok()?;
    if enabled == 0 {
        return None;
    }
    let server = key.get_value::<String, _>("ProxyServer").ok()?;
    let bypass = key
        .get_value::<String, _>("ProxyOverride")
        .unwrap_or_default();
    Some((server, bypass))
}

#[cfg(not(windows))]
fn windows_system_proxy() -> Option<(String, String)> {
    None
}

/// Apply the proxy setting to a client builder.
///
/// - Enabled and usable: all non-local requests go through that proxy.
/// - Enabled but unusable: remote requests are blocked (they never fall back to
///   a direct connection); local destinations still connect directly.
/// - Disabled, with a proxy environment variable set: honor `all_proxy`,
///   `http_proxy` and `https_proxy` (lowercase first, then uppercase) with
///   `no_proxy`/`NO_PROXY`. When that list is unset, Windows `ProxyOverride`
///   exclusions apply to these proxies too. An unusable value blocks its
///   scheme and logs the variable name. A scheme no variable covers uses the
///   Windows system proxy
///   (`ProxyServer`/`ProxyOverride`) when `ProxyServer` is one plain address;
///   per-protocol lists (`http=...;https=...`) are not read. Local
///   destinations stay direct.
/// - Disabled, with none set: the builder is returned unchanged, so reqwest's
///   own system-proxy detection applies, with its own bypass rules.
pub fn apply_proxy_to_builder(
    builder: ClientBuilder,
    settings: &HttpProxySettings,
) -> ClientBuilder {
    apply_proxy_with_sources(
        builder,
        settings,
        |name| std::env::var(name).ok(),
        windows_system_proxy,
    )
}

#[cfg(test)]
fn apply_proxy_with_env(
    builder: ClientBuilder,
    settings: &HttpProxySettings,
    env: impl Fn(&str) -> Option<String>,
) -> ClientBuilder {
    apply_proxy_with_sources(builder, settings, env, || None)
}

/// Bypass list for one proxy.
///
/// An explicit `NO_PROXY` is kept as written. When it is unset, Windows
/// `ProxyOverride` exclusions are included so a host the system proxy would
/// skip is not sent through an environment proxy either.
fn environment_bypass_list(extra_no_proxy: Option<&str>, windows_bypass: Option<&str>) -> String {
    if let Some(extra) = extra_no_proxy.map(str::trim) {
        return if extra.is_empty() {
            LOCAL.to_string()
        } else {
            format!("{LOCAL},{extra}")
        };
    }
    let exclusions = windows_bypass
        .map(windows_proxy_exclusions)
        .unwrap_or_default();
    if exclusions.is_empty() {
        LOCAL.to_string()
    } else {
        format!("{LOCAL},{exclusions}")
    }
}

fn windows_proxy_exclusions(bypass: &str) -> String {
    bypass
        .split(';')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(",")
        .replace("*.", "")
}

fn apply_proxy_with_sources(
    builder: ClientBuilder,
    settings: &HttpProxySettings,
    env: impl Fn(&str) -> Option<String>,
    system: impl Fn() -> Option<(String, String)>,
) -> ClientBuilder {
    match resolve_proxy(settings) {
        Ok(Some(proxy)) => builder.proxy(proxy),
        Err(err) => {
            tracing::warn!(error = %err, "http proxy config unusable; blocking remote requests");
            builder.proxy(blocked_proxy())
        }
        Ok(None) => {
            let first_non_blank = |names: &[&'static str]| -> Option<(&'static str, String)> {
                names.iter().find_map(|name| {
                    env(name)
                        .filter(|value| !value.trim().is_empty())
                        .map(|value| (*name, value))
                })
            };
            let all = first_non_blank(&["all_proxy", "ALL_PROXY"]);
            let http = if env("REQUEST_METHOD").is_some() {
                all.clone()
            } else {
                first_non_blank(&["http_proxy", "HTTP_PROXY"]).or_else(|| all.clone())
            };
            let https = first_non_blank(&["https_proxy", "HTTPS_PROXY"]).or_else(|| all.clone());
            if http.is_none() && https.is_none() {
                return builder;
            }
            // A blank list is still an explicit one, so it keeps the Windows
            // exclusions out.
            let extra_no_proxy = first_non_blank(&["no_proxy", "NO_PROXY"])
                .map(|(_, value)| value)
                .or_else(|| env("no_proxy"))
                .or_else(|| env("NO_PROXY"));
            let system_proxy = system();
            let no_proxy = environment_bypass_list(
                extra_no_proxy.as_deref(),
                system_proxy.as_ref().map(|(_, bypass)| bypass.as_str()),
            );
            let scheme_proxy = |raw: Option<(&'static str, String)>,
                                https: bool|
             -> Option<Proxy> {
                let (variable, raw) = raw?;
                let parsed = parse_proxy_url(&raw);
                if parsed.is_err() {
                    // Name the variable only: its value may hold credentials.
                    tracing::warn!(
                        variable,
                        scheme = if https { "https" } else { "http" },
                        "proxy environment variable is not a usable proxy address; blocking remote requests"
                    );
                }
                let proxy = match (parsed, https) {
                    (Ok(url), false) => Proxy::http(url.as_str()),
                    (Ok(url), true) => Proxy::https(url.as_str()),
                    (Err(_), false) => Proxy::http("http://127.0.0.1:0"),
                    (Err(_), true) => Proxy::https("http://127.0.0.1:0"),
                };
                match proxy {
                    Ok(proxy) => Some(proxy.no_proxy(NoProxy::from_string(&no_proxy))),
                    Err(_) => Some(blocked_proxy()),
                }
            };
            let missing_http = http.is_none();
            let missing_https = https.is_none();
            let mut builder = builder;
            if let Some(proxy) = scheme_proxy(http, false) {
                builder = builder.proxy(proxy);
            }
            if let Some(proxy) = scheme_proxy(https, true) {
                builder = builder.proxy(proxy);
            }
            if (missing_http || missing_https)
                && let Some((server, bypass)) = system_proxy
                && let Ok(url) = parse_proxy_url(&server)
            {
                let system_no_proxy =
                    environment_bypass_list(extra_no_proxy.as_deref(), Some(&bypass));
                if missing_http && let Ok(proxy) = Proxy::http(url.as_str()) {
                    builder = builder.proxy(proxy.no_proxy(NoProxy::from_string(&system_no_proxy)));
                }
                if missing_https && let Ok(proxy) = Proxy::https(url.as_str()) {
                    builder = builder.proxy(proxy.no_proxy(NoProxy::from_string(&system_no_proxy)));
                }
            }
            builder
        }
    }
}

/// Convenience: apply the current app settings proxy to a builder.
///
/// Also turns gzip off, because most callers read the whole body without a
/// size limit and a small compressed answer can unpack to a huge one. A caller
/// that reads through `read_bounded_response` can turn it back on.
///
/// In this crate's unit tests the builder connects direct instead (see
/// [`app_proxy_settings`]).
pub fn apply_app_proxy(builder: ClientBuilder) -> ClientBuilder {
    let builder = builder.no_gzip();
    match app_proxy_settings() {
        Some(settings) => apply_proxy_to_builder(builder, &settings),
        None => builder.no_proxy(),
    }
}

/// The saved proxy settings, or `None` in this crate's unit tests and in
/// tests of crates that enable `test-support` (the app crate's cli tests).
///
/// Tests talk to mock servers on loopback. Reading the developer's saved
/// settings there would send those calls through their app proxy, so a test
/// hangs or fails on one machine and passes in CI. Tests also skip the system
/// proxy for the same reason.
fn app_proxy_settings() -> Option<HttpProxySettings> {
    if cfg!(any(test, feature = "test-support")) {
        None
    } else {
        Some(HttpProxySettings::from_app_settings())
    }
}

/// How the Sentry error reporter should use the proxy setting.
pub(crate) enum ReporterProxy {
    Unchanged,
    Through(String),
    Blocked,
}

pub(crate) fn reporter_proxy() -> ReporterProxy {
    match app_proxy_settings() {
        Some(settings) => reporter_proxy_for(&settings),
        None => ReporterProxy::Unchanged,
    }
}

pub(crate) fn reporter_proxy_for(settings: &HttpProxySettings) -> ReporterProxy {
    if !settings.enabled {
        return ReporterProxy::Unchanged;
    }
    match parse_proxy_url(&settings.url) {
        Ok(mut url) => match url.scheme() {
            "http" | "https" => {
                let user = settings.username.trim();
                if url.username().is_empty()
                    && !user.is_empty()
                    && url.set_username(user).is_ok()
                    && url.set_password(Some(settings.password.as_str())).is_err()
                {
                    return ReporterProxy::Blocked;
                }
                ReporterProxy::Through(url.to_string())
            }
            _ => ReporterProxy::Blocked,
        },
        Err(_) => ReporterProxy::Blocked,
    }
}

/// A proxy in the form a webview accepts. It takes no credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebviewProxy {
    pub kind: WebviewProxyKind,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebviewProxyKind {
    Http,
    Socks5,
}

/// The app proxy for a webview that loads remote pages. `None` means the
/// setting is off and the webview uses the Windows proxy. A proxy a webview
/// can't use is an error, so the page never loads around it.
pub fn webview_proxy() -> Result<Option<WebviewProxy>, String> {
    app_proxy_settings().map_or(Ok(None), |settings| webview_proxy_for(&settings))
}

fn webview_proxy_for(settings: &HttpProxySettings) -> Result<Option<WebviewProxy>, String> {
    if !settings.enabled {
        return Ok(None);
    }
    let url = parse_proxy_url(&settings.url)?;
    if !url.username().is_empty()
        || url.password().is_some()
        || !settings.username.trim().is_empty()
    {
        return Err("The sign-in window can't use a proxy that needs a username.".to_string());
    }
    let (kind, default_port) = match url.scheme() {
        "http" => (WebviewProxyKind::Http, 80),
        "socks5h" => (WebviewProxyKind::Socks5, 1080),
        _ => return Err("The sign-in window can use only an HTTP or SOCKS5 proxy.".to_string()),
    };
    Ok(Some(WebviewProxy {
        kind,
        host: url.host_str().ok_or(INVALID)?.to_string(),
        port: url.port().unwrap_or(default_port),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[tokio::test]
    async fn only_clients_that_opt_in_ask_for_gzip() {
        async fn asks(builder: ClientBuilder) -> bool {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                while !request.ends_with(b"\r\n\r\n") {
                    request.push(sock.read_u8().await.unwrap());
                }
                sock.write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
                    .await
                    .unwrap();
                String::from_utf8(request).unwrap().to_lowercase()
            });
            builder.build().unwrap().get(url).send().await.unwrap();
            server.await.unwrap().contains("accept-encoding: gzip")
        }
        let credentialed = crate::core::credentialed_http_client_builder;
        assert!(!asks(apply_app_proxy(reqwest::Client::builder())).await);
        assert!(!asks(credentialed()).await);
        assert!(asks(apply_app_proxy(reqwest::Client::builder()).gzip(true)).await);
    }

    #[test]
    fn unit_tests_never_read_saved_proxy_settings() {
        assert_eq!(app_proxy_settings(), None);
    }

    #[test]
    fn disabled_returns_none() {
        let s = HttpProxySettings::from_parts(false, "http://127.0.0.1:7890", "", "");
        assert!(resolve_proxy(&s).unwrap().is_none());
    }

    #[test]
    fn enabled_empty_url_errors() {
        let s = HttpProxySettings::from_parts(true, "  ", "", "");
        assert!(resolve_proxy(&s).unwrap_err().contains("required"));
    }

    #[test]
    fn valid_http_url_ok() {
        let s = HttpProxySettings::from_parts(true, "http://127.0.0.1:7890", "", "");
        assert!(resolve_proxy(&s).unwrap().is_some());
    }

    #[test]
    fn accepts_socks5_and_bare_host_port() {
        let s = HttpProxySettings::from_parts(true, "socks5://127.0.0.1:1080", "", "");
        assert!(resolve_proxy(&s).unwrap().is_some());
        let s = HttpProxySettings::from_parts(true, "127.0.0.1:7890", "", "");
        assert!(resolve_proxy(&s).unwrap().is_some());
    }

    #[test]
    fn rejects_unsupported_scheme_and_port_zero() {
        let s = HttpProxySettings::from_parts(true, "ftp://127.0.0.1:21", "", "");
        assert_eq!(resolve_proxy(&s).unwrap_err(), INVALID);
        let s = HttpProxySettings::from_parts(true, "http://127.0.0.1:0", "", "");
        assert_eq!(resolve_proxy(&s).unwrap_err(), INVALID);
    }

    #[test]
    fn rejects_garbage_url() {
        let s = HttpProxySettings::from_parts(true, "not a url", "", "");
        assert!(resolve_proxy(&s).is_err());
    }

    #[test]
    fn accepts_userinfo_in_url() {
        let s = HttpProxySettings::from_parts(true, "http://alice:secret@proxy.local:8080", "", "");
        assert!(resolve_proxy(&s).unwrap().is_some());
    }

    #[test]
    fn accepts_explicit_basic_auth_fields() {
        let s = HttpProxySettings::from_parts(true, "http://proxy.local:8080", "alice", "secret");
        assert!(resolve_proxy(&s).unwrap().is_some());
    }

    #[test]
    fn debug_never_leaks_credentials() {
        let s = HttpProxySettings::from_parts(
            true,
            "http://alice:secret@proxy.local:8080",
            "bob",
            "hunter2",
        );
        let rendered = format!("{s:?}");
        assert!(!rendered.contains("alice"));
        assert!(!rendered.contains("secret"));
        assert!(!rendered.contains("bob"));
        assert!(!rendered.contains("hunter2"));
        assert!(rendered.contains("<redacted>"));

        let plain = HttpProxySettings::from_parts(true, "http://proxy.local:8080", "", "");
        let rendered = format!("{plain:?}");
        assert!(rendered.contains("http://proxy.local:8080"));
    }

    #[test]
    fn webview_proxy_is_used_exactly_or_refused() {
        let proxy = |enabled, url: &str, user: &str| {
            webview_proxy_for(&HttpProxySettings::from_parts(enabled, url, user, ""))
        };
        let expected = |kind, host: &str, port| {
            Ok(Some(WebviewProxy {
                kind,
                host: host.to_string(),
                port,
            }))
        };
        assert_eq!(proxy(false, "not a proxy", ""), Ok(None));
        assert_eq!(
            proxy(true, "10.0.0.1:3128", ""),
            expected(WebviewProxyKind::Http, "10.0.0.1", 3128)
        );
        assert_eq!(
            proxy(true, "http://proxy.example.com", ""),
            expected(WebviewProxyKind::Http, "proxy.example.com", 80)
        );
        assert_eq!(
            proxy(true, "socks5://[::1]", ""),
            expected(WebviewProxyKind::Socks5, "[::1]", 1080)
        );
        for (url, user) in [
            ("", ""),
            ("https://proxy.example.com:443", ""),
            ("http://proxy.example.com:8080", "me"),
            ("http://me:canary@proxy.example.com:8080", ""),
        ] {
            let error = proxy(true, url, user).unwrap_err();
            assert!(!error.contains("canary"), "{error}");
        }
    }

    #[test]
    fn reporter_proxy_for_cases() {
        let off = HttpProxySettings::from_parts(false, "http://127.0.0.1:7890", "", "");
        assert!(matches!(reporter_proxy_for(&off), ReporterProxy::Unchanged));

        let http = HttpProxySettings::from_parts(true, "http://127.0.0.1:7890", "", "");
        match reporter_proxy_for(&http) {
            ReporterProxy::Through(url) => assert_eq!(url, "http://127.0.0.1:7890/"),
            _ => panic!("expected Through"),
        }

        let auth =
            HttpProxySettings::from_parts(true, "http://proxy.local:8080", "alice", "secret");
        match reporter_proxy_for(&auth) {
            ReporterProxy::Through(url) => {
                assert!(url.contains("alice"), "{url}");
                assert!(url.contains("secret"), "{url}");
            }
            _ => panic!("expected Through"),
        }

        let socks = HttpProxySettings::from_parts(true, "socks5://127.0.0.1:1080", "", "");
        assert!(matches!(reporter_proxy_for(&socks), ReporterProxy::Blocked));

        let invalid = HttpProxySettings::from_parts(true, "ftp://127.0.0.1:21", "", "");
        assert!(matches!(
            reporter_proxy_for(&invalid),
            ReporterProxy::Blocked
        ));
    }

    async fn spawn_http_origin() -> (std::net::SocketAddr, Arc<AtomicUsize>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let counter = connections.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    assert!(stream.read(&mut buf).await.unwrap() > 0);
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await
                        .ok();
                    stream.shutdown().await.ok();
                });
            }
        });
        (addr, connections)
    }

    async fn read_http_request(stream: &mut tokio::net::TcpStream) -> String {
        let mut data = Vec::new();
        let mut buf = [0u8; 1024];
        loop {
            let n = stream.read(&mut buf).await.unwrap();
            if n == 0 {
                break;
            }
            data.extend_from_slice(&buf[..n]);
            if data.windows(4).any(|w| w == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&data).into_owned()
    }

    async fn spawn_http_proxy() -> (
        std::net::SocketAddr,
        Arc<AtomicUsize>,
        Arc<std::sync::Mutex<Vec<String>>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let connections = Arc::new(AtomicUsize::new(0));
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let counter = connections.clone();
        let recorded = requests.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                counter.fetch_add(1, Ordering::SeqCst);
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let request = read_http_request(&mut stream).await;
                    let first_line = request.lines().next().unwrap_or("").to_string();
                    recorded.lock().unwrap().push(first_line);
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await
                        .ok();
                    stream.shutdown().await.ok();
                });
            }
        });
        (addr, connections, requests)
    }

    async fn spawn_socks5_proxy() -> (
        std::net::SocketAddr,
        Arc<std::sync::Mutex<Vec<(String, u16)>>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = seen.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let recorded = recorded.clone();
                tokio::spawn(async move {
                    let mut greeting = [0u8; 3];
                    stream.read_exact(&mut greeting).await.unwrap();
                    assert_eq!(greeting, [5, 1, 0]);
                    stream.write_all(&[5, 0]).await.unwrap();

                    let mut header = [0u8; 5];
                    stream.read_exact(&mut header).await.unwrap();
                    assert_eq!(header[0], 5);
                    assert_eq!(header[1], 1);
                    assert_eq!(header[3], 3);
                    let mut host = vec![0u8; header[4] as usize];
                    stream.read_exact(&mut host).await.unwrap();
                    let mut port = [0u8; 2];
                    stream.read_exact(&mut port).await.unwrap();
                    let host = String::from_utf8(host).unwrap();
                    let port = u16::from_be_bytes(port);
                    recorded.lock().unwrap().push((host, port));

                    stream
                        .write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
                        .await
                        .unwrap();
                    let request = read_http_request(&mut stream).await;
                    assert!(request.starts_with("GET /"), "{request}");
                    stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                        )
                        .await
                        .ok();
                    stream.shutdown().await.ok();
                });
            }
        });
        (addr, seen)
    }

    #[tokio::test]
    async fn invalid_setting_blocks_remote_but_allows_local() {
        let (origin, origin_conns) = spawn_http_origin().await;
        let settings = HttpProxySettings::from_parts(true, "ftp://127.0.0.1:21", "", "");
        let builder = reqwest::Client::builder().resolve("remote.test", origin);
        let client = apply_proxy_with_env(builder, &settings, |_| None)
            .build()
            .unwrap();

        let remote = client
            .get(format!("http://remote.test:{}/", origin.port()))
            .send()
            .await;
        assert!(remote.is_err());
        assert_eq!(origin_conns.load(Ordering::SeqCst), 0);

        let local = client
            .get(format!("http://127.0.0.1:{}/", origin.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(local.status(), 200);
        assert_eq_conns(&origin_conns, 1);
    }

    fn assert_eq_conns(counter: &AtomicUsize, expected: usize) {
        assert_eq!(counter.load(Ordering::SeqCst), expected);
    }

    #[tokio::test]
    async fn http_proxy_setting_routes_remote_and_skips_local() {
        let (origin, origin_conns) = spawn_http_origin().await;
        let (proxy, proxy_conns, proxy_requests) = spawn_http_proxy().await;
        let settings = HttpProxySettings::from_parts(
            true,
            format!("http://127.0.0.1:{}", proxy.port()),
            "",
            "",
        );
        let builder = reqwest::Client::builder().resolve("remote.test", origin);
        let client = apply_proxy_with_env(builder, &settings, |_| None)
            .build()
            .unwrap();

        let remote = client
            .get(format!("http://remote.test:{}/", origin.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(remote.status(), 200);
        assert_eq!(origin_conns.load(Ordering::SeqCst), 0);
        let requests = proxy_requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0].starts_with(&format!("GET http://remote.test:{}/ ", origin.port())),
            "{}",
            requests[0]
        );

        let local = client
            .get(format!("http://127.0.0.1:{}/", origin.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(local.status(), 200);
        assert_eq_conns(&origin_conns, 1);
        assert_eq_conns(&proxy_conns, 1);
    }

    #[tokio::test]
    async fn socks5_setting_routes_remote_through_socks() {
        let (origin, origin_conns) = spawn_http_origin().await;
        let (socks, seen) = spawn_socks5_proxy().await;
        let settings = HttpProxySettings::from_parts(
            true,
            format!("socks5://127.0.0.1:{}", socks.port()),
            "",
            "",
        );
        let builder = reqwest::Client::builder().resolve("remote.test", origin);
        let client = apply_proxy_with_env(builder, &settings, |_| None)
            .build()
            .unwrap();

        let remote = client
            .get(format!("http://remote.test:{}/", origin.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(remote.status(), 200);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "remote.test");
        assert_eq!(seen[0].1, origin.port());
        drop(seen);
        assert_eq_conns(&origin_conns, 0);
    }

    #[tokio::test]
    async fn only_http_proxy_env_keeps_system_proxy_for_https() {
        let (proxy_addr, _proxy_conns, proxy_requests) = spawn_http_proxy().await;
        let settings = HttpProxySettings::from_parts(false, "", "", "");
        let builder = reqwest::Client::builder();
        let client = apply_proxy_with_sources(
            builder,
            &settings,
            |name| (name == "http_proxy").then(|| "http://127.0.0.1:9".to_string()),
            || Some((proxy_addr.to_string(), String::new())),
        )
        .build()
        .unwrap();

        // The fake proxy records the CONNECT line but opens no TLS tunnel.
        let result = client.get("https://remote.test:443/").send().await;
        assert!(result.is_err());
        let requests = proxy_requests.lock().unwrap().clone();
        assert!(
            requests
                .iter()
                .any(|line| line.starts_with("CONNECT remote.test:443")),
            "{requests:?}"
        );
    }

    #[tokio::test]
    async fn setting_off_honors_env_http_proxy() {
        let (origin, origin_conns) = spawn_http_origin().await;
        let (proxy, proxy_conns, proxy_requests) = spawn_http_proxy().await;
        let proxy_url = format!("http://127.0.0.1:{}", proxy.port());
        let settings = HttpProxySettings::from_parts(false, "", "", "");
        let builder = reqwest::Client::builder().resolve("remote.test", origin);
        let client = apply_proxy_with_env(builder, &settings, |name| {
            (name == "http_proxy").then_some(proxy_url.clone())
        })
        .build()
        .unwrap();

        let remote = client
            .get(format!("http://remote.test:{}/", origin.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(remote.status(), 200);
        assert_eq_conns(&origin_conns, 0);
        let requests = proxy_requests.lock().unwrap().clone();
        assert_eq!(requests.len(), 1);
        assert!(
            requests[0].starts_with(&format!("GET http://remote.test:{}/ ", origin.port())),
            "{}",
            requests[0]
        );

        let local = client
            .get(format!("http://127.0.0.1:{}/", origin.port()))
            .send()
            .await
            .unwrap();
        assert_eq!(local.status(), 200);
        assert_eq_conns(&origin_conns, 1);
        assert_eq_conns(&proxy_conns, 1);
    }

    #[test]
    fn unusable_env_proxy_logs_the_variable_but_not_its_value() {
        let logs = crate::logging::DiagnosticBuffer::default();
        let subscriber = tracing_subscriber::fmt()
            .with_writer(logs.clone())
            .with_ansi(false)
            .finish();
        let settings = HttpProxySettings::from_parts(false, "", "", "");
        tracing::subscriber::with_default(subscriber, || {
            apply_proxy_with_env(reqwest::Client::builder(), &settings, |name| {
                (name == "HTTPS_PROXY").then(|| "http://alice:secret@proxy.test:8080/path".into())
            })
            .build()
            .unwrap();
        });
        let logs = logs.contents();
        assert!(logs.contains("HTTPS_PROXY"), "{logs}");
        for hidden in ["alice", "secret", "proxy.test"] {
            assert!(!logs.contains(hidden), "{logs}");
        }
    }

    #[test]
    fn environment_proxy_without_no_proxy_keeps_windows_exclusions() {
        let list = environment_bypass_list(None, Some("api.example.com;*.internal.example"));
        assert!(
            list.split(',').any(|part| part == "api.example.com"),
            "{list}"
        );
        assert!(
            list.split(',').any(|part| part == "internal.example"),
            "{list}"
        );
        assert!(list.contains("localhost"), "{list}");
    }

    #[test]
    fn explicit_no_proxy_is_not_replaced_by_windows_exclusions() {
        let list = environment_bypass_list(Some("corp.example"), Some("api.example.com"));
        assert!(list.contains("corp.example"), "{list}");
        assert!(!list.contains("api.example.com"), "{list}");
        assert_eq!(
            environment_bypass_list(Some("  "), Some("api.example.com")),
            LOCAL
        );
    }
}
