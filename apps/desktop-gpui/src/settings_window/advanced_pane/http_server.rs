//! HTTP server section (apps/desktop-tauri/src/surfaces/settings/tabs/HttpServerSection.tsx).
//! Ported: the enable switch (starts and stops the server in this process through
//! codexbar::cli::serve), the status line, and the dashboard URL with its copy
//! button (the URL never carries the token). Still captioned: token generation and
//! editing, bind, port, cache, timeout and identity editing, Apply, the plain-HTTP
//! switch and the corrupt-file overwrite confirm. Start at launch lives in main.rs.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use codexbar::settings::{HTTP_SERVER_IDENTITY_FULL, HttpServerConfig, HttpServerValidationError};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};

use super::*;

/// What the pane shows for the server.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ServerStatus {
    Stopped,
    /// Dashboard URL. It never carries the token.
    Running(String),
    Failed(K),
}

struct Runtime {
    generation: u64,
    status: ServerStatus,
    /// Dropping this sender stops the running server.
    stop: Option<oneshot::Sender<()>>,
}

static RUNTIME: Mutex<Runtime> = Mutex::new(Runtime {
    generation: 0,
    status: ServerStatus::Stopped,
    stop: None,
});

fn state() -> MutexGuard<'static, Runtime> {
    RUNTIME
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn current_status() -> ServerStatus {
    state().status.clone()
}

/// Stops the server if one runs. The new generation makes a stopped thread's late
/// status write a no-op.
pub(crate) fn stop() {
    let mut runtime = state();
    runtime.generation += 1;
    runtime.stop = None;
    runtime.status = ServerStatus::Stopped;
}

/// Starts the server on its own thread. `notify` gets one message per
/// finished or failed start.
pub(crate) fn start(config: &HttpServerConfig, notify: mpsc::UnboundedSender<()>) {
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let generation = {
        let mut runtime = state();
        runtime.generation += 1;
        runtime.stop = Some(stop_tx);
        runtime.status = ServerStatus::Stopped;
        runtime.generation
    };
    let config = config.clone();
    let spawned = std::thread::Builder::new()
        .name("codexbar-http-server".to_string())
        .spawn(move || {
            let outcome = serve(config, generation, stop_rx);
            set_if_current(generation, outcome);
            let _ = notify.unbounded_send(());
        });
    if spawned.is_err() {
        set_if_current(
            generation,
            ServerStatus::Failed(K::HttpServerStatusStartFailed),
        );
    }
}

fn set_if_current(generation: u64, status: ServerStatus) {
    let mut runtime = state();
    if runtime.generation == generation {
        runtime.status = status;
    }
}

/// Runs one server until it fails or the stop sender is dropped or fired.
fn serve(
    config: HttpServerConfig,
    generation: u64,
    stop_rx: oneshot::Receiver<()>,
) -> ServerStatus {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        return ServerStatus::Failed(K::HttpServerStatusStartFailed);
    };
    runtime.block_on(async move {
        let bound = match codexbar::cli::serve::bind(config.serve_args()).await {
            Ok(bound) => bound,
            Err(_) => return ServerStatus::Failed(K::HttpServerStatusStartFailed),
        };
        set_if_current(generation, ServerStatus::Running(config.url()));
        match futures::future::select(Box::pin(bound.serve()), stop_rx).await {
            futures::future::Either::Left(_) => ServerStatus::Failed(K::HttpServerStatusExited),
            futures::future::Either::Right(_) => ServerStatus::Stopped,
        }
    })
}

/// The copy of the server config the pane edits, and where it is saved.
pub(crate) struct HttpServerUi {
    pub(crate) config: HttpServerConfig,
    config_path: Option<PathBuf>,
    /// The saved file could not be read, so the pane changes nothing (no overwrite).
    load_failed: bool,
    notice: Option<K>,
}

impl HttpServerUi {
    pub(crate) fn load() -> Self {
        let config_path = HttpServerConfig::default_path();
        let (config, load_failed) = match config_path.as_deref().map(HttpServerConfig::load_from) {
            None => (HttpServerConfig::default(), false),
            Some(Ok(config)) => (config, false),
            Some(Err(_)) => (HttpServerConfig::default(), true),
        };
        Self {
            config,
            config_path,
            load_failed,
            notice: None,
        }
    }

    /// Applies an enable or disable click. Returns the config to start now, if any.
    fn set_enabled(&mut self, on: bool) -> Option<HttpServerConfig> {
        self.notice = None;
        if self.load_failed {
            self.notice = Some(K::HttpServerLoadError);
            return None;
        }
        let next = match enable_decision(&self.config, on) {
            Ok(next) => next,
            Err(error) => {
                self.notice = Some(validation_key(error));
                return None;
            }
        };
        if !on {
            stop();
            self.config.enabled = false;
        }
        let saved = self
            .config_path
            .as_ref()
            .is_some_and(|path| next.save_to(path).is_ok());
        if !saved {
            self.notice = Some(K::HttpServerApplyFailed);
            return None;
        }
        self.config = next.clone();
        on.then_some(next)
    }
}

/// The config that results from switching the server on or off. Turning it on
/// runs the same validation as the Tauri pane.
pub(crate) fn enable_decision(
    config: &HttpServerConfig,
    enable: bool,
) -> Result<HttpServerConfig, HttpServerValidationError> {
    let mut next = config.clone();
    next.enabled = enable;
    if enable {
        if let Some(error) = next.validation_error() {
            return Err(error);
        }
    }
    Ok(next)
}

/// The locale key for a validation error.
pub(crate) fn validation_key(error: HttpServerValidationError) -> K {
    match error {
        HttpServerValidationError::InvalidHost => K::HttpServerErrorHost,
        HttpServerValidationError::InvalidPort => K::HttpServerErrorPort,
        HttpServerValidationError::InvalidTiming => K::HttpServerErrorTiming,
        HttpServerValidationError::InvalidIdentity => K::HttpServerErrorIdentity,
        HttpServerValidationError::InvalidToken => K::HttpServerErrorToken,
        HttpServerValidationError::PlainHttpNotAccepted => K::HttpServerErrorPlainHttp,
    }
}

fn plain_value(value: SharedString) -> AnyElement {
    div()
        .text_size(px(12.0))
        .text_color(rgb(TEXT))
        .child(value)
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn advanced_http_set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(config) = self.advanced.http.set_enabled(on) {
            let (notify, mut changes) = mpsc::unbounded::<()>();
            cx.spawn(async move |this, cx| {
                while changes.next().await.is_some() {
                    if this.update(cx, |_, cx| cx.notify()).is_err() {
                        break;
                    }
                }
            })
            .detach();
            start(&config, notify);
        }
        cx.notify();
    }

    pub(crate) fn advanced_http_group(&self, cx: &mut Context<Self>) -> Div {
        let http = &self.advanced.http;
        let config = &http.config;
        let dim = !config.enabled;
        let identity = if config.identity == HTTP_SERVER_IDENTITY_FULL {
            K::HttpServerIdentityFull
        } else {
            K::HttpServerIdentityRedacted
        };
        let (status_text, dashboard) = match current_status() {
            ServerStatus::Stopped => (self.t(K::HttpServerStatusStopped), None),
            ServerStatus::Running(url) => (self.t(K::HttpServerStatusRunning), Some(url)),
            ServerStatus::Failed(key) => (self.t(key), None),
        };

        let mut fields = vec![
            Self::field(
                self.t(K::HttpServerEnableLabel),
                None,
                self.toggle(
                    "advanced-http-enabled",
                    config.enabled,
                    |this, on, cx| this.advanced_http_set_enabled(on, cx),
                    cx,
                ),
            ),
            Self::field(
                self.t(K::HttpServerBindLabel),
                None,
                read_only(shown(&config.host), dim),
            ),
            Self::field(
                self.t(K::HttpServerPortLabel),
                None,
                read_only(shown(&config.port.to_string()), dim),
            ),
            stub(self.t(K::HttpServerTokenLabel)),
            stub(self.t(K::HttpServerGenerateToken)),
            Self::field(
                self.t(K::HttpServerCacheLabel),
                None,
                read_only(shown(&config.refresh_interval_secs.to_string()), dim),
            ),
            Self::field(
                self.t(K::HttpServerTimeoutLabel),
                None,
                read_only(shown(&config.request_timeout_secs.to_string()), dim),
            ),
            Self::field(
                self.t(K::HttpServerIdentityLabel),
                None,
                read_only(self.t(identity), dim),
            ),
            stub(self.t(K::HttpServerPlainHttpLabel)),
            stub(self.t(K::HttpServerApply)),
            Self::field(
                self.t(K::HttpServerStatusLabel),
                None,
                plain_value(status_text),
            ),
        ];
        if let Some(url) = dashboard {
            let copy_url = url.clone();
            let copy = Self::button("advanced-http-copy-url", self.t(K::HttpServerCopy), false)
                .on_click(cx.listener(move |_, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_url.clone()))
                }));
            fields.push(Self::field(
                self.t(K::HttpServerDashboardLabel),
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(plain_value(SharedString::from(url)))
                    .child(copy)
                    .into_any_element(),
            ));
        }

        let footer = match http.notice {
            Some(key) => div()
                .text_size(px(12.0))
                .text_color(rgb(ERROR))
                .child(self.t(key))
                .into_any_element(),
            None => div()
                .text_size(px(12.0))
                .text_color(rgb(TEXT_2))
                .child(self.t(K::HttpServerCaption))
                .into_any_element(),
        };
        Self::group(Some(self.t(K::HttpServerTitle)), fields, Some(footer))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ready_config() -> HttpServerConfig {
        HttpServerConfig {
            token: "abc123".to_string(),
            ..HttpServerConfig::default()
        }
    }

    #[test]
    fn turning_on_needs_a_valid_config() {
        let default = HttpServerConfig::default();
        assert_eq!(
            enable_decision(&default, true),
            Err(HttpServerValidationError::InvalidToken)
        );
        assert!(matches!(enable_decision(&default, false), Ok(c) if !c.enabled));
        assert!(matches!(enable_decision(&ready_config(), true), Ok(c) if c.enabled));
    }

    #[test]
    fn validation_errors_map_to_their_keys() {
        assert_eq!(
            validation_key(HttpServerValidationError::InvalidToken),
            K::HttpServerErrorToken
        );
        assert_eq!(
            validation_key(HttpServerValidationError::PlainHttpNotAccepted),
            K::HttpServerErrorPlainHttp
        );
    }
}
