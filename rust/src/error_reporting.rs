//! Opt-in error reporting through Sentry.
//!
//! Off by default: nothing is initialized unless the caller passes an enabled
//! config with a DSN (the binary supplies the DSN with `option_env!`, so this
//! crate, the CLI and the tests never hold one). Every event, breadcrumb and
//! log leaves this module through a scrubber, so a secret, an email or a user
//! directory name never reaches Sentry even when a provider or the shell
//! logs one.
//!
//! The shell calls [`init`] once at startup and keeps the returned guard for
//! the whole process, then adds [`tracing_layer`] to its subscriber with
//! [`crate::logging::init_with_error_reporting`]. On Windows Tauri exits via
//! `process::exit`, so [`flush`] runs explicitly on the exit event.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use regex_lite::Regex;
use sentry::protocol::{Breadcrumb, Context, Event, Log, Value};

/// A boxed layer for the default `tracing_subscriber` registry, so the Sentry
/// layers can be handed to [`crate::logging`] without naming their real type.
pub type RegistryLayer =
    Box<dyn tracing_subscriber::Layer<tracing_subscriber::Registry> + Send + Sync>;

/// Stand-in for the machine name, so the hostname never leaves the device.
pub const SERVER_NAME_PLACEHOLDER: &str = "codexbar";

static ACTIVE: AtomicBool = AtomicBool::new(false);
static WEBVIEW_ENABLED: AtomicBool = AtomicBool::new(false);

/// Everything [`init`] needs, built by the binary that owns the DSN.
pub struct ErrorReportingConfig {
    pub enabled: bool,
    pub dsn: Option<&'static str>,
    pub release: String,
}

/// Sentry release name for a crate version.
pub fn release_name(version: &str) -> String {
    format!("codexbar@{version}")
}

/// Which build sent the report.
pub fn environment() -> &'static str {
    if cfg!(debug_assertions) {
        "development"
    } else {
        "production"
    }
}

/// Trace sampling: everything while developing, a tenth in the field.
pub const fn traces_sample_rate(debug: bool) -> f32 {
    if debug { 1.0 } else { 0.1 }
}

/// Reads the launch-time switch and starts the Sentry client.
///
/// Returns `None` (and starts nothing) when the setting is off, the DSN is
/// absent, blank or unparseable. The returned guard must be kept alive for as
/// long as reports should be sent.
pub fn init(config: &ErrorReportingConfig) -> Option<sentry::ClientInitGuard> {
    if !config.enabled {
        WEBVIEW_ENABLED.store(false, Relaxed);
        return None;
    }
    let proxy = crate::core::reporter_proxy();
    WEBVIEW_ENABLED.store(webview_may_report(&proxy), Relaxed);
    let Some(raw_dsn) = config.dsn.map(str::trim).filter(|dsn| !dsn.is_empty()) else {
        tracing::debug!("error reporting is off: no build-time DSN");
        return None;
    };
    // Never log the DSN itself: it is a write-capable URL.
    let Ok(dsn) = raw_dsn.parse::<sentry::types::Dsn>() else {
        tracing::warn!("error reporting DSN is invalid");
        return None;
    };

    // reqwest 0.13 panics when no rustls crypto provider is installed, so
    // install one before any client is built. A second attempt (the other
    // webview window, or a provider the app already chose) is not an error.
    install_ring_provider();

    let mut options = client_options(config);
    options.dsn = Some(dsn);
    match proxy {
        crate::core::ReporterProxy::Unchanged => {}
        crate::core::ReporterProxy::Through(url) => {
            options.http_proxy = Some(url.clone().into());
            options.https_proxy = Some(url.into());
        }
        crate::core::ReporterProxy::Blocked => {
            tracing::warn!(
                "error reporting is off: the proxy setting cannot be used by the reporter"
            );
            return None;
        }
    }
    let guard = sentry::init(options);
    if guard.is_enabled() {
        ACTIVE.store(true, Relaxed);
        // The Sentry layers' filters cache a per-callsite answer; any callsite
        // hit before this point cached "off", so ask every callsite again.
        tracing::callsite::rebuild_interest_cache();
        tracing::info!("error reporting enabled");
    }
    Some(guard)
}

/// The webview's reporter can't use the app proxy, so it runs only when that
/// proxy is off. Otherwise its reports would go out around the proxy.
fn webview_may_report(proxy: &crate::core::ReporterProxy) -> bool {
    matches!(proxy, crate::core::ReporterProxy::Unchanged)
}

#[expect(
    deprecated,
    reason = "rustls 0.23.48 deprecated the ring provider for missing post-quantum key exchange; ring is the backend already in this tree and aws-lc-rs is not an option here."
)]
fn install_ring_provider() {
    if rustls::crypto::ring::default_provider()
        .install_default()
        .is_err()
    {
        tracing::debug!("rustls crypto provider already installed");
    }
}

fn client_options(config: &ErrorReportingConfig) -> sentry::ClientOptions {
    sentry::ClientOptions::new()
        .release(config.release.clone())
        .environment(environment())
        .send_default_pii(false)
        .server_name(SERVER_NAME_PLACEHOLDER)
        .traces_sample_rate(traces_sample_rate(cfg!(debug_assertions)))
        .max_request_body_size(sentry::MaxRequestBodySize::None)
        .before_send(|event| Some(scrub_event(event)))
        .before_breadcrumb(|breadcrumb| Some(scrub_breadcrumb(breadcrumb)))
        .before_send_log(|log| Some(scrub_log(log)))
}

/// Whether a working Sentry client was started in this process.
pub fn is_active() -> bool {
    ACTIVE.load(Relaxed)
}

/// Tags later events with the sending shell. Does nothing while reporting is off.
pub fn set_shell_tag(shell: &'static str) {
    if is_active() {
        sentry::configure_scope(|scope| scope.set_tag("shell", shell));
    }
}

/// Whether the webview may start its own reporter: the switch and the proxy
/// setting as they stood at launch. Changes take effect on the next launch.
pub fn webview_enabled() -> bool {
    WEBVIEW_ENABLED.load(Relaxed)
}

/// Blocks briefly so queued reports are sent before the process exits.
pub fn flush(timeout: std::time::Duration) {
    if !is_active() {
        return;
    }
    if let Some(client) = sentry::Hub::main().client() {
        let _flushed = client.flush(Some(timeout));
    }
}

/// The Sentry `tracing` layers, gated on [`is_active`].
///
/// Each layer gets its own dynamic filter, so the layer can be installed
/// before the client exists and still stay silent while reporting is off.
pub fn tracing_layer() -> RegistryLayer {
    use tracing::Level;
    use tracing_subscriber::Layer;
    use tracing_subscriber::filter::filter_fn;

    sentry_tracing::SpanLayer::new()
        .with_filter(filter_fn(|meta| {
            gate(meta, |level| {
                matches!(*level, Level::ERROR | Level::WARN | Level::INFO)
            })
        }))
        .and_then(
            sentry_tracing::BreadcrumbLayer::new().with_filter(filter_fn(|meta| {
                gate(meta, |level| matches!(*level, Level::WARN | Level::INFO))
            })),
        )
        .and_then(
            sentry_tracing::ErrorLayer::new().with_filter(filter_fn(|meta| {
                gate(meta, |level| matches!(*level, Level::ERROR))
            })),
        )
        .and_then(
            sentry_tracing::LogLayer::new().with_filter(filter_fn(|meta| {
                gate(meta, |level| {
                    matches!(*level, Level::ERROR | Level::WARN | Level::INFO)
                })
            })),
        )
        .boxed()
}

fn gate(meta: &tracing::Metadata<'_>, allow: fn(&tracing::Level) -> bool) -> bool {
    is_active() && allow(meta.level())
}

static JWT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\beyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}")
        .expect("Invalid JWT regex")
});

// An account folder name runs to the next separator, double quote or line
// end, apostrophes and spaces included. That can also hide text after a
// single-quoted path (`'C:\Users\Alice': denied` loses `': denied`); hiding
// too much is the safe side.
static WINDOWS_USER_DIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?i)(\\+users\\+)[^\\/"\r\n]+"#).expect("Invalid Windows user dir regex")
});

static UNIX_USER_DIR_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(/(?:Users|home)/)[^/"\r\n]+"#).expect("Invalid Unix user dir regex")
});

// The shared email pattern stops at an apostrophe, so `o'brien@example.com`
// would keep `o'`. This one lets apostrophes join the local part.
static APOSTROPHE_EMAIL_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)[A-Z0-9._%+-]+(?:'[A-Z0-9._%+-]+)+@[A-Z0-9.-]+\.[A-Z]{2,}")
        .expect("Invalid apostrophe email regex")
});

/// Redacts secrets, tokens, emails and account directory names from free text.
pub fn scrub_text(input: &str) -> String {
    let scrubbed = crate::core::SecretRedactor::redact(input);
    let scrubbed = JWT_RE.replace_all(&scrubbed, "[REDACTED]").to_string();
    let scrubbed = WINDOWS_USER_DIR_RE
        .replace_all(&scrubbed, "${1}[USER]")
        .to_string();
    let scrubbed = UNIX_USER_DIR_RE
        .replace_all(&scrubbed, "${1}[USER]")
        .to_string();
    let scrubbed = APOSTROPHE_EMAIL_RE
        .replace_all(&scrubbed, crate::core::EMAIL_PLACEHOLDER)
        .to_string();
    crate::core::PersonalInfoRedactor::redact_emails_in_text(Some(&scrubbed), true)
        .unwrap_or(scrubbed)
}

fn scrub_value(value: &mut Value) {
    match value {
        Value::String(text) => *text = scrub_text(text),
        Value::Array(items) => {
            for item in items {
                scrub_value(item);
            }
        }
        Value::Object(entries) => {
            for nested in entries.values_mut() {
                scrub_value(nested);
            }
        }
        _ => {}
    }
}

/// Strips request, user and host identity from an event, then scrubs the text
/// that remains in every field Sentry is shown.
pub fn scrub_event(mut event: Event<'static>) -> Event<'static> {
    event.request = None;
    event.user = None;
    event.server_name = None;

    if let Some(message) = event.message.as_mut() {
        *message = scrub_text(message);
    }
    if let Some(logentry) = event.logentry.as_mut() {
        logentry.message = scrub_text(&logentry.message);
        for param in &mut logentry.params {
            scrub_value(param);
        }
    }
    for exception in &mut event.exception.values {
        if let Some(value) = exception.value.as_mut() {
            *value = scrub_text(value);
        }
        scrub_stacktrace(exception.stacktrace.as_mut());
        scrub_stacktrace(exception.raw_stacktrace.as_mut());
    }
    scrub_stacktrace(event.stacktrace.as_mut());
    for thread in &mut event.threads.values {
        scrub_stacktrace(thread.stacktrace.as_mut());
        scrub_stacktrace(thread.raw_stacktrace.as_mut());
    }
    for extra in event.extra.values_mut() {
        scrub_value(extra);
    }
    for context in event.contexts.values_mut() {
        if let Context::Other(entries) = context {
            for value in entries.values_mut() {
                scrub_value(value);
            }
        }
    }
    for tag in event.tags.values_mut() {
        *tag = scrub_text(tag);
    }
    let breadcrumbs = std::mem::take(&mut event.breadcrumbs.values);
    event.breadcrumbs.values = breadcrumbs.into_iter().map(scrub_breadcrumb).collect();
    scrub_debug_images(&mut event.debug_meta.to_mut().images);
    event
}

/// Scrubs the module paths of loaded debug images. Sentry attaches them for
/// PDB symbolication, and a binary run from a user profile names the account.
/// The debug ids, code ids and addresses stay, because symbolication needs them.
fn scrub_debug_images(images: &mut [sentry::protocol::DebugImage]) {
    use sentry::protocol::DebugImage;
    for image in images {
        match image {
            DebugImage::Apple(apple) => apple.name = scrub_text(&apple.name),
            DebugImage::Symbolic(symbolic) => {
                symbolic.name = scrub_text(&symbolic.name);
                if let Some(debug_file) = symbolic.debug_file.as_mut() {
                    *debug_file = scrub_text(debug_file);
                }
            }
            DebugImage::Wasm(wasm) => {
                wasm.name = scrub_text(&wasm.name);
                wasm.code_file = scrub_text(&wasm.code_file);
                if let Some(debug_file) = wasm.debug_file.as_mut() {
                    *debug_file = scrub_text(debug_file);
                }
            }
            DebugImage::Proguard(_) => {}
        }
    }
}

/// Scrubs the paths, source lines and variables of every frame, since a frame
/// path built under a user profile names the account.
fn scrub_stacktrace(stacktrace: Option<&mut sentry::protocol::Stacktrace>) {
    let Some(stacktrace) = stacktrace else {
        return;
    };
    for frame in &mut stacktrace.frames {
        for field in [
            &mut frame.filename,
            &mut frame.abs_path,
            &mut frame.package,
            &mut frame.context_line,
        ] {
            if let Some(text) = field.as_mut() {
                *text = scrub_text(text);
            }
        }
        for line in frame
            .pre_context
            .iter_mut()
            .chain(frame.post_context.iter_mut())
        {
            *line = scrub_text(line);
        }
        for value in frame.vars.values_mut() {
            scrub_value(value);
        }
    }
}

/// Scrubs a breadcrumb's message and its data map.
pub fn scrub_breadcrumb(mut breadcrumb: Breadcrumb) -> Breadcrumb {
    if let Some(message) = breadcrumb.message.as_mut() {
        *message = scrub_text(message);
    }
    for value in breadcrumb.data.values_mut() {
        scrub_value(value);
    }
    breadcrumb
}

/// Attributes Sentry adds itself that identify the machine or the account.
const DROPPED_LOG_ATTRIBUTES: [&str; 4] = ["server.address", "user.id", "user.name", "user.email"];

/// Scrubs a log body and drops the identity attributes.
pub fn scrub_log(mut log: Log) -> Log {
    log.body = scrub_text(&log.body);
    for key in DROPPED_LOG_ATTRIBUTES {
        let _removed = log.attributes.remove(key);
    }
    for attribute in log.attributes.values_mut() {
        scrub_value(&mut attribute.0);
    }
    log
}

#[cfg(test)]
mod tests {
    use super::*;
    use sentry::protocol::{Exception, LogLevel, Request, User};
    use std::time::SystemTime;

    fn config(enabled: bool, dsn: Option<&'static str>) -> ErrorReportingConfig {
        ErrorReportingConfig {
            enabled,
            dsn,
            release: release_name("0.0.0-test"),
        }
    }

    fn value_map(pairs: &[(&str, &str)]) -> sentry::protocol::Map<String, Value> {
        let mut entries = sentry::protocol::Map::new();
        for (key, value) in pairs {
            let _inserted = entries.insert((*key).to_string(), Value::String((*value).to_string()));
        }
        entries
    }

    fn attribute_map(
        pairs: &[(&str, &str)],
    ) -> sentry::protocol::Map<String, sentry::protocol::LogAttribute> {
        value_map(pairs)
            .into_iter()
            .map(|(key, value)| (key, sentry::protocol::LogAttribute(value)))
            .collect()
    }

    #[test]
    fn scrub_text_redacts_secrets_emails_jwt_and_user_dirs() {
        let jwt = "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJMGdKU0FrZQ";
        let input = format!(
            "Bearer abc123def; key sk-test12345678; mail user@example.com; \
             jwt {jwt}; path C:\\Users\\alice\\x and /Users/alice/x; Cookie: a=b"
        );
        let scrubbed = scrub_text(&input);
        for leaked in [
            "abc123def",
            "a=b",
            "sk-test12345678",
            "user@example.com",
            jwt,
            "alice",
        ] {
            assert!(!scrubbed.contains(leaked), "leaked {leaked}: {scrubbed}");
        }
        assert!(
            scrubbed.contains("[REDACTED]"),
            "expected markers: {scrubbed}"
        );
        assert!(
            scrubbed.contains("Hidden"),
            "expected email marker: {scrubbed}"
        );
        assert!(
            scrubbed.contains("[USER]"),
            "expected user marker: {scrubbed}"
        );
    }

    #[test]
    fn scrub_event_drops_request_user_server_name_and_scrubs_text() {
        let mut event = Event {
            message: Some("request to sk-test12345678 failed".to_string()),
            user: Some(User::default()),
            request: Some(Request::default()),
            server_name: Some("alice-laptop".into()),
            ..Default::default()
        };
        event.exception.values.push(Exception {
            ty: "ProviderError".to_string(),
            value: Some("token eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.SflKxwRJMGdKU0FrZQ rejected".to_string()),
            ..Default::default()
        });
        event.breadcrumbs.values.push(Breadcrumb {
            message: Some("contact user@example.com".to_string()),
            ..Default::default()
        });

        let scrubbed = scrub_event(event);
        assert!(scrubbed.request.is_none());
        assert!(scrubbed.user.is_none());
        assert!(scrubbed.server_name.is_none());
        let rendered = format!("{scrubbed:?}");
        for leaked in [
            "sk-test12345678",
            "alice-laptop",
            "user@example.com",
            "SflKxwRJMGdKU0FrZQ",
        ] {
            assert!(!rendered.contains(leaked), "leaked {leaked}: {rendered}");
        }
        let message = scrubbed.message.unwrap_or_default();
        assert!(message.contains("[REDACTED]"), "expected marker: {message}");
        let breadcrumb = &scrubbed.breadcrumbs.values[0];
        assert!(
            breadcrumb
                .message
                .as_deref()
                .unwrap_or_default()
                .contains("Hidden"),
            "expected email marker in breadcrumb"
        );
    }

    #[test]
    fn scrub_breadcrumb_scrubs_message_and_data() {
        let breadcrumb = Breadcrumb {
            message: Some("Cookie: session=abc123def".to_string()),
            data: value_map(&[("url", "https://api.test/v1?token=abc123def")]),
            ..Default::default()
        };
        let scrubbed = scrub_breadcrumb(breadcrumb);
        assert!(
            !scrubbed.message.unwrap_or_default().contains("abc123def"),
            "message must be scrubbed"
        );
        let url = scrubbed
            .data
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or_default();
        assert!(!url.contains("abc123def"), "data must be scrubbed: {url}");
    }

    #[test]
    fn scrub_log_removes_server_address_and_scrubs_body() {
        let log = Log {
            level: LogLevel::Error,
            body: "fetch failed with key sk-test12345678".to_string(),
            trace_id: None,
            timestamp: SystemTime::now(),
            severity_number: None,
            attributes: attribute_map(&[
                ("server.address", "internal-host.corp"),
                ("user.id", "alice"),
                ("user.name", "Alice"),
                ("user.email", "user@example.com"),
                ("code", "Bearer abc123def"),
            ]),
        };
        let scrubbed = scrub_log(log);
        assert!(
            !scrubbed.body.contains("sk-test12345678"),
            "body: {scrubbed:?}"
        );
        for key in DROPPED_LOG_ATTRIBUTES {
            assert!(
                !scrubbed.attributes.contains_key(key),
                "{key} must be dropped"
            );
        }
        let code = scrubbed
            .attributes
            .get("code")
            .map(|attribute| attribute.0.as_str().unwrap_or_default())
            .unwrap_or_default();
        assert!(
            !code.contains("abc123def"),
            "attribute must be scrubbed: {code}"
        );
    }

    #[test]
    fn scrub_text_removes_account_dirs_with_spaces() {
        let scrubbed = scrub_text("open C:\\Users\\Alice Smith\\x and /home/Alice Smith/y");
        assert!(!scrubbed.contains("Smith"), "{scrubbed}");
        assert!(scrubbed.contains("C:\\Users\\[USER]\\x"), "{scrubbed}");
        assert!(scrubbed.contains("/home/[USER]/y"), "{scrubbed}");
    }

    #[test]
    fn scrub_text_removes_account_dirs_with_apostrophes() {
        let scrubbed = scrub_text("C:\\Users\\O'Brien\\x and /Users/O'Brien/y");
        assert!(!scrubbed.contains("Brien"), "{scrubbed}");
    }

    #[test]
    fn scrub_text_removes_every_account_dir_in_one_message() {
        let scrubbed =
            scrub_text("copy C:\\Users\\Alice to D:\\Users\\Bob\\f; /home/Carol to /home/Dave/g");
        for name in ["Alice", "Bob", "Carol", "Dave"] {
            assert!(!scrubbed.contains(name), "{name} left in {scrubbed}");
        }
    }

    #[test]
    fn scrub_text_hides_whole_account_dirs_in_quotes_and_odd_names() {
        for input in [
            "open 'C:\\Users\\Alice': access denied",
            "open '/home/Alice': access denied",
            "C:\\Users\\O' Brien\\x and /home/O' Brien/x",
            "C:\\Users\\O''Brien\\x and /Users/O''Brien/x",
        ] {
            let scrubbed = scrub_text(input);
            assert!(!scrubbed.contains("Alice"), "{scrubbed}");
            assert!(!scrubbed.contains("Brien"), "{scrubbed}");
        }
        assert_eq!(
            scrub_text("open \"C:\\Users\\O'Brien\": denied"),
            "open \"C:\\Users\\[USER]\": denied"
        );
    }

    #[test]
    fn scrub_text_removes_emails_with_apostrophes() {
        let scrubbed = scrub_text("sent to o'brien@example.com and 'jane@example.com'");
        assert!(!scrubbed.contains("brien"), "{scrubbed}");
        assert!(!scrubbed.contains("jane"), "{scrubbed}");
        assert!(scrubbed.contains("'Hidden'"), "{scrubbed}");
    }

    #[test]
    fn scrub_event_scrubs_stack_frame_paths() {
        use sentry::protocol::{Frame, Stacktrace, Thread};
        let frames = || Stacktrace {
            frames: vec![Frame {
                filename: Some("C:\\Users\\Alice\\src\\main.rs".into()),
                abs_path: Some("/home/Alice/src/main.rs".into()),
                context_line: Some("let p = \"C:\\Users\\Alice\";".into()),
                pre_context: vec!["// /Users/Alice/notes".into()],
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut event = Event::default();
        event.exception.values.push(Exception {
            ty: "panic".into(),
            stacktrace: Some(frames()),
            ..Default::default()
        });
        event.stacktrace = Some(frames());
        event.threads.values.push(Thread {
            stacktrace: Some(frames()),
            ..Default::default()
        });
        let json = serde_json::to_string(&scrub_event(event)).expect("event serializes");
        assert!(!json.contains("Alice"), "{json}");
        assert!(json.contains("[USER]"), "{json}");
    }

    #[test]
    fn scrub_event_scrubs_debug_image_paths() {
        use sentry::protocol::{DebugImage, DebugMeta, SymbolicDebugImage};
        let debug_id = "3249d99d-0c40-4931-8610-f4e4fb0b6936-1"
            .parse()
            .expect("valid debug id");
        let event = Event {
            debug_meta: std::borrow::Cow::Owned(DebugMeta {
                images: vec![DebugImage::Symbolic(SymbolicDebugImage {
                    name: "C:\\Users\\alice\\AppData\\Local\\Programs\\CodexBar\\codexbar.exe"
                        .into(),
                    arch: None,
                    image_addr: 0x1000.into(),
                    image_size: 4096,
                    image_vmaddr: 0.into(),
                    id: debug_id,
                    code_id: None,
                    debug_file: Some("C:\\Users\\alice\\build\\codexbar.pdb".into()),
                })],
                ..Default::default()
            }),
            ..Default::default()
        };
        let scrubbed = scrub_event(event);
        let json = serde_json::to_string(&scrubbed).expect("event serializes");
        assert!(!json.contains("alice"), "{json}");
        assert!(json.contains("[USER]"), "{json}");
        let DebugImage::Symbolic(image) = &scrubbed.debug_meta.images[0] else {
            panic!("image kind changed");
        };
        assert_eq!(image.id, debug_id, "symbolication keeps the debug id");
        assert_eq!(image.image_size, 4096);
    }

    #[test]
    fn traces_sample_rate_is_full_in_debug_and_tenth_in_release() {
        assert_eq!(traces_sample_rate(true), 1.0);
        assert_eq!(traces_sample_rate(false), 0.1);
    }

    #[test]
    fn release_name_has_codexbar_prefix() {
        assert_eq!(release_name("0.87.0"), "codexbar@0.87.0");
    }

    #[test]
    fn environment_matches_the_build_profile() {
        assert_eq!(
            environment(),
            if cfg!(debug_assertions) {
                "development"
            } else {
                "production"
            }
        );
    }

    #[test]
    fn init_returns_none_when_disabled_or_dsn_missing() {
        let valid = "https://public@sentry.example.com/1";
        assert!(init(&config(false, Some(valid))).is_none());
        assert!(init(&config(true, None)).is_none());
        assert!(init(&config(true, Some("  "))).is_none());
        assert!(init(&config(true, Some("sentry://not-a-dsn"))).is_none());
        assert!(
            !is_active(),
            "a rejected config must not activate reporting"
        );
    }

    #[test]
    fn the_webview_reports_only_without_an_app_proxy() {
        use crate::core::ReporterProxy;

        assert!(webview_may_report(&ReporterProxy::Unchanged));
        assert!(!webview_may_report(&ReporterProxy::Blocked));
        assert!(!webview_may_report(&ReporterProxy::Through(
            "http://127.0.0.1:7890/".into()
        )));
    }
}
