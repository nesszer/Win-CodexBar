//! Screen-reader tree of the Providers pane.

use super::a11y::{assert_labeled, pane_tree_without_costs};
use crate::settings_window::Pane;

const SEED: &str = r#"[{"providerId":"codex","accountEmail":"dev@example.com"},{"providerId":"gemini","accountEmail":"dev@example.com"}]"#;

fn providers_tree(provider: Option<&str>) -> String {
    pane_tree_without_costs(SEED, Pane::Providers, provider)
}

#[test]
fn providers_pane_labels_its_controls() {
    assert_labeled(
        &providers_tree(None),
        &["Search settings", "General", "Provider list options"],
    );
    // Not "Refresh usage": it sits on each account row, and the rows come from the machine's
    // real ~/.codex sign-in, which CI runners don't have.
    assert_labeled(&providers_tree(Some("codex")), &["Enabled", "Add account"]);
    // Not Claude: its 30-day chart scans the real ~/.claude logs, which takes minutes on a dev machine.
    assert_labeled(&providers_tree(Some("gemini")), &["Enabled", "Refresh"]);
}
