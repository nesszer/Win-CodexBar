use std::time::{Duration, Instant};

use codexbar::core::CookieSignInSpec;
use tauri::RunEvent;

use super::*;
use crate::cookie_signin::{self, SignInResult};

#[test]
fn only_https_pages_open() {
    for url in ["https://ollama.com/signin", "about:blank"] {
        assert!(is_allowed_page(url), "{url}");
    }
    for url in [
        "http://ollama.com/signin",
        "http://ipc.localhost/quit_app",
        "http://tauri.localhost/",
        "tauri://localhost/",
        "file:///C:/Windows/win.ini",
        "data:text/html,hi",
        "javascript:alert(1)",
        "ms-settings:",
        "about:config",
        "",
    ] {
        assert!(!is_allowed_page(url), "{url}");
    }
    assert!(!is_https("about:blank"), "a pop-up needs a real page");
}

#[test]
fn the_app_proxy_keeps_its_kind_and_address() {
    let proxy = |kind| {
        proxy_config(WebviewProxy {
            kind,
            host: "proxy.example.com".to_string(),
            port: 3128,
        })
    };
    let is_same =
        |endpoint: &ProxyEndpoint| endpoint.host == "proxy.example.com" && endpoint.port == "3128";
    assert!(matches!(proxy(WebviewProxyKind::Http), ProxyConfig::Http(e) if is_same(&e)));
    assert!(matches!(proxy(WebviewProxyKind::Socks5), ProxyConfig::Socks5(e) if is_same(&e)));
}

#[test]
fn window_title_shows_only_the_https_host_and_tracks_navigation() {
    let base = "Sign in to Ollama - CodexBar";
    assert_eq!(
        title_for_url(base, "https://OLLAMA.COM/signin?code=secret#frag"),
        "ollama.com — Sign in to Ollama - CodexBar"
    );
    assert_eq!(
        title_for_url(base, "https://user:pass@auth.example.com:8443/oauth"),
        "auth.example.com:8443 — Sign in to Ollama - CodexBar"
    );
    assert_eq!(title_for_url(base, "about:blank"), base);
    assert_eq!(title_for_url(base, "http://ollama.com/signin"), base);

    let mut tracker = HostTitleTracker::new(base.to_string(), "https://ollama.com/signin");
    assert_eq!(tracker.update("https://ollama.com/settings"), None);
    assert_eq!(
        tracker
            .update("https://signin.ollama.com/?client_id=123")
            .as_deref(),
        Some("signin.ollama.com — Sign in to Ollama - CodexBar")
    );
    assert_eq!(tracker.update("https://signin.ollama.com/step2"), None);
    assert_eq!(
        tracker
            .update("https://accounts.google.com/o/oauth2/v2/auth")
            .as_deref(),
        Some("accounts.google.com — Sign in to Ollama - CodexBar")
    );
    assert_eq!(
        tracker.update("https://ollama.com/settings").as_deref(),
        Some("ollama.com — Sign in to Ollama - CodexBar")
    );
    assert_eq!(tracker.update("about:blank").as_deref(), Some(base));
    assert_eq!(tracker.update("about:blank"), None);
}

const SPEC: CookieSignInSpec = CookieSignInSpec {
    login_url: "https://example.com/",
    cookie_url: "https://example.com/",
    session_cookies: &["wcb-canary"],
    chunked_session_cookies: &[],
    signed_out_paths: &[],
};

/// Drives the real window against example.com with a made-up cookie. Nobody
/// signs in, and nothing is saved.
#[test]
#[ignore = "opens a real WebView2 window and needs the network; run by hand on a desktop session"]
fn a_real_window_signs_in_privately_and_cleans_up() {
    shell::activation::suppress_all();
    let mut context = tauri::generate_context!();
    context.config_mut().app.windows.clear();
    let app = tauri::Builder::default()
        .any_thread()
        .build(context)
        .unwrap();
    let handle = app.handle().clone();
    let scenarios = tauri::async_runtime::spawn(async move {
        let checks = tauri::async_runtime::spawn(run_scenarios(handle.clone())).await;
        handle.exit(0);
        checks
    });
    app.run_return(|_, event| {
        cookie_signin::handle_run_event(&event);
        // Closing the only window must not end the test's app.
        if let RunEvent::ExitRequested {
            code: None, api, ..
        } = event
        {
            api.prevent_exit();
        }
    });
    tauri::async_runtime::block_on(scenarios).unwrap().unwrap();
}

async fn run_scenarios(app: AppHandle) {
    closing_the_window_cancels(&app).await;
    the_session_cookie_is_returned(&app).await;
    pages_are_confined_and_nothing_is_kept(&app).await;
}

async fn closing_the_window_cancels(app: &AppHandle) {
    let run = start(app);
    wait_for_page(app, "https://example.com/").await;
    let id = on_main_thread(app, || open_window().unwrap().id)
        .await
        .unwrap();
    app.send_tao_window_event(id, WindowMessage::Close).unwrap();
    assert!(matches!(run.await.unwrap(), Ok(SignInResult::Cancelled)));
    assert!(script(app, "1").await.is_none(), "the webview must be gone");
}

async fn the_session_cookie_is_returned(app: &AppHandle) {
    let run = start(app);
    wait_for_page(app, "https://example.com/").await;
    set_cookies(app).await;
    let Ok(SignInResult::SignedIn { cookie_header }) = run.await.unwrap() else {
        panic!("expected a session");
    };
    assert_eq!(cookie_header, "wcb-canary=synthetic");
}

async fn pages_are_confined_and_nothing_is_kept(app: &AppHandle) {
    let profile = std::env::temp_dir().join(format!("codexbar-test-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&profile).unwrap();
    let signals = Arc::new(SignInSignals::default());
    let window = open(app, "Sign-in test", SPEC.login_url, &profile, &signals)
        .await
        .unwrap();
    wait_for_page(app, "https://example.com/").await;

    for global in ["__TAURI_INTERNALS__", "__TAURI__", "isTauri"] {
        let found = script(app, &format!("typeof window.{global}")).await;
        assert_eq!(found.as_deref(), Some("\"undefined\""), "{global}");
    }

    script(app, "location.href = 'http://example.com/blocked'").await;
    script(app, "window.open('http://example.com/blocked')").await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    wait_for_page(app, "https://example.com/").await;
    script(app, "window.open('https://example.com/?popup')").await;
    wait_for_page(app, "https://example.com/?popup").await;

    set_cookies(app).await;
    let cookies = window.read_cookies(SPEC.cookie_url).await.unwrap();
    assert!(cookies.iter().any(|cookie| cookie.name == "wcb-canary"));
    window.close().await;

    remove_when_released(&profile, b"wcb-canary").await;
}

fn start(app: &AppHandle) -> tauri::async_runtime::JoinHandle<Result<SignInResult, String>> {
    let app = app.clone();
    tauri::async_runtime::spawn(
        async move { cookie_signin::run(&app, &SPEC, "Sign-in test").await },
    )
}

async fn wait_for_page(app: &AppHandle, url: &str) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let shown = on_main_thread(app, || {
            open_window().and_then(|window| window.webview.url().ok())
        })
        .await
        .unwrap();
        let ready = script(app, "document.readyState").await;
        if shown.as_deref() == Some(url) && ready.as_deref() == Some("\"complete\"") {
            return;
        }
        assert!(Instant::now() < deadline, "expected {url}, got {shown:?}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Runs `code` in the page and returns its JSON result, or `None` without a
/// webview.
async fn script(app: &AppHandle, code: &str) -> Option<String> {
    let code = code.to_string();
    let (done, result) = tokio::sync::oneshot::channel();
    let done = std::sync::Mutex::new(Some(done));
    on_main_thread(app, move || {
        let window = open_window()?;
        window
            .webview
            .evaluate_script_with_callback(&code, move |value| {
                if let Some(done) = done.lock().unwrap().take() {
                    let _ = done.send(value);
                }
            })
            .ok()
    })
    .await
    .unwrap()?;
    result.await.ok()
}

/// A persistent `HttpOnly` cookie, which a normal profile would write to disk.
async fn set_cookies(app: &AppHandle) {
    on_main_thread(app, || {
        let cookie = wry::cookie::Cookie::build(("wcb-canary", "synthetic"))
            .domain("example.com")
            .path("/")
            .secure(true)
            .http_only(true)
            .max_age(wry::cookie::time::Duration::days(30))
            .build();
        open_window().unwrap().webview.set_cookie(&cookie).unwrap();
    })
    .await
    .unwrap();
}

/// Deletes `folder` once WebView2 has let go of it, after checking that no file
/// in it holds `canary`.
async fn remove_when_released(folder: &Path, canary: &[u8]) {
    // WebView2 writes a normal profile's cookies while it shuts down.
    tokio::time::sleep(Duration::from_secs(3)).await;
    let files = retry_while_locked(|| read_files(folder)).await;
    assert!(!files.is_empty(), "WebView2 did not use its own folder");
    for (path, bytes) in files {
        let found = bytes.windows(canary.len()).any(|part| part == canary);
        assert!(!found, "the session reached {}", path.display());
    }
    retry_while_locked(|| std::fs::remove_dir_all(folder)).await;
}

async fn retry_while_locked<T>(work: impl Fn() -> std::io::Result<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        match work() {
            Ok(value) => return value,
            Err(error) => assert!(Instant::now() < deadline, "still locked: {error}"),
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

fn read_files(folder: &Path) -> std::io::Result<Vec<(PathBuf, Vec<u8>)>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let path = entry?.path();
        if path.is_dir() {
            files.extend(read_files(&path)?);
        } else {
            let bytes = std::fs::read(&path)?;
            files.push((path, bytes));
        }
    }
    Ok(files)
}
