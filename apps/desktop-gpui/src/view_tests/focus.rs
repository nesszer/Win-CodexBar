//! Keyboard focus checks on gpui's test platform: Tab and Shift-Tab move
//! through the Settings controls, and Enter on the focused About tab opens it.

use codexbar::locale::{LocaleKey, current_language, get_text};
use gpui::{
    FocusHandle, KeyBinding, KeyUpEvent, Keystroke, Modifiers, VisualTestContext, WindowHandle,
    point, px,
};
use serde_json::Value;

use super::a11y::tree_json;
use crate::press::tests::press_from_reader;
use crate::settings_window::{Pane, SettingsView};
use crate::{FocusNextControl, FocusPrevControl};

fn open_settings() -> (WindowHandle<SettingsView>, VisualTestContext) {
    open_settings_on(Pane::General)
}

pub(super) fn open_settings_on(pane: Pane) -> (WindowHandle<SettingsView>, VisualTestContext) {
    let mut cx = super::test_cx();
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        // The app binds these in main; the test app skips main, so bind the same keys here.
        app.bind_keys([
            KeyBinding::new("tab", FocusNextControl, None),
            KeyBinding::new("shift-tab", FocusPrevControl, None),
        ]);
    });
    let window = cx.add_window(move |window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    let vcx = VisualTestContext::from_window(window.into(), &cx);
    (window, vcx)
}

fn focused_handle(vcx: &mut VisualTestContext) -> Option<FocusHandle> {
    vcx.update(|window, cx| window.focused(cx))
}

/// The accessible label of the control that has keyboard focus, read from the a11y tree.
pub(super) fn focused_label(vcx: &mut VisualTestContext) -> Option<String> {
    // The key press already redrew the window, so read that frame; the first call has no tree yet.
    let current = vcx.update(|window, _| window.debug_a11y_tree_json());
    let json = match current {
        Some(json) => json,
        None => tree_json(vcx),
    };
    let tree: Value = serde_json::from_str(&json).expect("the tree is valid JSON");
    let key = tree["gpui_focus"].as_str()?;
    tree["nodes"][key]["aria"]["label"]
        .as_str()
        .map(str::to_owned)
}

#[test]
fn tab_and_shift_tab_move_focus_between_controls() {
    let (_window, mut vcx) = open_settings();
    let mut visited: Vec<FocusHandle> = Vec::new();
    for _ in 0..5 {
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
        let handle = focused_handle(&mut vcx).expect("Tab leaves a control focused");
        if !visited.contains(&handle) {
            visited.push(handle);
        }
    }
    assert!(
        visited.len() >= 4,
        "five Tab presses visit at least 4 controls, got {}",
        visited.len()
    );

    let last = focused_handle(&mut vcx).expect("a control is focused");
    assert_eq!(last, visited[visited.len() - 1]);
    vcx.simulate_keystrokes("shift-tab");
    vcx.run_until_parked();
    let back = focused_handle(&mut vcx).expect("Shift-Tab leaves a control focused");
    assert_eq!(back, visited[visited.len() - 2]);
}

#[test]
fn tab_reaches_the_about_tab_and_enter_opens_it() {
    let (window, mut vcx) = open_settings();
    let mut reached = false;
    for _ in 0..80 {
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
        if focused_label(&mut vcx).as_deref() == Some("About") {
            reached = true;
            break;
        }
    }
    assert!(reached, "Tab reaches the About tab within 80 presses");

    // gpui turns Enter into a click on key-up; simulate_keystrokes sends only key-down.
    vcx.simulate_keystrokes("enter");
    vcx.simulate_event(KeyUpEvent {
        keystroke: Keystroke::parse("enter").expect("enter parses"),
    });
    vcx.run_until_parked();
    let pane = window
        .update(&mut vcx, |view, _, _| view.nav.pane)
        .expect("settings window should stay open");
    assert_eq!(pane, Pane::About);
}

#[test]
fn tab_reaches_the_panel_scale_slider_and_arrows_change_it() {
    // The arrow keys save settings to the shared temp file.
    let _guard = super::save_lock();
    let (window, mut vcx) = open_settings_on(Pane::Menu);
    let mut reached = false;
    for _ in 0..200 {
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
        if focused_label(&mut vcx).as_deref() == Some("Panel scale") {
            reached = true;
            break;
        }
    }
    assert!(
        reached,
        "Tab reaches the Panel scale slider within 200 presses"
    );

    let scale = |vcx: &mut VisualTestContext| {
        window
            .update(vcx, |view, _, _| view.settings.tray_scale_percent)
            .expect("settings window should stay open")
    };
    let before = scale(&mut vcx);
    vcx.simulate_keystrokes("home");
    vcx.run_until_parked();
    let low = scale(&mut vcx);
    assert!(low <= before, "Home moves to the minimum");
    vcx.simulate_keystrokes("right");
    vcx.run_until_parked();
    assert!(scale(&mut vcx) > low, "Right raises the value");
    vcx.simulate_keystrokes("left");
    vcx.run_until_parked();
    assert_eq!(scale(&mut vcx), low, "Left lowers it back");
}

/// Focus that lands on a container, not a control, still has a name to announce.
#[test]
fn containers_that_take_focus_are_named() {
    let (_window, mut vcx) = open_settings();
    assert_eq!(
        focused_label(&mut vcx).as_deref(),
        Some("CodexBar Settings")
    );
    assert!(press_from_reader(&mut vcx, "shortcut-record"));
    let chip = focused_label(&mut vcx).expect("the shortcut chip is named");
    assert!(chip.contains(": "), "it reads the shortcut too: {chip}");
    assert!(press_from_reader(&mut vcx, "switcher-open"));
    assert!(press_from_reader(&mut vcx, "sw-rec-0"));
    assert_eq!(
        focused_label(&mut vcx),
        Some(get_text(current_language(), LocaleKey::SwitcherShortcutsTitle).to_string())
    );

    let (_window, mut vcx) = open_settings_on(Pane::Hooks);
    let pane = get_text(current_language(), LocaleKey::TabHooks).to_string();
    let named = (0..20).any(|step| {
        let at = point(px(500.0), px(80.0 + 20.0 * step as f32));
        vcx.simulate_click(at, Modifiers::default());
        vcx.run_until_parked();
        focused_label(&mut vcx).as_ref() == Some(&pane)
    });
    assert!(named, "a click between the hook controls focuses the pane");

    let (window, cx) = super::keep_height::open_flyout();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    assert_eq!(focused_label(&mut vcx).as_deref(), Some("CodexBar"));
}
