//! Screen-reader tree check for the Usage & Spend pane. The default view renders
//! no activity heatmap, trend bars or spend rows.

use super::a11y::{assert_labeled, pane_tree_without_costs};
use crate::settings_window::Pane;

#[test]
fn usage_spend_pane_labels_its_controls() {
    let json = pane_tree_without_costs("[]", Pane::UsageSpend, None);
    assert_labeled(&json, &["Usage & Spend", "General"]);
}
