//! Every Settings pane on gpui's test platform.
//! Opening a pane only reads settings (`SettingsView::new` calls `Settings::load`).
//! Nothing here calls `SettingsView::update` or `Settings::save`, so the real file stays untouched.

use gpui::{TestAppContext, WindowHandle};

use super::SEED_SNAPSHOT;
use crate::model;
use crate::settings_window::{Pane, SettingsView};

fn open_pane(cx: &mut TestAppContext, seed: &str, pane: Pane) -> WindowHandle<SettingsView> {
    let window = super::add_settings_window(cx, seed, pane);
    cx.run_until_parked();
    window
}

fn assert_window_renders(cx: &mut TestAppContext, window: WindowHandle<SettingsView>) {
    window
        .update(cx, |_, window, _| window.refresh())
        .expect("settings window should stay open");
    cx.run_until_parked();
}

fn assert_panes_render(seed: &str, panes: &[Pane]) {
    for &pane in panes {
        // Shown only when the test fails, to name the pane that broke.
        println!("rendering {pane:?}");
        let mut cx = super::test_cx();
        let window = open_pane(&mut cx, seed, pane);
        assert_window_renders(&mut cx, window);
    }
}

#[test]
fn settings_panes_render_seeded_data() {
    let providers = model::load_providers_from(SEED_SNAPSHOT);
    assert_eq!(providers.len(), 1, "seed should parse into one provider");
    assert_panes_render(
        SEED_SNAPSHOT,
        &[
            Pane::General,
            Pane::Notifications,
            Pane::MenuBar,
            Pane::Menu,
            Pane::Providers,
        ],
    );
}

#[test]
fn settings_panes_render_with_no_providers() {
    assert_panes_render(
        "[]",
        &[
            Pane::MenuBar,
            Pane::Providers,
            Pane::Advanced,
            Pane::Hooks,
            Pane::About,
        ],
    );
}

#[test]
fn settings_pane_ids_select_their_panes() {
    assert_eq!(Pane::from_id("general"), Pane::General);
    assert_eq!(Pane::from_id("notifications"), Pane::Notifications);
    assert_eq!(Pane::from_id("menuBar"), Pane::MenuBar);
    assert_eq!(Pane::from_id("menu"), Pane::Menu);
    assert_eq!(Pane::from_id("not-a-pane"), Pane::General);
}

fn assert_pane_follows_store_change(pane: Pane) {
    let mut cx = super::test_cx();
    let window = open_pane(&mut cx, SEED_SNAPSHOT, pane);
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
fn settings_notifications_pane_follows_store_change() {
    assert_pane_follows_store_change(Pane::Notifications);
}

#[test]
fn settings_menu_pane_follows_store_change() {
    assert_pane_follows_store_change(Pane::Menu);
}

#[test]
fn settings_providers_inline_error_sets_and_clears() {
    let mut cx = super::test_cx();
    let window = open_pane(&mut cx, "[]", Pane::Providers);

    let has_error = |cx: &mut TestAppContext| {
        window
            .update(cx, |view, _, _| view.prov_error("codex").is_some())
            .expect("settings window should stay open")
    };
    assert!(!has_error(&mut cx), "no error line before one is set");

    window
        .update(&mut cx, |view, _, _| {
            view.prov_error_set("codex", Some("Sign-in expired".to_string()))
        })
        .expect("settings window should stay open");
    assert!(has_error(&mut cx), "error line shows after it is set");

    window
        .update(&mut cx, |view, _, _| view.prov_error_set("codex", None))
        .expect("settings window should stay open");
    assert!(!has_error(&mut cx), "error line clears on None");
}
