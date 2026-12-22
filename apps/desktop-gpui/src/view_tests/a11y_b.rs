//! Screen-reader tree checks for the Usage & Spend pane: every control that
//! takes a click has an accessible name, except the icon-only ids listed below.

use gpui::VisualTestContext;

use super::a11y::{tree_json, unlabeled_controls};
use crate::settings_window::{Pane, SettingsView};

/// Icon-only controls with no locale key to name them, so they stay unlabeled.
/// Empty: the default view renders no activity heatmap, trend bars or spend rows.
const ICON_ONLY_IDS: &[&str] = &[];

/// Whether some node in the tree carries exactly this accessible label.
fn has_label(json: &str, label: &str) -> bool {
    let tree: serde_json::Value = serde_json::from_str(json).expect("the tree is valid JSON");
    tree["nodes"]
        .as_object()
        .expect("the tree has a nodes map")
        .values()
        .any(|node| node["aria"]["label"].as_str() == Some(label))
}

#[test]
fn usage_spend_pane_labels_its_controls() {
    // Turning cost tracking off saves settings to the shared temp file.
    let _guard = super::save_lock();
    let mut cx = super::test_cx();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::UsageSpend, window, cx));
    // Cost tracking off: opening the pane would otherwise scan the real usage logs on this thread.
    window
        .update(&mut cx, |view, _, cx| {
            view.update(cx, |settings| settings.cost_usage_enabled = false)
        })
        .expect("the settings window is open");
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);

    let json = tree_json(&mut vcx);
    let mut unlabeled = unlabeled_controls(&json);
    unlabeled.sort();
    let mut expected: Vec<String> = ICON_ONLY_IDS.iter().map(|id| id.to_string()).collect();
    expected.sort();
    assert_eq!(unlabeled, expected, "unlabeled controls");
    assert!(
        has_label(&json, "Usage & Spend"),
        "the Usage & Spend sidebar tab is labeled"
    );
    assert!(
        has_label(&json, "General"),
        "the General sidebar tab is labeled"
    );
}
