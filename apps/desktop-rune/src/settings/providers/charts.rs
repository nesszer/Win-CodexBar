//! Providers pane: usage and API usage charts, pace, burndown, usage item visibility. Owned by piece C4.

pub mod api;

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
