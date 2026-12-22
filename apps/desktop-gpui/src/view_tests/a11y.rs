//! Screen-reader tree checks on gpui's test platform: the accessibility tree
//! GPUI builds for a window, read back as JSON.

use gpui::VisualTestContext;
use serde_json::Value;

use crate::settings_window::{Pane, SettingsView};

/// Roles a screen reader has to name, so a node with one of them needs a label.
const NAMED_ROLES: &[&str] = &[
    "Button",
    "CheckBox",
    "Switch",
    "Tab",
    "ComboBox",
    "TextInput",
    "Link",
    "MenuItem",
    "RadioButton",
    "ListBoxOption",
];

/// The window's accessibility tree after a screen reader activates, as JSON.
pub(super) fn tree_json(cx: &mut VisualTestContext) -> String {
    cx.simulate_accessibility_activation();
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| window.debug_a11y_tree_json())
        .expect("an accessibility tree once a screen reader is active")
}

/// Element ids (or node keys) of every named-role node that has no label.
pub(super) fn unlabeled_controls(json: &str) -> Vec<String> {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    let nodes = tree["nodes"].as_object().expect("the tree has a nodes map");
    nodes
        .iter()
        .filter_map(|(key, node)| {
            let aria = &node["aria"];
            let role = aria["role"].as_str()?;
            let labeled = aria["label"]
                .as_str()
                .is_some_and(|label| !label.is_empty());
            (NAMED_ROLES.contains(&role) && !labeled)
                .then(|| node["element_id"].as_str().unwrap_or(key).to_string())
        })
        .collect()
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
fn settings_general_pane_labels_its_controls() {
    let mut cx = super::test_cx();
    cx.update(|app| crate::install_store(Vec::new(), None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::General, window, cx));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);

    let json = tree_json(&mut vcx);
    let unlabeled = unlabeled_controls(&json);
    assert!(unlabeled.is_empty(), "unlabeled controls: {unlabeled:?}");
    assert!(
        has_label(&json, "General"),
        "the General sidebar tab is labeled"
    );
    assert!(
        has_label(&json, "Search settings"),
        "the sidebar search box is labeled"
    );
}
