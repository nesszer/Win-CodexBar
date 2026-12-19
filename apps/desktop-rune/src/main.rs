//! CodexBar on Rune: tray, flyout (`panel`), Settings (`settings`) and float bar (`floatbar`).

// Release builds are GUI apps: no console window (and no conhost child) on Windows.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod floatbar;
mod panel;
mod settings;
mod shell;

use panel::PanelState;
use rune::{App, AppSpec};

fn main() {
    // Proof mode can run Settings or the float bar as the main window (headless --snap too).
    let mode = std::env::var("CODEXBAR_PROOF_MODE").unwrap_or_default();
    if mode.starts_with("settings") {
        let mut options = rune::WindowOptions::default();
        options.position = shell::proof_origin();
        let app = App::new(settings::app_spec()).window_options(options);
        settings::publish_handle(app.handle());
        app.run();
        return;
    }
    if mode == "floatbar" {
        // The same borderless, always-on-top window the app opens, not a plain one.
        floatbar::app(&codexbar::settings::Settings::load()).run();
        return;
    }
    let spec = AppSpec::<PanelState> {
        setup: Some(shell::setup),
        poll: Some(shell::poll),
        // Rune's default minimum is 420x400, wider than the 310 px flyout.
        min_size: Some((shell::FLYOUT_WIDTH, 120.0)),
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
    let app = if shell::proof_mode() {
        app
    } else {
        app.windowless()
    };
    shell::publish_handle(app.handle());
    app.run();
}
