//! Tray icon and menu (tray-icon crate). The icon, status rows and tooltip
//! come from tray_plan (the Tauri shell's tray_presentation policy) and the
//! shared codexbar::tray renderer. Left click toggles the flyout; the menu
//! follows tray_menu.rs: status rows, Refresh, Open, Float bar, Providers,
//! Settings, Check for updates, About, Quit. Check for updates opens the
//! About pane (the updater itself isn't ported).
//! Per-provider mode keeps one icon, as the Tauri shell does today.

use codexbar::core::ProviderId;
use codexbar::locale::{LocaleKey, get_text};
use codexbar::settings::Settings;
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, Global};
use tray_icon::menu::{
    CheckMenuItem, IsMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem, Submenu,
};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

/// The tray icon's screen rect (physical pixels), to place the flyout.
#[derive(Clone, Copy, Debug)]
pub struct Anchor {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

enum Event {
    Toggle(Anchor),
    Open,
    Refresh,
    FloatBar,
    ToggleProvider(String),
    Settings,
    About,
    Quit,
}

struct Tray(Option<TrayIcon>);
impl Global for Tray {}

const OPEN: &str = "pop_out";
const REFRESH: &str = "refresh";
const QUIT: &str = "quit";
const SETTINGS: &str = "settings";
const CHECK_UPDATES: &str = "check_for_updates";
const ABOUT: &str = "about";
const FLOAT_BAR: &str = "toggle_float_bar";
const TOGGLE_PROVIDER: &str = "toggle_provider:";

fn icon_of(plan: &crate::tray_plan::Plan) -> Option<Icon> {
    let (rgba, w, h) = plan.render();
    Icon::from_rgba(rgba, w, h).ok()
}

/// tray_menu::build_tray_menu_with for the entries the GPUI shell handles.
fn build_menu(s: &Settings, status_rows: &[(String, String)]) -> Option<Menu> {
    let lang = s.ui_language;
    let text = |key| get_text(lang, key);
    let menu = Menu::new();
    let mut items: Vec<Box<dyn IsMenuItem>> = Vec::new();
    for (id, label) in status_rows {
        items.push(Box::new(MenuItem::with_id(
            format!("status_{id}"),
            label,
            false,
            None,
        )));
    }
    if !status_rows.is_empty() {
        items.push(Box::new(PredefinedMenuItem::separator()));
    }
    items.push(Box::new(MenuItem::with_id(
        REFRESH,
        text(LocaleKey::TrayRefreshAll),
        true,
        None,
    )));
    items.push(Box::new(MenuItem::with_id(
        OPEN,
        text(LocaleKey::TrayPopOutDashboard),
        true,
        None,
    )));
    items.push(Box::new(CheckMenuItem::with_id(
        FLOAT_BAR,
        text(LocaleKey::TrayShowFloatBar),
        true,
        s.float_bar_enabled,
        None,
    )));
    items.push(Box::new(PredefinedMenuItem::separator()));
    let providers = Submenu::new(text(LocaleKey::TrayProviders), true);
    for id in ProviderId::all() {
        let name = id.cli_name();
        let item = CheckMenuItem::with_id(
            format!("{TOGGLE_PROVIDER}{name}"),
            id.display_name(),
            true,
            s.enabled_providers.contains(name),
            None,
        );
        providers.append(&item).ok()?;
    }
    items.push(Box::new(providers));
    items.push(Box::new(PredefinedMenuItem::separator()));
    for (id, key) in [
        (SETTINGS, LocaleKey::TraySettings),
        (CHECK_UPDATES, LocaleKey::TrayCheckForUpdates),
        (ABOUT, LocaleKey::MenuAbout),
    ] {
        items.push(Box::new(MenuItem::with_id(id, text(key), true, None)));
    }
    items.push(Box::new(PredefinedMenuItem::separator()));
    items.push(Box::new(MenuItem::with_id(
        QUIT,
        text(LocaleKey::MenuQuit),
        true,
        None,
    )));
    let refs: Vec<&dyn IsMenuItem> = items.iter().map(|b| b.as_ref()).collect();
    menu.append_items(&refs).ok()?;
    Some(menu)
}

pub fn install(cx: &mut App) {
    let settings = Settings::load();
    let store = crate::store(cx);
    let s = store.read(cx);
    let plan = crate::tray_plan::resolve(&settings, &s.providers);
    let tip = crate::tray_plan::tooltip(&settings, &s.providers);
    // Windows 11 puts the text an icon has when it appears on the taskbar before
    // every later tooltip in its accessible name. Adding a pinned icon without
    // text avoids that; an icon pinned while the app runs still gets it.
    let mut builder = TrayIconBuilder::new().with_menu_on_left_click(false);
    if let Some(menu) = build_menu(&settings, &plan.status_rows) {
        proof_dump(&menu, &tip);
        builder = builder.with_menu(Box::new(menu));
    }
    if let Some(icon) = icon_of(&plan) {
        builder = builder.with_icon(icon);
    }
    let icon = match builder.build() {
        Ok(icon) => {
            let _ = icon.set_tooltip(Some(tip));
            Some(icon)
        }
        Err(e) => {
            eprintln!("tray: {e}");
            None
        }
    };
    cx.set_global(Tray(icon));

    // Both handlers run on the UI thread's message loop; the channel hands
    // the events to a GPUI task, so idle stays at zero wakeups.
    let (tx, mut rx) = mpsc::unbounded::<Event>();
    let tray_tx = tx.clone();
    TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
        if let TrayIconEvent::Click {
            button: MouseButton::Left,
            button_state: MouseButtonState::Up,
            rect,
            ..
        } = event
        {
            let _ = tray_tx.unbounded_send(Event::Toggle(Anchor {
                x: rect.position.x as f32,
                y: rect.position.y as f32,
                w: rect.size.width as f32,
                h: rect.size.height as f32,
            }));
        }
    }));
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        let id = event.id.as_ref();
        let msg = match id {
            OPEN => Event::Open,
            REFRESH => Event::Refresh,
            FLOAT_BAR => Event::FloatBar,
            QUIT => Event::Quit,
            SETTINGS => Event::Settings,
            CHECK_UPDATES | ABOUT => Event::About,
            _ => match id.strip_prefix(TOGGLE_PROVIDER) {
                Some(p) => Event::ToggleProvider(p.to_string()),
                None => return,
            },
        };
        let _ = tx.unbounded_send(msg);
    }));
    cx.spawn(async move |cx| {
        while let Some(event) = rx.next().await {
            cx.update(|cx| match event {
                Event::Toggle(anchor) => crate::toggle_flyout(Some(anchor), cx),
                Event::Open => crate::show_flyout(cx),
                Event::Refresh => crate::refresh_all(cx),
                Event::FloatBar => {
                    crate::floatbar::toggle(cx);
                    sync(cx);
                }
                Event::ToggleProvider(id) => toggle_provider(&id, cx),
                Event::Settings => {
                    crate::settings_window::open(crate::settings_window::Pane::General, cx)
                }
                Event::About => {
                    crate::settings_window::open(crate::settings_window::Pane::About, cx)
                }
                Event::Quit => crate::quit(cx),
            });
        }
    })
    .detach();
}

/// tray_bridge MenuAction::ToggleProvider: flip, save, drop a disabled
/// provider's card, refresh.
pub(crate) fn toggle_provider(id: &str, cx: &mut App) {
    let mut enable = false;
    let saved = Settings::update(|settings| {
        enable = !settings.enabled_providers.remove(id);
        if enable {
            settings.enabled_providers.insert(id.to_string());
        }
    });
    if let Err(e) = saved {
        eprintln!("tray: save settings: {e}");
        sync(cx);
        return;
    }
    if enable {
        if let Some(id) = codexbar::core::ProviderId::from_cli_name(id) {
            crate::provider_enabled_during_round(cx, id);
        }
    } else {
        let store = crate::store(cx);
        store.update(cx, |s, cx| {
            s.providers.retain(|p| p.id != id);
            cx.notify();
        });
    }
    crate::refresh_all(cx);
    sync(cx);
}

/// Redraw the icon, tooltip and menu from the store and saved settings.
pub fn sync(cx: &mut App) {
    // No tray icon (not created yet, creation failed, or a view test): nothing
    // to update, so skip the settings load and the native menu build.
    let Some(Tray(Some(tray))) = cx.try_global::<Tray>() else {
        return;
    };
    let settings = Settings::load();
    let s = crate::store(cx).read(cx);
    let plan = crate::tray_plan::resolve(&settings, &s.providers);
    let tip = crate::tray_plan::tooltip(&settings, &s.providers);
    if let Some(icon) = icon_of(&plan) {
        let _ = tray.set_icon(Some(icon));
    }
    let _ = tray.set_tooltip(Some(tip.clone()));
    if let Some(menu) = build_menu(&settings, &plan.status_rows) {
        proof_dump(&menu, &tip);
        tray.set_menu(Some(Box::new(menu)));
    }
}

/// Proof only: CODEXBAR_PROOF_TRAY_MENU_DUMP=<absolute path> writes the
/// installed menu in the Tauri shell's proof_tray_menu JSON shape, plus the
/// tooltip, after every rebuild. Read back from the native menu objects.
fn proof_dump(menu: &Menu, tooltip: &str) {
    use tray_icon::menu::MenuItemKind;
    if std::env::var_os("CODEXBAR_PROOF_MODE").is_none() {
        return;
    }
    let Some(path) =
        std::env::var_os("CODEXBAR_PROOF_TRAY_MENU_DUMP").map(std::path::PathBuf::from)
    else {
        return;
    };
    if !path.is_absolute() {
        return;
    }
    fn node(item: &MenuItemKind) -> serde_json::Value {
        let (id, text, kind, enabled, checked, children) = match item {
            MenuItemKind::MenuItem(i) => (
                Some(i.id().0.clone()),
                i.text(),
                "item",
                i.is_enabled(),
                None,
                vec![],
            ),
            MenuItemKind::Check(i) => (
                Some(i.id().0.clone()),
                i.text(),
                "check",
                i.is_enabled(),
                Some(i.is_checked()),
                vec![],
            ),
            MenuItemKind::Submenu(i) => (
                Some(i.id().0.clone()),
                i.text(),
                "submenu",
                i.is_enabled(),
                None,
                i.items().iter().map(node).collect(),
            ),
            MenuItemKind::Predefined(_) => (None, String::new(), "separator", true, None, vec![]),
            MenuItemKind::Icon(i) => (
                Some(i.id().0.clone()),
                i.text(),
                "icon",
                i.is_enabled(),
                None,
                vec![],
            ),
        };
        serde_json::json!({ "id": id, "text": text, "kind": kind, "enabled": enabled, "checked": checked, "children": children })
    }
    let items: Vec<_> = menu.items().iter().map(node).collect();
    let doc = serde_json::json!({ "items": items, "tooltip": tooltip });
    let _ = std::fs::write(path, serde_json::to_string_pretty(&doc).unwrap_or_default());
}

/// Drop the icon before exit so Windows doesn't leave a ghost icon.
pub fn remove(cx: &mut App) {
    if cx.has_global::<Tray>() {
        cx.set_global(Tray(None));
    }
}
