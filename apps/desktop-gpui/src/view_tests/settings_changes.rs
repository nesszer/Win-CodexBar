//! GPUI view tests that change settings through `SettingsView::update`.
//! Each saving test holds `super::save_lock()`, because all view tests share one temp settings file.
//! Only settings whose change runs no save follow-up (refresh, float bar, stay awake, currency) are used.

use gpui::{TestAppContext, WindowHandle};

use codexbar::settings::Settings;

use crate::settings_window::{Nav, Pane, SettingsView};

fn open(cx: &mut TestAppContext, pane: Pane) -> WindowHandle<SettingsView> {
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    window
}

/// Applies `change` through the same `update` path the pane controls use, then
/// returns the view's settings and the settings read back from the file.
fn change_and_read_back(
    cx: &mut TestAppContext,
    window: WindowHandle<SettingsView>,
    change: impl FnOnce(&mut Settings),
) -> (Settings, Settings) {
    window
        .update(cx, |view, _, cx| view.update(cx, change))
        .expect("settings window should stay open");
    cx.run_until_parked();
    let viewed = window
        .update(cx, |view, _, _| view.settings.clone())
        .expect("settings window should stay open");
    (viewed, Settings::load())
}

fn nav_state(
    cx: &mut TestAppContext,
    window: WindowHandle<SettingsView>,
) -> (Nav, Vec<Nav>, Vec<Nav>) {
    window
        .update(cx, |view, _, _| {
            (view.nav.clone(), view.back.clone(), view.forward.clone())
        })
        .expect("settings window should stay open")
}

#[test]
fn settings_navigation_moves_back_and_forward() {
    let mut cx = super::test_cx();
    let window = open(&mut cx, Pane::General);
    let general = Nav {
        pane: Pane::General,
        provider: None,
    };
    let notifications = Nav {
        pane: Pane::Notifications,
        provider: None,
    };
    let menu = Nav {
        pane: Pane::Menu,
        provider: None,
    };

    window
        .update(&mut cx, |view, _, cx| {
            view.navigate(notifications.clone(), cx)
        })
        .expect("settings window should stay open");
    window
        .update(&mut cx, |view, _, cx| view.navigate(menu.clone(), cx))
        .expect("settings window should stay open");
    assert_eq!(
        nav_state(&mut cx, window),
        (
            menu.clone(),
            vec![general.clone(), notifications.clone()],
            vec![]
        )
    );

    window
        .update(&mut cx, |view, _, cx| view.go_back(cx))
        .expect("settings window should stay open");
    assert_eq!(
        nav_state(&mut cx, window),
        (
            notifications.clone(),
            vec![general.clone()],
            vec![menu.clone()]
        )
    );

    window
        .update(&mut cx, |view, _, cx| view.go_forward(cx))
        .expect("settings window should stay open");
    assert_eq!(
        nav_state(&mut cx, window),
        (menu, vec![general, notifications], vec![])
    );
}

#[test]
fn settings_general_start_minimized_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::General);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.start_minimized)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.start_minimized = on);
    assert_eq!(viewed.start_minimized, on);
    assert_eq!(saved.start_minimized, on);
}

#[test]
fn settings_menu_bar_color_pace_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::MenuBar);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.menu_bar_color_pace)
        .expect("settings window should stay open");

    let (viewed, saved) =
        change_and_read_back(&mut cx, window, move |s| s.menu_bar_color_pace = on);
    assert_eq!(viewed.menu_bar_color_pace, on);
    assert_eq!(saved.menu_bar_color_pace, on);
}

#[test]
fn settings_menu_bar_color_by_provider_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::MenuBar);
    let on = !window
        .update(&mut cx, |view, _, _| {
            view.settings.menu_bar_color_by_provider
        })
        .expect("settings window should stay open");

    let (viewed, saved) =
        change_and_read_back(&mut cx, window, move |s| s.menu_bar_color_by_provider = on);
    assert_eq!(viewed.menu_bar_color_by_provider, on);
    assert_eq!(saved.menu_bar_color_by_provider, on);
}

#[test]
fn settings_menu_refresh_on_open_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Menu);
    let on = !window
        .update(&mut cx, |view, _, _| {
            view.settings.refresh_all_providers_on_menu_open
        })
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| {
        s.refresh_all_providers_on_menu_open = on
    });
    assert_eq!(viewed.refresh_all_providers_on_menu_open, on);
    assert_eq!(saved.refresh_all_providers_on_menu_open, on);
}

#[test]
fn settings_notifications_show_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Notifications);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.show_notifications)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.show_notifications = on);
    assert_eq!(viewed.show_notifications, on);
    assert_eq!(saved.show_notifications, on);
}

#[test]
fn settings_notifications_sound_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Notifications);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.sound_enabled)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.sound_enabled = on);
    assert_eq!(viewed.sound_enabled, on);
    assert_eq!(saved.sound_enabled, on);
}

#[test]
fn settings_advanced_hide_personal_info_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Advanced);
    let on = !window
        .update(&mut cx, |view, _, _| view.settings.hide_personal_info)
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| s.hide_personal_info = on);
    assert_eq!(viewed.hide_personal_info, on);
    assert_eq!(saved.hide_personal_info, on);
}

#[test]
fn settings_advanced_error_reporting_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Advanced);
    let off = window
        .update(&mut cx, |view, _, _| view.settings.error_reporting_enabled)
        .expect("settings window should stay open");
    assert!(!off, "error reporting is off by default");

    window
        .update(&mut cx, |view, _, cx| view.set_error_reporting(true, cx))
        .expect("settings window should stay open");
    cx.run_until_parked();
    assert!(Settings::load().error_reporting_enabled);

    let (viewed, saved) = change_and_read_back(&mut cx, window, |s| {
        s.hide_personal_info = !s.hide_personal_info
    });
    assert!(viewed.error_reporting_enabled);
    assert!(saved.error_reporting_enabled);

    window
        .update(&mut cx, |view, _, cx| view.set_error_reporting(false, cx))
        .expect("settings window should stay open");
    cx.run_until_parked();
    assert!(!Settings::load().error_reporting_enabled);
    assert!(Settings::load().error_reporting_prompted);
}

#[test]
fn settings_providers_sort_alphabetically_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Providers);
    let on = !window
        .update(&mut cx, |view, _, _| {
            view.settings.providers_sorted_alphabetically
        })
        .expect("settings window should stay open");

    let (viewed, saved) = change_and_read_back(&mut cx, window, move |s| {
        s.providers_sorted_alphabetically = on
    });
    assert_eq!(viewed.providers_sorted_alphabetically, on);
    assert_eq!(saved.providers_sorted_alphabetically, on);
}

#[test]
fn settings_providers_order_change_saves() {
    let mut cx = super::test_cx();
    let _guard = super::save_lock();
    let window = open(&mut cx, Pane::Providers);
    let mut order = window
        .update(&mut cx, |view, _, _| view.settings.provider_order.clone())
        .expect("settings window should stay open");
    order.reverse();

    let reversed = order.clone();
    let (viewed, _saved) =
        change_and_read_back(&mut cx, window, move |s| s.provider_order = reversed);
    assert_eq!(viewed.provider_order, order);
}
