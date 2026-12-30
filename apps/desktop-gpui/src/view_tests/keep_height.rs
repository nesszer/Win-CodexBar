//! Settings > Menu > "Keep panel height when switching tabs" in the flyout.

use codexbar::settings::Settings;
use gpui::{KeyUpEvent, Keystroke, TestAppContext, WindowHandle};

use super::focus::{focused_label, open_settings_on};
use crate::settings_window::Pane;
use crate::{FlyoutMode, Panel, model};

/// Two providers, so Overview is taller than either provider's own tab.
const SEED: &str = r#"[
    { "providerId": "codex",
      "primary": { "usedPercent": 42.0, "windowMinutes": 300 },
      "secondary": { "usedPercent": 10.0, "windowMinutes": 10080 } },
    { "providerId": "claude",
      "primary": { "usedPercent": 20.0, "windowMinutes": 300 } }
]"#;

/// Puts the shared settings back when a test ends, also after a failed assert.
struct Restore(Settings);

impl Drop for Restore {
    fn drop(&mut self) {
        if let Err(e) = self.0.save() {
            eprintln!("restore settings: {e:#}");
        }
    }
}

fn save_keep(on: bool) {
    let mut s = Settings::load();
    s.tray_panel_keep_height = on;
    // The flyout would otherwise scan the real usage logs.
    s.cost_usage_enabled = false;
    s.save().expect("settings save");
}

pub(super) fn open_flyout() -> (WindowHandle<Panel>, TestAppContext) {
    open_flyout_growing(false)
}

fn open_flyout_growing(up: bool) -> (WindowHandle<Panel>, TestAppContext) {
    let mut cx = super::test_cx();
    let providers = model::load_providers_from(SEED);
    assert_eq!(providers.len(), 2, "the seed has two providers");
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|window, cx| {
        let parts = crate::flyout_parts(cx, &Settings::load());
        let mode = FlyoutMode::Live {
            blur_dismiss: false,
        };
        crate::build_panel(parts, up, mode, window, cx)
    });
    cx.run_until_parked();
    (window, cx)
}

/// Shows a tab (None is Overview) and returns the window height after it settles.
fn show(window: WindowHandle<Panel>, cx: &mut TestAppContext, tab: Option<usize>) -> f32 {
    window
        .update(cx, |panel, window, cx| panel.select(tab, window, cx))
        .expect("the flyout stays open");
    height(window, cx)
}

fn height(window: WindowHandle<Panel>, cx: &mut TestAppContext) -> f32 {
    cx.run_until_parked();
    window
        .update(cx, |_, window, _| f32::from(window.bounds().size.height))
        .expect("the flyout stays open")
}

/// (Overview, first provider) heights with the setting off.
fn natural_heights() -> (f32, f32) {
    save_keep(false);
    let (window, mut cx) = open_flyout();
    show(window, &mut cx, Some(0));
    let overview = show(window, &mut cx, None);
    let provider = show(window, &mut cx, Some(0));
    assert!(
        provider < overview,
        "off: {provider} should be under {overview}"
    );
    (overview, provider)
}

#[test]
fn on_never_shrinks_but_still_grows() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    let (overview, provider) = natural_heights();

    save_keep(true);
    let (window, mut cx) = open_flyout();
    // The very first switch already keeps the height the flyout opened at.
    assert_eq!(show(window, &mut cx, Some(0)), overview);
    assert_eq!(show(window, &mut cx, None), overview);

    let (window, mut cx) = open_flyout();
    window
        .update(&mut cx, |panel, _, _| {
            // As if this opening had started on the short tab.
            panel.held_height = provider;
        })
        .expect("the flyout stays open");
    assert_eq!(show(window, &mut cx, Some(0)), provider);
    assert_eq!(show(window, &mut cx, None), overview, "it still grows");
}

#[test]
fn a_change_applies_to_the_open_flyout() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    let (overview, provider) = natural_heights();

    let (window, mut cx) = open_flyout();
    assert_eq!(show(window, &mut cx, Some(0)), provider);
    assert_eq!(show(window, &mut cx, None), overview);
    save_keep(true);
    cx.update(crate::settings_changed);
    assert_eq!(show(window, &mut cx, Some(0)), overview, "turned on");
    save_keep(false);
    cx.update(crate::settings_changed);
    assert_eq!(height(window, &mut cx), provider, "turned off");
}

/// Refits that follow each other before the window has moved still end on the same bottom edge.
#[test]
fn quick_height_changes_keep_the_bottom_edge() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    let (overview, provider) = natural_heights();

    let (window, mut cx) = open_flyout_growing(true);
    window
        .update(&mut cx, |panel, window, cx| {
            let top = f32::from(window.bounds().origin.y);
            let bottom = top + overview;
            panel.bottom = Some(bottom);
            for (tab, h) in [(Some(0), provider), (None, overview), (Some(0), provider)] {
                panel.select(tab, window, cx);
                let (_, y) = panel.reanchored_to.expect("the refit moves the panel");
                assert_eq!(y + h, bottom, "tab {tab:?}");
            }
        })
        .expect("the flyout stays open");
}

/// Right after opening, only a move the user started lets go of the bottom edge.
#[test]
fn an_early_drag_lets_go_of_the_bottom_edge() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());

    let (window, mut cx) = open_flyout_growing(true);
    window
        .update(&mut cx, |panel, window, cx| {
            panel.movable = true;
            panel.bottom = Some(900.0);
            cx.default_global::<crate::Flyout>().gesture_began = None;
            panel.on_bounds(window, cx);
            assert_eq!(panel.bottom, Some(900.0), "the flyout being placed");

            let before = panel
                .opened_at
                .checked_sub(std::time::Duration::from_secs(1));
            cx.default_global::<crate::Flyout>().gesture_began = before;
            panel.on_bounds(window, cx);
            assert_eq!(panel.bottom, Some(900.0), "a drag of the last flyout");

            cx.default_global::<crate::Flyout>().gesture_began = Some(std::time::Instant::now());
            panel.on_bounds(window, cx);
            assert_eq!(panel.bottom, None, "a drag");
            cx.default_global::<crate::Flyout>().gesture_began = None;
        })
        .expect("the flyout stays open");
}

/// Tab reaches the Menu pane's switch, and Enter turns it on and saves it.
#[test]
fn the_menu_switch_saves() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_keep(false);
    let (_window, mut cx) = open_settings_on(Pane::Menu);
    let reached = (0..200).any(|_| {
        cx.simulate_keystrokes("tab");
        cx.run_until_parked();
        focused_label(&mut cx).as_deref() == Some("Keep panel height when switching tabs")
    });
    assert!(reached, "Tab reaches the switch");
    // gpui turns Enter into a click on key-up; simulate_keystrokes sends only key-down.
    cx.simulate_keystrokes("enter");
    cx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("a key name"),
    });
    cx.run_until_parked();
    assert!(Settings::load().tray_panel_keep_height);
}
