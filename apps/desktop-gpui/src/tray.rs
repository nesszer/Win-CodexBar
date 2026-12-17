//! Tray icon and menu (tray-icon crate). Icon pixels come from the shared
//! codexbar::tray renderer, like the Tauri shell's tray_bridge. Left click
//! toggles the flyout; the right-click menu opens it, refreshes, toggles the
//! float bar or quits.
//! Not ported yet: the icon mode, provider choice and pace tint settings, and
//! the per-provider menu rows of tray_menu.rs.

use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, Global};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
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
    Quit,
}

struct Tray(Option<TrayIcon>);
impl Global for Tray {}

const OPEN: &str = "open";
const REFRESH: &str = "refresh";
const QUIT: &str = "quit";
const FLOAT_BAR: &str = "floatbar";

fn icon_for(providers: &[crate::model::Provider]) -> Option<Icon> {
    // First provider with data; grey error icon when none has any.
    let shown = providers
        .iter()
        .find(|p| p.error.is_none() && !p.windows.is_empty());
    let (session, weekly, error) = match shown {
        Some(p) => (
            p.windows.first().map_or(0.0, |(_, w, _)| w.used),
            p.windows.get(1).map(|(_, w, _)| w.used),
            false,
        ),
        None => (0.0, None, true),
    };
    let (rgba, w, h) = codexbar::tray::render_bar_icon_rgba(session, weekly, error);
    Icon::from_rgba(rgba, w, h).ok()
}

fn tooltip_for(providers: &[crate::model::Provider], refreshing: bool) -> String {
    let mut tip = String::from("CodexBar");
    for p in providers {
        let line = match (&p.error, p.windows.first()) {
            (Some(_), _) => format!("\n{}: error", p.name),
            (None, Some((label, w, _))) => {
                format!(
                    "\n{}: {} {}% left",
                    p.name,
                    label,
                    (100.0 - w.used).clamp(0.0, 100.0).round()
                )
            }
            (None, None) => format!("\n{}: no data", p.name),
        };
        tip.push_str(&line);
    }
    if providers.is_empty() {
        tip.push_str(if refreshing {
            "\nRefreshing..."
        } else {
            "\nNo providers"
        });
    }
    // Windows caps tray tooltips at 127 UTF-16 units.
    tip.chars().take(120).collect()
}

pub fn install(cx: &mut App) {
    let menu = Menu::new();
    let items = [
        MenuItem::with_id(OPEN, "Open CodexBar", true, None),
        MenuItem::with_id(REFRESH, "Refresh", true, None),
    ];
    let float_bar = MenuItem::with_id(FLOAT_BAR, "Float bar", true, None);
    let quit = MenuItem::with_id(QUIT, "Quit", true, None);
    let appended = menu
        .append_items(&[
            &items[0],
            &items[1],
            &float_bar,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .is_ok();
    let store = crate::store(cx);
    let s = store.read(cx);
    let mut builder = TrayIconBuilder::new()
        .with_tooltip(tooltip_for(&s.providers, true))
        .with_menu_on_left_click(false);
    if appended {
        builder = builder.with_menu(Box::new(menu));
    }
    if let Some(icon) = icon_for(&s.providers) {
        builder = builder.with_icon(icon);
    }
    let icon = match builder.build() {
        Ok(icon) => Some(icon),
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
        let msg = match event.id.as_ref() {
            OPEN => Event::Open,
            REFRESH => Event::Refresh,
            FLOAT_BAR => Event::FloatBar,
            QUIT => Event::Quit,
            _ => return,
        };
        let _ = tx.unbounded_send(msg);
    }));
    cx.spawn(async move |cx| {
        while let Some(event) = rx.next().await {
            let done = cx.update(|cx| match event {
                Event::Toggle(anchor) => crate::toggle_flyout(Some(anchor), cx),
                Event::Open => crate::show_flyout(cx),
                Event::Refresh => crate::refresh_all(cx),
                Event::FloatBar => crate::floatbar::toggle(cx),
                Event::Quit => crate::quit(cx),
            });
            let _ = done;
        }
    })
    .detach();
}

/// Redraw the icon and tooltip from the store.
pub fn sync(cx: &mut App) {
    let s = crate::store(cx).read(cx);
    let icon = icon_for(&s.providers);
    let tip = tooltip_for(&s.providers, s.refreshing);
    if let Some(Tray(Some(tray))) = cx.try_global::<Tray>() {
        if let Some(icon) = icon {
            let _ = tray.set_icon(Some(icon));
        }
        let _ = tray.set_tooltip(Some(tip));
    }
}

/// Drop the icon before exit so Windows doesn't leave a ghost icon.
pub fn remove(cx: &mut App) {
    if cx.has_global::<Tray>() {
        cx.set_global(Tray(None));
    }
}
