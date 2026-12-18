//! Providers pane: quota burndown, usage history charts and usage item visibility. Owned by piece C4.

mod burndown;
mod data;
mod format;
mod history;
mod labels;
mod visibility;

pub mod api;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::time::Duration;

use codexbar::core::ProviderId;
use rune::{Cx, El};
use rune_kit::Kit;

use crate::settings::SettingsWin;

/// Chart data older than this is reloaded in the background on the next render.
const FRESH: Duration = Duration::from_secs(60);

/// Provider keys with a load in flight, so one provider never loads twice at once.
static BUILDING: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

#[derive(Default)]
pub struct State {
    /// Selected tab per provider key.
    pub tabs: BTreeMap<String, String>,
    pub data: BTreeMap<String, data::ChartData>,
}

/// This part's groups for provider `id`, in Tauri order. Empty when the provider has none.
pub fn sections(
    s: &SettingsWin,
    id: ProviderId,
    cx: &mut Cx<SettingsWin>,
    k: &Kit,
    layer: &mut Vec<El>,
) -> Vec<El> {
    if matches!(id, ProviderId::OpenAIApi | ProviderId::Groq) {
        return api::sections(s, id, cx, k, layer);
    }
    let key: &'static str = id.cli_name();
    let has_history = matches!(key, "claude" | "codex" | "muse" | "openai" | "pi");
    let mut out = Vec::new();
    if has_history {
        ensure(s, id);
    }
    let loaded = s.panes.providers.charts.data.get(key);
    if matches!(id, ProviderId::Claude | ProviderId::Codex) {
        if let Some(model) = loaded.and_then(|d| d.burndown.as_ref()) {
            out.extend(burndown::group(s, model, k));
        }
    }
    if has_history {
        out.push(history::group(s, key, loaded, k));
    }
    out.extend(visibility::group(s, id));
    out
}

/// Starts a background load when the data is missing or stale. The UI thread never scans.
fn ensure(s: &SettingsWin, id: ProviderId) {
    let key = id.cli_name();
    let fresh = s
        .panes
        .providers
        .charts
        .data
        .get(key)
        .is_some_and(|d| d.loaded_at.elapsed() < FRESH);
    if fresh {
        return;
    }
    let Ok(mut building) = BUILDING.lock() else {
        return;
    };
    if !building.insert(key.to_string()) {
        return;
    }
    drop(building);
    let inputs = data::inputs(s, id);
    let owned_key = key.to_string();
    let spawned = std::thread::Builder::new()
        .name(format!("charts-{key}"))
        .spawn(move || {
            let loaded = data::load(&inputs);
            if let Ok(mut building) = BUILDING.lock() {
                building.remove(&owned_key);
            }
            if let Some(handle) = crate::settings::handle() {
                let key = owned_key.clone();
                handle.update(move |s, _| {
                    s.panes.providers.charts.data.insert(key, loaded);
                });
            }
        });
    if spawned.is_err() {
        if let Ok(mut building) = BUILDING.lock() {
            building.remove(key);
        }
    }
}
