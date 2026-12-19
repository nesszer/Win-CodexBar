//! Settings panes General, Notifications, Menu bar and Menu on gpui's test platform.
//! Opening a pane only reads settings (`SettingsView::new` calls `Settings::load`).
//! Nothing here calls `SettingsView::update` or `Settings::save`, so the real file stays untouched.

use gpui::{TestAppContext, WindowHandle};

use super::SEED_SNAPSHOT;
use crate::model;
use crate::settings_window::{Pane, SettingsView};

fn seed_store(cx: &mut TestAppContext, raw: &str) {
    let providers = model::load_providers_from(raw);
    cx.update(|app| crate::install_store(providers, None, None, app));
}

fn open_pane(cx: &mut TestAppContext, pane: Pane) -> WindowHandle<SettingsView> {
    let window = cx.add_window(|window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    window
}

fn assert_window_renders(cx: &mut TestAppContext, window: WindowHandle<SettingsView>) {
    window
        .update(cx, |_, window, _| window.refresh())
        .expect("settings window should stay open");
    cx.run_until_parked();
}

#[test]
fn settings_general_pane_renders_seeded_data() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, SEED_SNAPSHOT);
    let window = open_pane(&mut cx, Pane::General);
    assert_window_renders(&mut cx, window);
}

#[test]
fn settings_notifications_pane_renders_seeded_data() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, SEED_SNAPSHOT);
    let window = open_pane(&mut cx, Pane::Notifications);
    assert_window_renders(&mut cx, window);
}

#[test]
fn settings_menu_bar_pane_renders_seeded_data() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, SEED_SNAPSHOT);
    let window = open_pane(&mut cx, Pane::MenuBar);
    assert_window_renders(&mut cx, window);
}

#[test]
fn settings_menu_pane_renders_seeded_data() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, SEED_SNAPSHOT);
    let window = open_pane(&mut cx, Pane::Menu);
    assert_window_renders(&mut cx, window);
}

#[test]
fn settings_menu_bar_pane_renders_with_no_providers() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, "[]");
    let window = open_pane(&mut cx, Pane::MenuBar);
    assert_window_renders(&mut cx, window);
}

#[test]
fn settings_pane_ids_select_their_panes() {
    assert_eq!(Pane::from_id("general"), Pane::General);
    assert_eq!(Pane::from_id("notifications"), Pane::Notifications);
    assert_eq!(Pane::from_id("menuBar"), Pane::MenuBar);
    assert_eq!(Pane::from_id("menu"), Pane::Menu);
    assert_eq!(Pane::from_id("not-a-pane"), Pane::General);
}

#[test]
fn settings_notifications_pane_follows_store_change() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, SEED_SNAPSHOT);
    let window = open_pane(&mut cx, Pane::Notifications);
    cx.update(|app| {
        let store = crate::store(app);
        store.update(app, |s, cx| {
            s.providers.clear();
            cx.notify();
        });
        assert!(store.read(app).providers.is_empty());
    });
    cx.run_until_parked();
    assert_window_renders(&mut cx, window);
}

#[test]
fn settings_menu_pane_follows_store_change() {
    let mut cx = TestAppContext::single();
    seed_store(&mut cx, SEED_SNAPSHOT);
    let window = open_pane(&mut cx, Pane::Menu);
    cx.update(|app| {
        let store = crate::store(app);
        store.update(app, |s, cx| {
            s.providers.clear();
            cx.notify();
        });
        assert!(store.read(app).providers.is_empty());
    });
    cx.run_until_parked();
    assert_window_renders(&mut cx, window);
}
