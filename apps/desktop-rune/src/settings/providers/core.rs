//! Providers pane: header, enable switch, options, usage, identity, quota warnings. Owned by piece C2.

use codexbar::core::ProviderId;
use rune::{Cx, El};
use rune_kit::Kit;

use crate::settings::SettingsWin;
use crate::settings::ui;

#[derive(Default)]
pub struct State {}

/// This part's groups for provider `id`, in Tauri order. Empty when the provider has none.
pub fn sections(
    _s: &SettingsWin,
    _id: ProviderId,
    _cx: &mut Cx<SettingsWin>,
    _k: &Kit,
    _layer: &mut Vec<El>,
) -> Vec<El> {
    Vec::new()
}

/// The Providers pane with no provider picked (provider list / order).
pub fn overview(s: &SettingsWin, _cx: &mut Cx<SettingsWin>, _k: &Kit, _layer: &mut Vec<El>) -> El {
    ui::not_ported(s, "Providers")
}
