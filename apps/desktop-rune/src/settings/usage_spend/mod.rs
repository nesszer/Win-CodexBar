//! The Usage & Spend pane (Tauri UsageSpendTab; GPUI usage_pane.rs and children).
//! Composition, frozen 2026-12-18: piece C8 owns this file, `overview.rs` (summary, breakdown,
//! share) and the data builders it needs (GPUI usage_spend/*); piece C9 owns `trend.rs`,
//! `activity.rs` and `sessions.rs`. C8 decides where each C9 section sits (sub-tabs or order,
//! as Tauri does) by calling their `view`.

pub mod activity;
pub mod overview;
pub mod sessions;
pub mod trend;

use rune::{Cx, El, col};
use rune_kit::Kit;

use crate::settings::SettingsWin;

#[derive(Default)]
pub struct State {
    pub overview: overview::State,
    pub trend: trend::State,
    pub activity: activity::State,
    pub sessions: sessions::State,
}

pub fn view(s: &SettingsWin, cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    col()
        .key("usage-spend")
        .gap(20.0)
        .child(overview::view(s, cx, k, layer))
        .child(trend::view(s, cx, k, layer))
        .child(activity::view(s, cx, k, layer))
        .child(sessions::view(s, cx, k, layer))
}
