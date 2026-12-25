//! GPUI view tests on gpui's test platform (no desktop session).
//! Every test starts from `test_cx`, which points this process's settings at a
//! temp file, so `Settings::load` and saves never touch the user's real settings,
//! the start-at-login Run key or the migration marker.

mod a11y;
mod a11y_a;
mod a11y_b;
mod a11y_c;
mod a11y_d;
mod error_report_prompt;
mod flyout_selection;
mod focus;
mod keep_height;
mod keyboard;
mod panes_a;
mod panes_b;
mod press;
mod sessions_list;
mod settings_changes;
mod spend_keys;

use std::sync::{Mutex, MutexGuard, Once};

use gpui::TestAppContext;

use crate::model;
use crate::settings_window::{Pane, SettingsView};

/// Held by every test that saves settings, because all view tests share one temp settings file.
/// Isolates the settings first, so a test can't save to the real file by calling
/// this before `test_cx`.
pub(super) fn save_lock() -> MutexGuard<'static, ()> {
    isolate_settings();
    static SAVE_LOCK: Mutex<()> = Mutex::new(());
    SAVE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Points this process's settings, and the stores beside them, at a temp folder.
pub(super) fn isolate_settings() {
    static ISOLATE: Once = Once::new();
    ISOLATE.call_once(|| {
        let dir =
            std::env::temp_dir().join(format!("codexbar-gpui-view-tests-{}", std::process::id()));
        let file = dir.join("settings.json");
        let in_effect = codexbar::settings::set_settings_file_override(file.clone());
        assert_eq!(in_effect, file, "settings override was already set");
        assert_eq!(
            codexbar::settings::Settings::settings_path().as_deref(),
            Some(file.as_path()),
            "Settings::load must read the temp file"
        );
    });
}

/// A test app context whose settings live in a per-process temp file.
pub(super) fn test_cx() -> TestAppContext {
    isolate_settings();
    TestAppContext::single()
}

#[test]
fn window_position_files_follow_the_settings_override() {
    let _cx = test_cx();
    let dir = codexbar::settings::Settings::settings_path()
        .and_then(|p| p.parent().map(std::path::Path::to_path_buf))
        .expect("override has a folder");
    for path in [
        crate::flyout_placement::file_path(),
        crate::floatbar::saved_path(),
    ] {
        let path = path.expect("a position file path");
        assert_eq!(
            path.parent(),
            Some(dir.as_path()),
            "{path:?} must sit beside the test settings"
        );
    }
}

/// Synthetic seed: one Codex snapshot with an example.com identity.
const SEED_SNAPSHOT: &str = r#"{
    "providerId": "codex",
    "accountEmail": "dev@example.com",
    "primary": { "usedPercent": 42.0, "windowMinutes": 300, "resetDescription": "Resets in 2h" }
}"#;

#[test]
fn settings_providers_pane_renders_seeded_data() {
    let mut cx = test_cx();
    let providers = model::load_providers_from(SEED_SNAPSHOT);
    assert_eq!(providers.len(), 1, "seed should parse into one provider");

    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::Providers, window, cx));
    cx.run_until_parked();

    window
        .update(&mut cx, |_, window, _| window.refresh())
        .expect("settings window should stay open");
    cx.run_until_parked();
}
