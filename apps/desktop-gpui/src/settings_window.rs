//! The Settings window: the Tauri shell's decoration-less 880x620 Settings
//! (Settings.tsx, SettingsSidebar.tsx, tabs/GeneralTab.tsx) drawn with GPUI.
//! Sizes and colors are the dark values measured over CDP from the Tauri
//! proof build (.proof/screens/settings-general-*.json). The General tab is
//! ported; every other pane names itself and says it isn't ported yet.
//! GPUI 0.3 has no select, toggle or text field, so they are built here.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use codexbar::core::{ProviderId, RefreshInteraction};
use codexbar::currency::CURRENCIES;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};
use codexbar::providers::providers_with_changed_inputs;
use codexbar::settings::{
    Language, LowPowerModePreference, PreferencesDocument, Settings, ThemePreference,
    normalize_provider_order,
};
use codexbar::status::status_source;
use gpui::{
    AnyElement, App, Bounds, Context, Div, FocusHandle, FontWeight, Global, Hsla, KeyDownEvent,
    MouseButton, MouseMoveEvent, NavigationDirection, PathPromptOptions, Role, ScrollHandle,
    SharedString, Stateful, Toggled, Window, WindowBounds, WindowControlArea, WindowHandle,
    WindowKind, WindowOptions, anchored, deferred, div, img, point, prelude::*, px, rgb, size, svg,
};

use crate::press::{Press, cover_if, disabled_if};
use crate::{FONT, KeyboardFocus, status_poller, white};

pub(crate) const WIN_W: f32 = 880.0;
pub(crate) const WIN_H: f32 = 620.0;
const TITLE_H: f32 = 32.0;
const SIDEBAR_W: f32 = 240.0;
const CONTENT_W: f32 = 541.0;
const CONTENT_LEFT: f32 = 44.0;
const MENU_BG: u32 = 0x2c2c2e;
mod about_pane;
pub(crate) use about_pane::app_version;
pub(crate) use about_pane::updater::{install_ready_on_quit, launch_check_blocking};
pub(crate) mod advanced_pane;
mod hooks_pane;
mod menu_bar_pane;
mod menu_pane;
mod notifications_pane;
pub(crate) mod providers_pane;
mod switcher_dialog;
mod usage_pane;

const SELECT_CLOSE_GRACE: Duration = Duration::from_millis(400);

/// With `CODEXBAR_PAINT_TRACE` set, prints the time since `lap` for one first-paint step
/// and restarts `lap`. Off by default.
pub(crate) fn paint_trace(step: &str, lap: &mut Instant) {
    if std::env::var_os("CODEXBAR_PAINT_TRACE").is_some() {
        eprintln!(
            "paint-trace: {step}: {:.1} ms",
            lap.elapsed().as_secs_f64() * 1000.0
        );
    }
    *lap = Instant::now();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    General,
    UsageSpend,
    Notifications,
    MenuBar,
    Menu,
    Advanced,
    Hooks,
    About,
    Providers,
}

/// SettingsSidebar PANES order.
const SIDEBAR_PANES: [Pane; 8] = [
    Pane::General,
    Pane::UsageSpend,
    Pane::Notifications,
    Pane::MenuBar,
    Pane::Menu,
    Pane::Advanced,
    Pane::Hooks,
    Pane::About,
];

impl Pane {
    /// surface_target.rs tab ids; unknown ids fall back to General.
    pub fn from_id(id: &str) -> Self {
        match id {
            "usageSpend" => Pane::UsageSpend,
            "notifications" => Pane::Notifications,
            "menuBar" => Pane::MenuBar,
            "menu" => Pane::Menu,
            "advanced" => Pane::Advanced,
            "hooks" => Pane::Hooks,
            "about" => Pane::About,
            "providers" => Pane::Providers,
            _ => Pane::General,
        }
    }

    fn key(self) -> K {
        match self {
            Pane::General => K::TabGeneral,
            Pane::UsageSpend => K::TabUsageSpend,
            Pane::Notifications => K::TabNotifications,
            Pane::MenuBar => K::TabMenuBar,
            Pane::Menu => K::TabMenu,
            Pane::Advanced => K::TabAdvanced,
            Pane::Hooks => K::TabHooks,
            Pane::About => K::TabAbout,
            Pane::Providers => K::TabProviders,
        }
    }

    fn chip(self) -> u32 {
        match self {
            Pane::General => 0x8e8e93,
            Pane::UsageSpend => 0x30d158,
            Pane::Notifications => 0xff453a,
            Pane::MenuBar => 0x0a84ff,
            Pane::Menu => 0x40c8e0,
            Pane::Advanced => 0xbf5af2,
            Pane::Hooks => 0xff9f0a,
            Pane::About | Pane::Providers => 0x8e8e93,
        }
    }

    fn glyph(self) -> Option<&'static str> {
        Some(match self {
            Pane::General => "icons/pane-general.svg",
            Pane::UsageSpend => "icons/pane-usageSpend.svg",
            Pane::Notifications => "icons/pane-notifications.svg",
            Pane::MenuBar => "icons/pane-menuBar.svg",
            Pane::Menu => "icons/pane-menu.svg",
            Pane::Advanced => "icons/pane-advanced.svg",
            Pane::Hooks => "icons/pane-hooks.svg",
            Pane::About | Pane::Providers => return None,
        })
    }
}

#[derive(Clone, PartialEq, Debug)]
pub(crate) struct Nav {
    pub(crate) pane: Pane,
    pub(crate) provider: Option<String>,
}

#[derive(Default)]
struct Open {
    handle: Option<WindowHandle<SettingsView>>,
    opening: bool,
    /// The window has drawn its first frame, so showing it costs no paint.
    drawn: bool,
    /// `open` asked for this pane before the window could be shown.
    show_pending: Option<Pane>,
    /// `prewarm` ran: keep a hidden window ready, and build a new one after a close.
    keep_warm: bool,
    /// A pane the first frame showed the window for, before the handle was known.
    nav_after_open: Option<Pane>,
}
impl Global for Open {}

/// Focus the open Settings window on `pane`, or open it.
pub fn open(pane: Pane, cx: &mut App) {
    crate::launch_mark("settings open asked");
    let open = cx.default_global::<Open>();
    let (handle, drawn) = (open.handle, open.drawn);
    if let Some(handle) = handle {
        let shown = handle.update(cx, |view, window, cx| {
            view.navigate(
                Nav {
                    pane,
                    provider: None,
                },
                cx,
            );
            if drawn {
                show(window);
            }
        });
        match shown {
            Ok(()) if drawn => return,
            Ok(()) => {
                cx.default_global::<Open>().show_pending = Some(pane);
                return;
            }
            Err(_) => *cx.default_global::<Open>() = Open::default(),
        }
    }
    cx.default_global::<Open>().show_pending = Some(pane);
    build(pane, cx);
}

/// Builds Settings hidden and draws its first frame, so a later `open` only
/// shows it. Also rebuilds it after each close.
pub fn prewarm(cx: &mut App) {
    let open = cx.default_global::<Open>();
    open.keep_warm = true;
    if open.handle.is_none() {
        build(Pane::General, cx);
    }
}

fn show(window: &mut Window) {
    window.activate_window();
    crate::launch_mark("settings shown");
}

/// Opens the Settings window hidden; it is shown after its first frame when
/// `open` asked for it.
fn build(pane: Pane, cx: &mut App) {
    if std::mem::replace(&mut cx.default_global::<Open>().opening, true) {
        return;
    }
    let size = size(px(WIN_W), px(WIN_H));
    let bounds = match crate::proof_origin() {
        Some(origin) => Bounds::new(origin, size),
        None => Bounds::centered(None, size, cx),
    };
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::Normal,
            is_resizable: true,
            is_minimizable: true,
            window_min_size: Some(gpui::size(px(800.0), px(540.0))),
            show: false,
            ..Default::default()
        },
        move |window, cx| {
            window.set_window_title("CodexBar Settings");
            window.on_next_frame(move |window, cx| {
                let open = cx.default_global::<Open>();
                open.drawn = true;
                if let Some(wanted) = open.show_pending.take() {
                    if open.handle.is_none() {
                        open.nav_after_open = Some(wanted);
                    }
                    show(window);
                }
            });
            cx.new(|cx| SettingsView::new(pane, window, cx))
        },
    );
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let open = cx.default_global::<Open>();
            open.opening = false;
            match opened {
                Ok(handle) => {
                    open.handle = Some(handle);
                    let drawn = open.drawn;
                    let pending = if drawn {
                        open.show_pending.take()
                    } else {
                        open.show_pending
                    };
                    let target = open.nav_after_open.take().or(pending);
                    if let Some(target) = target.filter(|p| *p != pane) {
                        handle
                            .update(cx, |view, _, cx| {
                                view.navigate(
                                    Nav {
                                        pane: target,
                                        provider: None,
                                    },
                                    cx,
                                )
                            })
                            .ok();
                    }
                    if drawn && pending.is_some() {
                        handle.update(cx, |_, window, _| show(window)).ok();
                    }
                }
                Err(e) => eprintln!("settings: {e:#}"),
            }
        })
    })
    .detach();
}

/// After a close, build the next hidden window once the app is idle again.
fn rewarm_after_close(cx: &mut App) {
    let keep_warm = cx.default_global::<Open>().keep_warm;
    *cx.default_global::<Open>() = Open {
        keep_warm,
        ..Open::default()
    };
    if keep_warm {
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            cx.update(|cx| {
                if cx.default_global::<Open>().handle.is_none() {
                    prewarm(cx);
                }
            });
        })
        .detach();
    }
}

struct Drag {
    content: bool,
    start_y: f32,
    start_offset: f32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Popup {
    Select(&'static str),
    Filter,
}

type Pick = fn(&mut SettingsView, &str, &mut Context<SettingsView>);
type Flip = fn(&mut SettingsView, bool, &mut Context<SettingsView>);

pub struct SettingsView {
    pal: crate::theme::Palette,
    pub(crate) settings: Settings,
    pub(crate) nav: Nav,
    pub(crate) back: Vec<Nav>,
    pub(crate) forward: Vec<Nav>,
    search: String,
    search_focus: FocusHandle,
    /// Focused on open so key events (Tab) have a path; not itself a tab stop.
    root_focus: FocusHandle,
    spend_search_focus: FocusHandle,
    popup: Option<Popup>,
    /// The popup the last outside click closed, so the click on its own
    /// button doesn't reopen it.
    closed: Option<(Popup, Instant)>,
    recording: bool,
    chip_focus: FocusHandle,
    shortcut_error: Option<String>,
    /// The last failed save; shown as a banner until a save succeeds.
    save_error: Option<String>,
    transfer: Option<Result<String, String>>,
    switcher_sheet: bool,
    sidebar_scroll: ScrollHandle,
    content_scroll: ScrollHandle,
    drag: Option<Drag>,
    /// Provider order before the last sort or restore (Undo).
    undo_order: Option<(Vec<String>, bool)>,
    spend: usage_pane::SpendState,
    // Pane state the parallel port fills in.
    #[allow(dead_code)]
    notifications: notifications_pane::NotificationsState,
    #[allow(dead_code)]
    menu_bar: menu_bar_pane::MenuBarState,
    #[allow(dead_code)]
    menu: menu_pane::MenuState,
    #[allow(dead_code)]
    advanced: advanced_pane::AdvancedState,
    #[allow(dead_code)]
    hooks: hooks_pane::HooksState,
    #[allow(dead_code)]
    about: about_pane::AboutState,
    #[allow(dead_code)]
    providers: providers_pane::ProvidersState,
}

/// Lowercase with Latin accents folded, so "Gemini" matches "gémini".
fn fold(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' | 'ạ' | 'ả' | 'ấ' | 'ầ' | 'ẩ'
            | 'ẫ' | 'ậ' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' => 'a',
            'ç' | 'ć' | 'č' => 'c',
            'đ' | 'ď' => 'd',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ę' | 'ě' | 'ẹ' | 'ẻ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ'
            | 'ệ' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'ị' | 'ỉ' | 'ĩ' => 'i',
            'ñ' | 'ń' | 'ň' => 'n',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ơ' | 'ọ' | 'ỏ' | 'ố' | 'ồ' | 'ổ' | 'ỗ'
            | 'ộ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' => 'o',
            'ś' | 'š' => 's',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ư' | 'ụ' | 'ủ' | 'ũ' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự' => {
                'u'
            }
            'ý' | 'ÿ' | 'ỳ' | 'ỵ' | 'ỷ' | 'ỹ' => 'y',
            'ź' | 'ż' | 'ž' => 'z',
            other => other,
        })
        .collect()
}

/// filterProvidersByQuery: every query word must appear in one of `hay`.
fn matches(query: &str, hay: &[&str]) -> bool {
    let hay: Vec<String> = hay.iter().map(|h| fold(h)).collect();
    fold(query)
        .split_whitespace()
        .all(|word| hay.iter().any(|h| h.contains(word)))
}

/// One sidebar provider row.
struct SidebarProvider {
    id: String,
    name: &'static str,
    enabled: bool,
}

/// The provider list in sidebar order: saved order, or enabled first then
/// by name when sorted alphabetically; optionally only enabled ones.
fn sidebar_providers(s: &Settings) -> Vec<SidebarProvider> {
    let mut rows: Vec<SidebarProvider> = normalize_provider_order(&s.provider_order)
        .into_iter()
        .filter_map(|id| {
            let pid = ProviderId::from_cli_name(&id)?;
            Some(SidebarProvider {
                enabled: s.enabled_providers.contains(&id),
                name: pid.display_name(),
                id,
            })
        })
        .collect();
    if s.providers_sorted_alphabetically {
        rows.sort_by(|a, b| {
            b.enabled
                .cmp(&a.enabled)
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                .then_with(|| a.id.cmp(&b.id))
        });
    }
    if s.providers_enabled_only {
        rows.retain(|p| p.enabled);
    }
    rows
}

/// Restore-default merges the listed order into the current full order, keeping hidden providers' slots.
fn restore_default_order(current: &[String], listed: &[String]) -> Vec<String> {
    codexbar::settings::merge_visible_provider_order(current, listed)
        .unwrap_or_else(|| current.to_vec())
}

fn default_order() -> Vec<String> {
    normalize_provider_order(&[])
}

/// ShortcutCapture composeAccelerator from a GPUI keystroke.
fn compose(ev: &KeyDownEvent) -> Option<String> {
    let k = &ev.keystroke;
    let m = k.modifiers;
    let mut parts = Vec::new();
    if m.control {
        parts.push("Ctrl".to_string());
    }
    if m.shift {
        parts.push("Shift".to_string());
    }
    if m.alt {
        parts.push("Alt".to_string());
    }
    if m.platform {
        parts.push("Super".to_string());
    }
    if parts.is_empty() {
        return None;
    }
    let key = k.key.as_str();
    let named = match key {
        "space" => "Space".to_string(),
        "enter" => "Enter".to_string(),
        "tab" => "Tab".to_string(),
        _ if key.len() == 1 && key.chars().all(|c| c.is_ascii_alphanumeric()) => {
            key.to_ascii_uppercase()
        }
        _ if key.starts_with('f')
            && key[1..].parse::<u8>().is_ok_and(|n| (1..=12).contains(&n)) =>
        {
            key.to_ascii_uppercase()
        }
        _ => return None,
    };
    parts.push(named);
    Some(parts.join("+"))
}

/// Battery Saver on (Windows 10+ SYSTEM_POWER_STATUS flag 0x01), as the
/// Tauri auto_refresh does; false when unknown.
pub fn battery_saver_on() -> bool {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemPowerStatus {
            ac_line_status: u8,
            battery_flag: u8,
            battery_life_percent: u8,
            system_status_flag: u8,
            battery_life_time: u32,
            battery_full_life_time: u32,
        }
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetSystemPowerStatus(status: *mut SystemPowerStatus) -> i32;
        }
        let mut status = SystemPowerStatus {
            ac_line_status: 255,
            battery_flag: 255,
            battery_life_percent: 255,
            system_status_flag: 0,
            battery_life_time: 0,
            battery_full_life_time: 0,
        };
        // SAFETY: GetSystemPowerStatus writes one SYSTEM_POWER_STATUS.
        let ok = unsafe { GetSystemPowerStatus(&mut status) } != 0;
        ok && status.system_status_flag & 0x01 != 0
    }
    #[cfg(not(windows))]
    false
}

/// auto_refresh resolve_refresh_interval: None is manual. Adaptive uses its
/// 5-minute base (the adaptive activity signals aren't ported). Low Power
/// floors automatic intervals to 30 minutes.
pub fn refresh_interval(s: &Settings) -> Option<Duration> {
    let requested = if s.adaptive_refresh {
        Duration::from_secs(300)
    } else if s.refresh_interval_secs == 0 {
        return None;
    } else {
        Duration::from_secs(s.refresh_interval_secs)
    };
    let low_power = s.low_power_mode_preference.resolve(battery_saver_on());
    Some(if low_power {
        requested.max(Duration::from_secs(30 * 60))
    } else {
        requested
    })
}

/// True for Ctrl+F with no other modifier, the Settings search shortcut.
fn focus_search_keystroke(k: &gpui::Keystroke) -> bool {
    k.key.eq_ignore_ascii_case("f")
        && k.modifiers.control
        && !k.modifiers.platform
        && !k.modifiers.alt
        && !k.modifiers.shift
}

/// True when Ctrl+F should move focus to the sidebar search box.
fn focus_search_shortcut(k: &gpui::Keystroke, text_field_focused: bool) -> bool {
    !text_field_focused && focus_search_keystroke(k)
}

/// True when the focused element's key context names a shared text input.
fn context_is_text_field(stack: &[gpui::KeyContext]) -> bool {
    stack.iter().any(|context| {
        context
            .primary()
            .is_some_and(|entry| entry.key.as_ref() == "TextInput")
    })
}

impl SettingsView {
    pub(crate) fn new(pane: Pane, window: &mut Window, cx: &mut Context<Self>) -> Self {
        crate::launch_mark("settings view new");
        cx.observe(&crate::store(cx), |this, _, cx| {
            this.pick_up_error_report_answer();
            this.schedule_spend_reload(cx);
            cx.notify();
        })
        .detach();
        cx.observe_window_appearance(window, |_, _, cx| cx.notify())
            .detach();
        cx.on_release(|_, cx| rewarm_after_close(cx)).detach();
        let search_focus = cx.focus_handle();
        // Key events start at the focused node, so Tab needs something focused on open.
        // The root is not a tab stop, so the first Tab lands on the first control.
        let root_focus = cx.focus_handle();
        window.focus(&root_focus, cx);
        let mut lap = Instant::now();
        let settings = Settings::load();
        paint_trace("Settings::load", &mut lap);
        let notifications = notifications_pane::NotificationsState::new(cx);
        paint_trace("notifications state", &mut lap);
        let menu_bar = menu_bar_pane::MenuBarState::new(cx);
        paint_trace("menu bar state", &mut lap);
        let menu = menu_pane::MenuState::new(cx);
        paint_trace("menu state", &mut lap);
        let advanced = advanced_pane::AdvancedState::new(cx);
        paint_trace("advanced state", &mut lap);
        let hooks = hooks_pane::HooksState::new(cx);
        paint_trace("hooks state", &mut lap);
        let about = about_pane::AboutState::new(cx);
        paint_trace("about state", &mut lap);
        let providers = providers_pane::ProvidersState::new(cx);
        paint_trace("providers state (load_providers)", &mut lap);
        Self {
            pal: crate::theme::DARK,
            settings,
            nav: Nav {
                pane,
                provider: None,
            },
            back: Vec::new(),
            forward: Vec::new(),
            search: String::new(),
            search_focus,
            root_focus,
            spend_search_focus: cx.focus_handle(),
            popup: None,
            closed: None,
            recording: false,
            chip_focus: cx.focus_handle(),
            shortcut_error: None,
            save_error: None,
            transfer: None,
            switcher_sheet: false,
            sidebar_scroll: ScrollHandle::new(),
            content_scroll: ScrollHandle::new(),
            drag: None,
            undo_order: None,
            spend: usage_pane::SpendState::default(),
            notifications,
            menu_bar,
            menu,
            advanced,
            hooks,
            about,
            providers,
        }
    }

    fn lang(&self) -> Language {
        self.settings.ui_language
    }

    fn t(&self, key: K) -> SharedString {
        get_text(self.lang(), key).into()
    }

    /// True while focus is in a text field, where Ctrl+F belongs to the editor.
    fn text_field_focused(&self, window: &Window) -> bool {
        self.search_focus.is_focused(window)
            || self.spend_search_focus.is_focused(window)
            || self.menu.custom_focus.is_focused(window)
            || self.menu.ssh_focus.is_focused(window)
            || context_is_text_field(&window.context_stack())
    }

    /// Load, change, save, then let the tray, flyout, float bar, stay awake
    /// and provider data follow.
    pub(crate) fn update(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Settings)) {
        self.update_with(cx, Settings::save, change);
    }

    /// The flyout's question can be answered while this window is open. After a
    /// failed save this window may hold an answer that never reached the file.
    fn pick_up_error_report_answer(&mut self) {
        if self.save_error.is_some() || crate::error_report_prompt::should_ask(&self.settings) {
            let saved = Settings::load();
            self.settings.error_reporting_enabled = saved.error_reporting_enabled;
            self.settings.error_reporting_prompted = saved.error_reporting_prompted;
        }
    }

    /// Saves the error-reporting choice, which only this save path may change.
    pub(crate) fn set_error_reporting(&mut self, on: bool, cx: &mut Context<Self>) {
        self.update_with(cx, Settings::save_with_error_reporting_choice, |s| {
            s.error_reporting_enabled = on;
            // Answers the flyout's one-time question too.
            s.error_reporting_prompted = true;
        });
    }

    pub(crate) fn update_with(
        &mut self,
        cx: &mut Context<Self>,
        save: fn(&Settings) -> gpui::Result<()>,
        change: impl FnOnce(&mut Settings),
    ) {
        let write_guard = Settings::lock_writes();
        let mut s = Settings::load();
        let before = s.clone();
        change(&mut s);
        let saved = save(&s);
        drop(write_guard);
        let saved_ok = saved.is_ok();
        match saved {
            Ok(()) => self.save_error = None,
            Err(e) => {
                // TODO: switch to tracing::warn once desktop-gpui depends on tracing.
                eprintln!("settings: save: {e:#}");
                self.save_error = Some(format!("{e:#}"));
            }
        }
        let follow_ups = save_follow_ups(&before, &s);
        if saved_ok {
            let changed = providers_with_changed_inputs(&before, &s);
            if !changed.is_empty() {
                // Turning a provider on or off in the same save makes it a user action.
                let interaction = if follow_ups.refresh_providers {
                    RefreshInteraction::UserInitiated
                } else {
                    RefreshInteraction::Background
                };
                crate::credentials_changed_many(cx, &changed, interaction);
            }
        }
        if s.preferred_currency_code != before.preferred_currency_code {
            crate::currency_rates::refresh_if_stale(cx, &s.preferred_currency_code);
        }
        self.settings = s;
        if let Some(enabled) = follow_ups.stay_awake {
            crate::stay_awake::settings_changed(enabled);
        }
        match follow_ups.float_bar {
            Some(true) => crate::floatbar::open(cx),
            Some(false) => crate::floatbar::close(cx),
            None => {}
        }
        if follow_ups.refresh_providers {
            crate::refresh_all(cx);
        }
        crate::tray::sync(cx);
        crate::settings_changed(cx);
        cx.notify();
    }

    /// One-line error banner for the last failed save, at the top of the pane.
    fn save_error_banner(&self) -> Option<AnyElement> {
        let pal = self.pal;
        self.save_error.as_ref().map(|error| {
            div()
                .mb(px(12.0))
                .text_size(px(12.0))
                .line_height(px(16.8))
                .text_color(rgb(pal.error_row))
                .child(format!("{} {}", self.t(K::ErrorPrefix), error))
                .into_any_element()
        })
    }

    pub(crate) fn navigate(&mut self, nav: Nav, cx: &mut Context<Self>) {
        if nav != self.nav {
            self.back.push(std::mem::replace(&mut self.nav, nav));
            self.forward.clear();
            self.after_nav();
        }
        cx.notify();
    }

    pub(crate) fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(prev) = self.back.pop() {
            self.forward.push(std::mem::replace(&mut self.nav, prev));
            self.after_nav();
            cx.notify();
        }
    }

    pub(crate) fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(next) = self.forward.pop() {
            self.back.push(std::mem::replace(&mut self.nav, next));
            self.after_nav();
            cx.notify();
        }
    }

    fn after_nav(&mut self) {
        self.popup = None;
        self.recording = false;
        self.switcher_sheet = false;
        self.switcher_reset();
        self.content_scroll.set_offset(point(px(0.0), px(0.0)));
        // Reopening the pane rescans silently, like the Tauri tab's mount.
        self.spend.requested = false;
        self.spend.notice = None;
    }

    // ── Popups ────────────────────────────────────────────────────────
    fn toggle_popup(&mut self, popup: Popup, cx: &mut Context<Self>) {
        let just_closed = self
            .closed
            .take()
            .is_some_and(|(p, at)| p == popup && at.elapsed() < SELECT_CLOSE_GRACE);
        self.popup = if self.popup == Some(popup) || just_closed {
            None
        } else {
            Some(popup)
        };
        cx.notify();
    }

    fn close_popup(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.popup.take() {
            self.closed = Some((p, Instant::now()));
            cx.notify();
        }
    }

    fn popup_menu(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let pal = self.pal;
        div()
            .id("popup-menu")
            .occlude()
            .min_w(px(140.0))
            .max_h(px(320.0))
            .overflow_y_scroll()
            .bg(rgb(pal.menu_bg))
            .border_1()
            .border_color(pal.tint(0.12))
            .rounded(px(6.0))
            .p(px(4.0))
            .shadow_lg()
            .text_size(px(13.0))
            .text_color(rgb(pal.text))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close_popup(cx)))
    }

    fn menu_item(
        pal: crate::theme::Palette,
        id: SharedString,
        label: SharedString,
        checked: Option<bool>,
        enabled: bool,
    ) -> Stateful<Div> {
        let row = div()
            .id(id)
            .focus_ring(pal.accent)
            .role(Role::MenuItem)
            .aria_label(label.clone())
            .h(px(24.0))
            .px(px(8.0))
            .rounded(px(4.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .whitespace_nowrap()
            .children(checked.map(|on| {
                div().w(px(12.0)).children(on.then(|| {
                    svg()
                        .path("icons/menu-check.svg")
                        .size(px(12.0))
                        .text_color(rgb(pal.text))
                }))
            }))
            .child(label);
        if enabled {
            row.hover(|s| s.bg(rgb(pal.selection)))
        } else {
            row.text_color(pal.tint(0.3))
        }
    }

    /// A `select--menu`: transparent, as wide as its longest option, value
    /// right-aligned, a filled chevron; clicking opens an options menu.
    fn select(
        &self,
        id: &'static str,
        options: Vec<(String, SharedString)>,
        selected: &str,
        pick: Pick,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pal = self.pal;
        let current = options
            .iter()
            .find(|(v, _)| v == selected)
            .map(|(_, l)| l.clone())
            .unwrap_or_default();
        let open = self.popup == Some(Popup::Select(id));
        let sizers = div()
            .flex()
            .flex_col()
            .children(options.iter().map(|(_, l)| {
                div()
                    .h(px(0.0))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child(l.clone())
            }));
        let mut el = div()
            .id(id)
            .focus_ring(pal.accent)
            .role(Role::ComboBox)
            .aria_label(current.clone())
            .aria_expanded(open)
            .relative()
            .flex_none()
            .h(px(28.0))
            .pl(px(11.0))
            .pr(px(29.0))
            .rounded(px(5.0))
            .flex()
            .flex_col()
            .justify_center()
            .child(sizers)
            .child(
                div()
                    .absolute()
                    .right(px(28.0))
                    .top_0()
                    .bottom_0()
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .child(current),
            )
            .child(
                svg()
                    .path("icons/select-chevron.svg")
                    .absolute()
                    .right(px(10.0))
                    .top(px(11.0))
                    .w(px(10.0))
                    .h(px(6.0))
                    .text_color(rgb(pal.text_2)),
            )
            .on_press(cx.listener(move |this, _, _, cx| this.toggle_popup(Popup::Select(id), cx)));
        if open {
            let mut menu = self.popup_menu(cx);
            for (n, (value, label)) in options.into_iter().enumerate() {
                let on = value == selected;
                menu = menu.child(
                    Self::menu_item(pal, format!("{id}-opt-{n}").into(), label, Some(on), true)
                        .on_press(cx.listener(move |this, _, _, cx| {
                            this.popup = None;
                            pick(this, &value, cx);
                        })),
                );
            }
            el = el.child(
                div().absolute().top(px(30.0)).right_0().child(
                    deferred(
                        anchored()
                            .anchor(gpui::Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.0))
                            .child(menu),
                    )
                    .with_priority(1),
                ),
            );
        }
        el.into_any_element()
    }

    fn toggle(
        &self,
        id: &'static str,
        label: SharedString,
        on: bool,
        flip: Flip,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let pal = self.pal;
        let (track, knob): (Hsla, Hsla) = if on {
            (rgb(pal.accent).into(), rgb(0xffffff).into())
        } else {
            (pal.tint(0.16), rgb(pal.control).into())
        };
        div()
            .id(id)
            .focus_ring(pal.accent)
            .role(Role::Switch)
            .aria_label(label)
            .aria_toggled(if on { Toggled::True } else { Toggled::False })
            .flex_none()
            .relative()
            .w(px(32.0))
            .h(px(18.0))
            .rounded(px(9.0))
            .border_1()
            .border_color(track)
            .bg(track)
            .child(
                div()
                    .absolute()
                    .top(px(1.0))
                    .left(px(if on { 15.0 } else { 1.0 }))
                    .size(px(14.0))
                    .rounded_full()
                    .bg(knob),
            )
            .on_press(cx.listener(move |this, _, _, cx| flip(this, !on, cx)))
            .into_any_element()
    }

    /// `credential-btn`: padding 5 12, 0.78rem semibold, tinted.
    fn button_in(
        pal: crate::theme::Palette,
        id: &'static str,
        label: SharedString,
        primary: bool,
    ) -> Stateful<Div> {
        let b = div()
            .id(id)
            .focus_ring(pal.accent)
            .flex_none()
            .h(px(27.0))
            .px(px(12.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.0))
            .border_1()
            .text_size(px(12.48))
            .font_weight(FontWeight(600.0))
            .whitespace_nowrap()
            .role(Role::Button)
            .aria_label(label.clone())
            .child(label);
        if primary {
            b.text_color(rgb(pal.accent))
                .bg(gpui::rgba((pal.accent << 8) | 0x26))
                .border_color(gpui::rgba((pal.accent << 8) | 0x4d))
                .hover(|s| s.bg(gpui::rgba((pal.accent << 8) | 0x40)))
        } else {
            b.text_color(rgb(pal.text_2))
                .bg(pal.tint(0.06))
                .border_color(pal.tint(0.1))
                .hover(|s| {
                    s.bg(pal.tint(0.1))
                        .text_color(rgb(pal.text))
                        .border_color(pal.tint(0.18))
                })
        }
    }

    // ── Title bar ─────────────────────────────────────────────────────
    fn control(id: &'static str) -> Stateful<Div> {
        div()
            .id(id)
            .flex_none()
            .w(px(46.0))
            .h(px(TITLE_H))
            .flex()
            .items_center()
            .justify_center()
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let history = |id, icon, label: SharedString, enabled: bool| {
            let color: Hsla = if enabled {
                pal.tint(0.82)
            } else {
                pal.tint(0.3)
            };
            let el = Self::control(id)
                .focus_ring(pal.accent)
                .role(Role::Button)
                .aria_label(label)
                .child(svg().path(icon).size(px(12.0)).text_color(color));
            if enabled {
                el.hover(|s| s.bg(pal.tint(0.12)))
            } else {
                el
            }
        };
        div()
            .flex_none()
            .h(px(TITLE_H))
            .bg(rgb(pal.bg))
            .flex()
            .items_center()
            .child(
                history(
                    "nav-back",
                    "icons/nav-back.svg",
                    self.t(K::SettingsHistoryBack),
                    !self.back.is_empty(),
                )
                .on_press(cx.listener(|this, _, _, cx| this.go_back(cx))),
            )
            .child(
                history(
                    "nav-forward",
                    "icons/nav-forward.svg",
                    self.t(K::SettingsHistoryForward),
                    !self.forward.is_empty(),
                )
                .on_press(cx.listener(|this, _, _, cx| this.go_forward(cx))),
            )
            .child(
                div()
                    .id("title-drag")
                    .window_control_area(WindowControlArea::Drag)
                    .flex_1()
                    .h_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(650.0))
                    .child(self.t(self.nav.pane.key())),
            )
            .child(
                Self::control("win-min")
                    .focus_ring(pal.accent)
                    .role(Role::Button)
                    .aria_label(self.t(K::WindowMinimize))
                    .window_control_area(WindowControlArea::Min)
                    .hover(|s| s.bg(pal.tint(0.12)))
                    .child(
                        div()
                            .w(px(10.0))
                            .h(px(1.0))
                            .rounded(px(1.0))
                            .bg(pal.tint(0.82)),
                    )
                    .on_press(|_, window, _| window.minimize_window()),
            )
            .child(
                Self::control("win-close")
                    .focus_ring(pal.accent)
                    .role(Role::Button)
                    .aria_label(self.t(K::WindowClose))
                    .window_control_area(WindowControlArea::Close)
                    .hover(|s| s.bg(rgb(0xe81123)))
                    .child(
                        svg()
                            .path("icons/win-close.svg")
                            .size(px(12.0))
                            .text_color(pal.tint(0.82)),
                    )
                    .on_press(|_, window, _| window.remove_window()),
            )
    }

    // ── Sidebar ───────────────────────────────────────────────────────
    fn search_box(&self, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let focused = self.search_focus.is_focused(window);
        let text: SharedString = if self.search.is_empty() {
            self.t(K::SettingsSidebarSearch)
        } else {
            self.search.clone().into()
        };
        div()
            .id("sidebar-search")
            .role(Role::TextInput)
            .aria_label(self.t(K::SettingsSidebarSearch))
            .track_focus(&self.search_focus)
            .flex_1()
            .h(px(28.0))
            .rounded(px(6.0))
            .bg(gpui::rgba(0x00000033))
            .border_1()
            .border_color(if focused {
                rgb(pal.accent).into()
            } else {
                pal.tint(0.08)
            })
            .flex()
            .items_center()
            .pl(px(7.0))
            .pr(px(6.0))
            .gap(px(5.0))
            .child(
                svg()
                    .path("icons/search.svg")
                    .flex_none()
                    .size(px(12.0))
                    .text_color(rgb(pal.text_2)),
            )
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .flex()
                    .items_center()
                    .text_size(px(13.0))
                    .text_color(if self.search.is_empty() {
                        rgb(pal.text_2)
                    } else {
                        rgb(pal.text)
                    })
                    .child(text)
                    .when(focused, |d| {
                        d.child(div().ml(px(1.0)).w(px(1.0)).h(px(15.0)).bg(rgb(pal.text)))
                    }),
            )
            .when(!self.search.is_empty(), |d| {
                d.child(
                    div()
                        .id("search-clear")
                        .focus_ring(pal.accent)
                        .role(Role::Button)
                        .aria_label(self.t(K::ProviderSidebarClearSearch))
                        .flex_none()
                        .size(px(16.0))
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .hover(|s| s.bg(pal.tint(0.12)))
                        .child(
                            svg()
                                .path("icons/clear.svg")
                                .size(px(10.0))
                                .text_color(rgb(pal.text_2)),
                        )
                        .on_press(cx.listener(|this, _, _, cx| {
                            this.search.clear();
                            cx.notify();
                        })),
                )
            })
            .on_press(cx.listener(|this, _, window, cx| {
                window.focus(&this.search_focus, cx);
                cx.notify();
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                let k = &ev.keystroke;
                match k.key.as_str() {
                    "escape" => this.search.clear(),
                    "backspace" => {
                        this.search.pop();
                    }
                    "v" if k.modifiers.control => {
                        if let Some(t) = cx.read_from_clipboard().and_then(|c| c.text()) {
                            this.search.push_str(t.lines().next().unwrap_or(""));
                        }
                    }
                    _ => match &k.key_char {
                        Some(c) if !k.modifiers.control && !c.chars().any(char::is_control) => {
                            this.search.push_str(c)
                        }
                        _ => return,
                    },
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .into_any_element()
    }

    fn toolbar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let s = &self.settings;
        let filter_open = self.popup == Some(Popup::Filter);
        let reorderable = s.providers_sorted_alphabetically || s.provider_order != default_order();
        let mut filter = div()
            .id("sidebar-filter")
            .focus_ring(pal.accent)
            .role(Role::Button)
            .aria_label(self.t(K::ProviderSidebarOptions))
            .relative()
            .flex_none()
            .w(px(18.0))
            .h(px(28.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .justify_center()
            .hover(|st| st.bg(pal.tint(0.08)))
            .child(
                svg()
                    .path("icons/chevron-down.svg")
                    .size(px(10.0))
                    .text_color(rgb(pal.text_2)),
            )
            .on_press(cx.listener(|this, _, _, cx| this.toggle_popup(Popup::Filter, cx)));
        if filter_open {
            let menu = self
                .popup_menu(cx)
                .child(
                    Self::menu_item(
                        pal,
                        "filter-enabled".into(),
                        self.t(K::ProviderSidebarShowEnabledOnly),
                        Some(s.providers_enabled_only),
                        true,
                    )
                    .on_press(cx.listener(|this, _, _, cx| {
                        this.popup = None;
                        let on = !this.settings.providers_enabled_only;
                        this.update(cx, |s| s.providers_enabled_only = on);
                    })),
                )
                .child(div().my(px(4.0)).h(px(1.0)).bg(pal.tint(0.12)))
                .child({
                    let item = Self::menu_item(
                        pal,
                        "filter-restore".into(),
                        self.t(K::ProviderSidebarRestoreDefaultOrder),
                        Some(false),
                        reorderable,
                    );
                    if reorderable {
                        item.on_press(cx.listener(|this, _, _, cx| {
                            this.popup = None;
                            this.undo_order = Some((
                                this.settings.provider_order.clone(),
                                this.settings.providers_sorted_alphabetically,
                            ));
                            this.update(cx, |s| {
                                s.providers_sorted_alphabetically = false;
                                let current = normalize_provider_order(&s.provider_order);
                                let listed = s.provider_default_order_names();
                                s.provider_order = restore_default_order(&current, &listed);
                            });
                        }))
                    } else {
                        item
                    }
                })
                .child({
                    let can_undo = self.undo_order.is_some();
                    let item = Self::menu_item(
                        pal,
                        "filter-undo".into(),
                        self.t(K::ProviderSidebarUndoOrder),
                        Some(false),
                        can_undo,
                    );
                    if can_undo {
                        item.on_press(cx.listener(|this, _, _, cx| {
                            this.popup = None;
                            if let Some((order, sorted)) = this.undo_order.take() {
                                this.update(cx, |s| {
                                    s.provider_order = order;
                                    s.providers_sorted_alphabetically = sorted;
                                });
                            }
                        }))
                    } else {
                        item
                    }
                });
            filter = filter.child(
                div().absolute().top(px(30.0)).right_0().child(
                    deferred(
                        anchored()
                            .anchor(gpui::Anchor::TopRight)
                            .snap_to_window_with_margin(px(8.0))
                            .child(menu),
                    )
                    .with_priority(1),
                ),
            );
        }
        let sorted = s.providers_sorted_alphabetically;
        div()
            .flex_none()
            .h(px(40.0))
            .px(px(8.0))
            .pt(px(0.0))
            .flex()
            .items_center()
            .gap(px(4.0))
            .child(self.search_box(window, cx))
            .child(
                div()
                    .id("sidebar-sort")
                    .focus_ring(pal.accent)
                    .role(Role::Switch)
                    .aria_label(self.t(K::SettingsSidebarSortProviders))
                    .aria_toggled(if sorted {
                        Toggled::True
                    } else {
                        Toggled::False
                    })
                    .flex_none()
                    .size(px(28.0))
                    .rounded(px(6.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .when(sorted, |d| d.bg(pal.tint(0.12)))
                    .hover(|st| st.bg(pal.tint(0.08)))
                    .child(
                        svg()
                            .path("icons/sort.svg")
                            .size(px(14.0))
                            .text_color(if sorted {
                                rgb(pal.text)
                            } else {
                                rgb(pal.text_2)
                            }),
                    )
                    .on_press(cx.listener(|this, _, _, cx| {
                        this.undo_order = Some((
                            this.settings.provider_order.clone(),
                            this.settings.providers_sorted_alphabetically,
                        ));
                        let on = !this.settings.providers_sorted_alphabetically;
                        this.update(cx, |s| s.providers_sorted_alphabetically = on);
                    })),
            )
            .child(filter)
    }

    fn pane_row(&self, pane: Pane, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let active = self.nav.pane == pane && pane != Pane::Providers;
        let chip = match pane.glyph() {
            Some(glyph) => div()
                .flex_none()
                .size(px(20.0))
                .rounded(px(4.0))
                .bg(rgb(pane.chip()))
                .flex()
                .items_center()
                .justify_center()
                .child(svg().path(glyph).size(px(14.0)).text_color(rgb(pal.ink))),
            None => div()
                .flex_none()
                .size(px(20.0))
                .rounded(px(4.0))
                .overflow_hidden()
                .child(img("icons/app.png").size(px(20.0))),
        };
        div()
            .id(SharedString::from(format!("pane-{pane:?}")))
            .focus_ring(pal.accent)
            .role(Role::Tab)
            .aria_label(self.t(pane.key()))
            .aria_selected(active)
            .flex_none()
            .h(px(28.0))
            .px(px(8.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(active, |d| d.bg(pal.tint(0.12)))
            .when(!active, |d| d.hover(|s| s.bg(pal.tint(0.05))))
            .child(chip)
            .child(
                div()
                    .text_size(px(13.0))
                    .whitespace_nowrap()
                    .child(self.t(pane.key())),
            )
            .on_press(cx.listener(move |this, _, _, cx| {
                this.navigate(
                    Nav {
                        pane,
                        provider: None,
                    },
                    cx,
                )
            }))
            .into_any_element()
    }

    fn provider_row(&self, p: SidebarProvider, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let active =
            self.nav.pane == Pane::Providers && self.nav.provider.as_deref() == Some(&p.id);
        let (icon, letter) = crate::provider_icons::icon(&p.id);
        let icon = match icon {
            Some(path) => svg()
                .path(path)
                .flex_none()
                .size(px(16.0))
                .text_color(pal.tint(0.85))
                .into_any_element(),
            None => div()
                .flex_none()
                .size(px(16.0))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(11.0))
                .font_weight(FontWeight(700.0))
                .text_color(pal.tint(0.85))
                .child(letter)
                .into_any_element(),
        };
        let service_id = ProviderId::from_cli_name(&p.id)
            .filter(|id| self.settings.status_checks_enabled && status_source(*id).is_some());
        let dot = p.enabled.then(|| {
            if let Some(id) = service_id {
                let color = status_poller::dot_color(status_poller::current(id).as_ref());
                return Some(
                    div()
                        .flex_none()
                        .size(px(6.0))
                        .rounded_full()
                        .bg(rgb(color)),
                );
            }
            let store = crate::store(cx).read(cx);
            let color = match store.providers.iter().find(|x| x.id == p.id) {
                Some(x) if x.error.is_some() => 0xff453a,
                Some(x)
                    if x.updated_at
                        .is_some_and(|t| crate::now_secs() - t > 10.0 * 60.0) =>
                {
                    0xf59e0b
                }
                Some(_) => 0x22c55e,
                None if store.refreshing => 0x60a5fa,
                None => return None,
            };
            Some(
                div()
                    .flex_none()
                    .size(px(6.0))
                    .rounded_full()
                    .bg(rgb(color)),
            )
        });
        let id = p.id.clone();
        div()
            .id(SharedString::from(format!("provider-{}", p.id)))
            .focus_ring(pal.accent)
            .role(Role::Tab)
            .aria_label(p.name)
            .aria_selected(active)
            .flex_none()
            .h(px(28.0))
            .px(px(8.0))
            .py(px(4.0))
            .rounded(px(6.0))
            .flex()
            .items_center()
            .gap(px(8.0))
            .when(!p.enabled, |d| d.opacity(0.62))
            .when(active, |d| d.bg(pal.tint(0.12)))
            .when(!active, |d| d.hover(|s| s.bg(pal.tint(0.05))))
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(13.0))
                    .child(p.name),
            )
            .children(dot.flatten())
            .on_press(cx.listener(move |this, _, _, cx| {
                this.navigate(
                    Nav {
                        pane: Pane::Providers,
                        provider: Some(id.clone()),
                    },
                    cx,
                )
            }))
            .into_any_element()
    }

    fn sidebar(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.lang();
        let query = self.search.trim();
        let panes: Vec<Pane> = SIDEBAR_PANES
            .into_iter()
            .filter(|p| query.is_empty() || matches(query, &[&get_text(lang, p.key())]))
            .collect();
        let all = sidebar_providers(&self.settings);
        let on_count = self
            .settings
            .enabled_providers
            .iter()
            .filter(|id| ProviderId::from_cli_name(id).is_some())
            .count();
        let providers: Vec<SidebarProvider> = all
            .into_iter()
            .filter(|p| query.is_empty() || matches(query, &[p.name, &p.id]))
            .collect();
        let mut list = div()
            .id("sidebar-scroll")
            .flex_1()
            .min_h(px(0.0))
            .overflow_y_scroll()
            .track_scroll(&self.sidebar_scroll)
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .px(px(8.0))
            .pt(px(4.0))
            .pb(px(8.0))
            .flex()
            .flex_col();
        for pane in &panes {
            list = list.child(self.pane_row(*pane, cx));
        }
        if panes.is_empty() && !query.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(rgb(pal.text_2))
                    .child(self.t(K::SettingsSidebarNoMatches)),
            );
        }
        list = list.child(
            div()
                .flex_none()
                .pt(px(8.0))
                .px(px(8.0))
                .pb(px(4.0))
                .flex()
                .gap(px(8.0))
                .text_size(px(12.0))
                .text_color(rgb(pal.text_2))
                .child(
                    div()
                        .font_weight(FontWeight(650.0))
                        .child(self.t(K::TabProviders)),
                )
                .child(format_locale(
                    lang,
                    K::SettingsSidebarProvidersOnCount,
                    &[&on_count.to_string()],
                )),
        );
        if providers.is_empty() && !query.is_empty() {
            list = list.child(
                div()
                    .px(px(8.0))
                    .py(px(6.0))
                    .text_size(px(12.0))
                    .text_color(rgb(pal.text_2))
                    .child(self.t(K::ProviderSidebarNoMatches)),
            );
        }
        for p in providers {
            list = list.child(self.provider_row(p, cx));
        }
        div()
            .flex_none()
            .w(px(SIDEBAR_W))
            .h_full()
            .relative()
            .bg(pal.tint(0.043))
            .border_r_1()
            .border_color(pal.tint(0.08))
            .flex()
            .flex_col()
            .child(self.toolbar(window, cx))
            .child(list)
            .children(self.thumb(false, 1.0, cx))
    }

    // ── Scrollbars ────────────────────────────────────────────────────
    /// The overlay thumb for one scroll area: (top, height) in its viewport.
    fn thumb_geometry(handle: &ScrollHandle) -> Option<(f32, f32, f32)> {
        let view = f32::from(handle.bounds().size.height);
        let max = f32::from(handle.max_offset().y);
        if view <= 0.0 || max <= 0.5 {
            return None;
        }
        let h = (view * view / (view + max)).max(24.0);
        let top = (-f32::from(handle.offset().y)).clamp(0.0, max) / max * (view - h);
        Some((top, h, view))
    }

    fn thumb(&self, content: bool, right: f32, cx: &mut Context<Self>) -> Option<AnyElement> {
        let pal = self.pal;
        let handle = if content {
            &self.content_scroll
        } else {
            &self.sidebar_scroll
        };
        let (top, h, _) = Self::thumb_geometry(handle)?;
        let origin_y = f32::from(handle.bounds().origin.y) - TITLE_H;
        let dragging = self.drag.as_ref().is_some_and(|d| d.content == content);
        Some(
            div()
                .id(if content {
                    "content-thumb"
                } else {
                    "sidebar-thumb"
                })
                .absolute()
                .right(px(right))
                .top(px(origin_y + top))
                .w(px(7.0))
                .h(px(h))
                .rounded(px(4.0))
                .bg(pal.tint(if dragging { 0.5 } else { 0.3 }))
                .hover(|s| s.bg(pal.tint(0.45)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                        let handle = if content {
                            &this.content_scroll
                        } else {
                            &this.sidebar_scroll
                        };
                        this.drag = Some(Drag {
                            content,
                            start_y: f32::from(ev.position.y),
                            start_offset: -f32::from(handle.offset().y),
                        });
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
                .into_any_element(),
        )
    }

    fn drag_move(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &self.drag else {
            return;
        };
        if ev.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            cx.notify();
            return;
        }
        let handle = if drag.content {
            &self.content_scroll
        } else {
            &self.sidebar_scroll
        };
        let Some((_, h, view)) = Self::thumb_geometry(handle) else {
            return;
        };
        let max = f32::from(handle.max_offset().y);
        let per_px = max / (view - h).max(1.0);
        let next = (drag.start_offset + (f32::from(ev.position.y) - drag.start_y) * per_px)
            .clamp(0.0, max);
        handle.set_offset(point(px(0.0), px(-next)));
        cx.notify();
    }

    // ── Content: groups and fields ────────────────────────────────────
    fn group_in(
        pal: crate::theme::Palette,
        title: Option<SharedString>,
        fields: Vec<AnyElement>,
        footer: Option<AnyElement>,
    ) -> Div {
        let mut boxed = div()
            .bg(pal.tint(0.05))
            .border_1()
            .border_color(pal.tint(0.08))
            .rounded(px(6.0))
            .px(px(12.0))
            .flex()
            .flex_col();
        for (n, f) in fields.into_iter().enumerate() {
            boxed = boxed.child(
                div()
                    .when(n > 0, |d| d.border_t_1().border_color(pal.tint(0.08)))
                    .child(f),
            );
        }
        div()
            .flex()
            .flex_col()
            .children(title.map(|t| {
                div()
                    .pl(px(12.0))
                    .mb(px(8.0))
                    .h(px(16.0))
                    .flex()
                    .items_center()
                    .text_size(px(13.0))
                    .font_weight(FontWeight(650.0))
                    .child(t)
            }))
            .child(boxed)
            .children(footer.map(|f| {
                div()
                    .mt(px(8.0))
                    .px(px(12.0))
                    .text_size(px(12.0))
                    .line_height(px(16.8))
                    .text_color(rgb(pal.text_2))
                    .child(f)
            }))
    }

    fn field_in(
        pal: crate::theme::Palette,
        label: SharedString,
        desc: Option<SharedString>,
        control: AnyElement,
    ) -> AnyElement {
        div()
            .py(px(10.0))
            .flex()
            .items_center()
            .gap(px(12.0))
            .child(
                // A full-width control (a text input) would otherwise squeeze
                // the label to one letter per line; keep it readable.
                div()
                    .flex_1()
                    .min_w(px(140.0))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(13.0)).line_height(px(18.2)).child(label))
                    .children(desc.map(|d| {
                        div()
                            .mt(px(3.0))
                            .text_size(px(12.0))
                            .line_height(px(16.8))
                            .text_color(rgb(pal.text_2))
                            .child(d)
                    })),
            )
            .child(control)
            .into_any_element()
    }

    fn general(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let s = &self.settings;
        let lang = self.lang();
        let t = |k| -> SharedString { get_text(lang, k).into() };

        // System
        let mut languages = vec![("system".to_string(), t(K::InterfaceLanguageSystem))];
        languages.extend(
            Language::all()
                .iter()
                .map(|l| (l.label().to_string(), SharedString::from(l.display_name()))),
        );
        let language_value = if s.ui_language_follows_system {
            "system"
        } else {
            s.ui_language.label()
        };
        let mut currencies = vec![("AUTO".to_string(), t(K::PreferredCurrencyAuto))];
        currencies.extend(CURRENCIES.iter().map(|c| {
            (
                c.code.to_string(),
                SharedString::from(format!("{} ({})", c.code, c.symbol)),
            )
        }));
        let currency_value =
            codexbar::currency::normalize_preferred_currency(&s.preferred_currency_code);
        let themes = vec![
            ("auto".to_string(), t(K::ThemeAutoOption)),
            ("light".to_string(), t(K::ThemeLightOption)),
            ("dark".to_string(), t(K::ThemeDarkOption)),
        ];
        let theme_value = match s.theme {
            ThemePreference::Auto => "auto",
            ThemePreference::Light => "light",
            ThemePreference::Dark => "dark",
        };
        let system = Self::group_in(
            pal,
            Some(t(K::StartupSettings)),
            vec![
                Self::field_in(
                    pal,
                    t(K::InterfaceLanguage),
                    Some(t(K::GeneralLanguageHelper)),
                    self.select(
                        "language",
                        languages,
                        language_value,
                        |this, v, cx| {
                            let v = v.to_string();
                            this.update(cx, |s| {
                                if v == "system" {
                                    s.ui_language_follows_system = true;
                                } else if let Some(l) =
                                    Language::all().iter().find(|l| l.label() == v)
                                {
                                    s.ui_language = *l;
                                    s.ui_language_follows_system = false;
                                }
                                s.resolve_system_language_with(Language::system());
                            });
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::PreferredCurrencyLabel),
                    Some(t(K::PreferredCurrencyHelper)),
                    self.select(
                        "currency",
                        currencies,
                        &currency_value,
                        |this, v, cx| {
                            let v = codexbar::currency::normalize_preferred_currency(v);
                            this.update(cx, |s| s.preferred_currency_code = v);
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::Appearance),
                    Some(t(K::ThemeHelper)),
                    self.select(
                        "theme",
                        themes,
                        theme_value,
                        |this, v, cx| {
                            let theme = match v {
                                "light" => ThemePreference::Light,
                                "dark" => ThemePreference::Dark,
                                _ => ThemePreference::Auto,
                            };
                            this.update(cx, |s| s.theme = theme);
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::StartAtLogin),
                    None,
                    self.toggle(
                        "start-at-login",
                        t(K::StartAtLogin),
                        s.start_at_login,
                        |this, on, cx| {
                            this.update(cx, |s| {
                                if let Err(e) = s.set_start_at_login(on) {
                                    eprintln!("settings: start at login: {e}");
                                }
                            });
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::StartMinimized),
                    Some(t(K::StartMinimizedHelper)),
                    self.toggle(
                        "start-minimized",
                        t(K::StartMinimized),
                        s.start_minimized,
                        |this, on, cx| {
                            this.update(cx, |s| s.start_minimized = on);
                        },
                        cx,
                    ),
                ),
            ],
            None,
        );

        // Refreshing
        let mut cadence: Vec<(String, SharedString)> = [
            ("0", K::RefreshIntervalManual),
            ("60", K::RefreshInterval1Min),
            ("120", K::RefreshInterval2Min),
            ("300", K::RefreshInterval5Min),
            ("900", K::RefreshInterval15Min),
            ("1800", K::RefreshInterval30Min),
            ("3600", K::RefreshInterval1Hour),
            ("adaptive", K::RefreshIntervalAdaptive),
        ]
        .into_iter()
        .map(|(v, k)| (v.to_string(), t(k)))
        .collect();
        let refresh_value = if s.adaptive_refresh {
            "adaptive".to_string()
        } else {
            s.refresh_interval_secs.to_string()
        };
        if !cadence.iter().any(|(v, _)| *v == refresh_value) {
            cadence.push((
                refresh_value.clone(),
                format!(
                    "{} {}",
                    s.refresh_interval_secs,
                    get_text(lang, K::UsageSpendSeconds)
                )
                .into(),
            ));
        }
        let manual = !s.adaptive_refresh && s.refresh_interval_secs == 0;
        let low_power = vec![
            ("off".to_string(), t(K::LowPowerModeOff)),
            ("on".to_string(), t(K::LowPowerModeOn)),
            ("automatic".to_string(), t(K::LowPowerModeAutomatic)),
        ];
        let low_power_value = match s.low_power_mode_preference {
            LowPowerModePreference::Off => "off",
            LowPowerModePreference::On => "on",
            LowPowerModePreference::Automatic => "automatic",
        };
        let refreshing = Self::group_in(
            pal,
            Some(t(K::SectionRefreshing)),
            vec![
                Self::field_in(
                    pal,
                    t(K::RefreshIntervalLabel),
                    None,
                    self.select(
                        "refresh-interval",
                        cadence,
                        &refresh_value,
                        |this, v, cx| {
                            let v = v.to_string();
                            this.update(cx, |s| {
                                if v == "adaptive" {
                                    s.adaptive_refresh = true;
                                } else if let Ok(secs) = v.parse::<u64>() {
                                    s.adaptive_refresh = false;
                                    s.refresh_interval_secs = secs;
                                }
                            });
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::RefreshAllProvidersOnMenuOpen),
                    None,
                    self.toggle(
                        "refresh-on-open",
                        t(K::RefreshAllProvidersOnMenuOpen),
                        s.refresh_all_providers_on_menu_open,
                        |this, on, cx| {
                            this.update(cx, |s| s.refresh_all_providers_on_menu_open = on)
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::LowPowerMode),
                    Some(t(K::LowPowerModeHelper)),
                    self.select(
                        "low-power",
                        low_power,
                        low_power_value,
                        |this, v, cx| {
                            let pref = match v {
                                "on" => LowPowerModePreference::On,
                                "automatic" => LowPowerModePreference::Automatic,
                                _ => LowPowerModePreference::Off,
                            };
                            this.update(cx, |s| s.low_power_mode_preference = pref);
                        },
                        cx,
                    ),
                ),
                Self::field_in(
                    pal,
                    t(K::CheckProviderStatus),
                    Some(t(K::CheckProviderStatusHelper)),
                    self.toggle(
                        "status-checks",
                        t(K::CheckProviderStatus),
                        s.status_checks_enabled,
                        |this, on, cx| this.update(cx, |s| s.status_checks_enabled = on),
                        cx,
                    ),
                ),
            ],
            manual.then(|| div().child(t(K::RefreshManualFooter)).into_any_element()),
        );

        // Portable preferences
        let mut transfer_fields = vec![
            div()
                .py(px(10.0))
                .flex()
                .gap(px(8.0))
                .child(
                    Self::button_in(pal, "prefs-export", t(K::PreferencesExportButton), false)
                        .on_press(cx.listener(|this, _, _, cx| this.export(cx))),
                )
                .child(
                    Self::button_in(pal, "prefs-import", t(K::PreferencesImportButton), false)
                        .on_press(cx.listener(|this, _, _, cx| this.import(cx))),
                )
                .into_any_element(),
            div()
                .py(px(10.0))
                .flex()
                .child(
                    Self::button_in(
                        pal,
                        "switcher-open",
                        t(K::SwitcherShortcutsOpenButton),
                        false,
                    )
                    .on_press(cx.listener(|this, _, _, cx| {
                        this.switcher_sheet = true;
                        cx.notify();
                    })),
                )
                .into_any_element(),
        ];
        if let Some(outcome) = &self.transfer {
            let (msg, color) = match outcome {
                Ok(m) => (m.clone(), rgb(pal.text_2)),
                Err(m) => (m.clone(), rgb(pal.error_row)),
            };
            transfer_fields.push(
                div()
                    .py(px(10.0))
                    .text_size(px(12.0))
                    .text_color(color)
                    .child(msg)
                    .into_any_element(),
            );
        }
        let transfer = Self::group_in(
            pal,
            Some(t(K::SectionPreferencesTransfer)),
            transfer_fields,
            Some(
                div()
                    .child(t(K::PreferencesTransferFooter))
                    .into_any_element(),
            ),
        );

        // Keyboard shortcut
        let shortcut_footer = div()
            .flex()
            .flex_col()
            .child(t(K::ShortcutRecordingHint))
            .children(
                self.shortcut_error
                    .clone()
                    .map(|e| div().text_color(rgb(pal.error_row)).child(e)),
            )
            .into_any_element();
        let keyboard = Self::group_in(
            pal,
            Some(t(K::SectionKeyboard)),
            vec![Self::field_in(
                pal,
                t(K::GlobalShortcutFieldLabel),
                None,
                self.shortcut_capture(cx),
            )],
            Some(shortcut_footer),
        );

        let version = format!("{} {}", get_text(lang, K::Version), app_version());
        let footer = div()
            .mt(px(20.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .text_size(px(12.0))
            .text_color(rgb(pal.text_2))
            .child(version)
            .child(
                Self::button_in(pal, "quit", t(K::QuitCodexBar), true)
                    .on_press(|_, _, cx| crate::quit(cx)),
            );

        div()
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(system)
            .child(refreshing)
            .child(transfer)
            .child(keyboard)
            .child(footer)
    }

    fn shortcut_capture(&self, cx: &mut Context<Self>) -> AnyElement {
        let pal = self.pal;
        let value = self.settings.global_shortcut.clone();
        let (text, mono, dim): (SharedString, bool, bool) = if self.recording {
            (self.t(K::ShortcutRecordingHint), false, true)
        } else if value.is_empty() {
            (self.t(K::ShortcutEmptyPlaceholder), false, true)
        } else {
            (value.into(), true, false)
        };
        let chip = div()
            .id("shortcut-chip")
            .role(Role::Group)
            .aria_label(format!("{}: {text}", self.t(K::GlobalShortcutFieldLabel)))
            .track_focus(&self.chip_focus)
            .min_w(px(160.0))
            .h(px(30.0))
            .px(px(12.0))
            .rounded(px(8.0))
            .bg(pal.tint(0.03))
            .border_1()
            .border_color(if self.recording {
                rgb(pal.accent).into()
            } else {
                pal.tint(0.06)
            })
            .flex()
            .items_center()
            .justify_center()
            .whitespace_nowrap()
            .text_size(px(13.6))
            .when(mono, |d| d.font_family("Consolas"))
            .when(dim, |d| d.text_color(rgb(pal.text_2)).italic())
            .child(text)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if !this.recording {
                    return;
                }
                cx.stop_propagation();
                let k = &ev.keystroke;
                let m = k.modifiers;
                if k.key == "escape" {
                    this.recording = false;
                } else if k.key == "backspace" && !m.control && !m.alt && !m.platform {
                    this.recording = false;
                    this.commit_shortcut(String::new(), cx);
                } else if let Some(accel) = compose(ev) {
                    this.recording = false;
                    this.commit_shortcut(accel, cx);
                }
                cx.notify();
            }));
        // shortcut-capture__button: 13.12px, the chip's tint; Clear is semibold.
        let capture_button = |id: &'static str, label: SharedString, weight: f32| {
            div()
                .id(id)
                .focus_ring(pal.accent)
                .role(Role::Button)
                .aria_label(label.clone())
                .flex_none()
                .h(px(30.0))
                .px(px(13.0))
                .flex()
                .items_center()
                .rounded(px(8.0))
                .bg(pal.tint(0.03))
                .border_1()
                .border_color(pal.tint(0.06))
                .hover(|s| s.bg(pal.tint(0.08)))
                .text_size(px(13.12))
                .font_weight(FontWeight(weight))
                .whitespace_nowrap()
                .child(label)
        };
        let record = capture_button(
            "shortcut-record",
            self.t(if self.recording {
                K::ShortcutRecordingLabel
            } else {
                K::ShortcutRecordButton
            }),
            400.0,
        )
        .on_press(cx.listener(|this, _, window, cx| {
            this.recording = !this.recording;
            if this.recording {
                window.focus(&this.chip_focus, cx);
            }
            cx.notify();
        }));
        let clear = capture_button("shortcut-clear", self.t(K::ShortcutClearButton), 600.0)
            .on_press(cx.listener(|this, _, _, cx| {
                this.recording = false;
                this.commit_shortcut(String::new(), cx);
            }));
        div()
            .flex_none()
            .flex()
            .items_center()
            .child(chip)
            .child(div().ml(px(8.0)).child(record))
            .child(div().ml(px(6.0)).child(clear))
            .into_any_element()
    }

    /// Save the shortcut, then re-register it; a failed register shows its
    /// error under the group like the Tauri shortcut_bridge.
    fn commit_shortcut(&mut self, accel: String, cx: &mut Context<Self>) {
        self.update(cx, |s| s.global_shortcut = accel);
        self.shortcut_error = crate::hotkey::install(cx).err();
        cx.notify();
    }

    fn export(&mut self, cx: &mut Context<Self>) {
        let dir = std::env::var_os("USERPROFILE")
            .map(|h| PathBuf::from(h).join("Documents"))
            .unwrap_or_default();
        let rx = cx.prompt_for_new_path(&dir, Some("codexbar-preferences.json"));
        let lang = self.lang();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(path))) = rx.await else {
                return;
            };
            let result = PreferencesDocument::from_settings(&Settings::load())
                .and_then(|doc| doc.write_file(&path))
                .map(|_| get_text(lang, K::PreferencesExportSuccess))
                .map_err(|e| e.to_string());
            this.update(cx, |this, cx| {
                this.transfer = Some(result);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn import(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        let lang = self.lang();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else {
                return;
            };
            let Some(path) = paths.into_iter().next() else {
                return;
            };
            // Validate the whole file before saving anything.
            let result = PreferencesDocument::read_file(&path)
                .map_err(|e| e.to_string())
                .and_then(|doc| {
                    let _write_guard = Settings::lock_writes();
                    let mut s = Settings::load();
                    doc.apply_to(&mut s).map_err(|e| e.to_string())?;
                    s.save().map_err(|e| e.to_string())?;
                    Ok(s)
                });
            this.update(cx, |this, cx| {
                this.transfer = Some(result.map(|s| {
                    this.settings = s;
                    get_text(lang, K::PreferencesImportSuccess)
                }));
                codexbar::local_usage_summary::clear_provider_local_usage_cache();
                crate::tray::sync(cx);
                crate::settings_changed(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn not_ported(&self) -> Div {
        let pal = self.pal;
        let mut title = self.t(self.nav.pane.key()).to_string();
        if let Some(id) = &self.nav.provider
            && let Some(p) = ProviderId::from_cli_name(id)
        {
            title = p.display_name().to_string();
        }
        Self::group_in(
            pal,
            None,
            vec![
                div()
                    .py(px(10.0))
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(div().text_size(px(13.0)).child(title))
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(rgb(pal.text_2))
                            .child("Not ported to GPUI yet."),
                    )
                    .into_any_element(),
            ],
            None,
        )
    }

    fn content(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let body = match self.nav.pane {
            Pane::General => self.general(cx),
            Pane::UsageSpend => self.usage_spend(window, cx),
            Pane::Notifications => self.notifications_pane(cx),
            Pane::MenuBar => self.menu_bar_pane(cx),
            Pane::Menu => self.menu_pane(cx),
            Pane::Advanced => self.advanced_pane(cx),
            Pane::Hooks => self.hooks_pane(cx),
            Pane::About => self.about_pane(cx),
            Pane::Providers => self.providers_pane(cx),
        };
        div()
            .flex_1()
            .min_w(px(0.0))
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .child(
                div()
                    .id("settings-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .track_scroll(&self.content_scroll)
                    .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
                    .child(
                        div()
                            .ml(px(CONTENT_LEFT))
                            .w(px(CONTENT_W))
                            .pt(px(16.0))
                            .pb(px(24.0))
                            .children(self.save_error_banner())
                            .child(body),
                    ),
            )
            .children(self.thumb(true, 22.0, cx))
    }

    // Dark-palette entry points for callers outside this file's owner set.
    fn group(
        title: Option<SharedString>,
        fields: Vec<AnyElement>,
        footer: Option<AnyElement>,
    ) -> Div {
        Self::group_in(crate::theme::current(), title, fields, footer)
    }
    fn button(id: &'static str, label: SharedString, primary: bool) -> Stateful<Div> {
        Self::button_in(crate::theme::current(), id, label, primary)
    }
    fn field(label: SharedString, desc: Option<SharedString>, control: AnyElement) -> AnyElement {
        Self::field_in(crate::theme::current(), label, desc, control)
    }
}

impl Render for SettingsView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        crate::launch_mark("settings render");
        static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        crate::first_frame_mark(&FIRST, "settings", window);
        let pal = crate::theme::palette(self.settings.theme, window.appearance());
        self.pal = pal;
        crate::theme::set_current(pal);
        self.ensure_spend(cx);
        self.notifications_ensure(cx);
        self.menu_bar_ensure(cx);
        self.menu_ensure(cx);
        self.advanced_ensure(cx);
        self.hooks_ensure(cx);
        self.about_ensure(cx);
        self.providers_ensure(cx);
        // Scroll bounds land after the first layout; draw the thumbs then.
        if f32::from(self.content_scroll.bounds().size.height) <= 0.0 {
            window.request_animation_frame();
        }
        let covered = cover_if(self.switcher_sheet || self.spend.share.open);
        let title_bar = self.title_bar(cx);
        let sidebar = self.sidebar(window, cx);
        let content = self.content(window, cx);
        drop(covered);
        div()
            .id("settings-root")
            .role(Role::Group)
            .aria_label("CodexBar Settings")
            .track_focus(&self.root_focus)
            .focus_nav()
            .size_full()
            .relative()
            .bg(rgb(pal.bg))
            .font_family(FONT)
            .text_color(rgb(pal.text))
            .text_size(px(13.0))
            .flex()
            .flex_col()
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, window, cx| {
                let k = &ev.keystroke;
                if focus_search_shortcut(k, this.text_field_focused(window)) {
                    cx.stop_propagation();
                    window.focus(&this.search_focus, cx);
                    cx.notify();
                } else if k.modifiers.alt && k.key == "left" {
                    this.go_back(cx);
                } else if k.modifiers.alt && k.key == "right" {
                    this.go_forward(cx);
                } else if k.key == "escape" && this.switcher_sheet {
                    this.switcher_sheet = false;
                    this.switcher_reset();
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Navigate(NavigationDirection::Back),
                cx.listener(|this, _, _, cx| this.go_back(cx)),
            )
            .on_mouse_up(
                MouseButton::Navigate(NavigationDirection::Forward),
                cx.listener(|this, _, _, cx| this.go_forward(cx)),
            )
            .on_mouse_move(cx.listener(Self::drag_move))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.drag.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(title_bar)
            .child(
                div()
                    .flex_1()
                    .min_h(px(0.0))
                    .flex()
                    .child(sidebar)
                    .child(content),
            )
            .when(self.switcher_sheet, |d| d.child(self.sheet(cx)))
            .children(self.share_overlay(cx))
    }
}

/// Side effects one settings save needs beyond the tray rebuild that every save gets.
#[derive(Debug, Default, PartialEq, Eq)]
struct SaveFollowUps {
    /// New value when Stay Awake changed.
    stay_awake: Option<bool>,
    /// New value when the float bar toggle changed.
    float_bar: Option<bool>,
    refresh_providers: bool,
}

fn save_follow_ups(before: &Settings, after: &Settings) -> SaveFollowUps {
    SaveFollowUps {
        stay_awake: (before.stay_awake_enabled != after.stay_awake_enabled)
            .then_some(after.stay_awake_enabled),
        float_bar: (before.float_bar_enabled != after.float_bar_enabled)
            .then_some(after.float_bar_enabled),
        refresh_providers: before.enabled_providers != after.enabled_providers
            || ProviderId::all().iter().any(|&id| {
                before.optional_details_enabled(id) != after.optional_details_enabled(id)
            }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restore_default_order_keeps_hidden_slots() {
        let to_vec = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<String>>();
        let current = to_vec(&["codex", "kimik2", "claude", "gemini"]);
        let listed = to_vec(&["claude", "codex", "gemini"]);
        assert_eq!(
            restore_default_order(&current, &listed),
            to_vec(&["claude", "kimik2", "codex", "gemini"])
        );
    }

    #[test]
    fn restore_default_order_keeps_current_when_listed_is_unknown() {
        let to_vec = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<String>>();
        let current = to_vec(&["codex", "claude"]);
        let listed = to_vec(&["codex", "nope"]);
        assert_eq!(restore_default_order(&current, &listed), current);
    }

    #[test]
    fn search_words_all_match_accent_insensitive() {
        assert!(matches("gem", &["Gemini", "gemini"]));
        assert!(matches("GÉM ini", &["Gemini"]));
        assert!(!matches("gem claude", &["Gemini", "gemini"]));
    }

    #[test]
    fn pane_ids_fall_back_to_general() {
        assert_eq!(Pane::from_id("menuBar"), Pane::MenuBar);
        assert_eq!(Pane::from_id("display"), Pane::General);
    }

    #[test]
    fn sorted_sidebar_puts_enabled_first() {
        let mut s = Settings {
            enabled_providers: ["gemini".to_string(), "claude".to_string()].into(),
            providers_sorted_alphabetically: true,
            ..Settings::default()
        };
        let rows = sidebar_providers(&s);
        assert_eq!(rows[0].id, "claude");
        assert_eq!(rows[1].id, "gemini");
        assert!(!rows[2].enabled);
        s.providers_enabled_only = true;
        assert_eq!(sidebar_providers(&s).len(), 2);
    }

    #[test]
    fn manual_refresh_has_no_interval_and_low_power_floors() {
        let mut s = Settings {
            adaptive_refresh: false,
            refresh_interval_secs: 0,
            ..Settings::default()
        };
        assert_eq!(refresh_interval(&s), None);
        s.refresh_interval_secs = 120;
        s.low_power_mode_preference = LowPowerModePreference::On;
        assert_eq!(refresh_interval(&s), Some(Duration::from_secs(1800)));
    }

    #[test]
    fn unchanged_save_has_no_follow_ups() {
        let s = Settings::default();
        assert_eq!(save_follow_ups(&s, &s.clone()), SaveFollowUps::default());
    }

    #[test]
    fn stay_awake_and_float_bar_toggles_report_the_new_value() {
        let before = Settings::default();
        let after = Settings {
            stay_awake_enabled: !before.stay_awake_enabled,
            float_bar_enabled: !before.float_bar_enabled,
            ..before.clone()
        };
        assert_eq!(
            save_follow_ups(&before, &after),
            SaveFollowUps {
                stay_awake: Some(!before.stay_awake_enabled),
                float_bar: Some(!before.float_bar_enabled),
                refresh_providers: false,
            }
        );
    }

    #[test]
    fn provider_selection_and_optional_details_refresh_providers() {
        let before = Settings::default();
        let mut selected = before.clone();
        selected
            .enabled_providers
            .insert("zz-test-provider".to_string());
        assert!(save_follow_ups(&before, &selected).refresh_providers);

        let mut details = before.clone();
        let on = before.optional_details_enabled(ProviderId::Claude);
        details.set_optional_details_enabled(ProviderId::Claude, !on);
        assert!(save_follow_ups(&before, &details).refresh_providers);
    }

    fn keystroke(key: &str, modifiers: gpui::Modifiers) -> gpui::Keystroke {
        gpui::Keystroke {
            key: key.to_string(),
            key_char: None,
            modifiers,
        }
    }

    #[test]
    fn ctrl_f_focuses_settings_search_outside_text_fields() {
        let ctrl = gpui::Modifiers {
            control: true,
            ..Default::default()
        };
        assert!(focus_search_shortcut(&keystroke("f", ctrl), false));
        assert!(!focus_search_shortcut(&keystroke("f", ctrl), true));
        assert!(!focus_search_shortcut(&keystroke("g", ctrl), false));
        let shifted = gpui::Modifiers {
            control: true,
            shift: true,
            ..Default::default()
        };
        assert!(!focus_search_shortcut(&keystroke("f", shifted), false));
        let alt = gpui::Modifiers {
            control: true,
            alt: true,
            ..Default::default()
        };
        assert!(!focus_search_shortcut(&keystroke("f", alt), false));
        let platform = gpui::Modifiers {
            platform: true,
            ..Default::default()
        };
        assert!(!focus_search_shortcut(&keystroke("f", platform), false));
        assert!(!focus_search_shortcut(
            &keystroke("f", gpui::Modifiers::default()),
            false
        ));
        assert!(context_is_text_field(&[gpui::KeyContext::parse(
            "TextInput"
        )
        .expect("TextInput parses")]));
        assert!(!context_is_text_field(&[gpui::KeyContext::parse(
            "settings-root"
        )
        .expect("context parses")]));
    }

    #[test]
    fn ctrl_f_focuses_the_sidebar_search() {
        let _guard = crate::view_tests::save_lock();
        let mut cx = crate::view_tests::test_cx();
        cx.update(|app| crate::install_store(Vec::new(), None, None, app));
        let window = cx.add_window(|window, cx| SettingsView::new(Pane::General, window, cx));
        cx.run_until_parked();
        let search_focus = window
            .update(&mut cx, |view, _, _| view.search_focus.clone())
            .expect("the settings window is open");
        let mut vcx = gpui::VisualTestContext::from_window(window.into(), &cx);
        vcx.simulate_keystrokes("ctrl-f");
        vcx.run_until_parked();
        let focused = vcx.update(|window, cx| window.focused(cx));
        assert_eq!(focused, Some(search_focus));
    }
}
