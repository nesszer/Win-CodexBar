//! The Settings window (Tauri Settings.tsx, SettingsSidebar.tsx; GPUI settings_window.rs) on Rune.
//!
//! Contract, frozen 2026-12-18 by the lead. Pieces own only their own files; change this file or
//! `ui.rs` signatures only through the lead.
//! - `SettingsWin` is the window's state. `settings` is the loaded `codexbar::settings::Settings`.
//! - `SettingsWin::update(change)` is the only way to change settings: it reloads from disk,
//!   applies `change`, saves through `Settings::save` (DPAPI on Windows), records a save error
//!   and tells the shell (`crate::shell::settings_changed`).
//! - `SettingsWin::t(key)` / `tf(key, args)` give locale text; every visible string uses a key.
//! - Each pane module exports `State` (its own UI state, stored in `SettingsWin::panes`) and
//!   `view(s, cx, kit, layer) -> El`. Popups and dialogs go into `layer`.
//! - `SettingsWin::providers` holds the live provider snapshots (bridge-shaped JSON values), fed
//!   by `publish_providers`.
//! - `open(pane)` opens or focuses the window from the tray or flyout.
//! - Proof: `CODEXBAR_PROOF_MODE=settings:<tab>` runs this window as the app's main window, so
//!   `cargo run -- --snap out.png --scale 1 --size 880x620` renders a pane headless on the Mac.

pub mod ui;

mod about;
mod advanced;
mod general;
mod hooks;
mod menu;
mod menu_bar;
mod notifications;
mod providers;
mod usage_spend;

use std::cell::RefCell;
use std::sync::Mutex;

use codexbar::core::ProviderId;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};
use codexbar::settings::{Language, Settings, ThemePreference, normalize_provider_order};
use rune::tok::TextStyle;
use rune::{
    AppHandle, AppSpec, Cx, El, WindowHandle, WindowOptions, WindowSpec, col, el, row, text,
};
use serde_json::Value;

pub const WIN_W: f32 = 880.0;
pub const WIN_H: f32 = 620.0;
pub const SIDEBAR_W: f32 = 240.0;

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

/// SettingsSidebar PANES order (Providers are listed under them).
pub const SIDEBAR_PANES: [Pane; 8] = [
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

    pub fn key(self) -> K {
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
}

/// Per-pane UI state. Each field belongs to the piece that owns that module.
#[derive(Default)]
pub struct PaneStates {
    pub general: general::State,
    pub usage_spend: usage_spend::State,
    pub notifications: notifications::State,
    pub menu_bar: menu_bar::State,
    pub menu: menu::State,
    pub advanced: advanced::State,
    pub hooks: hooks::State,
    pub about: about::State,
    pub providers: providers::State,
}

pub struct SettingsWin {
    pub settings: Settings,
    pub pane: Pane,
    /// The provider open in the Providers pane.
    pub provider: Option<ProviderId>,
    pub save_error: Option<String>,
    /// Live provider snapshots (bridge-shaped `ProviderUsageSnapshot` JSON).
    pub providers: Vec<Value>,
    pub panes: PaneStates,
    /// Frame-owned UI state (sidebar search, back/forward history).
    pub frame: FrameState,
}

#[derive(Default)]
pub struct FrameState {
    pub search: String,
    pub back: Vec<(Pane, Option<ProviderId>)>,
    pub forward: Vec<(Pane, Option<ProviderId>)>,
}

impl SettingsWin {
    pub fn new(pane: Pane) -> Self {
        Self {
            settings: Settings::load(),
            pane,
            provider: None,
            save_error: None,
            providers: crate::panel::PanelState::from_env().raw,
            panes: PaneStates::default(),
            frame: FrameState::default(),
        }
    }

    /// Proof mode `settings:<tab>` picks the first pane; `settings:providers:<cli_name>` a provider.
    pub fn from_env() -> Self {
        let mode = std::env::var("CODEXBAR_PROOF_MODE").unwrap_or_default();
        let mut parts = mode.strip_prefix("settings:").unwrap_or("").split(':');
        let pane = Pane::from_id(parts.next().unwrap_or(""));
        let mut s = Self::new(pane);
        if pane == Pane::Providers {
            s.provider = parts.next().and_then(ProviderId::from_cli_name);
        }
        s
    }

    /// The provider the Providers pane shows: the pick when it is still listed, else the first listed.
    pub fn shown_provider(&self) -> Option<ProviderId> {
        let listed = sidebar_providers(&self.settings);
        self.provider
            .filter(|id| listed.contains(id))
            .or_else(|| listed.first().copied())
    }

    pub fn lang(&self) -> Language {
        self.settings.ui_language
    }

    pub fn t(&self, key: K) -> String {
        get_text(self.lang(), key)
    }

    pub fn tf(&self, key: K, args: &[&str]) -> String {
        format_locale(self.lang(), key, args)
    }

    /// Load, change, save, then let the tray, flyout and float bar follow.
    pub fn update(&mut self, change: impl FnOnce(&mut Settings)) {
        let mut s = Settings::load();
        change(&mut s);
        match s.save() {
            Ok(()) => self.save_error = None,
            Err(e) => {
                eprintln!("settings: save: {e:#}");
                self.save_error = Some(format!("{e:#}"));
            }
        }
        self.settings = s;
        crate::shell::settings_changed(&self.settings);
    }

    /// Go to a pane (and provider), keeping back/forward history.
    pub fn navigate(&mut self, pane: Pane, provider: Option<ProviderId>) {
        if (pane, provider) == (self.pane, self.provider) {
            return;
        }
        self.frame.back.push((self.pane, self.provider));
        self.frame.forward.clear();
        self.pane = pane;
        self.provider = provider;
    }
}

pub fn app_spec() -> AppSpec<SettingsWin> {
    AppSpec {
        min_size: Some((800.0, 540.0)),
        ..AppSpec::new(
            "CodexBar Settings",
            (WIN_W, WIN_H),
            SettingsWin::from_env,
            view,
        )
    }
}

static HANDLE: Mutex<Option<AppHandle<SettingsWin>>> = Mutex::new(None);

thread_local! {
    static WINDOW: RefCell<Option<WindowHandle>> = const { RefCell::new(None) };
}

/// Called once the window's app exists (proof mode main window or `open`).
pub fn publish_handle(handle: AppHandle<SettingsWin>) {
    if let Ok(mut slot) = HANDLE.lock() {
        *slot = Some(handle);
    }
}

fn handle() -> Option<AppHandle<SettingsWin>> {
    HANDLE.lock().ok()?.clone()
}

/// Focus the open Settings window on `pane`, or open it. Call on the UI thread.
pub fn open(pane: Pane) {
    if let Some(h) = handle() {
        let alive = WINDOW.with(|w| w.borrow().as_ref().is_some_and(|w| !w.is_closed()));
        if alive {
            h.update(move |s, _| s.navigate(pane, None));
            WINDOW.with(|w| {
                if let Some(w) = w.borrow().as_ref() {
                    w.focus();
                }
            });
            return;
        }
    }
    let spec = AppSpec {
        init: SettingsWin::from_env,
        ..app_spec()
    };
    let app = rune::App::new(spec);
    publish_handle(app.handle());
    let mut options = WindowOptions::default();
    options.position = crate::shell::proof_origin();
    let window = rune::open_window(WindowSpec::from_app(
        "settings",
        app.window_options(options),
    ));
    if let Some(h) = handle() {
        h.update(move |s, _| s.navigate(pane, None));
    }
    WINDOW.with(|w| *w.borrow_mut() = Some(window));
}

/// Live refresh results, from the refresh thread.
pub fn publish_providers(values: Vec<Value>) {
    if let Some(h) = handle() {
        h.update(move |s, _| s.providers = values);
    }
}

/// The whole window: sidebar on the left, the current pane on the right.
pub fn view(s: &SettingsWin, cx: &mut Cx<SettingsWin>) -> El {
    // Auto has no OS appearance source in Rune yet, so it renders dark.
    ui::set_theme(!matches!(s.settings.theme, ThemePreference::Light));
    let p = ui::pal();
    let k = rune_kit::Kit::neutral(true);
    let mut layer = Vec::new();
    let body = match s.pane {
        Pane::General => general::view(s, cx, &k, &mut layer),
        Pane::UsageSpend => usage_spend::view(s, cx, &k, &mut layer),
        Pane::Notifications => notifications::view(s, cx, &k, &mut layer),
        Pane::MenuBar => menu_bar::view(s, cx, &k, &mut layer),
        Pane::Menu => menu::view(s, cx, &k, &mut layer),
        Pane::Advanced => advanced::view(s, cx, &k, &mut layer),
        Pane::Hooks => hooks::view(s, cx, &k, &mut layer),
        Pane::About => about::view(s, cx, &k, &mut layer),
        Pane::Providers => providers::view(s, cx, &k, &mut layer),
    };
    let mut content = col()
        .key("content")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .scroll(rune::ScrollSpec::default())
        .px(44.0)
        .py(24.0)
        .gap(20.0);
    if let Some(err) = &s.save_error {
        content = content.child(
            text(err.as_str())
                .key("save-error")
                .font(TextStyle::new(12.0, 400.0))
                .color(p.error)
                .wrap(),
        );
    }
    content = content.child(body);
    let window = row()
        .key("window")
        .fill(p.bg)
        .grow(1.0)
        .child(sidebar(s))
        .child(el().key("divider").w(1.0).fill(ui::tint(0.08)))
        .child(content);
    rune_kit::root(window, layer)
}

/// Pane rows, then the providers. The frame piece (C1) restyles this to the Tauri sidebar.
fn sidebar(s: &SettingsWin) -> El {
    let p = ui::pal();
    let mut list = col()
        .key("sidebar")
        .w(SIDEBAR_W)
        .py(12.0)
        .px(8.0)
        .gap(2.0)
        .scroll(rune::ScrollSpec::default());
    for pane in SIDEBAR_PANES {
        let on = s.pane == pane;
        list = list.child(
            row()
                .key(format!("pane-{pane:?}"))
                .role("tab")
                .checked(on)
                .focusable(true)
                .h(28.0)
                .px(10.0)
                .center_y()
                .radius(6.0)
                .fill(if on {
                    p.accent.alpha(0.25)
                } else {
                    rune::Color::TRANSPARENT
                })
                .on_press(move |s: &mut SettingsWin| s.navigate(pane, None))
                .child(
                    text(s.t(pane.key()))
                        .font(TextStyle::new(13.0, 400.0))
                        .color(p.text),
                ),
        );
    }
    list = list.child(
        text(s.t(K::TabProviders))
            .key("providers-title")
            .font(TextStyle::new(11.0, 600.0))
            .color(p.text_2)
            .mt(12.0)
            .ml(10.0),
    );
    for id in sidebar_providers(&s.settings) {
        let on = s.pane == Pane::Providers && s.shown_provider() == Some(id);
        list = list.child(
            row()
                .key(format!("provider-{}", id.cli_name()))
                .role("tab")
                .checked(on)
                .focusable(true)
                .h(28.0)
                .px(10.0)
                .center_y()
                .radius(6.0)
                .fill(if on {
                    p.accent.alpha(0.25)
                } else {
                    rune::Color::TRANSPARENT
                })
                .on_press(move |s: &mut SettingsWin| s.navigate(Pane::Providers, Some(id)))
                .child(
                    text(id.display_name())
                        .font(TextStyle::new(13.0, 400.0))
                        .color(p.text),
                ),
        );
    }
    list
}

/// Providers in sidebar order (GPUI `sidebar_providers`): saved order, enabled first when sorted
/// alphabetically, only enabled ones when that setting is on.
pub fn sidebar_providers(s: &Settings) -> Vec<ProviderId> {
    let mut rows: Vec<(ProviderId, bool)> = normalize_provider_order(&s.provider_order)
        .into_iter()
        .filter_map(|id| {
            let pid = ProviderId::from_cli_name(&id)?;
            Some((pid, s.enabled_providers.contains(&id)))
        })
        .collect();
    if s.providers_sorted_alphabetically {
        rows.sort_by(|a, b| {
            b.1.cmp(&a.1).then_with(|| {
                a.0.display_name()
                    .to_lowercase()
                    .cmp(&b.0.display_name().to_lowercase())
            })
        });
    }
    if s.providers_enabled_only {
        rows.retain(|p| p.1);
    }
    rows.into_iter().map(|p| p.0).collect()
}
