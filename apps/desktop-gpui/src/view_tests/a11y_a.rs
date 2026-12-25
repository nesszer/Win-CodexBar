//! Screen-reader tree checks for the About, Advanced and Hooks panes.

use super::a11y::{assert_labeled, pane_tree};
use crate::settings_window::Pane;

#[test]
fn about_pane_exposes_its_controls_to_screen_readers() {
    let json = pane_tree(Pane::About);
    assert_labeled(&json, &["Acknowledgements", "Check for Updates…"]);
}

#[test]
fn advanced_pane_exposes_its_controls_to_screen_readers() {
    let json = pane_tree(Pane::Advanced);
    assert_labeled(
        &json,
        &[
            "Enable HTTP server",
            "Copy diagnostics",
            "Send error reports",
        ],
    );
}

#[test]
fn hooks_pane_exposes_its_controls_to_screen_readers() {
    let json = pane_tree(Pane::Hooks);
    assert_labeled(&json, &["Enable hooks", "+ Add rule"]);
}
