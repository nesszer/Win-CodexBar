//! Ported: the HTTP server section of the Advanced pane (Tauri:
//! apps/desktop-tauri/src/surfaces/settings/tabs/HttpServerSection.tsx). The enable
//! switch starts and stops the server in this process. The bind, port, cache, timeout,
//! identity and token boxes (token masked, with Show/Hide) hold a draft that Apply
//! validates and saves on one path, as in Tauri. Plain HTTP is a switch on that same
//! Apply path. A corrupt config file needs an inline Overwrite/Cancel confirm first.
//! The dashboard URL never carries the token and has a copy button.
//! Generate fills the token box with 32 random bytes as hex (Tauri: crypto.getRandomValues),
//! from the Windows system RNG (BCryptGenRandom). main.rs starts a saved, enabled and
//! valid server at launch, except in proof runs, as the Tauri shell does.

use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use codexbar::settings::{HttpServerConfig, HttpServerValidationError};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};

use crate::text_input::TextInput;
use gpui::{App, Entity};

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
    /// The last server's thread. The next one waits for it, so the port is free.
    thread: Option<std::thread::JoinHandle<()>>,
}

static RUNTIME: Mutex<Runtime> = Mutex::new(Runtime {
    generation: 0,
    status: ServerStatus::Stopped,
    stop: None,
    thread: None,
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

/// Starts the server on its own thread. `notify` gets one message when it runs and
/// one when it ends or fails to start.
pub(crate) fn start(config: &HttpServerConfig, notify: mpsc::UnboundedSender<()>) {
    let (stop_tx, stop_rx) = oneshot::channel::<()>();
    let (generation, previous) = {
        let mut runtime = state();
        runtime.generation += 1;
        runtime.stop = Some(stop_tx);
        runtime.status = ServerStatus::Stopped;
        (runtime.generation, runtime.thread.take())
    };
    let config = config.clone();
    let spawned = std::thread::Builder::new()
        .name("codexbar-http-server".to_string())
        .spawn(move || {
            if let Some(previous) = previous {
                let _ = previous.join();
            }
            let outcome = serve(config, generation, stop_rx, &notify);
            set_if_current(generation, outcome);
            let _ = notify.unbounded_send(());
        });
    match spawned {
        Ok(thread) => state().thread = Some(thread),
        Err(_) => set_if_current(
            generation,
            ServerStatus::Failed(K::HttpServerStatusStartFailed),
        ),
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
    notify: &mpsc::UnboundedSender<()>,
) -> ServerStatus {
    let Ok(runtime) = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    else {
        return ServerStatus::Failed(K::HttpServerStatusStartFailed);
    };
    let outcome = runtime.block_on(async move {
        let bound = match codexbar::cli::serve::bind(config.serve_args()).await {
            Ok(bound) => bound,
            Err(_) => return ServerStatus::Failed(K::HttpServerStatusStartFailed),
        };
        set_if_current(generation, ServerStatus::Running(config.url()));
        let _ = notify.unbounded_send(());
        match futures::future::select(Box::pin(bound.serve()), stop_rx).await {
            futures::future::Either::Left(_) => ServerStatus::Failed(K::HttpServerStatusExited),
            futures::future::Either::Right(_) => ServerStatus::Stopped,
        }
    });
    // The listener is closed. Don't wait for a usage fetch that still runs.
    runtime.shutdown_background();
    outcome
}

/// The copy of the server config the pane edits, and where it is saved. The text
/// boxes hold the draft until Apply.
pub(crate) struct HttpServerUi {
    pub(crate) config: HttpServerConfig,
    config_path: Option<PathBuf>,
    /// The saved file could not be read; Apply asks before it replaces the file.
    load_failed: bool,
    /// The inline Overwrite/Cancel row is showing.
    confirm_overwrite: bool,
    plain_http: bool,
    token_revealed: bool,
    bind: Entity<TextInput>,
    port: Entity<TextInput>,
    token: Entity<TextInput>,
    cache: Entity<TextInput>,
    timeout: Entity<TextInput>,
    identity: Entity<TextInput>,
    notice: Option<K>,
}

/// A text box holding `text`. Masked boxes draw every character as a bullet.
fn text_box(text: String, masked: bool, cx: &mut Context<SettingsView>) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new("", cx).masked(masked).with_text(text))
}

/// Starts the server and redraws the pane whenever its status changes.
fn start_with_redraw(config: &HttpServerConfig, cx: &mut Context<SettingsView>) {
    let (notify, mut changes) = mpsc::unbounded::<()>();
    cx.spawn(async move |this, cx| {
        while changes.next().await.is_some() {
            if this.update(cx, |_, cx| cx.notify()).is_err() {
                break;
            }
        }
    })
    .detach();
    start(config, notify);
}

impl HttpServerUi {
    pub(crate) fn load(cx: &mut Context<SettingsView>) -> Self {
        let config_path = HttpServerConfig::default_path();
        let (config, load_failed) = match config_path.as_deref().map(HttpServerConfig::load_from) {
            None => (HttpServerConfig::default(), false),
            Some(Ok(config)) => (config, false),
            Some(Err(_)) => (HttpServerConfig::default(), true),
        };
        let plain_http = config.allow_plain_http;
        let bind = text_box(config.host.clone(), false, cx);
        let port = text_box(config.port.to_string(), false, cx);
        let token = text_box(config.token.clone(), true, cx);
        let cache = text_box(config.refresh_interval_secs.to_string(), false, cx);
        let timeout = text_box(config.request_timeout_secs.to_string(), false, cx);
        let identity = text_box(config.identity.clone(), false, cx);
        Self {
            config,
            config_path,
            load_failed,
            confirm_overwrite: false,
            plain_http,
            token_revealed: false,
            bind,
            port,
            token,
            cache,
            timeout,
            identity,
            notice: None,
        }
    }

    /// The config the draft describes. The host is trimmed and "localhost" becomes
    /// 127.0.0.1, as in the Tauri pane. A number that does not parse becomes a value
    /// that fails validation, so Apply reports it instead of saving it.
    fn candidate(&self, cx: &App) -> HttpServerConfig {
        let host = self.bind.read(cx).text();
        let host = host.trim();
        let host = if host.eq_ignore_ascii_case("localhost") {
            "127.0.0.1".to_string()
        } else {
            host.to_string()
        };
        let timing = |entity: &Entity<TextInput>| {
            entity
                .read(cx)
                .text()
                .trim()
                .parse::<f64>()
                .unwrap_or(f64::NAN)
        };
        HttpServerConfig {
            enabled: self.config.enabled,
            host,
            port: self.port.read(cx).text().trim().parse::<u32>().unwrap_or(0),
            token: self.token.read(cx).text(),
            refresh_interval_secs: timing(&self.cache),
            request_timeout_secs: timing(&self.timeout),
            identity: self.identity.read(cx).text().trim().to_string(),
            allow_plain_http: self.plain_http,
        }
    }

    /// True when the saved file can't be read. It is read again on each save, because it can
    /// break while Settings is open. Stays true until Overwrite, even if the file is repaired,
    /// because the boxes may not show what it holds.
    fn file_unreadable(&mut self) -> bool {
        self.load_failed |= self
            .config_path
            .as_deref()
            .is_some_and(|path| HttpServerConfig::load_from(path).is_err());
        self.load_failed
    }

    /// Applies an enable or disable click. Returns the config to start now, if any.
    fn set_enabled(&mut self, on: bool) -> Option<HttpServerConfig> {
        self.notice = None;
        // Turning off always stops the server, even when that can't be saved.
        if !on {
            stop();
            self.config.enabled = false;
        }
        if self.file_unreadable() {
            // As in Tauri: no server runs on settings that can no longer be read.
            stop();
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

/// Why Apply must not save the draft. A server that is off may keep an incomplete
/// draft, but never a non-finite time: JSON stores it as null, which neither app loads.
fn apply_error(candidate: &HttpServerConfig) -> Option<HttpServerValidationError> {
    if candidate.enabled {
        return candidate.validation_error();
    }
    let finite =
        candidate.refresh_interval_secs.is_finite() && candidate.request_timeout_secs.is_finite();
    (!finite).then_some(HttpServerValidationError::InvalidTiming)
}

/// The config that results from switching the server on or off. Turning it on
/// runs the same validation as the Tauri pane.
pub(crate) fn enable_decision(
    config: &HttpServerConfig,
    enable: bool,
) -> Result<HttpServerConfig, HttpServerValidationError> {
    let mut next = config.clone();
    next.enabled = enable;
    if enable && let Some(error) = next.validation_error() {
        return Err(error);
    }
    Ok(next)
}

/// Starts the saved server at launch when the config enables it and passes validation.
/// Nothing listens for status changes until the pane opens and reads current_status().
pub(crate) fn start_saved() {
    let Some(config) = HttpServerConfig::default_path()
        .as_deref()
        .and_then(|path| HttpServerConfig::load_from(path).ok())
    else {
        return;
    };
    if config.enabled && config.validation_error().is_none() {
        start(&config, mpsc::unbounded::<()>().0);
    }
}

/// 32 random bytes as lowercase hex, like Tauri's generateToken. None if the system
/// RNG fails, so the box keeps its value.
#[cfg(windows)]
pub(crate) fn generate_token() -> Option<String> {
    use windows::Win32::Security::Cryptography::{
        BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
    };
    let mut bytes = [0u8; 32];
    // SAFETY: the buffer is a valid, writable slice for the length passed.
    let status = unsafe { BCryptGenRandom(None, &mut bytes, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    status.is_ok().then(|| to_hex(&bytes))
}

#[cfg(not(windows))]
pub(crate) fn generate_token() -> Option<String> {
    None
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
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
        .text_color(rgb(crate::theme::current().text))
        .child(value)
        .into_any_element()
}

impl SettingsView {
    pub(crate) fn advanced_http_set_enabled(&mut self, on: bool, cx: &mut Context<Self>) {
        if let Some(config) = self.advanced.http.set_enabled(on) {
            start_with_redraw(&config, cx);
        }
        cx.notify();
    }

    /// Apply: one validation and save path for the whole draft, as in Tauri.
    pub(crate) fn advanced_http_apply(&mut self, cx: &mut Context<Self>) {
        self.advanced_http_save(false, cx);
    }

    /// Only `overwrite` replaces a file that couldn't be read. Pressing Apply again just asks again.
    fn advanced_http_save(&mut self, overwrite: bool, cx: &mut Context<Self>) {
        let candidate = self.advanced.http.candidate(cx);
        let http = &mut self.advanced.http;
        http.notice = None;
        if !overwrite && http.file_unreadable() {
            // As in Tauri: no server runs on settings that can no longer be read.
            stop();
            http.confirm_overwrite = true;
            cx.notify();
            return;
        }
        if let Some(error) = apply_error(&candidate) {
            stop();
            http.notice = Some(validation_key(error));
            cx.notify();
            return;
        }
        let saved_file_exists =
            |http: &HttpServerUi| http.config_path.as_ref().is_some_and(|path| path.exists());
        let had_file = saved_file_exists(http);
        let saved = http
            .config_path
            .as_ref()
            .is_some_and(|path| candidate.save_to(path).is_ok());
        if !saved {
            // The running server keeps running while its saved file is still there.
            if had_file && !saved_file_exists(http) {
                stop();
            }
            http.notice = Some(K::HttpServerApplyFailed);
            cx.notify();
            return;
        }
        stop();
        http.config = candidate.clone();
        http.load_failed = false;
        http.confirm_overwrite = false;
        if candidate.enabled {
            start_with_redraw(&candidate, cx);
        }
        cx.notify();
    }

    /// Overwrite in the corrupt-file row: the user has confirmed, so Apply saves.
    pub(crate) fn advanced_http_overwrite(&mut self, cx: &mut Context<Self>) {
        self.advanced_http_save(true, cx);
    }

    pub(crate) fn advanced_http_cancel_overwrite(&mut self, cx: &mut Context<Self>) {
        self.advanced.http.confirm_overwrite = false;
        self.advanced.http.notice = None;
        cx.notify();
    }

    /// Show/Hide: the token box is rebuilt, because masking is set when it is built.
    pub(crate) fn advanced_http_toggle_token(&mut self, cx: &mut Context<Self>) {
        let http = &mut self.advanced.http;
        let text = http.token.read(cx).text();
        http.token_revealed = !http.token_revealed;
        http.token = text_box(text, !http.token_revealed, cx);
        cx.notify();
    }

    /// Generate: a fresh token goes into the draft; Apply saves it.
    pub(crate) fn advanced_http_generate_token(&mut self, cx: &mut Context<Self>) {
        let Some(token) = generate_token() else {
            return;
        };
        let http = &mut self.advanced.http;
        http.token = text_box(token, !http.token_revealed, cx);
        cx.notify();
    }

    pub(crate) fn advanced_http_group(&self, cx: &mut Context<Self>) -> Div {
        let http = &self.advanced.http;
        let config = &http.config;
        // The boxes have no placeholder, so screen readers get the field label as their name.
        for (input, key) in [
            (&http.bind, K::HttpServerBindLabel),
            (&http.port, K::HttpServerPortLabel),
            (&http.token, K::HttpServerTokenLabel),
            (&http.cache, K::HttpServerCacheLabel),
            (&http.timeout, K::HttpServerTimeoutLabel),
            (&http.identity, K::HttpServerIdentityLabel),
        ] {
            let label = self.t(key);
            input.update(cx, |input, _| input.set_label(label));
        }
        let (status_text, dashboard) = match current_status() {
            ServerStatus::Stopped => (self.t(K::HttpServerStatusStopped), None),
            ServerStatus::Running(url) => (self.t(K::HttpServerStatusRunning), Some(url)),
            ServerStatus::Failed(key) => (self.t(key), None),
        };

        // Full width like the other inputs; the input takes the room left of Show.
        let token_row = div()
            .w_full()
            .min_w(px(0.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .child(div().flex_1().min_w(px(0.0)).child(http.token.clone()))
            .child(
                Self::button(
                    "advanced-http-token-reveal",
                    self.t(if http.token_revealed {
                        K::HttpServerHideToken
                    } else {
                        K::HttpServerShowToken
                    }),
                    false,
                )
                .on_press(cx.listener(|this, _, _, cx| this.advanced_http_toggle_token(cx))),
            )
            .into_any_element();
        let apply = Self::button("advanced-http-apply", self.t(K::HttpServerApply), true)
            .on_press(cx.listener(|this, _, _, cx| this.advanced_http_apply(cx)));
        let plain_note = http.plain_http.then(|| self.t(K::HttpServerWarning));
        let mut fields = vec![
            Self::field(
                self.t(K::HttpServerEnableLabel),
                None,
                self.toggle(
                    "advanced-http-enabled",
                    self.t(K::HttpServerEnableLabel),
                    config.enabled,
                    |this, on, cx| this.advanced_http_set_enabled(on, cx),
                    cx,
                ),
            ),
            Self::field(
                self.t(K::HttpServerBindLabel),
                None,
                http.bind.clone().into_any_element(),
            ),
            Self::field(
                self.t(K::HttpServerPortLabel),
                None,
                http.port.clone().into_any_element(),
            ),
            Self::field(self.t(K::HttpServerTokenLabel), None, token_row),
            Self::field(
                SharedString::from(""),
                None,
                Self::button(
                    "advanced-http-token-generate",
                    self.t(K::HttpServerGenerateToken),
                    false,
                )
                .on_press(cx.listener(|this, _, _, cx| this.advanced_http_generate_token(cx)))
                .into_any_element(),
            ),
            Self::field(
                self.t(K::HttpServerCacheLabel),
                None,
                http.cache.clone().into_any_element(),
            ),
            Self::field(
                self.t(K::HttpServerTimeoutLabel),
                None,
                http.timeout.clone().into_any_element(),
            ),
            Self::field(
                self.t(K::HttpServerIdentityLabel),
                None,
                http.identity.clone().into_any_element(),
            ),
            Self::field(
                self.t(K::HttpServerPlainHttpLabel),
                plain_note,
                self.toggle(
                    "advanced-http-plain",
                    self.t(K::HttpServerPlainHttpLabel),
                    http.plain_http,
                    |this, on, cx| {
                        this.advanced.http.plain_http = on;
                        cx.notify();
                    },
                    cx,
                ),
            ),
            Self::field(
                self.t(K::HttpServerStatusLabel),
                None,
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(plain_value(status_text))
                    .child(apply)
                    .into_any_element(),
            ),
        ];
        if http.confirm_overwrite {
            let confirm = div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(
                    Self::button("advanced-http-overwrite", self.t(K::Overwrite), true)
                        .on_press(cx.listener(|this, _, _, cx| this.advanced_http_overwrite(cx))),
                )
                .child(
                    Self::button("advanced-http-cancel", self.t(K::Cancel), false).on_press(
                        cx.listener(|this, _, _, cx| this.advanced_http_cancel_overwrite(cx)),
                    ),
                )
                .into_any_element();
            fields.push(Self::field(
                self.t(K::HttpServerCorruptConfirm),
                None,
                confirm,
            ));
        }
        if let Some(url) = dashboard {
            let copy_url = url.clone();
            let copy = Self::button("advanced-http-copy-url", self.t(K::HttpServerCopy), false)
                .on_press(cx.listener(move |_, _, _, cx| {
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

        let footer_key = http
            .notice
            .or(http.load_failed.then_some(K::HttpServerCorruptWarning));
        let footer = match footer_key {
            Some(key) => div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().error_row))
                .child(self.t(key))
                .into_any_element(),
            None => div()
                .text_size(px(12.0))
                .text_color(rgb(crate::theme::current().text_2))
                .child(self.t(K::HttpServerCaption))
                .into_any_element(),
        };
        Self::group(Some(self.t(K::HttpServerTitle)), fields, Some(footer))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn token_hex_is_64_lowercase_chars() {
        let hex = super::to_hex(&[0xab; 32]);
        assert_eq!(hex.len(), 64);
        assert!(
            hex.chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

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
    fn apply_never_saves_a_non_finite_time() {
        for enabled in [false, true] {
            for bad in [f64::NAN, f64::INFINITY] {
                let base = HttpServerConfig {
                    enabled,
                    ..ready_config()
                };
                assert_eq!(apply_error(&base), None);
                let cache = HttpServerConfig {
                    refresh_interval_secs: bad,
                    ..base.clone()
                };
                let timeout = HttpServerConfig {
                    request_timeout_secs: bad,
                    ..base
                };
                for config in [cache, timeout] {
                    assert_eq!(
                        apply_error(&config),
                        Some(HttpServerValidationError::InvalidTiming)
                    );
                }
            }
        }
        // A server that is off may still save an incomplete draft.
        assert_eq!(apply_error(&HttpServerConfig::default()), None);
    }

    /// Applies the pane's draft against `path` while a server runs. True when it still runs.
    fn server_survives_apply(path: PathBuf) -> bool {
        let mut cx = crate::view_tests::test_cx();
        cx.update(|app| crate::install_store(Vec::new(), None, None, app));
        let window = cx.add_window(|window, cx| SettingsView::new(Pane::Advanced, window, cx));
        let (stop_tx, _stop_rx) = oneshot::channel::<()>();
        {
            let mut runtime = state();
            runtime.stop = Some(stop_tx);
            runtime.status = ServerStatus::Running("http://127.0.0.1:8080/".to_string());
        }
        window
            .update(&mut cx, |view, _, cx| {
                view.advanced.http.config_path = Some(path);
                view.advanced.http.load_failed = false;
                view.advanced_http_apply(cx);
            })
            .expect("settings window should stay open");
        let runs = matches!(current_status(), ServerStatus::Running(_));
        stop();
        runs
    }

    #[test]
    fn a_restart_on_the_same_port_waits_for_the_old_listener() {
        let _lock = crate::view_tests::save_lock();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("free port")
            .port();
        let config = HttpServerConfig {
            enabled: true,
            port: u32::from(port),
            ..ready_config()
        };
        for _ in 0..10 {
            let (notify, mut changes) = mpsc::unbounded::<()>();
            start(&config, notify);
            // The first message is what redraws the pane.
            assert_eq!(futures::executor::block_on(changes.next()), Some(()));
            assert_eq!(current_status(), ServerStatus::Running(config.url()));
        }
        stop();
    }

    #[test]
    fn apply_stops_the_server_only_when_the_saved_file_is_unreadable() {
        let _lock = crate::view_tests::save_lock();
        let dir = std::env::temp_dir().join(format!("codexbar-http-ui-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("http_server.json");
        std::fs::write(&file, "not json").expect("write");
        assert!(!server_survives_apply(file.clone()));
        // The parent is a file, so the save fails while the old settings still hold.
        assert!(server_survives_apply(file.join("http_server.json")));
        let _ = std::fs::remove_dir_all(&dir);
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
