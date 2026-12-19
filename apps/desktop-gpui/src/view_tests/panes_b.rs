//! GPUI view tests for the Providers, Advanced, Hooks and About panes.
//! Only render checks and in-memory state checks: nothing here calls
//! `SettingsView::update` or any `save` path, so the real settings file is never written.

use gpui::TestAppContext;

use crate::settings_window::{Pane, SettingsView};

fn render_pane(pane: Pane) {
    let mut cx = TestAppContext::single();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    window
        .update(&mut cx, |_, window, _| window.refresh())
        .expect("settings window should stay open");
    cx.run_until_parked();
}

#[test]
fn settings_providers_pane_renders_without_providers() {
    render_pane(Pane::Providers);
}

#[test]
fn settings_advanced_pane_renders() {
    render_pane(Pane::Advanced);
}

#[test]
fn settings_hooks_pane_renders() {
    render_pane(Pane::Hooks);
}

#[test]
fn settings_about_pane_renders() {
    render_pane(Pane::About);
}

#[test]
fn settings_pane_ids_map_to_their_panes() {
    assert_eq!(Pane::from_id("providers"), Pane::Providers);
    assert_eq!(Pane::from_id("advanced"), Pane::Advanced);
    assert_eq!(Pane::from_id("hooks"), Pane::Hooks);
    assert_eq!(Pane::from_id("about"), Pane::About);
    assert_eq!(Pane::from_id("no-such-pane"), Pane::General);
}

#[test]
fn settings_providers_inline_error_sets_and_clears() {
    let mut cx = TestAppContext::single();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::Providers, window, cx));
    cx.run_until_parked();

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
