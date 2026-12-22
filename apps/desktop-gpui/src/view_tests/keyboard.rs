//! Keyboard reach: every control a screen reader can click is also a Tab stop.
//! A node that supports the Click action but not Focus is mouse-only.

use gpui::VisualTestContext;
use serde_json::Value;

use super::SEED_SNAPSHOT;
use super::a11y::tree_json;
use crate::model;
use crate::settings_window::{Nav, Pane, SettingsView};

/// "element_id @ source_location" of every clickable node that can't take focus.
pub(super) fn mouse_only_controls(json: &str) -> Vec<String> {
    let tree: Value = serde_json::from_str(json).expect("the tree is valid JSON");
    let nodes = tree["nodes"].as_object().expect("the tree has a nodes map");
    let mut out: Vec<String> = nodes
        .iter()
        .filter_map(|(key, node)| {
            let actions: Vec<&str> = node["aria"]["on_action"]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let element_id = node["element_id"].as_str().unwrap_or(key);
            // Chart cells and bars take no focus of their own: their chart's Tab stop moves between them with arrows.
            let in_chart = element_id.contains("activity-cell") || element_id.contains("trend-bar");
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

/// The pane's tree, seeded so provider rows and cards render, optionally with
/// one provider's detail open.
fn tree(pane: Pane, provider: Option<&str>) -> String {
    // Turning cost tracking off saves settings to the shared temp file.
    let _guard = super::save_lock();
    let mut cx = super::test_cx();
    let providers = model::load_providers_from(SEED_SNAPSHOT);
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(pane, window, cx));
    // Cost tracking off: these panes would otherwise scan the real usage logs on this thread.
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

/// Provider detail views with their own controls. Not Claude: its 30-day chart
/// scans the real ~/.claude logs.
const DETAIL_PROVIDERS: &[&str] = &[
    "codex",
    "gemini",
    "grok",
    "cursor",
    "copilot",
    "openrouter",
    "jetbrains",
    "kiro",
    "vercel",
    "openai",
    "zai",
    "factory",
    "augment",
    "amp",
];

#[test]
fn provider_detail_controls_are_tab_stops() {
    let mut failures = Vec::new();
    for id in DETAIL_PROVIDERS {
        let controls = mouse_only_controls(&tree(Pane::Providers, Some(id)));
        for line in by_location(&controls) {
            failures.push(format!("{id}: {line}"));
        }
    }
    assert!(
        failures.is_empty(),
        "mouse-only provider controls:\n{}",
        failures.join("\n")
    );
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
        .filter(|(_, node)| {
            node["element_id"]
                .as_str()
                .is_some_and(|id| id.contains("menu-slider"))
        })
        .collect();
    assert_eq!(sliders.len(), 3, "the menu pane has three sliders");
    for (key, node) in sliders {
        let actions: Vec<&str> = node["aria"]["on_action"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        assert!(
            actions.contains(&"Focus"),
            "slider {key} has no Focus action: {actions:?}"
        );
    }
}
