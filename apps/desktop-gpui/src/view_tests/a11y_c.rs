//! Screen-reader tree checks for the Notifications, Menu Bar and Menu panes.

use gpui::VisualTestContext;
use serde_json::Value;

use super::a11y::{tree_json, unlabeled_controls};
use crate::settings_window::{Pane, SettingsView};

/// How many nodes in the tree carry a non-empty accessible label.
fn labeled_count(json: &str) -> usize {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    tree["nodes"]
        .as_object()
        .expect("the tree has a nodes map")
        .values()
        .filter(|node| {
            node["aria"]["label"]
                .as_str()
                .is_some_and(|l| !l.is_empty())
        })
        .count()
}

/// The search box and the 9 sidebar tabs are labeled in every pane.
const SIDEBAR_LABELS: usize = 10;

fn pane_tree(pane: Pane) -> String {
    let mut cx = super::test_cx();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(move |window, cx| SettingsView::new(pane, window, cx));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

#[test]
fn settings_notifications_pane_labels_its_controls() {
    let json = pane_tree(Pane::Notifications);
    let unlabeled = unlabeled_controls(&json);
    assert!(unlabeled.is_empty(), "unlabeled controls: {unlabeled:?}");
    assert!(
        labeled_count(&json) > SIDEBAR_LABELS,
        "the pane body's controls carry labels"
    );
}

#[test]
fn settings_menu_bar_pane_labels_its_controls() {
    let json = pane_tree(Pane::MenuBar);
    let unlabeled = unlabeled_controls(&json);
    assert!(unlabeled.is_empty(), "unlabeled controls: {unlabeled:?}");
    assert!(
        labeled_count(&json) > SIDEBAR_LABELS,
        "the pane body's controls carry labels"
    );
}

/// Whether some node in the tree carries exactly this accessible label.
fn has_label(json: &str, label: &str) -> bool {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    tree["nodes"]
        .as_object()
        .expect("the tree has a nodes map")
        .values()
        .any(|node| node["aria"]["label"].as_str() == Some(label))
}

#[test]
fn settings_menu_pane_labels_its_controls() {
    let json = pane_tree(Pane::Menu);
    let unlabeled = unlabeled_controls(&json);
    assert!(unlabeled.is_empty(), "unlabeled controls: {unlabeled:?}");
    assert!(
        labeled_count(&json) > SIDEBAR_LABELS,
        "the pane body's controls carry labels"
    );
    for label in ["Panel scale", "Floating bar opacity", "Floating bar size"] {
        assert!(
            has_label(&json, label),
            "the menu pane has a slider labeled {label:?}"
        );
    }
}
