//! The tray flyout (TrayPanel). Piece A owns this module, `model.rs` and `theme.rs`.
//! Contract with the shell (piece B), frozen 2026-12-18; change it only through the lead:
//! - `PanelState::from_env()` builds the state (seed from `CODEXBAR_SEED_USAGE_JSON` when set).
//! - `PanelState::set_providers(raw_snapshots_json_values)` swaps in fresh data from the live refresh.
//! - `PanelState::take_actions()` drains footer clicks the shell must act on.
//! - `PanelState::content_height()` is the flyout height in logical px for the current data.
//! - `view` draws the whole flyout.

use rune::tok;
use rune::{Cx, El, col, text};
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PanelAction {
    Refresh,
    Settings,
    About,
    Quit,
}

#[derive(Default)]
pub struct PanelState {
    pub raw: Vec<Value>,
    pub actions: Vec<PanelAction>,
}

impl PanelState {
    pub fn from_env() -> Self {
        let raw = std::env::var("CODEXBAR_SEED_USAGE_JSON")
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Value>(&s).ok())
            .map(|v| match v {
                Value::Array(a) => a,
                other => vec![other],
            })
            .unwrap_or_default();
        Self { raw, actions: Vec::new() }
    }

    pub fn set_providers(&mut self, raw: Vec<Value>) {
        self.raw = raw;
    }

    pub fn take_actions(&mut self) -> Vec<PanelAction> {
        std::mem::take(&mut self.actions)
    }

    pub fn content_height(&self) -> f32 {
        520.0
    }
}

pub fn view(s: &PanelState, _: &mut Cx<PanelState>) -> El {
    let t = tok::theme(true);
    col().w_full().h_full().gap(8.0).fill(t.bg)
        .child(text(format!("{} providers seeded", s.raw.len())).color(t.text))
}
