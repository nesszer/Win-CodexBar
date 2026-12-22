//! Screen-reader tree checks for the About, Advanced and Hooks panes.

use gpui::VisualTestContext;
use serde_json::Value;

use super::a11y::{tree_json, unlabeled_controls};
use crate::settings_window::{Pane, SettingsView};

/// Whether some node in the tree carries exactly this accessible label.
fn has_label(json: &str, label: &str) -> bool {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    tree["nodes"]
        .as_object()
        .expect("the tree has a nodes map")
        .values()
        .any(|node| node["aria"]["label"].as_str() == Some(label))
}

fn pane_tree(pane: Pane) -> String {
    let mut cx = super::test_cx();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

/// Icon-only controls with no locale key stay unlabeled. The list is exact,
/// so a new unlabeled control fails the test.
const ICON_ONLY_IDS: &[&str] = &[];

fn assert_pane_labeled(json: &str, expected_labels: &[&str]) {
    let mut unlabeled = unlabeled_controls(json);
    unlabeled.sort();
    let mut icon_only: Vec<String> = ICON_ONLY_IDS.iter().map(|id| id.to_string()).collect();
    icon_only.sort();
    assert_eq!(
        unlabeled, icon_only,
        "unlabeled controls differ from the icon-only list"
    );
    for label in expected_labels {
        assert!(has_label(json, label), "a control is labeled {label:?}");
    }
}

#[test]
fn about_pane_exposes_its_controls_to_screen_readers() {
    let json = pane_tree(Pane::About);
    assert_pane_labeled(&json, &["Acknowledgements", "Check for Updates…"]);
}

#[test]
fn advanced_pane_exposes_its_controls_to_screen_readers() {
    let json = pane_tree(Pane::Advanced);
    assert_pane_labeled(
        &json,
        &[
            "Enable HTTP server",
            "Copy diagnostics",
            "Send error reports",
        ],
    );
}

#[test]
fn hooks_pane_exposes_its_controls_to_screen_readers() {
    let json = pane_tree(Pane::Hooks);
    assert_pane_labeled(&json, &["Enable hooks", "+ Add rule"]);
}
