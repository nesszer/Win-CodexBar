//! The float bar (Tauri floatbar/; GPUI floatbar.rs): an always-on-top strip of provider usage.
//! Owned by piece C10. Contract, frozen 2026-12-18:
//! - `sync(settings)` opens, moves or closes the float bar to match the settings.
//! - `publish_providers(values)` feeds it the live snapshots.
//! - Proof: `CODEXBAR_PROOF_MODE=floatbar` runs it as the main window for headless `--snap`.

mod model;
mod view;
mod window;

use codexbar::settings::Settings;
use rune::{AppSpec, Cx, El};
use serde_json::Value;

pub use window::{app, publish_providers, sync};

const OPEN_SIZE: (f32, f32) = (360.0, 36.0);

pub struct FloatState {
    pub settings: Settings,
    pub providers: Vec<Value>,
    pub size: (f32, f32),
}

impl FloatState {
    pub fn from_env() -> Self {
        Self {
            settings: Settings::load(),
            providers: crate::panel::PanelState::from_env().raw,
            size: OPEN_SIZE,
        }
    }
}

pub fn app_spec() -> AppSpec<FloatState> {
    AppSpec {
        min_size: Some((120.0, 24.0)),
        ..AppSpec::new("CodexBar Float Bar", OPEN_SIZE, FloatState::from_env, view)
    }
}

pub fn view(s: &FloatState, cx: &mut Cx<FloatState>) -> El {
    view::draw(s, cx)
}
