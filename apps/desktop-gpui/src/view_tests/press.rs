//! Presses from a screen reader: they reach controls scrolled out of view, and
//! not controls that are turned off or behind a dialog.

use codexbar::settings::Settings;

use super::focus::open_settings_on;
use crate::press::tests::press_from_reader;
use crate::settings_window::Pane;

/// Puts the shared settings back when a test ends, also after a failed assert.
struct Restore(Settings);

impl Drop for Restore {
    fn drop(&mut self) {
        if let Err(e) = self.0.save() {
            eprintln!("restore settings: {e:#}");
        }
    }
}

fn save(change: impl FnOnce(&mut Settings)) {
    let mut s = Settings::load();
    change(&mut s);
    s.save().expect("settings save");
}

#[test]
fn a_switch_out_of_view_saves() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save(|s| s.tray_panel_keep_height = false);
    let (_window, mut cx) = open_settings_on(Pane::Menu);
    assert!(press_from_reader(&mut cx, "menu-panel-keep-height"));
    assert!(Settings::load().tray_panel_keep_height, "turned on");
    assert!(press_from_reader(&mut cx, "menu-panel-keep-height"));
    assert!(!Settings::load().tray_panel_keep_height, "turned off again");
}

#[test]
fn a_disabled_switch_has_no_press() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save(|s| s.float_bar_enabled = false);
    let (_window, mut cx) = open_settings_on(Pane::Menu);
    assert!(!press_from_reader(&mut cx, "menu-float-cost"));

    save(|s| s.float_bar_enabled = true);
    let (_window, mut cx) = open_settings_on(Pane::Menu);
    assert!(press_from_reader(&mut cx, "menu-float-cost"));
}

#[test]
fn a_dialog_blocks_the_controls_behind_it() {
    let _guard = super::save_lock();
    let (_window, mut cx) = open_settings_on(Pane::General);
    assert!(press_from_reader(&mut cx, "switcher-open"));
    assert!(!press_from_reader(&mut cx, "switcher-open"), "behind");
    assert!(!press_from_reader(&mut cx, "pane-About"), "behind");
    assert!(press_from_reader(&mut cx, "switcher-done"), "in the dialog");
    assert!(press_from_reader(&mut cx, "pane-About"), "closed");
}
