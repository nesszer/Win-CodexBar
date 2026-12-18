//! Usage & Spend overview. Owned by piece C8; see `settings/mod.rs` for the frozen contract.

use rune::{Cx, El};
use rune_kit::Kit;

use crate::settings::{SettingsWin, ui};

/// This pane's own UI state (open popups, text being edited, scroll). Only this piece edits it.
#[derive(Default)]
pub struct State {}

pub fn view(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, _k: &Kit, _layer: &mut Vec<El>) -> El {
    ui::not_ported(s, "Usage & Spend overview")
}
