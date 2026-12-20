//! Screen-reader tree checks on gpui's test platform: the accessibility tree
//! GPUI builds for a window, read back as JSON.

use gpui::VisualTestContext;
use serde_json::Value;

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
