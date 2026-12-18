//! The Providers pane (Tauri ProvidersTab + providers/*; GPUI providers_pane.rs and its children).
//! Composition, frozen 2026-12-18: the detail view is `core` (header, enable, options, usage,
//! identity, quota warnings), then `credentials` (API keys, cookies, credential sources), then
//! `accounts` (token, Codex, Claude, Claude swap, Grok accounts, switcher), then `charts`
//! (usage charts, pace, burndown, item visibility). `usage` (added 2026-12-19) sits right after
//! `core`: usage rows, cost and usage details, the pace chart and the issue notice. Piece C2 owns `core.rs` and this file's
//! layout details; C3 owns `credentials.rs` and `accounts.rs`; C4 owns `charts.rs`.

pub mod accounts;
pub mod charts;
pub mod core;
pub mod credentials;
pub mod usage;

use rune::{Cx, El, col};
use rune_kit::Kit;

use crate::settings::SettingsWin;

#[derive(Default)]
pub struct State {
    pub core: core::State,
    pub credentials: credentials::State,
    pub accounts: accounts::State,
    pub charts: charts::State,
    pub usage: usage::State,
}

pub fn view(s: &SettingsWin, cx: &mut Cx<SettingsWin>, k: &Kit, layer: &mut Vec<El>) -> El {
    // Tauri Settings.tsx: no pick (or a stale one) falls back to the first sidebar provider.
    let Some(id) = s.shown_provider() else {
        return core::overview(s, cx, k, layer);
    };
    let mut c = col().key("provider").gap(20.0);
    for part in [
        core::sections(s, id, cx, k, layer),
        usage::sections(s, id, cx, k, layer),
        credentials::sections(s, id, cx, k, layer),
        accounts::sections(s, id, cx, k, layer),
        charts::sections(s, id, cx, k, layer),
    ] {
        c = c.children(part);
    }
    c
}
