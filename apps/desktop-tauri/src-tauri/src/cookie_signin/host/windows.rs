//! The WebView2 sign-in window.
//!
//! A wry webview belongs to the thread that made it, so it lives in [`OPEN`]
//! on the main thread and [`SignInWindow`] sends work there.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use codexbar::core::{SignInCookie, WebviewProxy, WebviewProxyKind, webview_proxy};
use tauri::{AppHandle, Url};
use tauri_runtime_wry::tao::dpi::{LogicalSize, PhysicalPosition};
use tauri_runtime_wry::tao::window::{Icon, Theme};
use tauri_runtime_wry::wry::{
    self, NewWindowResponse, PageLoadEvent, ProxyConfig, ProxyEndpoint, WebContext, WebView,
    WebViewBuilder, WebViewBuilderExtWindows,
};
use tauri_runtime_wry::{TaoWindowBuilder, TaoWindowId, Window, WindowMessage};

use super::{SignInHost, WINDOW_LABEL};
use crate::cookie_signin::SignInSignals;
use crate::shell;
use crate::window_positioner::PanelSize;

const SIZE: PanelSize = PanelSize {
    width: 540,
    height: 720,
};
const MIN_SIZE: PanelSize = PanelSize {
    width: 420,
    height: 520,
};

thread_local! {
    /// The open window. Set only on the main thread.
    static OPEN: RefCell<Option<Rc<OpenWindow>>> = const { RefCell::new(None) };
}

struct OpenWindow {
    id: TaoWindowId,
    webview: WebView,
}

/// Stands for the window in [`OPEN`]; only one is open at a time.
pub(crate) struct SignInWindow {
    app: AppHandle,
}

impl SignInHost for SignInWindow {
    async fn read_cookies(&self, url: &str) -> Result<Vec<SignInCookie>, String> {
        let url = url.to_string();
        on_main_thread(&self.app, move || {
            let window = open_window().ok_or("The sign-in window is closed")?;
            let cookies = window
                .webview
                .cookies_for_url(&url)
                .map_err(|error| format!("Could not read the sign-in window's cookies: {error}"))?;
            Ok(cookies
                .iter()
                .map(|cookie| SignInCookie {
                    name: cookie.name().to_string(),
                    value: cookie.value().to_string(),
                })
                .collect())
        })
        .await?
    }

    async fn close(self) {
        let app = self.app.clone();
        let closed = on_main_thread(&self.app, move || {
            // The webview goes first: it needs its window to shut down cleanly.
            if let Some(id) = drop_webview() {
                destroy(&app, id);
            }
        })
        .await;
        if let Err(error) = closed {
            tracing::warn!("failed to close the sign-in window: {error}");
        }
    }
}

/// Opens `login_url` in an InPrivate window that keeps its files in `profile`
/// and reports finished page loads to `signals`. The caller has checked that
/// WebView2 supports InPrivate.
pub(crate) async fn open(
    app: &AppHandle,
    title: &str,
    login_url: &str,
    profile: &Path,
    signals: &Arc<SignInSignals>,
) -> Result<SignInWindow, String> {
    let page = SignInWebview {
        app: app.clone(),
        login_url: login_url.to_string(),
        profile: profile.to_path_buf(),
        proxy: webview_proxy()?.map(proxy_config),
        signals: Arc::clone(signals),
    };
    let title = title.to_string();
    on_main_thread(app, move || page.open_window(title)).await??;
    Ok(SignInWindow { app: app.clone() })
}

/// Drops the webview, which ends its InPrivate session. Main thread only.
pub(crate) fn shutdown() {
    drop_webview();
}

/// Returns the window that is left without its webview.
fn drop_webview() -> Option<TaoWindowId> {
    // Taken out before the drop, which can run window messages.
    OPEN.take().map(|window| window.id)
}

struct SignInWebview {
    app: AppHandle,
    login_url: String,
    profile: PathBuf,
    proxy: Option<ProxyConfig>,
    signals: Arc<SignInSignals>,
}

impl SignInWebview {
    fn open_window(self, title: String) -> Result<(), String> {
        let builder = window_builder(&self.app, title);
        let window = self
            .app
            .create_tao_window(move || (WINDOW_LABEL.to_string(), builder))
            .map_err(|error| format!("Could not open the sign-in window: {error}"))?
            .upgrade()
            .ok_or("The sign-in window closed while it was opening")?;
        let app = self.app.clone();
        match self.build(&window) {
            Ok(webview) => {
                OPEN.set(Some(Rc::new(OpenWindow {
                    id: window.id(),
                    webview,
                })));
                window.set_visible(true);
                if shell::activation::user_action_takes_focus() {
                    window.set_focus();
                }
                Ok(())
            }
            Err(error) => {
                destroy(&app, window.id());
                Err(format!("Could not open the sign-in window: {error}"))
            }
        }
    }

    /// Sets no IPC handler, custom protocol or script, so the page can't reach
    /// the app.
    fn build(self, window: &Window) -> wry::Result<WebView> {
        let Self {
            app,
            login_url,
            profile,
            proxy,
            signals,
        } = self;
        let mut context = WebContext::new(Some(profile));
        let mut builder = WebViewBuilder::new_with_web_context(&mut context)
            .with_incognito(true)
            .with_theme(wry::Theme::Dark)
            .with_devtools(false)
            .with_general_autofill_enabled(false)
            .with_navigation_handler(|url| is_allowed_page(&url))
            .with_download_started_handler(|_, _| false)
            .with_new_window_req_handler(move |url, _| {
                open_in_same_window(&app, url);
                NewWindowResponse::Deny
            })
            .with_on_page_load_handler(move |event, url| {
                if matches!(event, PageLoadEvent::Finished) {
                    signals.page_loaded(&url);
                }
            })
            .with_url(login_url);
        if let Some(proxy) = proxy {
            builder = builder.with_proxy_config(proxy);
        }
        builder.build(window)
    }
}

fn window_builder(app: &AppHandle, title: String) -> TaoWindowBuilder {
    let icon = app
        .default_window_icon()
        .and_then(|icon| Icon::from_rgba(icon.rgba().to_vec(), icon.width(), icon.height()).ok());
    let builder = TaoWindowBuilder::new()
        .with_title(title)
        .with_inner_size(LogicalSize::new(SIZE.width, SIZE.height))
        .with_min_inner_size(LogicalSize::new(MIN_SIZE.width, MIN_SIZE.height))
        .with_theme(Some(Theme::Dark))
        .with_window_icon(icon)
        .with_visible(false)
        .with_focused(false);
    match shell::centered_over_settings(app, &SIZE) {
        Some((x, y)) => builder.with_position(PhysicalPosition::new(x, y)),
        None => builder,
    }
}

/// A separate pop-up would escape the page and download rules, so its page
/// replaces the current one. WebView2 can go back with Alt+Left.
fn open_in_same_window(app: &AppHandle, url: String) {
    if !is_https(&url) {
        return;
    }
    let loaded = app.run_on_main_thread(move || {
        if let Some(window) = open_window()
            && let Err(error) = window.webview.load_url(&url)
        {
            tracing::warn!("failed to load a sign-in pop-up: {error}");
        }
    });
    if let Err(error) = loaded {
        tracing::warn!("failed to load a sign-in pop-up: {error}");
    }
}

fn is_allowed_page(url: &str) -> bool {
    url == "about:blank" || is_https(url)
}

fn is_https(url: &str) -> bool {
    Url::parse(url).is_ok_and(|url| url.scheme() == "https")
}

fn proxy_config(proxy: WebviewProxy) -> ProxyConfig {
    let endpoint = ProxyEndpoint {
        host: proxy.host,
        port: proxy.port.to_string(),
    };
    match proxy.kind {
        WebviewProxyKind::Http => ProxyConfig::Http(endpoint),
        WebviewProxyKind::Socks5 => ProxyConfig::Socks5(endpoint),
    }
}

fn open_window() -> Option<Rc<OpenWindow>> {
    OPEN.with_borrow(Clone::clone)
}

fn destroy(app: &AppHandle, id: TaoWindowId) {
    if let Err(error) = app.send_tao_window_event(id, WindowMessage::Destroy) {
        tracing::warn!("failed to close the sign-in window: {error}");
    }
}

/// Runs `work` on the main thread and waits for its result.
async fn on_main_thread<T: Send + 'static>(
    app: &AppHandle,
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (done, result) = tokio::sync::oneshot::channel();
    app.run_on_main_thread(move || {
        // The caller stops waiting when a cookie read takes too long.
        let _ = done.send(work());
    })
    .map_err(|error| error.to_string())?;
    result.await.map_err(|_| "CodexBar is closing".to_string())
}

#[cfg(test)]
mod tests;
