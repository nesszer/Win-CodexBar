//! CodexBar on Rune. Piece B owns this file and `shell/`; piece A owns `panel/`, `model.rs`, `theme.rs`.

mod panel;
mod shell;

use panel::PanelState;
use rune::{App, AppSpec};

fn main() {
    let spec = AppSpec::<PanelState> {
        setup: Some(shell::setup),
        poll: Some(shell::poll),
        ..AppSpec::new(
            "CodexBar",
            (shell::FLYOUT_WIDTH, shell::flyout_height()),
            PanelState::from_env,
            panel::view,
        )
    };
    let app = App::new(spec)
        .keep_running()
        .window_options(shell::flyout_options())
        .windows_window(shell::windows_options())
        .on_focus(shell::on_focus);
    let app = if shell::proof_mode() { app } else { app.windowless() };
    shell::publish_handle(app.handle());
    app.run();
}
