//! Which pages may call the shell's commands.
//!
//! `build.rs` declares no app ACL manifest, so Tauri checks `capabilities/`
//! only for plugin commands. Without this gate, every command in
//! `bridge_commands!` would answer any page in any Tauri webview, remote pages
//! included.

use tauri::ipc::Invoke;
use tauri::{Manager, Url, Wry};

/// The windows that load the React app. Keep in step with
/// `capabilities/default.json`.
const APP_WINDOWS: [&str; 4] = ["main", "settings", "floatbar", "flyout"];

/// Wraps the generated command handler so it only sees calls from the app's
/// own pages in the app's own windows. Everything else is rejected.
pub(crate) fn guarded<F>(commands: F) -> impl Fn(Invoke<Wry>) -> bool + Send + Sync + 'static
where
    F: Fn(Invoke<Wry>) -> bool + Send + Sync + 'static,
{
    move |invoke| {
        let webview = invoke.message.webview_ref();
        // Only a dev build serves the frontend from the dev server.
        let dev_url = webview
            .config()
            .build
            .dev_url
            .as_ref()
            .filter(|_| tauri::is_dev());
        let trusted = webview
            .url()
            .is_ok_and(|url| is_trusted_page(webview.label(), &url, dev_url));
        if trusted {
            return commands(invoke);
        }
        tracing::warn!(
            window = webview.label(),
            command = invoke.message.command(),
            "rejected a command from outside the app's own pages"
        );
        invoke.resolver.reject("Command not allowed from this page");
        true
    }
}

fn is_trusted_page(window: &str, url: &Url, dev_url: Option<&Url>) -> bool {
    APP_WINDOWS.contains(&window) && (is_bundled_page(url) || is_dev_page(url, dev_url))
}

/// The bundled frontend: `http(s)://tauri.localhost` on Windows,
/// `tauri://localhost` elsewhere.
fn is_bundled_page(url: &Url) -> bool {
    match url.scheme() {
        "http" | "https" => url.host_str() == Some("tauri.localhost") && url.port().is_none(),
        "tauri" => url.host_str() == Some("localhost"),
        _ => false,
    }
}

fn is_dev_page(url: &Url, dev_url: Option<&Url>) -> bool {
    dev_url.is_some_and(|dev| dev.origin() == url.origin())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trusted(window: &str, url: &str, dev_url: Option<&str>) -> bool {
        let dev_url = dev_url.map(|url| Url::parse(url).unwrap());
        is_trusted_page(window, &Url::parse(url).unwrap(), dev_url.as_ref())
    }

    #[test]
    fn app_windows_may_call_commands_from_the_bundled_frontend() {
        for window in APP_WINDOWS {
            for url in [
                "http://tauri.localhost/index.html?window=settings",
                "https://tauri.localhost/",
                "tauri://localhost/",
            ] {
                assert!(trusted(window, url, None), "{window} {url}");
            }
        }
    }

    #[test]
    fn other_windows_are_rejected_even_on_a_local_page() {
        for window in ["provider-signin", "Main", ""] {
            assert!(!trusted(window, "http://tauri.localhost/", None));
        }
    }

    #[test]
    fn remote_and_lookalike_pages_are_rejected_in_app_windows() {
        for url in [
            "https://ollama.com/signin",
            "https://tauri.localhost.evil.test/",
            "http://tauri.localhost:8080/",
            "http://ipc.localhost/quit_app",
            "http://localhost:5173/",
            "file:///C:/index.html",
            "about:blank",
            "data:text/html,hi",
        ] {
            assert!(!trusted("main", url, None), "{url}");
        }
    }

    #[test]
    fn the_dev_server_is_trusted_only_at_its_exact_origin() {
        let dev = Some("http://localhost:5173");
        assert!(trusted("main", "http://localhost:5173/index.html", dev));
        assert!(!trusted("main", "http://localhost:5174/", dev));
        assert!(!trusted("main", "https://localhost:5173/", dev));
        assert!(!trusted("provider-signin", "http://localhost:5173/", dev));
    }

    #[test]
    fn the_window_list_matches_the_default_capability() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../../capabilities/default.json")).unwrap();
        assert_eq!(capability["windows"], serde_json::json!(APP_WINDOWS));
    }
}
