//! Keyboard checks for the Usage & Spend charts on synthetic data: the heatmap
//! (Daily mode) and the trend bars. No test reads real usage logs.

use codexbar::locale::LocaleKey as K;
use gpui::{VisualTestContext, WindowHandle};
use serde_json::{Value, json};

use super::a11y::tree_json;
use crate::settings_window::{Nav, Pane, SettingsView};

/// Days in the synthetic window, 2026-01-01 through 2026-04-30. Over 45 days, so the trend uses weekly buckets.
const DAYS: usize = 120;
/// Flat heatmap cell count: 53 weeks of 7 days.
const CELL_COUNT: usize = 371;

fn day_string(offset: usize) -> String {
    const MONTHS: [(usize, usize); 4] = [(1, 31), (2, 28), (3, 31), (4, 30)];
    let mut rest = offset;
    for (month, len) in MONTHS {
        if rest < len {
            return format!("2026-{month:02}-{:02}", rest + 1);
        }
        rest -= len;
    }
    panic!("offset {offset} is past 2026-04-30");
}

/// Synthetic spend summary: one Codex source with an example.com identity.
fn fixture() -> Value {
    let token_days: Vec<Value> = (0..DAYS)
        .map(|i| json!({ "day": day_string(i), "totalTokens": 1000 + (i * 37) % 900, "isScanned": true }))
        .collect();
    let daily: Vec<Value> = (0..DAYS)
        .map(|i| json!({ "sourceId": "codex", "day": day_string(i), "costUsd": 0.5 + (i % 9) as f64 * 0.25 }))
        .collect();
    json!({
        "rows": [],
        "tokenActivity": [{ "providerId": "codex", "days": token_days }],
        "contract": { "providerId": "codex", "daily": daily.clone() },
        "trend": {
            "startDay": "2026-01-01",
            "endDay": "2026-04-30",
            "timeZone": "UTC",
            "sources": [{ "id": "codex", "providerId": "codex", "displayName": "Codex", "knownZero": false }],
            "daily": daily,
            "hourly": [],
            "hourlyDays": []
        }
    })
}

fn open_spend() -> (WindowHandle<SettingsView>, VisualTestContext) {
    let mut cx = super::test_cx();
    cx.update(|app| {
        crate::install_store(Vec::new(), None, None, app);
        app.bind_keys([
            gpui::KeyBinding::new("tab", crate::FocusNextControl, None),
            gpui::KeyBinding::new("shift-tab", crate::FocusPrevControl, None),
        ]);
    });
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::General, window, cx));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    // Navigate first (it clears `requested`), then install the seam in the same update so
    // render never starts a real log load.
    window
        .update(&mut vcx, |view, _, cx| {
            view.navigate(
                Nav {
                    pane: Pane::UsageSpend,
                    provider: None,
                },
                cx,
            );
            view.set_spend_summary_for_test(fixture(), cx);
        })
        .expect("settings window should stay open");
    vcx.run_until_parked();
    (window, vcx)
}

fn label_of(vcx: &mut VisualTestContext, window: WindowHandle<SettingsView>, key: K) -> String {
    window
        .update(vcx, |view, _, _| view.text_for_test(key).to_string())
        .expect("settings window should stay open")
}

/// The accessible label of the control with keyboard focus, read from the a11y tree.
fn focused_label(vcx: &mut VisualTestContext) -> Option<String> {
    let tree: Value = serde_json::from_str(&tree_json(vcx)).expect("the tree is valid JSON");
    let key = tree["gpui_focus"].as_str()?;
    tree["nodes"][key]["aria"]["label"]
        .as_str()
        .map(str::to_owned)
}

/// Presses Tab until the control labelled `label` has focus, or panics after `limit` presses.
fn tab_to(vcx: &mut VisualTestContext, label: &str, limit: usize) {
    for _ in 0..limit {
        if focused_label(vcx).as_deref() == Some(label) {
            return;
        }
        vcx.simulate_keystrokes("tab");
        vcx.run_until_parked();
    }
    panic!("Tab did not reach \"{label}\" within {limit} presses");
}

fn press(vcx: &mut VisualTestContext, key: &str) {
    vcx.simulate_keystrokes(key);
    vcx.run_until_parked();
}

fn cursor(window: WindowHandle<SettingsView>, vcx: &mut VisualTestContext) -> Option<usize> {
    window
        .update(vcx, |view, _, _| view.spend_keyboard_for_test())
        .expect("settings window should stay open")
}

fn pinned(window: WindowHandle<SettingsView>, vcx: &mut VisualTestContext) -> Option<i64> {
    window
        .update(vcx, |view, _, _| view.spend_pinned_for_test())
        .expect("settings window should stay open")
}

#[test]
fn usage_spend_with_data_controls_are_tab_stops() {
    let _lock = super::save_lock();
    let (_window, mut vcx) = open_spend();
    let json = tree_json(&mut vcx);
    let mouse_only = super::keyboard::mouse_only_controls(&json);
    assert!(
        mouse_only.is_empty(),
        "Usage & Spend with data has mouse-only controls: {mouse_only:?}"
    );
}

#[test]
fn heatmap_arrows_and_home_end_move_the_cursor() {
    let _lock = super::save_lock();
    let (window, mut vcx) = open_spend();
    let heatmap = label_of(&mut vcx, window, K::TokenActivityTitle);
    tab_to(&mut vcx, &heatmap, 200);

    press(&mut vcx, "home");
    let first = cursor(window, &mut vcx).expect("Home sets the cursor");
    assert!(first < CELL_COUNT, "Home lands on a grid cell, got {first}");

    press(&mut vcx, "down");
    let expected_down = if first % 7 < 6 { first + 1 } else { first };
    assert_eq!(
        cursor(window, &mut vcx),
        Some(expected_down),
        "Down moves one row"
    );

    let start = cursor(window, &mut vcx).expect("cursor set");
    press(&mut vcx, "right");
    assert_eq!(
        cursor(window, &mut vcx),
        Some(start + 7),
        "Right moves one week"
    );

    press(&mut vcx, "end");
    let last = cursor(window, &mut vcx).expect("End sets the cursor");
    assert!(last >= start + 7, "End lands after the start, got {last}");

    press(&mut vcx, "right");
    assert_eq!(
        cursor(window, &mut vcx),
        Some(last),
        "Right past today stays put"
    );

    press(&mut vcx, "left");
    assert_eq!(
        cursor(window, &mut vcx),
        Some(last - 7),
        "Left moves one week back"
    );
}

#[test]
fn trend_arrows_pin_and_enter_drills() {
    let _lock = super::save_lock();
    let (window, mut vcx) = open_spend();
    let trend = label_of(&mut vcx, window, K::UsageSpendDailySpend);
    tab_to(&mut vcx, &trend, 200);

    press(&mut vcx, "right");
    let last = pinned(window, &mut vcx).expect("Right pins the last bucket");

    press(&mut vcx, "left");
    let previous = pinned(window, &mut vcx).expect("Left keeps a bucket pinned");
    assert!(previous < last, "Left moves to an earlier bucket");

    press(&mut vcx, "enter");
    let interval = window
        .update(&mut vcx, |view, _, _| {
            view.spend_focused_interval_for_test()
        })
        .expect("settings window should stay open");
    assert!(
        interval.is_some(),
        "Enter on a weekly bucket drills into its interval"
    );
    assert_eq!(pinned(window, &mut vcx), None, "drilling clears the pin");
}
