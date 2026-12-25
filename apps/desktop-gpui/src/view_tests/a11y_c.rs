//! Screen-reader tree checks for the Notifications, Menu Bar and Menu panes.

use super::a11y::{aria_labels, assert_labeled, pane_tree};
use crate::settings_window::Pane;

/// The search box and the 9 sidebar tabs are labeled in every pane.
const SIDEBAR_LABELS: usize = 10;

fn assert_pane_body_labeled(pane: Pane, expected: &[&str]) {
    let json = pane_tree(pane);
    assert_labeled(&json, expected);
    let labeled = aria_labels(&json).iter().filter(|l| !l.is_empty()).count();
    assert!(
        labeled > SIDEBAR_LABELS,
        "the pane body's controls carry labels"
    );
}

#[test]
fn settings_notifications_pane_labels_its_controls() {
    assert_pane_body_labeled(Pane::Notifications, &[]);
}

#[test]
fn settings_menu_bar_pane_labels_its_controls() {
    assert_pane_body_labeled(Pane::MenuBar, &[]);
}

#[test]
fn settings_menu_pane_labels_its_controls() {
    assert_pane_body_labeled(
        Pane::Menu,
        &["Panel scale", "Floating bar opacity", "Floating bar size"],
    );
}
