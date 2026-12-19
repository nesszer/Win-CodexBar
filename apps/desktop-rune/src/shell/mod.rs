//! The Rune shell: tray icon and menu, the flyout window, proof mode and the live refresh.
//! Piece B owns this module. The flyout content comes from `panel` (piece A) through its frozen contract.

pub(crate) mod refresh;

use std::cell::RefCell;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use codexbar::core::ProviderId;
use codexbar::locale::{LocaleKey, get_text};
use codexbar::settings::Settings;
use rune::{
    AppHandle, Display, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, Waker, WindowOptions,
    WindowsWindowOptions,
};
use serde_json::Value;

use crate::panel::{PanelAction, PanelState};

pub const FLYOUT_WIDTH: f32 = 310.0;
const BLUR_HIDE_GUARD: Duration = Duration::from_millis(250);

static HANDLE: Mutex<Option<AppHandle<PanelState>>> = Mutex::new(None);
static LAST_BLUR_HIDE: Mutex<Option<Instant>> = Mutex::new(None);

thread_local! {
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
    /// Provider error rows at the top of the tray menu, as (provider id, label).
    static STATUS_ROWS: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
}

pub fn publish_handle(handle: AppHandle<PanelState>) {
    if let Ok(mut slot) = HANDLE.lock() {
        *slot = Some(handle);
    }
}

fn handle() -> Option<AppHandle<PanelState>> {
    HANDLE.lock().ok()?.clone()
}

pub fn proof_mode() -> bool {
    std::env::var_os("CODEXBAR_PROOF_MODE").is_some()
}

pub fn proof_origin() -> Option<(i32, i32)> {
    let raw = std::env::var("CODEXBAR_PROOF_WINDOW_ORIGIN").ok()?;
    let (x, y) = raw.split_once(',')?;
    Some((x.trim().parse().ok()?, y.trim().parse().ok()?))
}

fn primary_display() -> Option<Display> {
    rune::displays().into_iter().find(|display| display.primary)
}

/// Logical flyout height: the panel's content height, capped to the primary display height.
pub fn flyout_height() -> f32 {
    // Size from the data the flyout opens with (the seed in proof runs), not an empty state.
    let content = PanelState::from_env().content_height();
    match primary_display() {
        Some(display) => content.min(display.size.1 as f32 / display.scale as f32),
        None => content,
    }
}

pub fn flyout_options() -> WindowOptions {
    let mut options = WindowOptions::default();
    options.borderless = true;
    options.always_on_top = true;
    options.position = if proof_mode() { proof_origin() } else { None };
    options
}

pub fn windows_options() -> WindowsWindowOptions {
    WindowsWindowOptions::default()
        .skip_taskbar(true)
        .tool_window(true)
}

pub fn setup(state: &mut PanelState, _waker: Waker) {
    refresh::start();
    let settings = Settings::load();
    state.lang = settings.ui_language;
    if headless_run() {
        return;
    }
    let spec = TraySpec::new("codexbar", "CodexBar", tray_icon(0.0, None, false))
        .tooltip("CodexBar")
        .menu(tray_menu(&settings));
    match Tray::new(spec, forward_tray_event) {
        Ok(tray) => TRAY.with(|slot| *slot.borrow_mut() = Some(tray)),
        Err(err) => eprintln!("CodexBar tray unavailable: {err}"),
    }
}

fn headless_run() -> bool {
    std::env::args().skip(1).any(|arg| {
        ["--snap", "--tree", "--script", "--html"]
            .iter()
            .any(|flag| arg.starts_with(flag))
    })
}

fn tray_icon(session: f64, weekly: Option<f64>, has_error: bool) -> TrayIcon {
    let (pixels, width, height) = codexbar::tray::render_bar_icon_rgba(session, weekly, has_error);
    TrayIcon::rgba(width, height, pixels)
}

/// The tray menu in the Tauri order: status rows, refresh, pop out, float bar, providers,
/// settings, updates, about, quit.
fn tray_menu(settings: &Settings) -> Vec<TrayItem> {
    let lang = settings.ui_language;
    let status_rows = STATUS_ROWS.with(|rows| rows.borrow().clone());
    let mut menu = Vec::new();
    for (id, label) in status_rows.iter() {
        menu.push(TrayItem::action(format!("status_{id}"), label.clone()).enabled(false));
    }
    if !status_rows.is_empty() {
        menu.push(TrayItem::Separator);
    }
    menu.push(TrayItem::action(
        "refresh",
        get_text(lang, LocaleKey::TrayRefreshAll),
    ));
    menu.push(TrayItem::action(
        "pop_out",
        get_text(lang, LocaleKey::TrayPopOutDashboard),
    ));
    menu.push(TrayItem::check(
        "toggle_float_bar",
        get_text(lang, LocaleKey::TrayShowFloatBar),
        settings.float_bar_enabled,
    ));
    menu.push(TrayItem::Separator);
    let providers: Vec<TrayItem> = ProviderId::all()
        .iter()
        .copied()
        .filter(|id| settings.is_provider_listed(*id))
        .map(|id| {
            TrayItem::check(
                format!("toggle_provider:{}", id.cli_name()),
                id.display_name(),
                settings.is_provider_enabled(id),
            )
        })
        .collect();
    if !providers.is_empty() {
        menu.push(TrayItem::submenu(
            get_text(lang, LocaleKey::TrayProviders),
            providers,
        ));
        menu.push(TrayItem::Separator);
    }
    menu.push(TrayItem::action(
        "settings",
        get_text(lang, LocaleKey::TraySettings),
    ));
    // No updater is wired on Windows yet, so the row is shown disabled.
    menu.push(
        TrayItem::action(
            "check_for_updates",
            get_text(lang, LocaleKey::TrayCheckForUpdates),
        )
        .enabled(false),
    );
    menu.push(TrayItem::action(
        "about",
        get_text(lang, LocaleKey::MenuAbout),
    ));
    menu.push(TrayItem::Separator);
    menu.push(TrayItem::action(
        "quit",
        get_text(lang, LocaleKey::MenuQuit),
    ));
    menu
}

/// Tray events can arrive on the tray's own thread; the work runs on the app thread.
fn forward_tray_event(event: TrayEvent) {
    let Some(handle) = handle() else { return };
    handle.update(move |state, tx| match event {
        TrayEvent::Activate { .. } => toggle_flyout(state, tx),
        TrayEvent::Menu(id) => menu_action(state, tx, &id),
        _ => {}
    });
}

fn menu_action(state: &mut PanelState, tx: &mut Tx, id: &str) {
    match id {
        "pop_out" => show_flyout(state),
        "refresh" => refresh::request(),
        "toggle_float_bar" => update_settings(|s| s.float_bar_enabled = !s.float_bar_enabled),
        "settings" => apply(PanelAction::Settings, tx),
        "about" => apply(PanelAction::About, tx),
        "quit" => apply(PanelAction::Quit, tx),
        _ => {
            if let Some(cli) = id.strip_prefix("toggle_provider:") {
                toggle_provider(cli);
            }
        }
    }
}

fn toggle_provider(cli: &str) {
    let Some(id) = ProviderId::all()
        .iter()
        .copied()
        .find(|id| id.cli_name() == cli)
    else {
        return;
    };
    update_settings(|s| {
        if s.is_provider_enabled(id) {
            s.enabled_providers.remove(cli);
        } else {
            s.enabled_providers.insert(cli.to_string());
        }
    });
    refresh::request();
}

/// Changes one setting the way the settings window does: load, change, save, then tell the shell.
fn update_settings(change: impl FnOnce(&mut Settings)) {
    let mut settings = Settings::load();
    change(&mut settings);
    if let Err(err) = settings.save() {
        eprintln!("settings: save: {err:#}");
    }
    settings_changed(&settings);
}

fn toggle_flyout(state: &mut PanelState, tx: &mut Tx) {
    if tx.window_visible() {
        tx.close_window();
        return;
    }
    // The click that hid the flyout also blurs it; ignore that click's tray activation.
    let hidden_by_this_click = LAST_BLUR_HIDE
        .lock()
        .ok()
        .and_then(|slot| *slot)
        .is_some_and(|at| at.elapsed() < BLUR_HIDE_GUARD);
    if !hidden_by_this_click {
        show_flyout(state);
    }
}

fn show_flyout(state: &mut PanelState) {
    let Some(handle) = handle() else { return };
    let settings = Settings::load();
    state.lang = settings.ui_language;
    if settings.refresh_all_providers_on_menu_open {
        refresh::request();
    }
    let scale = rune::primary_display_scale().unwrap_or(1.0);
    let size = (FLYOUT_WIDTH * scale, flyout_height() * scale);
    let tray = TRAY.with(|slot| slot.borrow().as_ref().and_then(Tray::rect));
    handle.set_position(anchor(tray, size));
    handle.open();
}

/// Physical top-left for the flyout: centred under the tray icon, or bottom-right without one.
fn anchor(tray: Option<[i32; 4]>, (width, height): (f32, f32)) -> (i32, i32) {
    let (width, height) = (width as i32, height as i32);
    let Some(display) = primary_display() else {
        return (0, 0);
    };
    let (dx, dy) = display.position;
    let (dw, dh) = (display.size.0 as i32, display.size.1 as i32);
    match tray {
        Some([x, y, w, h]) => {
            let left = (x + w / 2 - width / 2).clamp(dx, dx + dw - width);
            let top = if y < dy + dh / 2 { y + h } else { y - height };
            (left, top.clamp(dy, dy + dh - height))
        }
        None => (dx + dw - width, dy + dh - height),
    }
}

fn apply(action: PanelAction, tx: &mut Tx) {
    match action {
        PanelAction::Refresh => refresh::request(),
        PanelAction::Quit => tx.quit(),
        PanelAction::Settings => crate::settings::open(crate::settings::Pane::General),
        PanelAction::About => crate::settings::open(crate::settings::Pane::About),
    }
}

pub fn poll(state: &mut PanelState, _now: f64, tx: &mut Tx) -> bool {
    let actions = state.take_actions();
    let changed = !actions.is_empty();
    for action in actions {
        apply(action, tx);
    }
    changed
}

pub fn on_focus(_state: &mut PanelState, focused: bool, tx: &mut Tx) {
    if focused || proof_mode() {
        return;
    }
    if let Ok(mut slot) = LAST_BLUR_HIDE.lock() {
        *slot = Some(Instant::now());
    }
    tx.close_window();
}

/// Settings were saved: the float bar and the tray menu follow.
pub fn settings_changed(settings: &Settings) {
    crate::floatbar::sync(settings);
    refresh_tray_menu(settings);
}

fn refresh_tray_menu(settings: &Settings) {
    TRAY.with(|slot| {
        if let Some(tray) = slot.borrow().as_ref() {
            tray.set_menu(tray_menu(settings));
        }
    });
}

/// Called from the refresh thread with the bridge-shaped provider values.
pub fn publish_providers(values: Vec<Value>) {
    crate::settings::publish_providers(values.clone());
    crate::floatbar::publish_providers(values.clone());
    let Some(handle) = handle() else { return };
    handle.update(move |state, _| {
        state.set_providers(values);
        refresh_tray_icon(state);
        refresh_status_rows(state);
    });
}

fn refresh_status_rows(state: &PanelState) {
    let rows: Vec<(String, String)> = state
        .raw
        .iter()
        .filter(|v| !v["error"].is_null())
        .filter_map(|v| {
            let id = v["providerId"].as_str()?;
            let provider = ProviderId::all()
                .iter()
                .copied()
                .find(|p| p.cli_name() == id)?;
            let error = get_text(state.lang, LocaleKey::TrayStatusRowError);
            Some((
                id.to_string(),
                format!("{}: {error}", provider.display_name()),
            ))
        })
        .collect();
    STATUS_ROWS.with(|slot| *slot.borrow_mut() = rows);
    refresh_tray_menu(&Settings::load());
}

fn refresh_tray_icon(state: &PanelState) {
    let first = state.raw.first();
    let session = first
        .and_then(|v| v["primary"]["usedPercent"].as_f64())
        .unwrap_or(0.0);
    let weekly = first.and_then(|v| v["secondary"]["usedPercent"].as_f64());
    let has_error = state.raw.iter().any(|v| !v["error"].is_null());
    let icon = tray_icon(session, weekly, has_error);
    TRAY.with(|slot| {
        if let Some(tray) = slot.borrow().as_ref() {
            if let Err(err) = tray.set_icon(icon) {
                eprintln!("CodexBar tray icon update failed: {err}");
            }
        }
    });
}
