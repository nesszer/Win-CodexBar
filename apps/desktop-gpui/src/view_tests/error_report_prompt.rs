//! The flyout's one-time error report question: when it shows, and what each answer saves.

use codexbar::locale::{LocaleKey, current_language, get_text};
use codexbar::settings::Settings;
use gpui::{KeyBinding, KeyUpEvent, Keystroke, VisualTestContext, WindowHandle};

use super::a11y::{aria_labels, tree_json, unlabeled_controls};
use super::keyboard::mouse_only_controls;
use crate::error_report_prompt::{TEST_DSN, height};
use crate::settings_window::{Pane, SettingsView};
use crate::{FlyoutMode, FocusNextControl, Panel};

const DSN: &str = "https://public@example.invalid/1";

/// Puts the shared settings back when a test ends, also after a failed assert.
struct Restore(Settings);

impl Drop for Restore {
    fn drop(&mut self) {
        if let Err(e) = self.0.save_with_error_reporting_choice() {
            eprintln!("restore settings: {e:#}");
        }
    }
}

fn save_answer(enabled: bool, prompted: bool) {
    let mut s = Settings::load();
    s.error_reporting_enabled = enabled;
    s.error_reporting_prompted = prompted;
    // The flyout would otherwise scan the real usage logs.
    s.cost_usage_enabled = false;
    s.save_with_error_reporting_choice().expect("settings save");
}

fn open_flyout(dsn: Option<&'static str>) -> (WindowHandle<Panel>, VisualTestContext) {
    TEST_DSN.set(dsn);
    let mut cx = super::test_cx();
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        app.bind_keys([KeyBinding::new("tab", FocusNextControl, None)]);
    });
    let window = cx.add_window(|window, cx| {
        let parts = crate::flyout_parts(cx, &Settings::load());
        let mode = FlyoutMode::Live {
            blur_dismiss: false,
        };
        crate::build_panel(parts, false, mode, window, cx)
    });
    cx.run_until_parked();
    let vcx = VisualTestContext::from_window(window.into(), &cx);
    (window, vcx)
}

/// The card is the one labeled with the prompt's title.
fn asks(cx: &mut VisualTestContext) -> bool {
    let title = get_text(current_language(), LocaleKey::ErrorReportingPromptTitle).to_string();
    aria_labels(&tree_json(cx)).contains(&title)
}

fn press(cx: &mut VisualTestContext, key: &'static str) {
    cx.simulate_keystrokes(key);
    let keystroke = Keystroke::parse(key).expect("a key name");
    cx.simulate_event(KeyUpEvent { keystroke });
    cx.run_until_parked();
}

#[test]
fn asks_only_in_a_build_with_a_dsn() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_answer(false, false);
    for (dsn, shown) in [(None, false), (Some("  "), false), (Some(DSN), true)] {
        let (_, mut cx) = open_flyout(dsn);
        assert_eq!(asks(&mut cx), shown, "dsn {dsn:?}");
    }
}

#[test]
fn does_not_ask_once_answered_or_on() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    for (enabled, prompted) in [(false, true), (true, false), (true, true)] {
        save_answer(enabled, prompted);
        let (_, mut cx) = open_flyout(Some(DSN));
        assert!(!asks(&mut cx), "enabled {enabled}, prompted {prompted}");
    }
}

#[test]
fn each_button_saves_its_answer_and_closes_the_card() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    // The card's buttons are the flyout's first two Tab stops.
    for (tabs, enabled) in [(1, true), (2, false)] {
        save_answer(false, false);
        let (window, mut cx) = open_flyout(Some(DSN));
        for _ in 0..tabs {
            press(&mut cx, "tab");
        }
        press(&mut cx, "enter");
        let saved = Settings::load();
        assert_eq!(saved.error_reporting_enabled, enabled, "{tabs} tabs");
        assert!(saved.error_reporting_prompted, "{tabs} tabs");
        assert!(!asks(&mut cx), "{tabs} tabs: the card is gone");
        let focused = window
            .update(&mut cx, |panel, window, _| panel.focus.is_focused(window))
            .expect("the flyout stays open");
        assert!(focused, "{tabs} tabs: the panel has the keyboard again");
    }
}

/// Settings that cannot be read are never overwritten, so the save fails.
#[test]
fn a_failed_save_keeps_the_card_for_another_try() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_answer(false, false);
    let path = Settings::settings_path().expect("a settings path");
    let (_, mut cx) = open_flyout(Some(DSN));

    std::fs::write(&path, "{ broken").expect("break the settings file");
    press(&mut cx, "tab");
    press(&mut cx, "enter");
    assert!(asks(&mut cx), "the card stays after a failed save");
    let on_disk = std::fs::read_to_string(&path).expect("read the settings file");
    assert_eq!(on_disk, "{ broken", "the file is left alone");

    std::fs::remove_file(&path).expect("clear the broken file");
    save_answer(false, false);
    // The button kept the keyboard, so Enter alone tries again.
    press(&mut cx, "enter");
    assert!(Settings::load().error_reporting_enabled);
    assert!(!asks(&mut cx), "the card goes once the save works");
}

#[test]
fn the_flyout_makes_room_for_the_card() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_answer(false, false);
    let content = |dsn| {
        TEST_DSN.set(dsn);
        let cx = super::test_cx();
        cx.update(|app| {
            crate::install_store(Vec::new(), None, None, app);
            let parts = crate::flyout_parts(app, &Settings::load());
            (parts.content_height, height(app))
        })
    };
    let (without, _) = content(None);
    let (with, card) = content(Some(DSN));
    assert!(card > 0.0);
    assert!(
        (with - without - card).abs() < 0.01,
        "{with} {without} {card}"
    );
}

#[test]
fn the_card_is_named_and_reachable() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_answer(false, false);
    let (_, mut cx) = open_flyout(Some(DSN));
    let json = tree_json(&mut cx);
    for label in ["Send error reports?", "Send reports", "No thanks"] {
        assert!(json.contains(label), "{label} is in the tree");
    }
    let mine = |ids: Vec<String>| ids.into_iter().any(|id| id.contains("error-report"));
    assert!(!mine(unlabeled_controls(&json)));
    assert!(!mine(mouse_only_controls(&json)));
}

#[test]
fn an_open_settings_window_picks_up_the_answer() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_answer(false, false);
    TEST_DSN.set(Some(DSN));
    let mut cx = super::test_cx();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::Advanced, window, cx));
    cx.run_until_parked();
    save_answer(true, true);
    cx.update(crate::settings_changed);
    cx.run_until_parked();
    let on = window
        .update(&mut cx, |view, _, _| view.settings.error_reporting_enabled)
        .expect("settings window should stay open");
    assert!(on);
}

/// An answer that Settings could not save must not hide the flyout's later one.
#[test]
fn settings_picks_up_the_answer_after_its_own_save_failed() {
    let _guard = super::save_lock();
    super::test_cx();
    let _restore = Restore(Settings::load());
    save_answer(false, false);
    TEST_DSN.set(Some(DSN));
    let path = Settings::settings_path().expect("a settings path");
    let mut cx = super::test_cx();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::Advanced, window, cx));
    cx.run_until_parked();

    std::fs::write(&path, "{ broken").expect("break the settings file");
    window
        .update(&mut cx, |view, _, cx| view.set_error_reporting(false, cx))
        .expect("settings window should stay open");
    cx.run_until_parked();
    std::fs::remove_file(&path).expect("clear the broken file");

    save_answer(true, true);
    cx.update(crate::settings_changed);
    cx.run_until_parked();
    let on = window
        .update(&mut cx, |view, _, _| view.settings.error_reporting_enabled)
        .expect("settings window should stay open");
    assert!(on);
}
