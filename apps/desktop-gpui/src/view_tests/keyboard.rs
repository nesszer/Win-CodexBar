//! Keyboard reach: every control a screen reader can click is also a Tab stop.
//! A node that supports the Click action but not Focus is mouse-only.

use std::collections::HashMap;

use codexbar::locale::{LocaleKey, current_language, get_text};
use gpui::VisualTestContext;
use serde_json::{Map, Value};

use super::SEED_SNAPSHOT;
use super::a11y::{pane_tree_without_costs, tree_json};
use crate::model;
use crate::settings_window::Pane;

fn actions_of(node: &Value) -> Vec<&str> {
    node["aria"]["on_action"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default()
}

/// Accessible names of the charts whose cells or bars are reached with arrow keys.
const CHART_LABELS: [LocaleKey; 3] = [
    LocaleKey::TokenActivityTitle,
    LocaleKey::UsageSpendHourlyEstimatedSpend,
    LocaleKey::UsageSpendDailySpend,
];

fn chart_label(key: LocaleKey) -> String {
    get_text(current_language(), key)
}

/// Whether the nearest group or grid above `key` is a chart that takes focus. Release trees
/// have no element ids, so the chart is known by its accessible name. Focus alone is not
/// enough: the Settings root is a focusable group too.
fn in_focusable_chart(
    key: &str,
    nodes: &Map<String, Value>,
    parents: &HashMap<&str, &str>,
) -> bool {
    let mut current = parents.get(key);
    while let Some(parent) = current {
        let node = &nodes[*parent];
        if matches!(node["aria"]["role"].as_str(), Some("Group" | "Grid")) {
            let label = node["aria"]["label"].as_str();
            return actions_of(node).contains(&"Focus")
                && CHART_LABELS
                    .iter()
                    .any(|key| label == Some(chart_label(*key).as_str()));
        }
        current = parents.get(parent);
    }
    false
}

/// "element_id @ source_location" of every clickable node that can't take focus.
pub(super) fn mouse_only_controls(json: &str) -> Vec<String> {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    let nodes = tree["nodes"].as_object().expect("the tree has a nodes map");
    // Debug builds name every node; release builds name none, so the chart is found from the tree.
    let has_ids = nodes.values().any(|node| node["element_id"].is_string());
    let parents: HashMap<&str, &str> = nodes
        .iter()
        .flat_map(|(key, node)| {
            node["children"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(move |child| (child, key.as_str()))
        })
        .collect();
    let mut out: Vec<String> = nodes
        .iter()
        .filter_map(|(key, node)| {
            let actions = actions_of(node);
            let element_id = node["element_id"].as_str().unwrap_or(key);
            // Chart cells and bars take no focus of their own: their chart's Tab stop moves between them with arrows.
            let in_chart = if has_ids {
                element_id.contains("activity-cell") || element_id.contains("trend-bar")
            } else {
                in_focusable_chart(key, nodes, &parents)
            };
            (actions.contains(&"Click") && !actions.contains(&"Focus") && !in_chart).then(|| {
                format!(
                    "{} @ {}",
                    element_id,
                    node["source_location"].as_str().unwrap_or("?")
                )
            })
        })
        .collect();
    out.sort();
    out
}

/// Without element ids, only cells of a focusable chart are excused, not every control
/// below a focusable group.
#[test]
fn without_ids_only_chart_cells_are_excused() {
    // The chart names follow the saved language, so keep this off the real settings.
    let _lock = super::save_lock();
    let tree = |role: &str, label: &str, actions: &[&str]| {
        serde_json::json!({ "nodes": {
            "parent": {
                "children": ["child"],
                "aria": { "role": role, "label": label, "on_action": actions },
            },
            "child": { "aria": { "role": "Button", "label": "x", "on_action": ["Click"] } },
        }})
        .to_string()
    };
    let flagged = ["child @ ?".to_string()];
    let settings_root = tree("Group", "CodexBar Settings", &["Focus"]);
    assert_eq!(mouse_only_controls(&settings_root), flagged);
    for key in CHART_LABELS {
        let label = chart_label(key);
        assert!(mouse_only_controls(&tree("Group", &label, &["Focus"])).is_empty());
        assert_eq!(mouse_only_controls(&tree("Grid", &label, &[])), flagged);
    }
}

/// The pane's tree, seeded so provider rows and cards render, optionally with
/// one provider's detail open.
fn tree(pane: Pane, provider: Option<&str>) -> String {
    pane_tree_without_costs(SEED_SNAPSHOT, pane, provider)
}

/// One line per source location: "location (count): first ids".
fn by_location(controls: &[String]) -> Vec<String> {
    let mut groups: std::collections::BTreeMap<&str, Vec<&str>> = Default::default();
    for c in controls {
        let (id, loc) = c.split_once(" @ ").unwrap_or((c, "?"));
        groups.entry(loc).or_default().push(id);
    }
    groups
        .into_iter()
        .map(|(loc, ids)| {
            let shown: Vec<&str> = ids.iter().take(3).copied().collect();
            format!("{loc} ({}): {}", ids.len(), shown.join(", "))
        })
        .collect()
}

fn assert_reachable(pane: Pane) {
    let failures = by_location(&mouse_only_controls(&tree(pane, None)));
    assert!(
        failures.is_empty(),
        "{pane:?}: mouse-only controls at {} places:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

macro_rules! pane_test {
    ($($name:ident => $pane:ident),* $(,)?) => {
        $(#[test]
        fn $name() {
            assert_reachable(Pane::$pane);
        })*
    };
}

pane_test! {
    general_pane_controls_are_tab_stops => General,
    usage_spend_pane_controls_are_tab_stops => UsageSpend,
    notifications_pane_controls_are_tab_stops => Notifications,
    menu_bar_pane_controls_are_tab_stops => MenuBar,
    menu_pane_controls_are_tab_stops => Menu,
    advanced_pane_controls_are_tab_stops => Advanced,
    hooks_pane_controls_are_tab_stops => Hooks,
    about_pane_controls_are_tab_stops => About,
    providers_pane_controls_are_tab_stops => Providers,
}

fn assert_provider_reachable(id: &str) {
    let failures = by_location(&mouse_only_controls(&tree(Pane::Providers, Some(id))));
    assert!(
        failures.is_empty(),
        "{id}: mouse-only provider controls:\n{}",
        failures.join("\n")
    );
}

macro_rules! provider_test {
    ($($name:ident => $id:literal),* $(,)?) => {
        $(#[test]
        fn $name() {
            assert_provider_reachable($id);
        })*
    };
}

// Provider detail views with their own controls. Not Claude: its 30-day chart
// scans the real ~/.claude logs.
provider_test! {
    codex_detail_controls_are_tab_stops => "codex",
    gemini_detail_controls_are_tab_stops => "gemini",
    grok_detail_controls_are_tab_stops => "grok",
    cursor_detail_controls_are_tab_stops => "cursor",
    copilot_detail_controls_are_tab_stops => "copilot",
    openrouter_detail_controls_are_tab_stops => "openrouter",
    jetbrains_detail_controls_are_tab_stops => "jetbrains",
    kiro_detail_controls_are_tab_stops => "kiro",
    vercel_detail_controls_are_tab_stops => "vercel",
    openai_detail_controls_are_tab_stops => "openai",
    zai_detail_controls_are_tab_stops => "zai",
    factory_detail_controls_are_tab_stops => "factory",
    augment_detail_controls_are_tab_stops => "augment",
    amp_detail_controls_are_tab_stops => "amp",
}

/// Mouse-only controls of one surface, grouped by source location.
fn assert_surface_reachable(surface: &str, json: &str) {
    let failures = by_location(&mouse_only_controls(json));
    assert!(
        failures.is_empty(),
        "{surface}: mouse-only controls at {} places:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// The flyout in its live layout, with blur dismiss off so the window stays up.
fn flyout_tree() -> String {
    let mut cx = super::test_cx();
    let providers = model::load_providers_from(SEED_SNAPSHOT);
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|window, cx| {
        let mut settings = codexbar::settings::Settings::load();
        // Cost tracking off: the flyout would otherwise scan the real usage logs.
        settings.cost_usage_enabled = false;
        let parts = crate::flyout_parts(cx, &settings);
        let mode = crate::FlyoutMode::Live {
            blur_dismiss: false,
        };
        crate::build_panel(parts, false, mode, window, cx)
    });
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

#[test]
fn flyout_controls_are_tab_stops() {
    assert_surface_reachable("flyout", &flyout_tree());
}

/// The float bar window's view, seeded like the settings tests.
fn float_bar_tree() -> String {
    let mut cx = super::test_cx();
    let providers = model::load_providers_from(SEED_SNAPSHOT);
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|_, cx| crate::floatbar::FloatBar::for_test(cx));
    cx.run_until_parked();
    let mut vcx = VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

#[test]
fn float_bar_controls_are_tab_stops() {
    assert_surface_reachable("float bar", &float_bar_tree());
}

/// Every menu slider takes focus, so keyboard users can reach it.
#[test]
fn menu_pane_sliders_take_focus() {
    let json = tree(Pane::Menu, None);
    let tree_value: Value = serde_json::from_str(&json).expect("the tree is valid JSON");
    let nodes = tree_value["nodes"]
        .as_object()
        .expect("the tree has a nodes map");
    let sliders: Vec<(&String, &Value)> = nodes
        .iter()
        .filter(|(_, node)| node["aria"]["role"].as_str() == Some("Slider"))
        .collect();
    assert_eq!(sliders.len(), 3, "the menu pane has three sliders");
    for (key, node) in sliders {
        let actions = actions_of(node);
        assert!(
            actions.contains(&"Focus"),
            "slider {key} has no Focus action: {actions:?}"
        );
    }
}
