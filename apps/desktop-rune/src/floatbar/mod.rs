//! The float bar (Tauri floatbar/; GPUI floatbar.rs): an always-on-top strip of provider usage.
//! Owned by piece C10. Contract, frozen 2026-12-18:
//! - `sync(settings)` opens, moves or closes the float bar to match the settings.
//! - `publish_providers(values)` feeds it the live snapshots.
//! - Proof: `CODEXBAR_PROOF_MODE=floatbar` runs it as the main window for headless `--snap`.

use codexbar::settings::Settings;
use rune::{AppSpec, Cx, El, row, text};
use serde_json::Value;

#[derive(Default)]
pub struct FloatState {
    pub providers: Vec<Value>,
}

impl FloatState {
    pub fn from_env() -> Self {
        Self {
            providers: crate::panel::PanelState::from_env().raw,
        }
    }
}

pub fn app_spec() -> AppSpec<FloatState> {
    AppSpec {
        min_size: Some((120.0, 24.0)),
        ..AppSpec::new(
            "CodexBar Float Bar",
            (320.0, 32.0),
            FloatState::from_env,
            view,
        )
    }
}

pub fn sync(_settings: &Settings) {}

pub fn publish_providers(_values: Vec<Value>) {}

pub fn view(s: &FloatState, _cx: &mut Cx<FloatState>) -> El {
    row()
        .key("floatbar")
        .child(text(format!("{} providers", s.providers.len())))
}
