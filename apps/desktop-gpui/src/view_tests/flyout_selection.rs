//! The flyout's selected provider while a refresh changes the provider list.

use codexbar::settings::Settings;
use gpui::{TestAppContext, WindowHandle};

use crate::{FlyoutMode, Panel, model};

const SEED: &str = r#"[
    { "providerId": "codex", "primary": { "usedPercent": 42.0, "windowMinutes": 300 } },
    { "providerId": "claude", "primary": { "usedPercent": 20.0, "windowMinutes": 300 } }
]"#;

fn selected_id(window: WindowHandle<Panel>, cx: &mut TestAppContext) -> Option<String> {
    cx.run_until_parked();
    window
        .update(cx, |panel, _, _| {
            panel.selected.map(|i| panel.providers[i].id.clone())
        })
        .expect("the flyout stays open")
}

fn set_providers(cx: &mut TestAppContext, providers: Vec<model::Provider>) {
    cx.update(|app| {
        crate::store(app).update(app, |s, cx| {
            s.providers = providers;
            cx.notify();
        });
    });
}

#[test]
fn the_selected_provider_stays_selected_when_the_list_changes() {
    let _guard = super::save_lock();
    let mut cx = super::test_cx();
    let both = model::load_providers_from(SEED);
    let first = both[..1].to_vec();
    let second = both[1..].to_vec();
    let second_id = second[0].id.clone();
    cx.update(|app| crate::install_store(second, None, None, app));
    let window = cx.add_window(|window, cx| {
        let parts = crate::flyout_parts(cx, &Settings::load());
        let mode = FlyoutMode::Live {
            blur_dismiss: false,
        };
        crate::build_panel(parts, false, mode, window, cx)
    });
    window
        .update(&mut cx, |panel, window, cx| {
            panel.select(Some(0), window, cx)
        })
        .expect("the flyout stays open");
    assert_eq!(selected_id(window, &mut cx), Some(second_id.clone()));

    set_providers(&mut cx, both);
    assert_eq!(selected_id(window, &mut cx), Some(second_id), "row above");

    set_providers(&mut cx, first);
    assert_eq!(selected_id(window, &mut cx), None, "selected row removed");
}
