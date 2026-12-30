//! Screen-reader tree checks on gpui's test platform: the accessibility tree
//! GPUI builds for a window, read back as JSON.

use gpui::VisualTestContext;
use serde_json::Value;

use crate::settings_window::{Nav, Pane};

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

/// Every accessible label in the tree.
pub(super) fn aria_labels(json: &str) -> Vec<String> {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    tree["nodes"]
        .as_object()
        .expect("the tree has a nodes map")
        .values()
        .filter_map(|node| node["aria"]["label"].as_str().map(str::to_string))
        .collect()
}

/// Every named-role control has a label, and each expected label is in the tree.
pub(super) fn assert_labeled(json: &str, expected: &[&str]) {
    let unlabeled = unlabeled_controls(json);
    assert!(unlabeled.is_empty(), "unlabeled controls: {unlabeled:?}");
    let labels = aria_labels(json);
    for label in expected {
        assert!(
            labels.iter().any(|l| l == label),
            "a control is labeled {label:?}"
        );
    }
}

/// The tree of Settings opened on `pane` with no providers.
pub(super) fn pane_tree(pane: Pane) -> String {
    let mut cx = super::test_cx();
    let window = super::add_settings_window(&mut cx, "[]", pane);
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

/// Like `pane_tree`, for panes that would scan the real usage logs on this thread:
/// cost tracking is off. Optionally opens one provider's detail.
pub(super) fn pane_tree_without_costs(seed: &str, pane: Pane, provider: Option<&str>) -> String {
    // Turning cost tracking off saves settings to the shared temp file.
    let _guard = super::save_lock();
    let mut cx = super::test_cx();
    let window = super::add_settings_window(&mut cx, seed, pane);
    window
        .update(&mut cx, |view, _, cx| {
            view.update(cx, |settings| settings.cost_usage_enabled = false)
        })
        .expect("the settings window is open");
    cx.run_until_parked();
    if let Some(id) = provider {
        window
            .update(&mut cx, |view, _, cx| {
                view.navigate(
                    Nav {
                        pane: Pane::Providers,
                        provider: Some(id.to_string()),
                    },
                    cx,
                )
            })
            .expect("the settings window is open");
        cx.run_until_parked();
    }
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

#[test]
fn settings_general_pane_labels_its_controls() {
    assert_labeled(&pane_tree(Pane::General), &["General", "Search settings"]);
}
