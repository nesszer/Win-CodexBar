//! CodexBar on Rune. Piece B owns this file and `shell/`; piece A owns `panel/`, `model.rs`, `theme.rs`.

mod panel;

use panel::PanelState;
use rune::AppSpec;

fn main() {
    rune::run(AppSpec::<PanelState> {
        ..AppSpec::new("CodexBar", (310.0, 520.0), PanelState::from_env, panel::view)
    });
}
