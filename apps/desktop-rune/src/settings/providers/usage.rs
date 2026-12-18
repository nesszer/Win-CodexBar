//! Providers pane: usage rows, cost and usage details, the pace chart and the issue notice
//! (GPUI providers_pane/usage_details.rs and pace_chart.rs). Piece C2b.

use codexbar::core::ProviderId;
use rune::{Cx, El};
use rune_kit::Kit;

use crate::settings::SettingsWin;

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
