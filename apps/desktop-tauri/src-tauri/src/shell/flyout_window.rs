//! Runs as an auxiliary Tauri window labeled `flyout`, independent of the
//! `main` window's surface state machine. It is the only dashboard layout:
//! tray left-click, "Pop Out Dashboard", the global shortcut, app launch and
//! single-instance relaunch all open it. The legacy PopOut layout on `main`
//! is retired.
//!
//! It opens next to the tray. With the **Movable panel** setting on, the
//! user can drag it elsewhere by the strip along its top and
//! `super::flyout_placement` remembers that spot.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use codexbar::settings::{Settings, ThemePreference};
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewUrl};

use super::activation::{self, Activation};
use crate::state::AppState;
use crate::surface::SurfaceMode;

pub const FLYOUT_LABEL: &str = "flyout";

/// The window paints this before the page loads and on every erase.
const PANEL_FILL: tauri::utils::config::Color = tauri::utils::config::Color(0xDE, 0xDE, 0xE2, 0xFF);

/// The fill of a dark panel: the Settings window's `--app-bg`, which the dark
/// panel's page background also uses.
const PANEL_FILL_DARK: tauri::utils::config::Color =
    tauri::utils::config::Color(0x1C, 0x1C, 0x1E, 0xFF);

fn panel_fill(dark: bool) -> tauri::utils::config::Color {
    if dark { PANEL_FILL_DARK } else { PANEL_FILL }
}

/// Same window used to close a same-click blur-dismiss/reopen race as the
/// pre-split tray panel handling (formerly `shell::transition::handle_tray_panel_click`,
/// removed once its only caller — the tray-icon left-click handler — was
/// retargeted to call this module directly).
const BLUR_DISMISS_CLICK_WINDOW: Duration = Duration::from_millis(250);
/// Grace period after showing the flyout during which a spurious Windows
/// blur (tray click focus race) is ignored — mirrors `main.rs`'s 500ms
/// `was_tray_panel_recently_shown` guard for the old shared window.
const RECENTLY_SHOWN_GRACE: Duration = Duration::from_millis(500);

/// Set once at startup by `CODEXBAR_START_VISIBLE`: keeps the flyout open
/// when it loses focus, for automation flows that need it to stay visible.
static KEEP_OPEN_ON_BLUR: AtomicBool = AtomicBool::new(false);

/// Set by a DPI change of the flyout; the next `Resized` (the rescale itself)
/// re-clamps a user-placed flyout at its new size.
static RECLAMP_AFTER_RESCALE: AtomicBool = AtomicBool::new(false);

/// Keep the flyout open on focus loss for the rest of this process.
pub fn keep_open_on_blur() {
    KEEP_OPEN_ON_BLUR.store(true, Ordering::Relaxed);
}

/// Whether the flyout window currently exists and is visible. Canonical
/// replacement for the pre-split `surface_machine.current() == TrayPanel`
/// check, now that the flyout is not a state of the shared machine.
pub fn is_open(app: &AppHandle) -> bool {
    app.get_webview_window(FLYOUT_LABEL)
        .is_some_and(|w| w.is_visible().unwrap_or(false))
}

/// Build (first open) or show (subsequent opens) the flyout window at
/// `position`, if given, else the default tray-anchored position.
/// `activation` says whether it may take focus once shown (see
/// [`super::activation`]); on first open the frontend reveals the window, so
/// the request is stored and applied by `reveal_tray_panel_window`.
///
/// `WebviewWindowBuilder::build` deadlocks when called synchronously from a
/// Tauri command on Windows (see `commands/surface.rs::open_settings_window`
/// precedent) — callers must invoke this from an async context (an `async`
/// command, or `tauri::async_runtime::spawn`), never a sync command handler.
pub fn open_or_focus(
    app: &AppHandle,
    position: Option<(i32, i32)>,
    activation: Activation,
) -> Result<(), String> {
    open_with_anchor(app, position, None, activation)
}

/// Open a desktop launch near its captured cursor location, retaining that
/// anchor through subsequent content-driven resizes.
pub fn open_near_cursor(
    app: &AppHandle,
    cursor: Option<(f64, f64)>,
    activation: Activation,
) -> Result<(), String> {
    open_with_anchor(app, None, cursor, activation)
}

fn open_with_anchor(
    app: &AppHandle,
    position: Option<(i32, i32)>,
    cursor: Option<(f64, f64)>,
    activation: Activation,
) -> Result<(), String> {
    app.state::<Mutex<AppState>>()
        .lock()
        .map_err(|e| e.to_string())?
        .flyout_cursor_anchor = cursor;
    let settings = Settings::load();
    if let Some(window) = app.get_webview_window(FLYOUT_LABEL) {
        apply_window_always_on_top(&window, settings.tray_panel_always_on_top)?;
        if let Some((x, y)) = position {
            // Best-effort reposition before show; the subsequent show/focus
            // is what the user sees, so the position result is non-fatal.
            let _set_position = window.set_position(PhysicalPosition::new(x, y));
        } else {
            reanchor(app)?;
        }
        // The hidden page doesn't poll the theme, so the native frame is
        // checked here right before the show, and the page re-reads it on
        // TRAY_PANEL_SHOWN (#1282).
        let dark = panel_is_dark(settings.theme, || {
            crate::commands::get_system_theme() == "dark"
        });
        show_themed(&window, dark)?;
        let _ = app.emit_to(FLYOUT_LABEL, crate::events::TRAY_PANEL_SHOWN, ());
        activation::apply(&window, activation)?;
        if show_grace_starts_now(false) {
            mark_shown(app);
        }
        return Ok(());
    }

    // Derive window properties from `SurfaceMode::TrayPanel.window_properties()`
    // — the historical single source of truth for the flyout's shape (size,
    // resizability, taskbar visibility). The variant is kept
    // specifically so this builder (and the geometry-store key, and
    // `default_surface_position`'s positioning branch) have one place to read
    // from, rather than duplicating these values as independent constants
    // that could silently drift from `surface.rs`.
    let props = SurfaceMode::TrayPanel.window_properties();
    let url = WebviewUrl::App("index.html?window=flyout".into());

    let builder = tauri::WebviewWindowBuilder::new(app, FLYOUT_LABEL, url)
        .title("CodexBar")
        .inner_size(props.width, props.height)
        .decorations(props.decorations)
        .shadow(false)
        .resizable(props.resizable)
        .maximizable(false)
        .always_on_top(settings.tray_panel_always_on_top)
        .skip_taskbar(props.skip_taskbar)
        // WebView2 shares `prefers-color-scheme` across the profile, so the
        // flyout stays pinned dark like the other windows.
        .theme(Some(tauri::Theme::Dark))
        .background_color(PANEL_FILL)
        // CRITICAL: dynamically-built windows default to drag-drop ENABLED,
        // which intercepts the HTML5 draggable events the provider grid's
        // drag-reorder (ProviderGrid.tsx) relies on — see `main`'s
        // `dragDropEnabled: false` in tauri.conf.json for why this must be
        // disabled explicitly on every window that hosts that grid.
        .disable_drag_drop_handler()
        // Showing never activates the flyout by itself (tao shows it with
        // SW_SHOWNOACTIVATE); `activation::apply` decides whether it takes
        // focus.
        .focused(false)
        .visible(false);
    let win = builder.build().map_err(|e| e.to_string())?;
    apply_window_always_on_top(&win, settings.tray_panel_always_on_top)?;

    super::dwm::light_panel_chrome(&win);
    super::flyout_placement::track_user_moves(&win);

    if cursor.is_some() || (position.is_none() && is_placed(&settings)) {
        reanchor(app)?;
    } else if let Some((x, y)) = position
        .or_else(|| proof_origin_position(&win, (props.width, props.height)))
        .or_else(|| super::position::default_surface_position(app, SurfaceMode::TrayPanel))
    {
        // Best-effort initial placement; the frontend re-reveals the
        // window, so a failed set_position here is non-fatal.
        let _set_initial = win.set_position(PhysicalPosition::new(x, y));
    }

    // Left `.visible(false)` above — the frontend reveals the window itself
    // after its first layout pass, then `reveal_tray_panel_window` starts the
    // recently-shown blur grace at the real show/focus boundary.
    if show_grace_starts_now(true) {
        mark_shown(app);
    }
    arm_reveal(app, activation)?;
    Ok(())
}

/// Match the flyout's native fill and DWM border to the panel's theme. Light
/// keeps the builder's fill and the hairline border; dark uses the Settings
/// window's background and border.
pub fn apply_theme(window: &tauri::WebviewWindow, dark: bool) -> Result<(), String> {
    window
        .set_background_color(Some(panel_fill(dark)))
        .map_err(|e| e.to_string())?;
    super::dwm::tray_panel_border(window, dark)
}

/// Whether the panel renders dark: the Theme setting, and for Automatic the
/// Windows app theme, which `system_dark` reads only then. The page resolves
/// the same way (`useResolvedTheme`).
fn panel_is_dark(theme: ThemePreference, system_dark: impl FnOnce() -> bool) -> bool {
    match theme {
        ThemePreference::Dark => true,
        ThemePreference::Light => false,
        ThemePreference::Auto => system_dark(),
    }
}

/// What showing the panel needs: its native theme, then the show itself.
pub(crate) trait ThemedShow {
    fn apply_theme(&self, dark: bool) -> Result<(), String>;
    fn show(&self) -> Result<(), String>;
}

impl ThemedShow for tauri::WebviewWindow {
    fn apply_theme(&self, dark: bool) -> Result<(), String> {
        apply_theme(self, dark)
    }

    fn show(&self) -> Result<(), String> {
        tauri::WebviewWindow::show(self).map_err(|e| e.to_string())
    }
}

/// Show the panel with its native fill and border already set for `dark`, so
/// it never appears with the other theme's frame. A failed theme step is
/// logged and the panel is still shown: a window that stays hidden would be
/// worse than a frame in the wrong colour.
pub(crate) fn show_themed(window: &impl ThemedShow, dark: bool) -> Result<(), String> {
    if let Err(error) = window.apply_theme(dark) {
        tracing::warn!(%error, dark, "failed to apply the tray panel theme before showing it");
    }
    window.show()
}

/// Proof runs with `CODEXBAR_PROOF_WINDOW_ORIGIN` place the flyout there
/// instead of next to the tray.
fn proof_origin_position(
    window: &tauri::WebviewWindow,
    logical_size: (f64, f64),
) -> Option<(i32, i32)> {
    crate::proof_harness::window_origin()?;
    let monitors = window.available_monitors().ok()?;
    crate::proof_harness::window_origin_position(&monitors, logical_size)
}

fn apply_window_always_on_top(window: &tauri::WebviewWindow, enabled: bool) -> Result<(), String> {
    window
        .set_always_on_top(enabled)
        .map_err(|error| error.to_string())
}

/// Reapply the setting to the already-created flyout. The label lookup keeps
/// this native mutation scoped to the tray-panel window.
pub fn apply_always_on_top(app: &AppHandle, settings: &Settings) {
    let Some(window) = app.get_webview_window(FLYOUT_LABEL) else {
        return;
    };
    if let Err(error) = apply_window_always_on_top(&window, settings.tray_panel_always_on_top) {
        tracing::warn!(%error, "failed to apply tray panel always-on-top setting");
    }
}

/// Whether losing focus hides the flyout. Next to the tray it behaves like a
/// menu and closes. Always on top keeps it. A panel the user moved away from
/// the tray (`placed`) stays open like a window too: it can be covered, and
/// closes from the tray icon, Escape, or by being put back next to the tray.
fn should_dismiss_on_blur(settings: &Settings, placed: bool) -> bool {
    !settings.tray_panel_always_on_top && !placed
}

/// Whether the flyout opens at a spot the user dragged it to rather than
/// next to the tray: the Movable panel setting is on and a spot is stored.
fn is_placed(settings: &Settings) -> bool {
    settings.tray_panel_movable && super::flyout_placement::stored_position().is_some()
}

/// Forget where the user dragged the flyout and anchor it to the tray again
/// (double-click on the move strip, or the Settings > Menu button).
pub fn reset_position(app: &AppHandle) -> Result<(), String> {
    super::flyout_placement::clear_position();
    // From Settings the panel may be closed; the next open anchors it.
    if app.get_webview_window(FLYOUT_LABEL).is_none() {
        return Ok(());
    }
    reanchor_to_tray(app)
}

/// Re-anchor next to the tray icon. A panel opened at the cursor would
/// otherwise snap back beside that old cursor spot instead of the tray.
fn reanchor_to_tray(app: &AppHandle) -> Result<(), String> {
    app.state::<Mutex<AppState>>()
        .lock()
        .map_err(|e| e.to_string())?
        .flyout_cursor_anchor = None;
    reanchor(app)
}

/// Reapply the Movable panel setting to an open flyout: turning it off puts
/// the panel back next to the tray. The remembered spot is kept, so turning
/// the setting on again reopens the panel there.
pub fn apply_movable(app: &AppHandle, settings: &Settings) {
    if settings.tray_panel_movable || !is_open(app) {
        return;
    }
    if let Err(error) = reanchor_to_tray(app) {
        tracing::warn!(%error, "failed to re-anchor the tray panel after Movable panel was turned off");
    }
}

fn show_grace_starts_now(first_build_hidden: bool) -> bool {
    !first_build_hidden
}

fn arm_reveal(app: &AppHandle, activation: Activation) -> Result<(), String> {
    let state = app
        .try_state::<Mutex<AppState>>()
        .ok_or_else(|| "app state unavailable".to_string())?;
    state
        .lock()
        .map_err(|e| e.to_string())?
        .arm_flyout_reveal(activation);
    Ok(())
}

/// Toggle the flyout: hide if open, open (or focus) otherwise. Consumes a
/// same-click blur-dismissal first (see `handle_window_event`'s
/// `Focused(false)` path) so a tray click that just blur-dismissed the
/// flyout cleanly closes it instead of instantly reopening.
///
/// Must be called from an async context — see [`open_or_focus`].
pub fn toggle_with_blur_consume(app: &AppHandle, position: Option<(i32, i32)>) {
    let consumed_blur_dismissal = {
        let st = app.state::<Mutex<AppState>>();
        st.lock()
            .unwrap()
            .take_recent_blur_dismissal(Instant::now(), BLUR_DISMISS_CLICK_WINDOW)
    };

    if consumed_blur_dismissal {
        return;
    }

    if is_open(app) {
        // Tray-toggle is fire-and-forget; a hide error leaves the window
        // closed from the user's perspective and is non-fatal.
        let _hide = hide(app);
    } else {
        // Tray-toggle is fire-and-forget; open_or_focus surfaces its own
        // errors via tracing, so the toggle call site discards the result.
        // Both callers (tray left-click, global hotkey) are user actions.
        let _open = open_or_focus(app, position, Activation::UserAction);
    }
}

/// Hide (never close) the flyout window. Hiding — rather than closing —
/// keeps the window's WebView2 instance alive across opens, matching
/// `settings_window::dismiss`'s rationale: closing risks Tauri's
/// process/window lifecycle treating it as an app-relevant close.
pub fn hide(app: &AppHandle) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(FLYOUT_LABEL) {
        let state = app
            .try_state::<Mutex<AppState>>()
            .ok_or_else(|| "app state unavailable".to_string())?;
        state
            .lock()
            .map_err(|e| e.to_string())?
            .clear_flyout_reveal();
        window.hide().map_err(|e| e.to_string())?;
        let _ = app.emit_to(FLYOUT_LABEL, crate::events::TRAY_PANEL_HIDDEN, ());
    }
    Ok(())
}

fn mark_shown(app: &AppHandle) {
    if let Some(st) = app.try_state::<Mutex<AppState>>()
        && let Ok(mut guard) = st.lock()
    {
        guard.mark_tray_panel_shown(Instant::now());
    }
}

/// Handle a `WindowEvent` targeting the flyout window. Returns `true` when
/// the event was for the flyout (and was handled), `false` otherwise so the
/// caller (`main.rs`'s single `on_window_event` dispatcher) can fall through
/// to its own `main`-window-only handling.
///
/// Ports the same four-guard chain `main.rs` applies to the old shared
/// window's `Focused(false)` (proof-mode suppression / startup grace /
/// recently-shown 500ms grace / gesture blur guard) so every previously
/// shipped anti-flicker behavior survives the window split.
pub fn handle_window_event(window: &tauri::Window, event: &tauri::WindowEvent) -> bool {
    if window.label() != FLYOUT_LABEL {
        return false;
    }

    let app = window.app_handle();

    match event {
        tauri::WindowEvent::Focused(false) => {
            let settings = Settings::load();
            if !should_dismiss_on_blur(&settings, is_placed(&settings)) {
                // Keep the opt-in flyout visible when focus moves elsewhere;
                // reapplying the native state also repairs any transient z-order
                // change caused by the focus transition. A placed panel without
                // Always on top stacks like any window.
                if settings.tray_panel_always_on_top {
                    let _ = window.set_always_on_top(true);
                }
                return true;
            }
            if crate::proof_harness::is_proof_mode(app) || KEEP_OPEN_ON_BLUR.load(Ordering::Relaxed)
            {
                return true;
            }
            // Movable panel: a press on the panel starts a native move, which
            // blurs the WebView before the drag begins.
            if settings.tray_panel_movable
                && super::flyout_placement::pointer_pressed_inside(window)
            {
                return true;
            }
            let Some(st) = app.try_state::<Mutex<AppState>>() else {
                return true;
            };
            {
                let guard = st.lock().unwrap();
                if guard.was_tray_panel_recently_shown(Instant::now(), RECENTLY_SHOWN_GRACE) {
                    return true;
                }
                if guard.is_gesture_blur_guard_active(Instant::now()) {
                    return true;
                }
            }
            if hide(app).is_ok() {
                st.lock().unwrap().mark_blur_dismissed(Instant::now());
            }
            true
        }
        tauri::WindowEvent::Focused(true) => {
            if let Some(st) = app.try_state::<Mutex<AppState>>() {
                st.lock()
                    .unwrap()
                    .clear_gesture_guard_on_refocus(Instant::now());
            }
            true
        }
        tauri::WindowEvent::ScaleFactorChanged { .. } => {
            // The window is rescaled right after this event; clamp on that
            // `Resized`, when the new size is in place.
            RECLAMP_AFTER_RESCALE.store(true, Ordering::Relaxed);
            true
        }
        tauri::WindowEvent::Resized(_) => {
            // Landing on a monitor with another DPI rescales a placed flyout
            // after it was clamped at the old size, which can push it past the
            // work area. Not while the user is still dragging it.
            if RECLAMP_AFTER_RESCALE.swap(false, Ordering::Relaxed)
                && is_placed(&Settings::load())
                && !super::flyout_placement::user_move_in_progress()
            {
                // Best-effort; a failure leaves the panel where Windows put it.
                let _reclamp = reanchor(app);
            }
            true
        }
        tauri::WindowEvent::CloseRequested { api, .. } => {
            // Hide-not-close on a native close request (Alt+F4-equivalent from
            // a screen reader): the flyout survives so it can be reopened without
            // rebuilding the WebView2 instance. A hide failure is non-fatal and
            // the window stays for reuse.
            api.prevent_close();
            let _hide_on_close = hide(app);
            true
        }
        _ => true,
    }
}

pub fn reanchor(app: &AppHandle) -> Result<(), String> {
    use crate::window_positioner::{PanelSize, Rect};

    let window = app
        .get_webview_window(FLYOUT_LABEL)
        .ok_or_else(|| "flyout window unavailable".to_string())?;

    // Never move the window out from under the user's drag; the loop's end
    // records where it landed.
    if super::flyout_placement::user_move_in_progress() {
        return Ok(());
    }

    // A flyout the user dragged elsewhere stays there; only its on-screen
    // clamp follows the current size.
    if Settings::load().tray_panel_movable
        && let Some((x, y)) = super::flyout_placement::placed_position(&window)
    {
        // Best-effort, like the anchored set_position below.
        let _set_placed = window.set_position(PhysicalPosition::new(x, y));
        return Ok(());
    }

    let scale = window.scale_factor().unwrap_or(1.0).max(1.0);

    let outer = window.outer_size().map_err(|e| e.to_string())?;
    let panel_size = PanelSize {
        // Rounded logical px fit u32 by design (whole physical px / scale).
        width: (outer.width as f64 / scale).round() as u32,
        height: (outer.height as f64 / scale).round() as u32,
    };

    if let Some((x, y)) = proof_origin_position(
        &window,
        (f64::from(panel_size.width), f64::from(panel_size.height)),
    ) {
        let _set_position = window.set_position(tauri::PhysicalPosition::new(x, y));
        return Ok(());
    }

    let (anchor, cursor) = app
        .try_state::<Mutex<AppState>>()
        .and_then(|state| {
            let state = state.lock().ok()?;
            Some((state.tray_anchor, state.flyout_cursor_anchor))
        })
        .unwrap_or_default();
    let monitors = window.available_monitors().unwrap_or_default();
    let monitor = cursor
        .and_then(|(x, y)| app.monitor_from_point(x, y).ok().flatten())
        .or_else(|| {
            anchor
                .and_then(|anchor| crate::shell::geometry::monitor_for_anchor(&monitors, anchor))
                .cloned()
        })
        .or_else(|| window.current_monitor().ok().flatten())
        .or_else(|| window.primary_monitor().ok().flatten())
        .ok_or_else(|| "no monitor".to_string())?;

    let work_area = crate::shell::geometry::monitor_work_area_rect(&monitor);
    // The target monitor can differ from the window's previous monitor.
    let scale = monitor.scale_factor().max(1.0);
    let monitor_bounds = Rect::new(
        monitor.position().x,
        monitor.position().y,
        monitor.size().width,
        monitor.size().height,
    );

    let (x, y) = {
        if let Some(cursor) = cursor {
            crate::window_positioner::calculate_cursor_position(
                cursor,
                &work_area,
                &panel_size,
                scale,
            )
        } else if let Some(a) = anchor {
            crate::window_positioner::calculate_panel_position(
                &Rect::new(a.x, a.y, a.width, a.height),
                &monitor_bounds,
                &work_area,
                &panel_size,
                scale,
            )
        } else {
            // No real click anchor yet: infer one from the taskbar side
            // (handles left/right/top-docked taskbars, not just bottom-right).
            crate::shell::inferred_tray_panel_position_for_monitor_size(&monitor, &panel_size)
        }
    };

    // Pass physical coordinates directly — tao converts PhysicalPosition to
    // OS logical internally by dividing by the window's scale factor.
    let pos = tauri::PhysicalPosition::new(x, y);
    tracing::debug!(
        "flyout_window::reanchor: panel={}x{} => ({},{})",
        panel_size.width,
        panel_size.height,
        pos.x,
        pos.y
    );
    // Best-effort re-anchor after resize; the position result is non-fatal
    // and the next geometry event re-anchors again.
    let _set_position = window.set_position(pos);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flyout_label_is_stable() {
        assert_eq!(FLYOUT_LABEL, "flyout");
    }

    #[test]
    fn panel_fill_matches_the_css_panel_background() {
        let css = include_str!("../../../src/styles/tray-panel.css");
        let tauri::utils::config::Color(r, g, b, a) = PANEL_FILL;
        assert_eq!(a, 0xFF);
        assert!(css.contains(&format!("--mac-panel-bg: #{r:02x}{g:02x}{b:02x};")));
    }

    #[test]
    fn the_dark_panel_fill_matches_the_settings_and_dark_panel_background() {
        let tokens = include_str!("../../../src/styles/tokens-and-forms.css");
        let dark_css = include_str!("../../../src/surfaces/tray-card-dark.css");
        let tauri::utils::config::Color(r, g, b, a) = panel_fill(true);
        assert_eq!(a, 0xFF);
        let hex = format!("#{r:02x}{g:02x}{b:02x}");
        assert!(tokens.contains(&format!("--app-bg: {hex};")));
        assert!(dark_css.contains(&format!("--mac-panel-bg: {hex};")));
        assert_eq!(panel_fill(false), PANEL_FILL);
    }

    #[test]
    fn the_panel_theme_reads_windows_only_under_automatic() {
        let unread = || -> bool { panic!("Windows read for an explicit theme") };
        assert!(panel_is_dark(ThemePreference::Dark, unread));
        assert!(!panel_is_dark(ThemePreference::Light, unread));
        assert!(panel_is_dark(ThemePreference::Auto, || true));
        assert!(!panel_is_dark(ThemePreference::Auto, || false));
    }

    /// Records the steps of a show, and can fail the theme step.
    struct Recorder {
        steps: std::cell::RefCell<Vec<String>>,
        theme_fails: bool,
    }

    impl Recorder {
        fn new(theme_fails: bool) -> Self {
            Self {
                steps: std::cell::RefCell::new(Vec::new()),
                theme_fails,
            }
        }
    }

    impl ThemedShow for Recorder {
        fn apply_theme(&self, dark: bool) -> Result<(), String> {
            self.steps.borrow_mut().push(format!("theme dark={dark}"));
            if self.theme_fails {
                Err("no handle".into())
            } else {
                Ok(())
            }
        }

        fn show(&self) -> Result<(), String> {
            self.steps.borrow_mut().push("show".into());
            Ok(())
        }
    }

    #[test]
    fn the_native_theme_is_applied_before_the_panel_is_shown() {
        let window = Recorder::new(false);
        show_themed(&window, true).unwrap();
        assert_eq!(*window.steps.borrow(), ["theme dark=true", "show"]);
    }

    #[test]
    fn a_failed_theme_step_still_shows_the_panel() {
        let window = Recorder::new(true);
        show_themed(&window, false).unwrap();
        assert_eq!(*window.steps.borrow(), ["theme dark=false", "show"]);
    }

    #[test]
    fn tray_panel_window_properties_still_the_single_source_for_flyout_shape() {
        let props = SurfaceMode::TrayPanel.window_properties();
        assert_eq!(props.width, 310.0);
        assert_eq!(props.height, 776.0);
        assert_eq!(props.min_width, None);
        assert_eq!(props.min_height, None);
        assert!(!props.resizable);
        assert!(!props.always_on_top);
        assert!(props.skip_taskbar);
        assert!(!props.decorations);
    }

    #[test]
    fn first_hidden_build_does_not_start_show_grace() {
        assert!(show_grace_starts_now(false));
        assert!(!show_grace_starts_now(true));
    }

    #[test]
    fn a_stored_spot_only_counts_while_movable_panel_is_on() {
        // Whatever the geometry file holds, the default setting keeps the
        // panel next to the tray.
        assert!(!is_placed(&Settings::default()));
    }

    #[test]
    fn tray_panel_blur_dismissal_is_disabled_only_when_opted_in() {
        assert!(should_dismiss_on_blur(&Settings::default(), false));
        assert!(!should_dismiss_on_blur(
            &Settings {
                tray_panel_always_on_top: true,
                ..Settings::default()
            },
            false
        ));
    }

    #[test]
    fn a_panel_the_user_moved_away_from_the_tray_stays_open_on_blur() {
        assert!(!should_dismiss_on_blur(&Settings::default(), true));
    }
}
