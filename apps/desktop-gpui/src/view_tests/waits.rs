//! Redraws and opens that must not read the settings file again.
//! Each test saves a language, so each runs in its own process; the parent
//! starts this test binary once more with CODEXBAR_VIEW_TEST_CHILD set.

use codexbar::locale::{LocaleKey, get_text};
use codexbar::settings::{Language, Settings};
use gpui::{TestAppContext, VisualTestContext, WindowHandle};

use super::a11y::{aria_labels, tree_json};
use crate::floatbar::FloatBar;
use crate::{FlyoutMode, Panel, model};

/// Two providers: codex with a 300 minute window, claude with a failed usage fetch.
const SEED: &str = r#"[
    { "providerId": "codex",
      "primary": { "usedPercent": 42.0, "windowMinutes": 300 } },
    { "providerId": "claude",
      "error": "Example: the usage endpoint returned HTTP 500" }
]"#;

/// Runs the named test in a child process and returns false in the parent,
/// so the parent test ends. In the child it returns true and the body runs.
fn in_own_process(name: &str) -> bool {
    if std::env::var_os("CODEXBAR_VIEW_TEST_CHILD").is_some() {
        return true;
    }
    let output = std::process::Command::new(std::env::current_exe().expect("the test binary"))
        .args([
            "--exact",
            &format!("view_tests::waits::{name}"),
            "--test-threads=1",
            "--nocapture",
        ])
        .env("CODEXBAR_VIEW_TEST_CHILD", "1")
        .output()
        .expect("the test child starts");
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        output.status.success() && log.contains("1 passed"),
        "{name} failed in its own process:\n{log}"
    );
    false
}

/// Saves the language and the flyout settings this file needs; does not tell the app.
fn save_language(lang: Language) {
    let mut settings = Settings::load();
    settings.ui_language = lang;
    settings.ui_language_follows_system = false;
    settings.tray_panel_movable = true;
    settings.cost_usage_enabled = false;
    settings.agent_sessions_enabled = false;
    settings.save().expect("settings save");
}

/// The three flyout labels this file checks, in `lang`.
fn panel_texts(lang: Language) -> [String; 3] {
    [
        get_text(lang, LocaleKey::PanelAllProviders),
        get_text(lang, LocaleKey::PanelMoveHandle),
        get_text(lang, LocaleKey::ActionCopyError),
    ]
}

/// The flyout built from `settings`, as the keep_height tests build it.
fn open_flyout(settings: &Settings) -> (WindowHandle<Panel>, TestAppContext) {
    let mut cx = super::test_cx();
    let providers = model::load_providers_from(SEED);
    assert_eq!(providers.len(), 2, "the seed has two providers");
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|window, cx| {
        let parts = crate::flyout_parts(cx, settings);
        let mode = FlyoutMode::Live {
            blur_dismiss: false,
        };
        crate::build_panel(parts, false, mode, window, cx)
    });
    cx.run_until_parked();
    (window, cx)
}

/// Redraws the flyout the way a store change does, then lets the app settle.
fn redraw_flyout(window: WindowHandle<Panel>, cx: &mut TestAppContext) {
    window
        .update(cx, |_, window, _| window.refresh())
        .expect("the flyout stays open");
    cx.run_until_parked();
}

fn flyout_labels(window: WindowHandle<Panel>, cx: &mut TestAppContext) -> Vec<String> {
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    aria_labels(&tree_json(&mut vcx))
}

fn assert_shows(labels: &[String], wanted: &[String], unwanted: &[String], when: &str) {
    for text in wanted {
        assert!(
            labels.contains(text),
            "{when}: missing {text:?} in {labels:?}"
        );
    }
    for text in unwanted {
        assert!(
            !labels.contains(text),
            "{when}: unexpected {text:?} in {labels:?}"
        );
    }
}

#[test]
fn flyout_redraw_keeps_the_loaded_language() {
    if !in_own_process("flyout_redraw_keeps_the_loaded_language") {
        return;
    }
    let _guard = super::save_lock();
    save_language(Language::English);
    let (window, mut cx) = open_flyout(&Settings::load());
    let en = panel_texts(Language::English);
    let zh = panel_texts(Language::Chinese);
    assert_shows(&flyout_labels(window, &mut cx), &en, &zh, "opened");

    // Saved, but the app is not told.
    save_language(Language::Chinese);
    redraw_flyout(window, &mut cx);
    redraw_flyout(window, &mut cx);
    assert_shows(
        &flyout_labels(window, &mut cx),
        &en,
        &zh,
        "after two redraws",
    );

    cx.update(crate::settings_changed);
    cx.run_until_parked();
    assert_shows(
        &flyout_labels(window, &mut cx),
        &zh,
        &en,
        "after the change is told",
    );
}

#[test]
fn flyout_opens_with_the_settings_it_was_given() {
    if !in_own_process("flyout_opens_with_the_settings_it_was_given") {
        return;
    }
    let _guard = super::save_lock();
    save_language(Language::English);
    let loaded = Settings::load();
    save_language(Language::Chinese);
    let (window, mut cx) = open_flyout(&loaded);
    let en = panel_texts(Language::English);
    let zh = panel_texts(Language::Chinese);
    assert_shows(
        &flyout_labels(window, &mut cx),
        &en,
        &zh,
        "opened with the loaded settings",
    );
}

/// The float bar window's view, seeded like the settings tests.
fn float_bar_labels(window: WindowHandle<FloatBar>, cx: &mut TestAppContext) -> Vec<String> {
    let mut vcx = VisualTestContext::from_window(window.into(), cx);
    aria_labels(&tree_json(&mut vcx))
}

#[test]
fn float_bar_redraw_keeps_the_loaded_language() {
    if !in_own_process("float_bar_redraw_keeps_the_loaded_language") {
        return;
    }
    let _guard = super::save_lock();
    save_language(Language::English);
    let mut cx = super::test_cx();
    let providers = model::load_providers_from(SEED);
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|_, cx| FloatBar::for_test(cx));
    cx.run_until_parked();
    let en = get_text(Language::English, LocaleKey::FloatBarMoveHandle);
    let zh = get_text(Language::Chinese, LocaleKey::FloatBarMoveHandle);
    let en_only = [en.clone()];
    let zh_only = [zh.clone()];
    assert_shows(
        &float_bar_labels(window, &mut cx),
        &en_only,
        &zh_only,
        "opened",
    );

    // Saved, but the app is not told.
    save_language(Language::Chinese);
    window
        .update(&mut cx, |_, window, _| window.refresh())
        .expect("the float bar stays open");
    cx.run_until_parked();
    assert_shows(
        &float_bar_labels(window, &mut cx),
        &en_only,
        &zh_only,
        "after a redraw",
    );

    // A burst of saves: the last one saved must be the one shown.
    window
        .update(&mut cx, |bar, _, cx| {
            save_language(Language::English);
            bar.reload(cx);
            save_language(Language::Chinese);
            bar.reload(cx);
        })
        .expect("the float bar stays open");
    cx.run_until_parked();
    assert_shows(
        &float_bar_labels(window, &mut cx),
        &zh_only,
        &en_only,
        "after the burst",
    );
}
