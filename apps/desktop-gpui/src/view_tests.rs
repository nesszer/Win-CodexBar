//! GPUI view tests on gpui's test platform (no desktop session).
//! `SettingsView::new` reads the real settings file, so view tests must not save.

#[path = "view_tests/panes_b.rs"]
mod panes_b;

use gpui::TestAppContext;

use crate::model;
use crate::settings_window::{Pane, SettingsView};

mod panes_a;

/// Synthetic seed: one Codex snapshot with an example.com identity.
const SEED_SNAPSHOT: &str = r#"{
    "providerId": "codex",
    "accountEmail": "dev@example.com",
    "primary": { "usedPercent": 42.0, "windowMinutes": 300, "resetDescription": "Resets in 2h" }
}"#;

#[test]
fn settings_providers_pane_renders_seeded_data() {
    let mut cx = TestAppContext::single();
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
