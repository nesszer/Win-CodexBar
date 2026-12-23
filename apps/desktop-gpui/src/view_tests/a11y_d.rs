//! Screen-reader tree of the Providers pane.

use serde_json::Value;

use super::a11y::{tree_json, unlabeled_controls};
use crate::settings_window::{Nav, Pane, SettingsView};

fn providers_tree(provider: Option<&str>) -> String {
    // Turning cost tracking off saves settings to the shared temp file.
    let _guard = super::save_lock();
    let mut cx = super::test_cx();
    let providers = crate::model::load_providers_from(
        r#"[{"providerId":"codex","accountEmail":"dev@example.com"},{"providerId":"gemini","accountEmail":"dev@example.com"}]"#,
    );
    cx.update(|app| crate::install_store(providers, None, None, app));
    let window = cx.add_window(|window, cx| SettingsView::new(Pane::Providers, window, cx));
    // Cost tracking off: the pane would otherwise scan the real usage logs on this thread.
    window
        .update(&mut cx, |view, _, cx| {
            view.update(cx, |settings| settings.cost_usage_enabled = false)
        })
        .expect("settings window stays open");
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
            .expect("settings window stays open");
        cx.run_until_parked();
    }
    let mut vcx = gpui::VisualTestContext::from_window(window.into(), &cx);
    tree_json(&mut vcx)
}

fn labels(json: &str) -> Vec<String> {
    let tree: Value = serde_json::from_str(json).expect("valid JSON");
    tree["nodes"]
        .as_object()
        .expect("nodes map")
        .values()
        .filter_map(|n| n["aria"]["label"].as_str().map(str::to_string))
        .collect()
}

fn assert_labeled(provider: Option<&str>, expected: &[&str]) {
    let json = providers_tree(provider);
    let unlabeled = unlabeled_controls(&json);
    assert!(
        unlabeled.is_empty(),
        "{provider:?} unlabeled controls: {unlabeled:?}"
    );
    let found = labels(&json);
    for label in expected {
        assert!(
            found.iter().any(|l| l == label),
            "{provider:?} has a control labeled {label:?}"
        );
    }
}

#[test]
fn providers_pane_labels_its_controls() {
    assert_labeled(
        None,
        &["Search settings", "General", "Provider list options"],
    );
    // Not "Refresh usage": it sits on each account row, and the rows come from the machine's
    // real ~/.codex sign-in, which CI runners don't have.
    assert_labeled(Some("codex"), &["Enabled", "Add account"]);
    // Not Claude: its 30-day chart scans the real ~/.claude logs, which takes minutes on a dev machine.
    assert_labeled(Some("gemini"), &["Enabled", "Refresh"]);
}
