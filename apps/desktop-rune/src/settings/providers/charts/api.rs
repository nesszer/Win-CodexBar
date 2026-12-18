//! Providers pane: the OpenAI API usage chart for API providers (GPUI providers_pane/api_usage_chart.rs).
//! Piece C4b. `charts::sections` calls this for the providers GPUI routes to `prov_api_usage_chart`.

use codexbar::core::ProviderId;
use rune::{Cx, El};
use rune_kit::Kit;

use crate::settings::SettingsWin;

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
