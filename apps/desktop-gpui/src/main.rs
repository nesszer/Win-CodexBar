//! Spike: CodexBar on GPUI instead of Tauri + WebView2: a tray icon and menu,
//! the TrayPanel flyout (left click toggles it, losing focus hides it unless a moved
//! panel stays open) and live
//! provider refresh through the shared codexbar crate. With
//! CODEXBAR_SEED_USAGE_JSON it shows that file instead, opens the flyout at
//! launch and keeps it open, like the Tauri proof harness, so the eval
//! compares both shells on identical data. Sizes,
//! colors and strings follow the dark Tauri panel as measured over CDP
//! (eval/tauri-dom.json); EVAL.md lists what is and isn't ported.
//! Ported: the movable tray panel (settings.tray_panel_movable). A grip strip at
//! the top of the flyout drags it; the position goes to the shared
//! window_geometry.json (key "flyout") and reopens there, clamped to the display.
//! A double-click on the strip, or Settings > Menu > "Put it back next to the
//! tray", clears it. A moved panel stays open on blur. Quota cards whose last
//! refresh failed keep their last good reading and dim, like Tauri's retained bars.
//! Not ported: the Win32 WM_EXITSIZEMOVE save (we save after a debounce), the
//! taskbar work-area exclusion, and Tauri's always-on-top blur rule.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod accounts;
mod agent_sessions_view;
mod auto_resume;
mod claude_reconcile;
mod currency_rates;
mod error_report_prompt;
mod floatbar;
mod flyout_placement;
mod hotkey;
mod inno_retire;
mod live;
mod model;
mod notify;
#[cfg(windows)]
mod powertoys;
mod press;
mod provider_icons;
mod settings_window;
mod single_instance;
#[cfg(feature = "snap")]
mod snap;
mod status_poller;
mod stay_awake;
mod text_input;
mod theme;
mod tray;
mod tray_plan;
mod usage_spend;
#[cfg(test)]
mod view_tests;
mod window_place;

use std::borrow::Cow;
use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use codexbar::core::{ProviderId, RefreshInteraction};
use codexbar::locale::{LocaleKey, format_locale, get_text};
use codexbar::settings::{Language, USAGE_ITEM_DETAIL_SECTION_PREFIX};
use futures::StreamExt;
use gpui::{
    App, AssetSource, Bounds, BoxShadow, ClipboardItem, Context, Div, Entity, FocusHandle,
    FontWeight, Global, Hsla, InteractiveElement, KeyBinding, MouseButton, MouseDownEvent,
    MouseUpEvent, Role, SharedString, Stateful, Window, WindowBounds, WindowControlArea,
    WindowHandle, WindowKind, WindowOptions, actions, div, point, prelude::*, px, relative, rgb,
    rgba, size, svg,
};
use gpui_platform::application;
use model::{Display, Provider, Row, RowKind, Spend};
use press::Press;

actions!(
    codexbar,
    [
        RefreshAll,
        QuitApp,
        NextProvider,
        PrevProvider,
        FocusNextControl,
        FocusPrevControl
    ]
);

/// Keyboard focus for a control: a Tab stop that shows an accent ring while focused.
pub(crate) trait KeyboardFocus: InteractiveElement + Sized {
    fn focus_ring(self, accent: u32) -> Self {
        self.tab_index(0).focus_visible(|s| {
            s.shadow(vec![BoxShadow {
                color: rgb(accent).into(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(2.),
                inset: false,
            }])
        })
    }

    fn focus_nav(self) -> Self {
        self.on_action(|_: &FocusNextControl, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPrevControl, window, cx| window.focus_prev(cx))
    }
}

impl<E: InteractiveElement> KeyboardFocus for E {}

// ── Tokens (dark theme, measured from the Tauri panel) ────────────────
const PANEL_W: f32 = 310.0;
const CONTENT_W: f32 = 268.0;
pub(crate) const FONT: &str = "Segoe UI Variable Text";
const TEXT: u32 = 0xf5f5f7;
const TEXT_2: u32 = 0x8e8e93;

fn white(alpha: f32) -> Hsla {
    rgba(0xffffff00 | (alpha * 255.0).round() as u32).into()
}

pub(crate) fn accent(id: &str) -> u32 {
    ProviderId::from_cli_name(id)
        .filter(|p| p.cli_name() == id)
        .and_then(|p| p.shell_accent())
        .unwrap_or(0x0a84ff)
}

// ── Assets: provider and footer icons, embedded ───────────────────────
struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        let bytes: &'static [u8] = match path {
            "icons/codex.svg" => include_bytes!("../assets/icons/codex.svg"),
            "icons/claude.svg" => include_bytes!("../assets/icons/claude.svg"),
            "icons/gemini.svg" => include_bytes!("../assets/icons/gemini.svg"),
            "icons/settings.svg" => include_bytes!("../assets/icons/settings.svg"),
            "icons/about.svg" => include_bytes!("../assets/icons/about.svg"),
            "icons/quit.svg" => include_bytes!("../assets/icons/quit.svg"),
            "icons/reset.svg" => include_bytes!("../assets/icons/reset.svg"),
            "icons/copy.svg" => include_bytes!("../assets/icons/copy.svg"),
            "icons/check.svg" => include_bytes!("../assets/icons/check.svg"),
            "icons/pane-general.svg" => include_bytes!("../assets/icons/pane-general.svg"),
            "icons/pane-usageSpend.svg" => include_bytes!("../assets/icons/pane-usageSpend.svg"),
            "icons/pane-notifications.svg" => {
                include_bytes!("../assets/icons/pane-notifications.svg")
            }
            "icons/pane-menuBar.svg" => include_bytes!("../assets/icons/pane-menuBar.svg"),
            "icons/pane-menu.svg" => include_bytes!("../assets/icons/pane-menu.svg"),
            "icons/pane-advanced.svg" => include_bytes!("../assets/icons/pane-advanced.svg"),
            "icons/pane-hooks.svg" => include_bytes!("../assets/icons/pane-hooks.svg"),
            "icons/search.svg" => include_bytes!("../assets/icons/search.svg"),
            "icons/sort.svg" => include_bytes!("../assets/icons/sort.svg"),
            "icons/chevron-down.svg" => include_bytes!("../assets/icons/chevron-down.svg"),
            "icons/clear.svg" => include_bytes!("../assets/icons/clear.svg"),
            "icons/nav-back.svg" => include_bytes!("../assets/icons/nav-back.svg"),
            "icons/nav-forward.svg" => include_bytes!("../assets/icons/nav-forward.svg"),
            "icons/win-close.svg" => include_bytes!("../assets/icons/win-close.svg"),
            "icons/menu-check.svg" => include_bytes!("../assets/icons/menu-check.svg"),
            "icons/select-chevron.svg" => include_bytes!("../assets/icons/select-chevron.svg"),
            "icons/app.png" => include_bytes!("../assets/icons/app.png"),
            other => match provider_icons::load(other) {
                Some(bytes) => bytes,
                None => return Ok(None),
            },
        };
        Ok(Some(Cow::Borrowed(bytes)))
    }

    fn list(&self, _path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

pub(crate) fn has_icon(id: &str) -> bool {
    matches!(id, "codex" | "claude" | "gemini")
}

// ── Data loading ──────────────────────────────────────────────────────
fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn read_env_file(var: &str) -> Option<String> {
    std::fs::read_to_string(std::env::var_os(var)?).ok()
}

/// `CODEXBAR_PROOF_MODE=settings-warm:<tab>`: the pane to open from the warm window.
fn warm_settings_proof() -> Option<settings_window::Pane> {
    let proof = std::env::var("CODEXBAR_PROOF_MODE").ok()?;
    let tab = proof.strip_prefix("settings-warm:")?;
    Some(settings_window::Pane::from_id(tab))
}

fn seed_mode() -> bool {
    std::env::var_os("CODEXBAR_SEED_USAGE_JSON").is_some()
}

fn load_seed_accounts() -> Option<accounts::Sources> {
    read_env_file("CODEXBAR_SEED_ACCOUNTS_JSON").and_then(|raw| accounts::from_seed(&raw))
}

fn load_providers() -> Vec<Provider> {
    read_env_file("CODEXBAR_SEED_USAGE_JSON")
        .map(|raw| model::load_providers_from(&raw))
        .unwrap_or_default()
}

/// How often the auto-refresh loop checks whether its interval passed, so a
/// changed interval applies without waiting out the old one.
const REFRESH_TICK: Duration = Duration::from_secs(30);

/// Tauri's provider cache staleness: a provider refreshed this recently is not fetched again on menu open.
const PROVIDER_CACHE_STALE_AFTER: Duration = Duration::from_secs(30);

// ── App state shared by the tray and the flyout ───────────────────────
pub struct Store {
    pub providers: Vec<Provider>,
    pub spend: Option<Spend>,
    /// Overview account rows; None while "Show all accounts" is off.
    pub accounts: Option<accounts::Sources>,
    /// Moves with each fetch and account change; account sources from an older round are dropped.
    pub round: u64,
    /// The last fetch that started. Account changes move `round` but not this.
    fetch_round: u64,
    /// Counts token-account edits that reloaded the account rows.
    pub token_account_edits: u64,
    pub refreshing: bool,
    /// The refresh to start when the running round ends, because a credential
    /// changed during it.
    pub rerun: Option<RefreshInteraction>,
    /// Providers turned on while a round was running; their follow-up is a user refresh.
    pub enabled_during_round: Vec<ProviderId>,
    /// When each provider was last refreshed, failed refreshes included.
    pub refreshed: HashMap<ProviderId, Instant>,
    /// Test-only count of refresh rounds actually started.
    #[cfg(test)]
    pub refresh_starts: Vec<RefreshInteraction>,
}

struct StoreGlobal(Entity<Store>);
impl Global for StoreGlobal {}

/// Version of an update found by the launch check, shown in the flyout footer.
struct UpdateNotice(String);
impl Global for UpdateNotice {}

/// The open flyout, and when blur last closed it: a tray click first blurs
/// the flyout, so the click that follows must not reopen it.
#[derive(Default)]
struct Flyout {
    handle: Option<WindowHandle<Panel>>,
    opening: bool,
    blurred_at: Option<Instant>,
    /// The tray anchor of the last open, reused when the panel is put back.
    last_anchor: Option<tray::Anchor>,
    /// When a drag of the move strip began; blur does not dismiss the flyout during it.
    gesture_began: Option<Instant>,
    /// A hidden flyout window kept ready, so a click swaps in fresh content
    /// and shows it instead of making a new window (swap chain, glyph atlas).
    spare: Option<WindowHandle<Panel>>,
    spare_building: bool,
}
impl Global for Flyout {}

/// The root of a parked flyout: draws nothing, observes nothing.
struct Blank;
impl Render for Blank {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

/// Keep a ready flyout (off for proof runs and the `CODEXBAR_NO_WARM_FLYOUT` A/B).
fn warm_flyout_enabled() -> bool {
    cfg!(windows)
        && std::env::var_os("CODEXBAR_NO_WARM_FLYOUT").is_none()
        && std::env::var_os("CODEXBAR_PROOF_MODE").is_none()
}

/// Closes the flyout: hides it as the ready window when there is none yet,
/// else removes it.
fn park_flyout(window: &mut Window, cx: &mut App) {
    let any = window.window_handle();
    let handle = any.downcast::<Panel>();
    let hwnd = window_place::raw_hwnd(window);
    let free = cx.default_global::<Flyout>().spare.is_none();
    let (true, true, Some(handle), Some(hwnd)) = (warm_flyout_enabled(), free, handle, hwnd) else {
        window.remove_window();
        return;
    };
    cx.default_global::<Flyout>().spare = Some(handle);
    // Hide first, then drop the panel, so the blank root never shows.
    cx.spawn(async move |cx| {
        window_place::hide(hwnd);
        let _ = cx.update_window(any, |_, window, cx| {
            window.replace_root(cx, |_, _| Blank);
        });
    })
    .detach();
}

/// Builds the hidden ready flyout once, shortly after launch.
fn prewarm_flyout(cx: &mut App) {
    let f = cx.default_global::<Flyout>();
    if !warm_flyout_enabled() || f.spare.is_some() || f.handle.is_some() || f.spare_building {
        return;
    }
    f.spare_building = true;
    let settings = codexbar::settings::Settings::load();
    let parts = flyout_parts(cx, &settings);
    let bounds = Bounds::new(
        point(px(0.), px(0.)),
        size(px(PANEL_W), px(parts.content_height)),
    );
    let grows_up = true;
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            show: false,
            focus: false,
            ..Default::default()
        },
        move |window, cx| {
            cx.new(|cx| {
                build_panel(
                    parts,
                    grows_up,
                    FlyoutMode::Live {
                        blur_dismiss: false,
                    },
                    window,
                    cx,
                )
            })
        },
    );
    cx.spawn(async move |cx| {
        let opened = opened.await;
        cx.update(|cx| {
            let f = cx.default_global::<Flyout>();
            f.spare_building = false;
            match opened {
                Ok(handle) if f.spare.is_none() && f.handle.is_none() => f.spare = Some(handle),
                Ok(handle) => {
                    handle
                        .update(cx, |_, window, _| window.remove_window())
                        .ok();
                }
                Err(e) => eprintln!("flyout prewarm: {e:#}"),
            }
        });
    })
    .detach();
}

fn store(cx: &App) -> Entity<Store> {
    cx.global::<StoreGlobal>().0.clone()
}

/// Installs the store global with the given data (the seed files, or empty).
pub(crate) fn install_store(
    providers: Vec<Provider>,
    spend: Option<Spend>,
    accounts: Option<accounts::Sources>,
    cx: &mut App,
) {
    let store = cx.new(|_| Store {
        providers,
        spend,
        accounts,
        round: 0,
        fetch_round: 0,
        token_account_edits: 0,
        refreshing: false,
        rerun: None,
        enabled_during_round: Vec::new(),
        refreshed: HashMap::new(),
        #[cfg(test)]
        refresh_starts: Vec::new(),
    });
    #[cfg(windows)]
    cx.observe(&store, |s, cx| powertoys::publish(&s.read(cx).providers))
        .detach();
    cx.set_global(StoreGlobal(store));
}

/// Drops superseded providers from a round, and providers no longer in `enabled`.
/// Keeps the store's current row for an enabled provider that was superseded, or
/// that was enabled after the round started, until the rerun replaces it.
fn filter_fetch_round(
    round: live::FetchRound,
    epochs: &HashMap<ProviderId, u64>,
    fetched: &[ProviderId],
    enabled: &[ProviderId],
    current: &[Provider],
) -> live::FetchRound {
    let superseded =
        |id: &str| ProviderId::from_cli_name(id).is_some_and(|id| live::superseded(id, epochs));
    let details = round
        .details
        .into_iter()
        .filter(|(id, _)| !superseded(id))
        .collect();
    let stale = round
        .stale
        .into_iter()
        .filter(|id| !superseded(id))
        .collect();
    let rows = enabled
        .iter()
        .filter_map(|id| {
            let source = if live::superseded(*id, epochs) || !fetched.contains(id) {
                current
            } else {
                &round.rows
            };
            source.iter().find(|p| p.id == id.cli_name()).cloned()
        })
        .collect();
    live::FetchRound {
        rows,
        details,
        stale,
    }
}

/// Replaces an enabled provider's row with a pending row, or inserts it in the
/// settings order when it had no row yet.
fn replace_with_pending(rows: &mut Vec<Provider>, pending: Provider, enabled: &[ProviderId]) {
    if let Some(existing) = rows.iter_mut().find(|p| p.id == pending.id) {
        *existing = pending;
        return;
    }
    let position = enabled.iter().position(|id| id.cli_name() == pending.id);
    let insert_at = position
        .and_then(|pos| {
            rows.iter().position(|p| {
                ProviderId::from_cli_name(&p.id)
                    .and_then(|id| enabled.iter().position(|e| *e == id))
                    .is_some_and(|i| i > pos)
            })
        })
        .unwrap_or(rows.len());
    rows.insert(insert_at, pending);
}

/// Refresh for a user action (Refresh, a provider switch, an account switch).
pub fn refresh_all(cx: &mut App) {
    refresh_with(RefreshInteraction::UserInitiated, cx);
}

/// Refresh nobody asked for by hand: launch, timer, menu open, and the one
/// after a credential change. Kiro's offline check and Bedrock's cost reuse
/// apply, as in Tauri's non-forced refreshes.
fn refresh_in_background(cx: &mut App) {
    refresh_with(RefreshInteraction::Background, cx);
}

/// Seed mode reloads the files; live mode fetches every enabled provider off
/// the UI thread, then updates the store and the tray icon.
fn refresh_with(interaction: RefreshInteraction, cx: &mut App) {
    let store = store(cx);
    if seed_mode() {
        store.update(cx, |s, cx| {
            s.providers = load_providers();
            s.spend = load_spend();
            s.accounts = load_seed_accounts();
            cx.notify();
        });
        tray::sync(cx);
        return;
    }
    if store.read(cx).refreshing {
        return;
    }
    store.update(cx, |s, _| {
        s.refreshing = true;
        s.round = s.round.wrapping_add(1);
        s.fetch_round = s.fetch_round.wrapping_add(1);
        #[cfg(test)]
        {
            s.refresh_starts.push(interaction);
        }
    });
    // View tests count started rounds; they must not reach the network.
    if !cfg!(test) {
        start_fetch_round(store, interaction, cx);
    }
}

/// How often a settled provider can reach the store mid-round; batches in between are coalesced.
const PARTIAL_INTERVAL: Duration = Duration::from_millis(100);

fn start_fetch_round(store: Entity<Store>, interaction: RefreshInteraction, cx: &mut App) {
    let (round, fetch_round) = {
        let s = store.read(cx);
        (s.round, s.fetch_round)
    };
    let epochs = live::credential_epochs();
    let epochs_for_fetch = epochs.clone();
    let (settled_tx, mut settled_rx) =
        futures::channel::mpsc::unbounded::<(Provider, model::LiveDetail, bool)>();
    let task = cx.background_executor().spawn(async move {
        let settings = codexbar::settings::Settings::load();
        let ids = settings.get_enabled_provider_ids();
        let fetched = live::fetch_all(&epochs_for_fetch, interaction, |provider, detail, stale| {
            let _ = settled_tx.unbounded_send((provider.clone(), detail.clone(), stale));
        });
        (ids, fetched)
    });
    let listener_store = store.clone();
    let listener_epochs = epochs.clone();
    cx.spawn(async move |cx| {
        while let Some(first) = settled_rx.next().await {
            let mut batch = vec![first];
            while let Ok(next) = settled_rx.try_recv() {
                batch.push(next);
            }
            cx.update(|cx| {
                apply_settled_batch(&listener_store, fetch_round, &listener_epochs, batch, cx)
            });
            cx.background_executor().timer(PARTIAL_INTERVAL).await;
        }
    })
    .detach();
    cx.spawn(async move |cx| {
        let (ids, fetched) = task.await;
        let (rows_for_bg, edits) = cx.update(|cx| {
            let edits = store.read(cx).token_account_edits;
            let rows = publish_round(fetched, &epochs, &ids, cx);
            notify::observe(&rows, cx);
            (rows, edits)
        });
        let sources_task = cx.background_executor().spawn(async move {
            auto_resume::observe_all(&rows_for_bg, round);
            let settings = codexbar::settings::Settings::load();
            accounts::load(&settings, &rows_for_bg)
        });
        let sources = sources_task.await;
        cx.update(|cx| store_account_sources(store, round, edits, sources, cx));
    })
    .detach();
    status_poller::spawn_poll(cx, false);
}

/// Puts the providers that settled so far in the store while the round still runs.
/// Batches from a round that is no longer running are dropped; publish_round has the last word.
/// An account change during the round drops only that provider's batch.
fn apply_settled_batch(
    store: &Entity<Store>,
    fetch_round: u64,
    epochs: &HashMap<ProviderId, u64>,
    batch: Vec<(Provider, model::LiveDetail, bool)>,
    cx: &mut App,
) {
    let enabled = codexbar::settings::Settings::load().get_enabled_provider_ids();
    store.update(cx, |s, cx| {
        if !s.refreshing || s.fetch_round != fetch_round {
            return;
        }
        for (provider, detail, stale) in batch {
            let Some(id) = ProviderId::from_cli_name(&provider.id) else {
                continue;
            };
            if live::superseded(id, epochs) || !enabled.contains(&id) {
                continue;
            }
            model::set_live_detail(&provider.id, detail);
            model::set_stale_provider(&provider.id, stale);
            replace_with_pending(&mut s.providers, provider, &enabled);
        }
        cx.notify();
    });
    tray::sync(cx);
}

/// Stores account sources from `round`, unless a newer round has started since.
/// Token accounts edited after `edits` was read are loaded again.
fn store_account_sources(
    store: Entity<Store>,
    round: u64,
    edits: u64,
    mut sources: Option<accounts::Sources>,
    cx: &mut App,
) {
    store.update(cx, |s, cx| {
        if s.round != round {
            return;
        }
        if s.token_account_edits != edits
            && let Some(loaded) = &mut sources
        {
            loaded.claude_tokens =
                accounts::load_claude_tokens(&codexbar::settings::Settings::load());
        }
        s.accounts = sources;
        cx.notify();
    });
}

/// Reloads the saved token-account rows of `id` after an edit that kept the credentials
/// the next fetch uses, such as a new label or order. Nothing is fetched again.
/// While the provider waits for a refresh its rows stay cleared; that refresh loads them.
pub(crate) fn token_accounts_edited(cx: &mut App, id: ProviderId) {
    if seed_mode() {
        return;
    }
    store(cx).update(cx, |s, cx| {
        s.token_account_edits = s.token_account_edits.wrapping_add(1);
        let waiting = s
            .providers
            .iter()
            .any(|p| p.id == id.cli_name() && live::is_pending(p));
        if !waiting && let Some(sources) = &mut s.accounts {
            sources.claude_tokens =
                accounts::load_claude_tokens(&codexbar::settings::Settings::load());
            cx.notify();
        }
    });
}

/// Puts a finished round for `ids` in the store, then starts the refresh that
/// changes during the round still need. Returns the published rows.
fn publish_round(
    fetched: live::FetchRound,
    epochs: &HashMap<ProviderId, u64>,
    ids: &[ProviderId],
    cx: &mut App,
) -> Vec<Provider> {
    let store = store(cx);
    // Providers can be turned on or off while the round runs.
    let enabled = codexbar::settings::Settings::load().get_enabled_provider_ids();
    let kept = filter_fetch_round(fetched, epochs, ids, &enabled, &store.read(cx).providers);
    let rows = kept.rows.clone();
    model::set_live_details(kept.details);
    model::set_stale_providers(kept.stale);
    let (requested, remembered) = store.update(cx, |s, cx| {
        s.providers = kept.rows;
        s.refreshing = false;
        let stamp = Instant::now();
        for &id in ids {
            if !live::superseded(id, epochs) {
                s.refreshed.insert(id, stamp);
            }
        }
        cx.notify();
        (s.rerun.take(), std::mem::take(&mut s.enabled_during_round))
    });
    tray::sync(cx);
    let turned_on = enabled.iter().any(|id| !ids.contains(id));
    let superseded = enabled.iter().any(|&id| live::superseded(id, epochs));
    let remembered_enabled = remembered.iter().any(|id| enabled.contains(id));
    let follow_up = if remembered_enabled || turned_on || (requested.is_none() && superseded) {
        // Turning a provider on is a user action, but its refresh found this round
        // running, also when the round already covers it. A superseded provider
        // without a queued refresh was off when its credentials changed, and was
        // turned on again since.
        Some(RefreshInteraction::UserInitiated)
    } else {
        requested
    };
    if let Some(interaction) = follow_up {
        refresh_with(interaction, cx);
    }
    rows
}

/// Remembers a provider turned on while a round is running, so the follow-up is user-initiated.
pub(crate) fn provider_enabled_during_round(cx: &mut App, id: ProviderId) {
    let store = store(cx);
    store.update(cx, |s, _| {
        if s.refreshing && !s.enabled_during_round.contains(&id) {
            s.enabled_during_round.push(id);
        }
    });
}

/// Clears one provider's refresh stamp, so the next menu open fetches it again.
pub(crate) fn invalidate_provider_freshness(
    refreshed: &mut HashMap<ProviderId, Instant>,
    id: ProviderId,
) {
    refreshed.remove(&id);
}

/// Called on the UI thread after a credential or account change for `id`, as Tauri's `credentials_changed` does.
pub fn credentials_changed(cx: &mut App, id: ProviderId) {
    credentials_changed_many(cx, &[id], RefreshInteraction::Background);
}

/// Like `credentials_changed`, for an account switch or sign-in: the refresh is
/// a user action, as in Tauri.
pub fn account_changed(cx: &mut App, id: ProviderId) {
    credentials_changed_many(cx, &[id], RefreshInteraction::UserInitiated);
}

/// Applies credential changes for several providers: bumps every epoch first,
/// replaces enabled providers' rows with pending cards, clears disabled ones,
/// then starts one refresh when at least one enabled provider changed. While a
/// round runs, that refresh starts when the round ends.
pub fn credentials_changed_many(cx: &mut App, ids: &[ProviderId], interaction: RefreshInteraction) {
    if ids.is_empty() {
        return;
    }
    for &id in ids {
        live::forget_credentials(id);
    }
    let settings = codexbar::settings::Settings::load();
    let enabled = settings.get_enabled_provider_ids();
    let mut enabled_changed = false;
    for &id in ids {
        crate::auto_resume::clear(id);
        let cli = id.cli_name();
        model::remove_live_detail(cli);
        model::remove_stale_provider(cli);
        if enabled.contains(&id) {
            enabled_changed = true;
        }
    }
    let store = store(cx);
    store.update(cx, |s, cx| {
        for &id in ids {
            invalidate_provider_freshness(&mut s.refreshed, id);
            if enabled.contains(&id) {
                replace_with_pending(&mut s.providers, live::pending_provider(id), &enabled);
            } else {
                s.providers.retain(|p| p.id != id.cli_name());
            }
            if let Some(sources) = s.accounts.as_mut() {
                sources.clear(id);
            }
        }
        if enabled_changed {
            s.round = s.round.wrapping_add(1);
        }
        cx.notify();
    });
    tray::sync(cx);
    if !enabled_changed {
        return;
    }
    if store.read(cx).refreshing {
        store.update(cx, |s, _| {
            if s.rerun != Some(RefreshInteraction::UserInitiated) {
                s.rerun = Some(interaction);
            }
        });
    } else {
        refresh_with(interaction, cx);
    }
}

/// Refreshes the enabled providers unless every one was refreshed within
/// `PROVIDER_CACHE_STALE_AFTER`, as Tauri's `refresh_providers_if_stale` does.
pub fn refresh_providers_if_stale(ids: &[ProviderId], cx: &mut App) {
    let fresh = provider_cache_is_fresh(&store(cx).read(cx).refreshed, ids, Instant::now());
    if !fresh {
        refresh_in_background(cx);
    }
}

fn provider_cache_is_fresh(
    refreshed: &HashMap<ProviderId, Instant>,
    ids: &[ProviderId],
    now: Instant,
) -> bool {
    ids.iter().all(|id| {
        refreshed
            .get(id)
            .is_some_and(|at| now.saturating_duration_since(*at) <= PROVIDER_CACHE_STALE_AFTER)
    })
}

/// Settings changed in the Settings window: redraw the flyout and float bar.
pub fn settings_changed(cx: &mut App) {
    store(cx).update(cx, |_, cx| cx.notify());
}

pub fn quit(cx: &mut App) {
    tray::remove(cx);
    stay_awake::shutdown();
    settings_window::install_ready_on_quit();
    cx.quit();
}

/// Left click on the tray icon: hide the flyout when open, else open it
/// next to the icon.
pub fn toggle_flyout(anchor: Option<tray::Anchor>, cx: &mut App) {
    let flyout = cx.default_global::<Flyout>();
    if let Some(handle) = flyout.handle.take()
        && cx
            .update_window(handle.into(), |_, window, cx| park_flyout(window, cx))
            .is_ok()
    {
        return;
    }
    let recently_blurred = cx
        .global::<Flyout>()
        .blurred_at
        .is_some_and(|t| t.elapsed() < Duration::from_millis(400));
    if recently_blurred {
        return;
    }
    cx.default_global::<Flyout>().last_anchor = anchor;
    open_flyout(anchor, cx);
}

fn load_spend() -> Option<Spend> {
    read_env_file("CODEXBAR_SEED_SPEND_JSON").and_then(|raw| model::load_spend_from(&raw))
}

// ── Layout heights (useTrayPanelLayout sizes the window to content) ───
const GRID_H: f32 = 46.0;
const GRID_DIVIDER_H: f32 = 13.0; // 7 + 1 + 5
/// The spend section without its last line, which can wrap.
const SPEND_H: f32 = 62.0;
const CARD_SEP_H: f32 = 15.0; // 7 + 1 + 7
const FOOTER_H: f32 = 101.0;
const UPDATE_ROW_H: f32 = 22.0;
const SURFACE_PAD: f32 = 5.0;

/// Card display settings and the clock the rows are formatted against.
#[derive(Clone)]
struct Look {
    theme: codexbar::settings::ThemePreference,
    display: Display,
    now: chrono::DateTime<chrono::Utc>,
    /// Overview (no provider selected); compact when the layout setting says so.
    overview: bool,
    /// "Show all accounts in Overview".
    all_accounts: bool,
    hide_personal_info: bool,
    /// The one-time error report question is still open.
    ask_error_reports: bool,
    /// Settings > Menu > "Keep panel height when switching tabs".
    keep_height: bool,
}

impl Look {
    fn from_settings(
        settings: &codexbar::settings::Settings,
        providers: &[Provider],
        now: f64,
    ) -> Self {
        Self {
            display: Display::from_settings(settings, providers),
            now: chrono::DateTime::from_timestamp_millis((now * 1000.0) as i64).unwrap_or_default(),
            overview: true,
            all_accounts: settings.merged_overview_all_accounts,
            hide_personal_info: settings.hide_personal_info,
            ask_error_reports: error_report_prompt::should_ask(settings),
            keep_height: settings.tray_panel_keep_height,
            theme: settings.theme,
        }
    }

    fn prompt_height(&self, cx: &App) -> f32 {
        if self.ask_error_reports {
            error_report_prompt::height(cx)
        } else {
            0.0
        }
    }

    fn compact(&self) -> bool {
        self.overview && self.display.compact_overview
    }
}

#[cfg(test)]
thread_local! {
    /// Counts `rows_of` calls, so a test can tell whether a redraw rebuilt the rows.
    static ROWS_BUILT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Rows shown per display-detail section (Tauri MAX_ROWS_PER_SECTION).
const DETAIL_ROWS_PER_SECTION: usize = 24;
const DETAIL_BAR_H: f32 = 4.0;
const DETAIL_CHART_H: f32 = 40.0;

fn detail_rows(p: &Provider, look: &Look) -> Vec<Row> {
    use crate::settings_window::providers_pane::usage_items::{
        hide_emails_in_title, redact_emails_in_text,
    };
    let lang = look.display.lang;
    let hide = look.hide_personal_info;
    let hidden = look.display.hidden_usage_item_ids.get(&p.id);
    let mut rows = Vec::new();
    let mut current_section: Option<String> = None;
    let mut section_count = 0usize;
    for d in &p.display_details {
        if d.hides_at.is_some_and(|t| t <= look.now) {
            continue;
        }
        let hidden_id = format!(
            "{USAGE_ITEM_DETAIL_SECTION_PREFIX}{}",
            redact_emails_in_text(&d.title, hide)
        );
        if hidden.is_some_and(|ids| ids.contains(&hidden_id)) {
            continue;
        }
        let raw_section = d.section_title.as_deref().filter(|t| !t.trim().is_empty());
        let same_section = raw_section == current_section.as_deref();
        if same_section && section_count >= DETAIL_ROWS_PER_SECTION {
            continue;
        }
        if !same_section {
            current_section = raw_section.map(str::to_owned);
            section_count = 0;
        }
        section_count += 1;
        let section = (!same_section)
            .then(|| {
                raw_section.map(|title| {
                    let title = hide_emails_in_title(title, hide);
                    codexbar::locale::window_labels::localize_window_label(
                        &title, lang, None, None, None,
                    )
                })
            })
            .flatten();
        let title = hide_emails_in_title(&d.title, hide);
        let label =
            codexbar::locale::window_labels::localize_window_label(&title, lang, None, None, None);
        let value = d.value.as_deref().unwrap_or("");
        let value = codexbar::locale::provider_text::localize_provider_text(
            &redact_emails_in_text(value, hide),
            lang,
        );
        let secondary = d.secondary_value.as_deref().map(|text| {
            codexbar::locale::provider_text::localize_provider_text(
                &redact_emails_in_text(text, hide),
                lang,
            )
        });
        let percent = d.progress.and_then(|(used, total)| {
            let pct = used / total * 100.0;
            (total > 0.0 && pct.is_finite()).then(|| pct.clamp(0.0, 100.0))
        });
        let chart = d
            .chart
            .as_ref()
            .map(|points| points.iter().map(|point| point.value).collect())
            .unwrap_or_default();
        rows.push(Row {
            label,
            kind: RowKind::Detail {
                section,
                value,
                secondary,
                percent,
                chart,
            },
            percent_text: None,
            reset_text: None,
            meta_text: None,
            detail_text: None,
            exhausted: false,
            fill: 0.0,
            pace_percent: None,
            pace_deficit: false,
            markers: Vec::new(),
            high_contrast_ticks: look.display.high_contrast_ticks,
        });
    }
    rows
}

fn rows_of(p: &Provider, look: &Look) -> Vec<Row> {
    #[cfg(test)]
    ROWS_BUILT.with(|built| built.set(built.get() + 1));
    let mut rows: Vec<Row> = p
        .windows
        .iter()
        .map(|(label, w, lane)| {
            model::row(
                label,
                w,
                *lane,
                &p.id,
                &look.display,
                look.compact(),
                look.now,
            )
        })
        .collect();
    let detail_allowed =
        !(look.compact() && rows.iter().any(|r| !matches!(r.kind, RowKind::Info { .. })));
    if detail_allowed {
        let balance = p.balance();
        let drops_balance = p.display_details.iter().any(|detail| {
            !detail.hides_at.is_some_and(|t| t <= look.now)
                && (p.balance_label.as_deref() == Some(detail.title.as_str())
                    || balance.is_some_and(|balance| {
                        detail.value.as_deref().map(str::trim) == Some(balance)
                    }))
        });
        rows.extend(detail_rows(p, look));
        if !drops_balance {
            rows.extend(model::balance_row(p, &look.display));
        }
    } else {
        rows.extend(model::balance_row(p, &look.display));
    }
    rows
}

fn next_detail_deadline(
    providers: &[Provider],
    now: chrono::DateTime<chrono::Utc>,
) -> Option<chrono::DateTime<chrono::Utc>> {
    providers
        .iter()
        .flat_map(|p| p.display_details.iter())
        .filter_map(|detail| detail.hides_at)
        .filter(|&deadline| deadline > now)
        .min()
}

/// The tray draws the "Exhausted" line as a 10 px caption.
const EXHAUSTED_H: f32 = 13.0;
const LINE_H: f32 = 13.0;

/// Height of 10 px text wrapped to `width`.
fn small_height(text: &str, width: f32, cx: &App) -> f32 {
    let text = SharedString::from(text.to_string());
    error_report_prompt::text_height(cx, text, 10.0, FontWeight::NORMAL, LINE_H, width).max(LINE_H)
}

/// CardMetricRow heights: 6 px gaps between title, bar and text lines.
fn row_height(r: &Row, classic: bool, cx: &App) -> f32 {
    let line = 6.0 + LINE_H;
    match &r.kind {
        RowKind::Blocked | RowKind::Info { .. } => 16.0 + line,
        RowKind::Detail {
            section,
            percent,
            chart,
            ..
        } => {
            let mut heights = vec![LINE_H];
            if section.is_some() {
                heights.insert(0, LINE_H);
            }
            if percent.is_some() {
                heights.push(DETAIL_BAR_H);
            }
            if !chart.is_empty() {
                heights.push(DETAIL_CHART_H);
            }
            heights.iter().sum::<f32>() + 6.0 * heights.len().saturating_sub(1) as f32
        }
        RowKind::Metric => {
            let mut h = 16.0 + 6.0 + if classic { 6.0 } else { 8.0 };
            if !classic && (r.percent_text.is_some() || r.reset_text.is_some()) {
                h += line;
            }
            for text in r.meta_text.iter().chain(&r.detail_text) {
                h += 6.0 + small_height(text, CONTENT_W, cx);
            }
            if r.exhausted {
                h += 6.0 + EXHAUSTED_H;
            }
            h
        }
    }
}

/// The error as shown. The pending card's stored text stays English because
/// `live::is_pending` reads it.
fn error_text(p: &Provider, lang: Language) -> Option<String> {
    let error = p.error.as_ref()?;
    Some(if lang != Language::English && live::is_pending(p) {
        get_text(lang, LocaleKey::UsageSpendRefreshing)
    } else {
        error.clone()
    })
}

/// "2 of 3 providers have spend · local/provider estimates".
fn spend_coverage(spend: &Spend, lang: Language) -> String {
    let counts = [spend.included.to_string(), spend.considered.to_string()];
    let coverage = format_locale(
        lang,
        LocaleKey::OverviewSpendProviderCoverage,
        &[&counts[0], &counts[1]],
    );
    let estimate = get_text(lang, LocaleKey::OverviewSpendEstimate);
    format!("{coverage} · {estimate}")
}

/// An error hides the details (describeCard): the card is its header only.
fn header_only(p: &Provider, rows: &[Row]) -> bool {
    p.error.is_some() || rows.is_empty()
}

/// Each entry's rows, in step with `entries`. Built when the data, settings or tab change.
fn card_rows(entries: &[accounts::Entry], selected: Option<usize>, look: &Look) -> Vec<Vec<Row>> {
    let look = Look {
        overview: selected.is_none(),
        ..look.clone()
    };
    entries
        .iter()
        .map(|e| rows_of(&e.provider, &look))
        .collect()
}

fn card_height(p: &Provider, rows: &[Row], look: &Look, cx: &App) -> f32 {
    if let Some(error) = error_text(p, look.display.lang) {
        // The error sits beside the 18 px copy button and the plan, and is
        // clamped to 4 lines.
        let plan = p.plan.as_ref().map_or(0.0, |plan| {
            let plan = SharedString::from(plan.clone());
            let size =
                error_report_prompt::text_size(cx, plan, 10.0, FontWeight::NORMAL, LINE_H, None);
            8.0 + f32::from(size.width).ceil().min(ERROR_PLAN_MAX)
        });
        let width = CONTENT_W - COPY_BUTTON - 8.0 - plan;
        let text = small_height(&error, width, cx).min(4.0 * LINE_H);
        return 6.0 + 16.0 + 4.0 + text.max(COPY_BUTTON) + 6.0;
    }
    if rows.is_empty() {
        return HEADER_ONLY_H;
    }
    rows_height(rows, look.display.classic, cx)
}

/// 6 px padding, the 33 px header, 6 px padding.
const HEADER_ONLY_H: f32 = 45.0;
/// CopyIconButton: 18x18, beside a card's error text.
const COPY_BUTTON: f32 = 18.0;
/// A long plan name leaves an error at least half of the card.
const ERROR_PLAN_MAX: f32 = CONTENT_W / 2.0;
/// The copy button shows its checkmark this long (CardHeader.tsx).
const COPIED_FOR: Duration = Duration::from_millis(900);

fn rows_height(rows: &[Row], classic: bool, cx: &App) -> f32 {
    let metrics: f32 = rows.iter().map(|r| row_height(r, classic, cx)).sum::<f32>()
        + 12.0 * rows.len().saturating_sub(1) as f32;
    6.0 + 33.0 + 6.0 + 1.0 + 16.0 + metrics + 6.0
}

/// The cards on screen: the selected provider, or every provider with
/// Overview account rows when "Show all accounts in Overview" is on.
fn entries(
    providers: &[Provider],
    sources: Option<&accounts::Sources>,
    selected: Option<usize>,
    look: &Look,
) -> Vec<accounts::Entry> {
    match (selected, sources) {
        (Some(i), _) if i < providers.len() => accounts::plain(&providers[i..=i]),
        (_, Some(sources)) if look.all_accounts => accounts::expand(
            providers,
            sources,
            look.hide_personal_info,
            &accounts::Words::of(look.display.lang),
        ),
        _ => accounts::plain(providers),
    }
}

fn content_height(
    entries: &[accounts::Entry],
    rows: &[Vec<Row>],
    spend: Option<&Spend>,
    selected: Option<usize>,
    look: &Look,
    cx: &App,
) -> f32 {
    let cards: f32 = entries
        .iter()
        .zip(rows)
        .map(|(e, rows)| card_height(&e.provider, rows, look, cx))
        .sum();
    let seps = CARD_SEP_H * entries.len().saturating_sub(1) as f32;
    let spend = spend.filter(|_| selected.is_none()).map_or(0.0, |spend| {
        SPEND_H + small_height(&spend_coverage(spend, look.display.lang), CONTENT_W, cx)
    });
    let update = if cx.try_global::<UpdateNotice>().is_some() {
        UPDATE_ROW_H
    } else {
        0.0
    };
    SURFACE_PAD
        + GRID_H
        + GRID_DIVIDER_H
        + spend
        + cards
        + seps
        + 1.0
        + FOOTER_H
        + update
        + SURFACE_PAD
}

// ── View ──────────────────────────────────────────────────────────────
/// A card's provider id and its place among that provider's cards. Unlike a
/// card index, it survives rows inserted above it.
type CardKey = (String, usize);

pub(crate) struct Panel {
    providers: Vec<Provider>,
    accounts: Option<accounts::Sources>,
    /// The cards on screen, rebuilt when the data, settings or selection change.
    entries: Vec<accounts::Entry>,
    /// Each card's rows, in step with `entries`.
    rows: Vec<Vec<Row>>,
    spend: Option<Spend>,
    /// The agent sessions list, when the setting is on.
    sessions: Option<Entity<agent_sessions_view::AgentSessions>>,
    /// None is Overview (all cards); Some(i) shows provider i only.
    selected: Option<usize>,
    now: f64,
    look: Look,
    pal: crate::theme::Palette,
    /// The Windows accent, read once when the flyout opened.
    system_accent: Option<u32>,
    focus: FocusHandle,
    /// The card whose error was just copied; it shows a checkmark.
    copied: Option<CardKey>,
    /// Clears `copied`; a newer copy replaces it, which cancels the older timer.
    copied_timer: Option<gpui::Task<()>>,
    /// Wakes sync when the next display detail expires; replaced or dropped on each sync.
    detail_timer: Option<gpui::Task<()>>,
    /// Settings > Menu > "movable tray panel" was on when the flyout opened.
    movable: bool,
    /// The saved "movable tray panel" setting, as of the last sync.
    movable_saved: bool,
    /// When the flyout opened; moves within SETTLE of it are the opening, not the user.
    opened_at: Instant,
    tracker: flyout_placement::MoveTracker,
    /// Keeps the window-bounds observer alive.
    _bounds: Option<gpui::Subscription>,
    /// The flyout opens upward from the tray, so a height change keeps its bottom edge.
    grows_up: bool,
    /// The content scale applied to the panel window (1.0 when there is no HWND).
    zoom: f32,
    /// The bottom edge that height changes keep, in screen units (physical / DPI).
    /// Read from the window when unset (after a drag): a resize reaches the window
    /// later, so two quick refits must not both read its old size.
    bottom: Option<f32>,
    /// Where the last height refit moved the panel, in screen units, so that move
    /// is not saved as a user drag.
    reanchored_to: Option<(f32, f32)>,
    /// The height last fitted. With "keep panel height" on the flyout never goes below it;
    /// each opening builds a new panel, so it starts over.
    held_height: f32,
}

impl Panel {
    fn card_key(&self, n: usize) -> Option<CardKey> {
        let id = &self.entries.get(n)?.provider.id;
        let before = self.entries[..n].iter();
        Some((id.clone(), before.filter(|e| e.provider.id == *id).count()))
    }

    fn copy_error(&mut self, n: usize, error: SharedString, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(error.to_string()));
        self.copied = self.card_key(n);
        cx.notify();
        self.copied_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        }));
    }

    fn rebuild(&mut self) {
        self.entries = entries(
            &self.providers,
            self.accounts.as_ref(),
            self.selected,
            &self.look,
        );
        self.rows = card_rows(&self.entries, self.selected, &self.look);
    }

    fn sessions_height(&self, cx: &App) -> f32 {
        self.sessions.as_ref().map_or(0.0, |s| s.read(cx).height())
    }

    fn fit_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rebuild();
        let old = window.bounds();
        let zoom = self.zoom;
        let applied = window_place::content_scale(window);
        let content = content_height(
            &self.entries,
            &self.rows,
            self.spend.as_ref(),
            self.selected,
            &self.look,
            cx,
        ) + self.sessions_height(cx)
            + self.look.prompt_height(cx);
        let content = if self.look.keep_height {
            content.max(self.held_height)
        } else {
            content
        };
        let old_x = f32::from(old.origin.x) * applied;
        let old_y = f32::from(old.origin.y) * applied;
        let old_w = f32::from(old.size.width) * applied;
        let old_h = f32::from(old.size.height) * applied;
        let centre = (old_x + old_w / 2.0, old_y + old_h / 2.0);
        let screen_h = window_work_area(window, centre, cx).map_or(content * zoom, |b| {
            capped_height(content * zoom, f32::from(b.size.height))
        });
        let h = screen_h / zoom;
        self.held_height = h;
        let bottom = *self.bottom.get_or_insert(old_y + old_h);
        let y = flyout_placement::reanchored_y(old_y, bottom, screen_h, self.grows_up);
        // An earlier refit's move may still be waiting, so compare with that one too.
        let moves = (y - old_y).abs() >= 0.5
            || self
                .reanchored_to
                .is_some_and(|(_, asked)| (y - asked).abs() >= 0.5);
        if moves
            && proof_origin().is_none()
            && !(self.movable_saved && flyout_placement::stored().is_some())
        {
            self.reanchored_to = Some((old_x, y));
            self.move_to_anchor(window, cx);
        }
        // Queued after the move, so `on_bounds` never sees the new size at the old place.
        window.resize(size(px(PANEL_W), px(h)));
    }

    /// Moves the window to the newest `reanchored_to`. When refits queue up, the first
    /// move already goes to the last place, so `on_bounds` can't take one for a drag.
    fn move_to_anchor(&self, window: &Window, cx: &mut Context<Self>) {
        let Some(hwnd) = window_place::raw_hwnd(window) else {
            return;
        };
        let dpi = window_place::dpi_scale(window);
        cx.spawn(async move |this, cx| {
            if let Ok(Some((x, y))) = this.read_with(cx, |this, _| this.reanchored_to) {
                window_place::pin_now(hwnd, dpi, point(px(x), px(y)));
            }
        })
        .detach();
    }

    /// Keeps the panel's horizontal centre after a zoom change, clamped into its work area.
    fn reanchor_after_zoom(
        &mut self,
        old: flyout_placement::Rect,
        zoom: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if proof_origin().is_some() {
            return;
        }
        let centre = (old.x + old.w / 2.0, old.y + old.h / 2.0);
        let Some(area) = window_work_area(window, centre, cx).map(|b| flyout_placement::Rect {
            x: f32::from(b.origin.x),
            y: f32::from(b.origin.y),
            w: f32::from(b.size.width),
            h: f32::from(b.size.height),
        }) else {
            return;
        };
        let height = self.held_height * zoom;
        let grows_up =
            self.grows_up && !(self.movable_saved && flyout_placement::stored().is_some());
        let bottom = grows_up.then(|| self.bottom.unwrap_or(old.y + old.h));
        let (x, y) = rezoom_origin(old, PANEL_W * zoom, height, area, bottom);
        self.reanchored_to = Some((x, y));
        self.bottom = Some(y + height);
        self.move_to_anchor(window, cx);
    }

    fn select(&mut self, selected: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected != selected {
            self.selected = selected;
            self.fit_window(window, cx);
            cx.notify();
        }
    }

    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let s = store(cx).read(cx);
        // Rows can be inserted above the selected one while a refresh runs.
        let selected = self.selected.and_then(|i| self.providers.get(i));
        self.selected = selected.and_then(|old| s.providers.iter().position(|p| p.id == old.id));
        self.providers = s.providers.clone();
        self.accounts = s.accounts.clone();
        self.spend = s.spend.clone();
        self.now = now_secs();
        let settings = codexbar::settings::Settings::load();
        self.look = Look::from_settings(&settings, &self.providers, self.now);
        self.movable_saved = settings.tray_panel_movable;
        if let Some(sessions) = &self.sessions {
            let lang = self.look.display.lang;
            sessions.update(cx, |s, cx| s.set_lang(lang, cx));
        }
        let new_zoom = panel_zoom(&settings);
        if (new_zoom - self.zoom).abs() > 0.001
            && let Some(hwnd) = window_place::raw_hwnd(window)
        {
            let old_bounds = window.bounds();
            let applied = window_place::content_scale(window);
            let old_rect = flyout_placement::Rect {
                x: f32::from(old_bounds.origin.x) * applied,
                y: f32::from(old_bounds.origin.y) * applied,
                w: f32::from(old_bounds.size.width) * applied,
                h: f32::from(old_bounds.size.height) * applied,
            };
            self.zoom = new_zoom;
            cx.spawn_in(window, async move |this, cx| {
                window_place::set_content_scale(hwnd, new_zoom);
                let _ = this.update_in(cx, |this, window, cx| {
                    this.fit_window(window, cx);
                    this.reanchor_after_zoom(old_rect, new_zoom, window, cx);
                    cx.notify();
                });
            })
            .detach();
        } else {
            self.fit_window(window, cx);
        }
        cx.notify();
        self.detail_timer = next_detail_deadline(&self.providers, self.look.now).map(|deadline| {
            let wait = (deadline + chrono::Duration::seconds(1) - chrono::Utc::now())
                .to_std()
                .unwrap_or(Duration::ZERO);
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update_in(cx, |this, window, cx| this.sync(window, cx));
            })
        });
    }

    fn step(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        // Overview is slot 0, providers follow.
        let slots = self.providers.len() as isize + 1;
        let current = self.selected.map_or(0, |i| i as isize + 1);
        let next = (current + delta).rem_euclid(slots);
        self.select((next > 0).then(|| next as usize - 1), window, cx);
    }

    fn grid_item(pal: crate::theme::Palette, id: SharedString, active: bool) -> Stateful<Div> {
        div()
            .id(id)
            .focus_ring(pal.accent)
            .role(Role::Tab)
            .aria_selected(active)
            .relative()
            .w(px(26.0))
            .h(px(30.0))
            .rounded(px(6.0))
            .flex()
            .flex_col()
            .items_center()
            .when(active, |d| d.bg(rgb(pal.selection)))
            .when(!active, |d| d.hover(|s| s.bg(pal.tint(0.1))))
    }

    fn grid(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let overview = Self::grid_item(pal, "grid-overview".into(), self.selected.is_none())
            .aria_label(get_text(
                self.look.display.lang,
                LocaleKey::PanelAllProviders,
            ))
            .child(
                div()
                    .mt(px(6.5))
                    .h(px(17.0))
                    .text_size(px(16.0))
                    .line_height(px(17.0))
                    .text_color(rgb(pal.ink))
                    .child("⊞"),
            )
            .on_press(cx.listener(|this, _, window, cx| this.select(None, window, cx)));
        let mut row = div()
            .h(px(GRID_H))
            .px(px(16.0))
            .pt(px(8.0))
            .flex()
            .gap(px(8.0))
            .child(overview);
        for (i, p) in self.providers.iter().enumerate() {
            let active = self.selected == Some(i);
            let color = accent(&p.id);
            let icon = if has_icon(&p.id) {
                svg()
                    .path(SharedString::from(format!("icons/{}.svg", p.id)))
                    .size(px(17.0))
                    .text_color(if active { rgb(pal.ink) } else { rgb(color) })
                    .into_any_element()
            } else {
                div()
                    .size(px(17.0))
                    .text_size(px(10.0))
                    .child(p.name.chars().take(2).collect::<String>())
                    .into_any_element()
            };
            let pct = model::switcher_percent(p).map(|pct| pct as f32);
            let mut button = Self::grid_item(pal, format!("grid-{}", p.id).into(), active)
                .aria_label(p.name.clone())
                .child(div().mt(px(6.5)).child(icon));
            if !active && let Some(pct) = pct {
                button = button.child(
                    div()
                        .absolute()
                        .left(px(3.0))
                        .top(px(26.0))
                        .w(px(20.0))
                        .h(px(2.0))
                        .rounded(px(1.0))
                        .bg(pal.tint(0.1))
                        .child(
                            div()
                                .h_full()
                                .w(px(20.0 * pct / 100.0))
                                .rounded(px(1.0))
                                .bg(rgb(color)),
                        ),
                );
            }
            row = row.child(button.on_press(
                cx.listener(move |this, _, window, cx| this.select(Some(i), window, cx)),
            ));
        }
        row
    }

    fn spend_section(pal: crate::theme::Palette, spend: &Spend, lang: Language) -> Div {
        let total = match spend.total {
            Some(t) => {
                let prefix = if spend.lower_bound {
                    "≥"
                } else if spend.included < spend.considered {
                    "~"
                } else {
                    ""
                };
                format!("{prefix}${t:.2}")
            }
            None => "—".into(),
        };
        div()
            .px(px(20.0))
            .py(px(10.0))
            .child(
                div()
                    .h(px(16.0))
                    .flex()
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(get_text(lang, LocaleKey::UsageSpendTitle))
                    .child(
                        div()
                            .ml(px(3.5))
                            .text_color(rgb(pal.text_2))
                            .child(format!("· {}", floatbar::period_label(&spend.period, lang))),
                    ),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .h(px(22.0))
                    .text_size(px(17.0))
                    .line_height(px(22.0))
                    .font_weight(FontWeight::BOLD)
                    .child(total),
            )
            .child(
                div()
                    .mt(px(2.0))
                    .text_size(px(10.0))
                    .line_height(px(LINE_H))
                    .text_color(rgb(pal.text_2))
                    .child(spend_coverage(spend, lang)),
            )
    }

    fn bar(pal: crate::theme::Palette, r: &Row, color: u32, height: f32) -> Div {
        let x = |pct: f64| CONTENT_W * pct as f32 / 100.0;
        // UsageProgressBar masks: the panel shows through a gap at 90%, then a
        // thin tick sits on top.
        let strip = |pct: f64, w: f32, c: Hsla| {
            div()
                .absolute()
                .top_0()
                .left(px(x(pct) - w / 2.0))
                .w(px(w))
                .h(px(height))
                .bg(c)
        };
        let gap: Hsla = rgba((pal.bg << 8) | 0xe6).into();
        let radius = height / 2.0;
        let mut bar = div()
            .relative()
            .w(px(CONTENT_W))
            .h(px(height))
            .child(
                div()
                    .absolute()
                    .size_full()
                    .rounded(px(radius))
                    .bg(pal.tint(0.1)),
            )
            .child(
                div()
                    .absolute()
                    .h_full()
                    .w(px(x(r.fill)))
                    .rounded(px(radius))
                    .bg(rgb(color)),
            );
        let warnings = || r.markers.iter().filter(|m| !m.workday).map(|m| m.percent);
        for m in warnings() {
            bar = bar.child(strip(m, 5.0, gap));
        }
        if let Some(p) = r.pace_percent {
            bar = bar.child(strip(p, 6.0, gap));
        }
        for m in warnings() {
            bar = bar.child(strip(m, 1.0, rgba((pal.text << 8) | 0xad).into()));
        }
        // Workday ticks: text-primary at 30% (subtle, 1 px) or 85% (2 px).
        let (tick_w, tick_a) = if r.high_contrast_ticks {
            (2.0, 0xd9)
        } else {
            (1.0, 0x4d)
        };
        for m in r.markers.iter().filter(|m| m.workday) {
            bar = bar.child(strip(
                m.percent,
                tick_w,
                rgba((pal.text << 8) | tick_a).into(),
            ));
        }
        if let Some(p) = r.pace_percent {
            let c = if r.pace_deficit {
                pal.deficit
            } else {
                pal.reserve
            };
            bar = bar.child(strip(p, 2.0, rgb(c).into()));
        }
        bar
    }

    /// One 10 px line; text that does not fit ends in "…".
    fn small(pal: crate::theme::Palette, text: String) -> Div {
        Self::wrapped(pal, text).h(px(LINE_H)).truncate()
    }

    /// 10 px text that may take several lines; `small_height` measures it.
    fn wrapped(pal: crate::theme::Palette, text: String) -> Div {
        div()
            .text_size(px(10.0))
            .line_height(px(LINE_H))
            .text_color(rgb(pal.text_2))
            .child(text)
    }

    fn title(text: String) -> Div {
        div()
            .h(px(16.0))
            .text_size(px(13.0))
            .line_height(px(16.0))
            .font_weight(FontWeight::MEDIUM)
            .truncate()
            .child(text)
    }

    /// CardMetricRow: blocked status, informational, then classic or modern.
    fn metric(
        pal: crate::theme::Palette,
        r: &Row,
        color: u32,
        classic: bool,
        lang: Language,
    ) -> Div {
        let col = div().flex().flex_col().gap(px(6.0));
        match &r.kind {
            RowKind::Blocked => {
                return col.child(Self::title(r.label.clone())).child(Self::small(
                    pal,
                    get_text(lang, LocaleKey::PanelBlockedByMonthlyLimit),
                ));
            }
            RowKind::Info { primary, secondary } => {
                return col.child(Self::title(r.label.clone())).child(
                    div()
                        .h(px(LINE_H))
                        .flex()
                        .justify_between()
                        .gap(px(8.0))
                        .child(Self::small(pal, primary.clone()).text_color(rgb(pal.text)))
                        .children(secondary.clone().map(|t| Self::small(pal, t))),
                );
            }
            RowKind::Detail {
                section,
                value,
                secondary,
                percent,
                chart,
            } => {
                let mut col = div().flex().flex_col().gap(px(6.0));
                if let Some(section) = section {
                    col = col.child(
                        div()
                            .h(px(LINE_H))
                            .text_size(px(10.0))
                            .line_height(px(LINE_H))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(pal.text_2))
                            .truncate()
                            .child(section.clone()),
                    );
                }
                let mut values = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .justify_end()
                    .gap(px(4.0))
                    .child(
                        Self::small(pal, value.clone())
                            .min_w_0()
                            .text_color(rgb(pal.text)),
                    );
                if let Some(secondary) = secondary {
                    values = values.child(Self::small(pal, secondary.clone()).min_w_0());
                }
                col = col.child(
                    div()
                        .h(px(LINE_H))
                        .flex()
                        .items_start()
                        .gap(px(8.0))
                        .child(
                            Self::small(pal, r.label.clone())
                                .flex_none()
                                .max_w(px(CONTENT_W * 0.55)),
                        )
                        .child(values),
                );
                if let Some(percent) = percent {
                    col = col.child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(DETAIL_BAR_H))
                            .rounded(px(DETAIL_BAR_H / 2.0))
                            .bg(pal.tint(0.1))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .left_0()
                                    .h_full()
                                    .w(relative((*percent as f32 / 100.0).clamp(0.0, 1.0)))
                                    .rounded(px(DETAIL_BAR_H / 2.0))
                                    .bg(rgb(color)),
                            ),
                    );
                }
                if !chart.is_empty() {
                    let max = chart.iter().copied().max().unwrap_or(0);
                    let max = if max == 0 { 1 } else { max } as f32;
                    let bars = chart.iter().map(move |value| {
                        let ratio = (*value as f32 / max).clamp(0.0, 1.0);
                        div()
                            .flex_1()
                            .h(relative(ratio))
                            .rounded(px(1.0))
                            .bg(rgb(color))
                    });
                    col = col.child(
                        div()
                            .h(px(DETAIL_CHART_H))
                            .w_full()
                            .flex()
                            .gap(px(1.0))
                            .items_end()
                            .children(bars),
                    );
                }
                return col;
            }
            RowKind::Metric => {}
        }
        let col = if classic {
            let title = match &r.percent_text {
                Some(p) => format!("{} {p}", r.label),
                None => r.label.clone(),
            };
            col.child(
                div()
                    .h(px(16.0))
                    .flex()
                    .justify_between()
                    .child(Self::title(title))
                    .children(
                        r.reset_text
                            .clone()
                            .map(|t| Self::small(pal, t).mt(px(3.0))),
                    ),
            )
            .child(Self::bar(pal, r, color, 6.0))
        } else {
            let head = (r.percent_text.is_some() || r.reset_text.is_some()).then(|| {
                div()
                    .h(px(LINE_H))
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .children(
                        r.percent_text
                            .clone()
                            .map(|p| Self::small(pal, p).flex_none().text_color(rgb(pal.text))),
                    )
                    .children(r.reset_text.clone().map(|t| Self::small(pal, t)))
            });
            col.child(Self::title(r.label.clone()))
                .child(Self::bar(pal, r, color, 8.0))
                .children(head)
        };
        col.children(r.meta_text.clone().map(|t| Self::wrapped(pal, t)))
            .children(r.detail_text.clone().map(|t| Self::wrapped(pal, t)))
            .children(r.exhausted.then(|| {
                div()
                    .h(px(EXHAUSTED_H))
                    .text_size(px(10.0))
                    .line_height(px(EXHAUSTED_H))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(pal.error))
                    .child(get_text(lang, LocaleKey::DetailWindowExhausted))
            }))
    }

    fn card(&self, n: usize, entry: &accounts::Entry, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let p = &entry.provider;
        // An account row's label is already privacy-safe; a plain card hides
        // its email under Hide personal information.
        let email = p
            .email
            .clone()
            .filter(|_| entry.account || !self.look.hide_personal_info);
        let rows = self.rows.get(n).map_or(&[][..], Vec::as_slice);
        let classic = self.look.display.classic;
        let lang = self.look.display.lang;
        // Retained (last-good) readings dim to neutral, like Tauri's `retained` bars.
        let color = if model::is_stale(&p.id) {
            pal.text_2
        } else {
            accent(&p.id)
        };
        let subtitle = match error_text(p, lang) {
            Some(e) => {
                let error = SharedString::from(e);
                let icon = if self.copied.is_some() && self.copied == self.card_key(n) {
                    "icons/check.svg"
                } else {
                    "icons/copy.svg"
                };
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_start()
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(px(10.0))
                            .line_height(px(13.0))
                            .text_color(rgb(pal.error))
                            .line_clamp(4)
                            .child(error.clone()),
                    )
                    .child(
                        div()
                            .id(("copy-error", n))
                            .focus_ring(pal.accent)
                            .role(Role::Button)
                            .aria_label(get_text(lang, LocaleKey::ActionCopyError))
                            .flex_none()
                            .size(px(COPY_BUTTON))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.0))
                            .opacity(0.75)
                            .hover(|s| s.opacity(1.0).bg(pal.tint(0.08)))
                            .child(svg().path(icon).size(px(10.0)).text_color(rgb(pal.text_2)))
                            .on_press(cx.listener(move |this, _, _, cx| {
                                this.copy_error(n, error.clone(), cx)
                            })),
                    )
                    .into_any_element()
            }
            None => {
                let when = model::relative_updated(p.updated_at, self.now, lang);
                let text = if model::is_stale(&p.id) {
                    format!(
                        "{when} · {}",
                        get_text(lang, LocaleKey::ProviderStatusStale)
                    )
                } else {
                    when
                };
                Self::small(pal, text).into_any_element()
            }
        };
        div()
            .px(px(20.0))
            .py(px(6.0))
            .child(
                div()
                    .h(px(16.0))
                    .flex()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(13.0))
                            .line_height(px(16.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(p.name.clone()),
                    )
                    .children(email.map(|e| {
                        div()
                            .mt(px(2.0))
                            .h(px(14.0))
                            .text_size(px(11.0))
                            .line_height(px(14.0))
                            .text_color(rgb(pal.text_2))
                            .child(e)
                    })),
            )
            .child(
                div()
                    .mt(px(4.0))
                    .min_h(px(13.0))
                    .flex()
                    .justify_between()
                    .gap(px(8.0))
                    .child(subtitle)
                    .children(p.plan.clone().map(|t| {
                        Self::small(pal, t)
                            .when(p.error.is_some(), |plan| plan.max_w(px(ERROR_PLAN_MAX)))
                    })),
            )
            .when(!header_only(p, rows), |card| {
                card.child(div().mt(px(6.0)).h(px(1.0)).bg(pal.tint(0.12)))
                    .child(
                        div().mt(px(16.0)).flex().flex_col().gap(px(12.0)).children(
                            rows.iter()
                                .map(|r| Self::metric(pal, r, color, classic, lang)),
                        ),
                    )
            })
    }

    fn footer_row(
        pal: crate::theme::Palette,
        id: &'static str,
        label: SharedString,
        icon: Option<&'static str>,
        shortcut: Option<&'static str>,
        height: f32,
    ) -> Stateful<Div> {
        div()
            .id(id)
            .focus_ring(pal.accent)
            .role(Role::Button)
            .aria_label(label.clone())
            .group(id)
            .relative()
            .h(px(height))
            .px(px(15.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .child(
                div()
                    .absolute()
                    .left(px(6.0))
                    .right(px(6.0))
                    .top(px(2.0))
                    .bottom(px(2.0))
                    .rounded(px(6.0))
                    .group_hover(id, |s| s.bg(rgb(pal.selection))),
            )
            .children(icon.map(|path| {
                svg()
                    .path(path)
                    .flex_none()
                    .size(px(16.0))
                    .text_color(rgb(pal.text))
                    .group_hover(id, |s| s.text_color(rgb(pal.ink)))
            }))
            .child(
                div()
                    .flex_1()
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .group_hover(id, |s| s.text_color(rgb(pal.ink)))
                    .child(label),
            )
            .children(shortcut.map(|s| {
                div()
                    .text_size(px(13.0))
                    .line_height(px(16.0))
                    .text_color(rgba((pal.soft << 8) | 0x73))
                    .group_hover(id, |st| st.text_color(rgb(pal.ink)))
                    .child(s)
            }))
    }

    fn footer(&self, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        let lang = self.look.display.lang;
        let text = |key| SharedString::from(get_text(lang, key));
        let mut footer = div()
            .mt(px(1.0))
            .flex()
            .flex_col()
            .child(div().mx(px(14.0)).mt(px(5.0)).h(px(1.0)).bg(pal.tint(0.08)))
            .child(
                Self::footer_row(
                    pal,
                    "refresh",
                    text(LocaleKey::TrayProviderRefresh),
                    None,
                    Some("Ctrl+R"),
                    24.0,
                )
                .mt(px(5.0))
                .on_press(|_, _, cx| refresh_all(cx)),
            )
            .child(
                Self::footer_row(
                    pal,
                    "settings",
                    text(LocaleKey::TraySettings),
                    Some("icons/settings.svg"),
                    Some("Ctrl+,"),
                    22.0,
                )
                .on_press(|_, _, cx| settings_window::open(settings_window::Pane::General, cx)),
            );
        if let Some(version) = cx.try_global::<UpdateNotice>().map(|n| n.0.clone()) {
            let prefix = get_text(lang, LocaleKey::BannerUpdateAvailablePrefix);
            footer = footer.child(
                Self::footer_row(
                    pal,
                    "update",
                    format!("{prefix} {version}").into(),
                    Some("icons/about.svg"),
                    None,
                    UPDATE_ROW_H,
                )
                .on_press(|_, _, cx| {
                    settings_window::open(settings_window::Pane::from_id("about"), cx)
                }),
            );
        }
        footer
            .child(
                Self::footer_row(
                    pal,
                    "about",
                    format_locale(
                        lang,
                        LocaleKey::MenuAboutVersion,
                        &[settings_window::app_version()],
                    )
                    .into(),
                    Some("icons/about.svg"),
                    None,
                    22.0,
                )
                .on_press(|_, _, cx| settings_window::open(settings_window::Pane::About, cx)),
            )
            .child(
                Self::footer_row(
                    pal,
                    "quit",
                    text(LocaleKey::MenuQuit),
                    Some("icons/quit.svg"),
                    Some("Ctrl+Q"),
                    22.0,
                )
                .on_press(|_, _, cx| quit(cx)),
            )
    }
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        first_frame_mark(&FIRST, "flyout", window);
        launch_mark("flyout render");
        let pal = crate::theme::palette(self.look.theme, window.appearance())
            .with_system_accent(self.system_accent);
        self.pal = pal;
        crate::theme::set_current(pal);
        let mut stack = div().flex().flex_col();
        for (n, entry) in self.entries.iter().enumerate() {
            if n > 0 {
                stack = stack.child(div().mx(px(14.0)).my(px(7.0)).h(px(1.0)).bg(pal.tint(0.08)));
            }
            stack = stack.child(self.card(n, entry, cx));
        }
        let spend = self
            .spend
            .as_ref()
            .filter(|_| self.selected.is_none())
            .map(|s| Self::spend_section(pal, s, self.look.display.lang));
        let strip = self.movable.then(|| self.move_strip(pal, cx));
        let prompt = self
            .look
            .ask_error_reports
            .then(|| error_report_prompt::card(pal, cx));
        div()
            .id("panel")
            .role(Role::Group)
            .aria_label("CodexBar")
            .focus_nav()
            .key_context("Panel")
            .track_focus(&self.focus)
            .on_action(|_: &RefreshAll, _, cx| refresh_all(cx))
            .on_action(cx.listener(|this, _: &NextProvider, window, cx| this.step(1, window, cx)))
            .on_action(cx.listener(|this, _: &PrevProvider, window, cx| this.step(-1, window, cx)))
            .on_action(|_: &QuitApp, _, cx| quit(cx))
            .size_full()
            .bg(rgb(pal.bg))
            .font_family(FONT)
            .text_color(rgb(pal.text))
            .text_size(px(13.0))
            .px(px(1.0))
            .py(px(SURFACE_PAD))
            .flex()
            .flex_col()
            .children(strip)
            .children(prompt)
            .children(self.sessions.clone())
            .child(self.grid(cx))
            .child(
                div()
                    .id("flyout-body")
                    .flex_1()
                    .min_h(px(0.0))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .mx(px(14.0))
                            .mt(px(7.0))
                            .mb(px(5.0))
                            .h(px(1.0))
                            .bg(pal.tint(0.08)),
                    )
                    .children(spend)
                    .child(stack),
            )
            .child(self.footer(cx))
    }
}

pub(crate) fn proof_origin() -> Option<gpui::Point<gpui::Pixels>> {
    let v = std::env::var("CODEXBAR_PROOF_WINDOW_ORIGIN").ok()?;
    let (x, y) = v.split_once(',')?;
    Some(point(
        px(x.trim().parse::<f32>().ok()?),
        px(y.trim().parse::<f32>().ok()?),
    ))
}

/// CODEXBAR_PROOF_WINDOW_ORIGIN=<x>,<y> places the panel like the Tauri proof
/// harness. Otherwise it centers on the tray icon, above it when the taskbar
/// is at the bottom, kept on the display; without an anchor it sits at the
/// bottom right.
/// The display whose work area holds `point`, else the primary display.
fn display_at(
    point: Option<(f32, f32)>,
    cx: &App,
) -> Option<std::rc::Rc<dyn gpui::PlatformDisplay>> {
    let holds_point = |b: &gpui::Bounds<gpui::Pixels>| {
        point.is_some_and(|(x, y)| {
            let (l, t) = (f32::from(b.origin.x), f32::from(b.origin.y));
            x >= l && x < l + f32::from(b.size.width) && y >= t && y < t + f32::from(b.size.height)
        })
    };
    cx.displays()
        .into_iter()
        .find(|d| holds_point(&d.visible_bounds()))
        .or_else(|| cx.primary_display())
}

/// The work area (taskbar excluded) of the display under `point`, else the primary display's.
fn work_area(point: Option<(f32, f32)>, cx: &App) -> Option<gpui::Bounds<gpui::Pixels>> {
    display_at(point, cx).map(|d| d.visible_bounds())
}

/// The work area of the display an open window is on, else of the display under `centre`.
fn window_work_area(
    window: &Window,
    centre: (f32, f32),
    cx: &App,
) -> Option<gpui::Bounds<gpui::Pixels>> {
    window_place::window_display_id(window)
        .and_then(|id| cx.displays().into_iter().find(|d| d.id() == id))
        .map(|d| d.visible_bounds())
        .or_else(|| work_area(Some(centre), cx))
}

/// The DPI scale of the display the panel was placed on. A hidden window can still be on
/// another display, so its own DPI may not fit the place it is about to open at.
fn target_dpi_scale(display: Option<gpui::DisplayId>, window: &Window) -> f32 {
    display
        .and_then(window_place::display_dpi_scale)
        .unwrap_or_else(|| window_place::dpi_scale(window))
}

/// Whether a new flyout window can be shown as it is created. Windows creates it on the
/// primary display, and moving it to a display with another scale resizes it, so there it
/// opens hidden and `show_at` moves it before sizing it.
fn shows_at_creation(zoom: f32, target: Option<f32>, primary: Option<f32>) -> bool {
    zoom == 1.0
        && target
            .zip(primary)
            .is_none_or(|(target, primary)| (target - primary).abs() < 0.001)
}

/// Panel scale from settings: clamped percent as a multiplier (1.0..=2.0).
fn panel_zoom(settings: &codexbar::settings::Settings) -> f32 {
    f32::from(codexbar::settings::clamp_tray_scale_percent(
        settings.tray_scale_percent,
    )) / 100.0
}

/// The flyout's screen-unit width and height: width scaled by `zoom`, content
/// height scaled and capped to the work area when known.
fn scaled_size(content: f32, zoom: f32, area_h: Option<f32>) -> (f32, f32) {
    let width = PANEL_W * zoom;
    let height = content * zoom;
    let height = area_h.map_or(height, |area_h| capped_height(height, area_h));
    (width, height)
}

/// The flyout height, capped to the work area with an 8 px margin top and bottom (200 px floor).
fn capped_height(content: f32, area_h: f32) -> f32 {
    content.min((area_h - 2.0 * 8.0).max(200.0))
}

fn clamp_panel_x(x: f32, left: f32, right: f32, width: f32) -> f32 {
    x.clamp(left, (right - width).max(left))
}

/// Origin after a zoom change: keeps the horizontal centre, then clamps into `area`.
/// `bottom` is the bottom edge to keep when growing up, or None to keep the top edge.
fn rezoom_origin(
    old: flyout_placement::Rect,
    width: f32,
    height: f32,
    area: flyout_placement::Rect,
    bottom: Option<f32>,
) -> (f32, f32) {
    let centre_x = old.x + old.w / 2.0;
    let x = clamp_panel_x(centre_x - width / 2.0, area.x, area.x + area.w, width);
    let y = match bottom {
        Some(b) => b - height,
        None => old.y,
    };
    let y = y.clamp(area.y, (area.y + area.h - height).max(area.y));
    (x, y)
}

fn place_in_area(
    anchor: Option<tray::Anchor>,
    width: f32,
    height: f32,
    area: flyout_placement::Rect,
) -> (f32, f32) {
    let (left, top) = (area.x, area.y);
    let (right, bottom) = (area.x + area.w, area.y + area.h);
    let gap = 8.0;
    let (x, y) = match anchor {
        Some(a) => {
            let x = a.x + a.w / 2.0 - width / 2.0;
            let y = if a.y + a.h / 2.0 > (top + bottom) / 2.0 {
                a.y - height - gap
            } else {
                a.y + a.h + gap
            };
            (x, y)
        }
        None => (right - width - gap, bottom - height - gap),
    };
    (
        clamp_panel_x(x, left, right, width),
        y.clamp(top, (bottom - height).max(top)),
    )
}

/// Where the panel opens: the index of its display, its origin and its size.
#[derive(Debug, PartialEq)]
struct PlacedPanel {
    display: usize,
    origin: (f32, f32),
    size: (f32, f32),
}

/// Chooses the display, caps the panel to that display's work area, and places it
/// there. A saved position picks the display by the scaled size capped to the tallest
/// work area (so it is never taller than any display) and is clamped into it, then
/// the final size caps on the chosen display; otherwise `anchor_display` is the
/// display under the tray icon, placed next to `anchor` (or the bottom-right corner).
fn placed_panel(
    areas: &[flyout_placement::Rect],
    content: f32,
    zoom: f32,
    stored: Option<(f32, f32)>,
    anchor: Option<tray::Anchor>,
    anchor_display: Option<usize>,
    stored_display: Option<usize>,
) -> Option<PlacedPanel> {
    let (display, origin, size) = if let Some(stored) = stored {
        let tallest = areas.iter().map(|a| a.h).fold(0.0_f32, f32::max);
        let chosen = scaled_size(content, zoom, Some(tallest));
        let panel = flyout_placement::Rect {
            x: stored.0,
            y: stored.1,
            w: chosen.0,
            h: chosen.1,
        };
        let display = stored_display
            .filter(|&i| i < areas.len())
            .or_else(|| flyout_placement::best_work_area(areas, panel))?;
        let area = areas[display];
        let size = scaled_size(content, zoom, Some(area.h));
        let origin = flyout_placement::clamp_into(stored, size, area);
        (display, origin, size)
    } else {
        let display = anchor_display?;
        let area = *areas.get(display)?;
        let size = scaled_size(content, zoom, Some(area.h));
        let origin = place_in_area(anchor, size.0, size.1, area);
        (display, origin, size)
    };
    Some(PlacedPanel {
        display,
        origin,
        size,
    })
}

/// Each display's physical rectangle, scale and screen-unit work area.
fn display_infos(
    displays: &[std::rc::Rc<dyn gpui::PlatformDisplay>],
) -> Vec<flyout_placement::DisplayInfo> {
    displays
        .iter()
        .map(|d| {
            let scale = window_place::display_dpi_scale(d.id())
                .filter(|s| s.is_finite() && *s > 0.0)
                .unwrap_or(1.0);
            let b = d.bounds();
            let physical = window_place::display_rect(d.id())
                .map(|(x, y, w, h)| flyout_placement::Rect {
                    x: x as f32,
                    y: y as f32,
                    w: w as f32,
                    h: h as f32,
                })
                .unwrap_or_else(|| flyout_placement::Rect {
                    x: f32::from(b.origin.x) * scale,
                    y: f32::from(b.origin.y) * scale,
                    w: f32::from(b.size.width) * scale,
                    h: f32::from(b.size.height) * scale,
                });
            // The work area (taskbar excluded), as Tauri clamps to.
            let work = d.visible_bounds();
            flyout_placement::DisplayInfo {
                physical,
                scale,
                work: flyout_placement::Rect {
                    x: f32::from(work.origin.x),
                    y: f32::from(work.origin.y),
                    w: f32::from(work.size.width),
                    h: f32::from(work.size.height),
                },
            }
        })
        .collect()
}

/// The complete pure placement decision: display, screen-unit origin and size,
/// and whether the panel opens upward.
#[derive(Debug, PartialEq)]
struct FlyoutPlan {
    display: usize,
    origin: (f32, f32),
    size: (f32, f32),
    grows_up: bool,
}

/// Chooses the display from the tray icon's physical centre, converts the anchor to
/// that display's screen units, then places the panel there (or restores the saved
/// position on its saved display).
fn plan_flyout_placement(
    displays: &[flyout_placement::DisplayInfo],
    primary: Option<usize>,
    anchor: Option<tray::Anchor>,
    content: f32,
    zoom: f32,
    stored: Option<(f32, f32)>,
    stored_display: Option<usize>,
) -> Option<FlyoutPlan> {
    let areas: Vec<flyout_placement::Rect> = displays.iter().map(|d| d.work).collect();
    let anchor_rect = anchor.map(|a| flyout_placement::Rect {
        x: a.x,
        y: a.y,
        w: a.w,
        h: a.h,
    });
    let target = flyout_placement::tray_target(displays, anchor_rect, primary);
    let grows_up = target.as_ref().is_none_or(|t| t.grows_up);
    let anchor_display = target.as_ref().map(|t| t.display);
    let screen_anchor = target
        .as_ref()
        .and_then(|t| t.anchor)
        .map(|r| tray::Anchor {
            x: r.x,
            y: r.y,
            w: r.w,
            h: r.h,
        });
    let placed = placed_panel(
        &areas,
        content,
        zoom,
        stored,
        screen_anchor,
        anchor_display,
        stored_display,
    )?;
    Some(FlyoutPlan {
        display: placed.display,
        origin: placed.origin,
        size: placed.size,
        grows_up,
    })
}

fn place_flyout(
    anchor: Option<tray::Anchor>,
    content: f32,
    zoom: f32,
    settings: &codexbar::settings::Settings,
    cx: &App,
) -> (
    gpui::Point<gpui::Pixels>,
    Option<gpui::DisplayId>,
    (f32, f32),
    bool,
) {
    let displays = cx.displays();
    let infos = display_infos(&displays);
    let areas: Vec<flyout_placement::Rect> = infos.iter().map(|d| d.work).collect();
    let index_of = |display: &Option<std::rc::Rc<dyn gpui::PlatformDisplay>>| {
        display
            .as_ref()
            .and_then(|d| displays.iter().position(|x| x.id() == d.id()))
    };
    let primary = cx
        .primary_display()
        .and_then(|d| displays.iter().position(|x| x.id() == d.id()));
    let anchor_rect = anchor.map(|a| flyout_placement::Rect {
        x: a.x,
        y: a.y,
        w: a.w,
        h: a.h,
    });
    let target = flyout_placement::tray_target(&infos, anchor_rect, primary);
    let grows_up = target.as_ref().is_none_or(|t| t.grows_up);
    if let Some(p) = proof_origin() {
        let display = display_at(Some((f32::from(p.x), f32::from(p.y))), cx);
        let index = index_of(&display);
        let size = scaled_size(content, zoom, index.map(|i| areas[i].h));
        return (p, display.map(|d| d.id()), size, grows_up);
    }
    let stored = settings
        .tray_panel_movable
        .then(flyout_placement::stored)
        .flatten();
    let stored_display = settings
        .tray_panel_movable
        .then(flyout_placement::stored_display)
        .flatten()
        .and_then(|origin| {
            displays
                .iter()
                .position(|d| window_place::display_origin(d.id()) == Some(origin))
        });
    if let Some(placed) = plan_flyout_placement(
        &infos,
        primary,
        anchor,
        content,
        zoom,
        stored,
        stored_display,
    ) {
        return (
            point(px(placed.origin.0), px(placed.origin.1)),
            displays.get(placed.display).map(|d| d.id()),
            placed.size,
            placed.grows_up,
        );
    }
    (
        point(px(0.0), px(0.0)),
        None,
        scaled_size(content, zoom, None),
        grows_up,
    )
}

/// Tray menu "Open CodexBar": open the flyout unless it is already open.
pub fn show_flyout(cx: &mut App) {
    let open = cx.default_global::<Flyout>().handle.is_some();
    if !open {
        open_flyout(None, cx);
    }
}

/// A moved panel stays open when it loses focus (Tauri: no blur dismiss while placed).
fn stays_open_on_blur() -> bool {
    codexbar::settings::Settings::load().tray_panel_movable && flyout_placement::stored().is_some()
}

/// Forgets the saved position and puts the flyout back next to the tray.
pub(crate) fn reset_flyout_position(cx: &mut App) {
    if let Err(e) = flyout_placement::clear() {
        eprintln!("flyout: {e}");
    }
    if let Some(handle) = cx.default_global::<Flyout>().handle.take() {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
    let anchor = cx.global::<Flyout>().last_anchor;
    open_flyout(anchor, cx);
}

impl Panel {
    /// Saves where the user dragged the panel. Moves inside the settle window
    /// after opening are the flyout being placed, so they are not saved.
    fn on_bounds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.movable || proof_origin().is_some() {
            return;
        }
        let b = window.bounds();
        let applied = window_place::content_scale(window);
        let origin = (
            f32::from(b.origin.x) * applied,
            f32::from(b.origin.y) * applied,
        );
        if self
            .reanchored_to
            .is_some_and(|(x, y)| (x - origin.0).abs() < 1.0 && (y - origin.1).abs() < 1.0)
        {
            return;
        }
        // A drag right after opening is not saved, but later height changes must follow it.
        let dragging = cx
            .default_global::<Flyout>()
            .gesture_began
            .filter(|began| *began >= self.opened_at);
        if flyout_placement::gesture_guard_active(dragging, Instant::now()) {
            self.bottom = None;
        }
        if let Some(ticket) = self.tracker.moved(origin, self.opened_at.elapsed()) {
            self.bottom = None;
            let display =
                window_place::window_display_id(window).and_then(window_place::display_origin);
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(flyout_placement::SAVE_DEBOUNCE)
                    .await;
                this.update(cx, |this, _| {
                    if this.tracker.is_current(ticket) {
                        let _ = flyout_placement::save(origin.0, origin.1, display);
                    }
                })
                .ok();
            })
            .detach();
        }
    }

    /// The grip above the grid: drag to move, double-click to put the panel back.
    fn move_strip(
        &self,
        pal: crate::theme::Palette,
        cx: &mut Context<Self>,
    ) -> gpui::Stateful<gpui::Div> {
        div()
            .id("panel-move")
            .role(Role::Button)
            .aria_label(get_text(self.look.display.lang, LocaleKey::PanelMoveHandle))
            .w_full()
            .h(px(18.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.0))
            // GPUI's Windows backend has no start_window_move; a Drag area hit-tests
            // as the caption, so Windows runs its own move loop from this strip.
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|_this, event: &MouseDownEvent, window, cx| {
                    if event.click_count >= 2 {
                        cx.stop_propagation();
                        cx.defer(reset_flyout_position);
                    } else {
                        cx.default_global::<Flyout>().gesture_began = Some(Instant::now());
                        if !cfg!(windows) {
                            window.start_window_move();
                        }
                    }
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|_this, _: &MouseUpEvent, _, cx| {
                    cx.default_global::<Flyout>().gesture_began = None;
                }),
            )
            .child(
                div()
                    .w(px(28.0))
                    .h(px(3.0))
                    .rounded(px(2.0))
                    .bg(rgb(pal.text_2)),
            )
            .child(Self::small(
                pal,
                get_text(self.look.display.lang, LocaleKey::TrayMoveHandleHint),
            ))
    }
}

/// The flyout's rows, spend, look and sessions, read from the store, and the
/// height that fits them. `open_flyout` and the `--snap` path both build it here.
pub(crate) struct FlyoutParts {
    providers: Vec<Provider>,
    accounts: Option<accounts::Sources>,
    entries: Vec<accounts::Entry>,
    rows: Vec<Vec<Row>>,
    spend: Option<Spend>,
    look: Look,
    sessions: Option<Entity<agent_sessions_view::AgentSessions>>,
    /// Settings > Menu > "movable tray panel", read with the rest of the settings.
    movable: bool,
    zoom: f32,
    content_height: f32,
}

#[cfg(feature = "snap")]
pub(crate) fn flyout_parts_from_store(cx: &mut App) -> FlyoutParts {
    flyout_parts(cx, &codexbar::settings::Settings::load())
}

fn flyout_parts(cx: &mut App, settings: &codexbar::settings::Settings) -> FlyoutParts {
    let (providers, accounts, spend) = {
        let s = store(cx).read(cx);
        (s.providers.clone(), s.accounts.clone(), s.spend.clone())
    };
    let look = Look::from_settings(settings, &providers, now_secs());
    let shown = entries(&providers, accounts.as_ref(), None, &look);
    let rows = card_rows(&shown, None, &look);
    let sessions = settings
        .agent_sessions_enabled
        .then(|| cx.new(|cx| agent_sessions_view::AgentSessions::new(settings, cx)));
    let sessions_h = sessions.as_ref().map_or(0.0, |s| s.read(cx).height());
    let height = content_height(&shown, &rows, spend.as_ref(), None, &look, cx)
        + sessions_h
        + look.prompt_height(cx);
    FlyoutParts {
        providers,
        accounts,
        entries: shown,
        rows,
        spend,
        look,
        sessions,
        movable: settings.tray_panel_movable,
        zoom: panel_zoom(settings),
        content_height: height,
    }
}

/// A live flyout dismisses on blur and saves where it was dragged; a snapshot does neither.
pub(crate) enum FlyoutMode {
    Live {
        blur_dismiss: bool,
    },
    #[cfg(feature = "snap")]
    Snapshot,
}

pub(crate) fn build_panel(
    parts: FlyoutParts,
    grows_up: bool,
    mode: FlyoutMode,
    window: &mut Window,
    cx: &mut Context<Panel>,
) -> Panel {
    let FlyoutParts {
        providers,
        accounts,
        entries,
        rows,
        spend,
        look,
        sessions,
        movable,
        zoom,
        content_height,
    } = parts;
    let zoom = if window_place::raw_hwnd(window).is_some() {
        zoom
    } else {
        1.0
    };
    let focus = cx.focus_handle();
    window.focus(&focus, cx);
    cx.observe_in(&store(cx), window, |this: &mut Panel, _, window, cx| {
        this.sync(window, cx)
    })
    .detach();
    if let Some(sessions) = &sessions {
        cx.observe_in(sessions, window, |this: &mut Panel, _, window, cx| {
            this.fit_window(window, cx)
        })
        .detach();
    }
    let bounds_sub = match mode {
        FlyoutMode::Live { blur_dismiss } => {
            let bounds_sub = cx.observe_window_bounds(window, |this: &mut Panel, window, cx| {
                this.on_bounds(window, cx)
            });
            if blur_dismiss {
                cx.observe_window_activation(window, |_, window, cx| {
                    if !window.is_window_active() && !stays_open_on_blur() {
                        let f = cx.default_global::<Flyout>();
                        if flyout_placement::gesture_guard_active(f.gesture_began, Instant::now()) {
                            return;
                        }
                        f.handle = None;
                        f.blurred_at = Some(Instant::now());
                        park_flyout(window, cx);
                    }
                })
                .detach();
            }
            Some(bounds_sub)
        }
        #[cfg(feature = "snap")]
        FlyoutMode::Snapshot => None,
    };
    Panel {
        pal: crate::theme::DARK,
        system_accent: None,
        providers,
        accounts,
        entries,
        rows,
        spend,
        selected: None,
        now: now_secs(),
        look,
        focus,
        copied: None,
        copied_timer: None,
        detail_timer: None,
        movable,
        movable_saved: movable,
        opened_at: Instant::now(),
        tracker: Default::default(),
        _bounds: bounds_sub,
        grows_up,
        zoom,
        bottom: None,
        reanchored_to: None,
        held_height: content_height,
        sessions,
    }
}

fn open_flyout(anchor: Option<tray::Anchor>, cx: &mut App) {
    launch_mark("flyout open asked");
    let settings = codexbar::settings::Settings::load();
    if !seed_mode() && settings.refresh_all_providers_on_menu_open {
        refresh_providers_if_stale(&settings.get_enabled_provider_ids(), cx);
    }
    let zoom = panel_zoom(&settings);
    let mut parts = flyout_parts(cx, &settings);
    let content = parts.content_height;
    let (origin, display, (width, height), grows_up) =
        place_flyout(anchor, content, zoom, &settings, cx);
    parts.content_height = height / zoom;
    let bounds = Bounds::new(origin, size(px(width), px(height)));
    let opened_bottom = f32::from(bounds.origin.y) + height;
    let blur_dismiss = !seed_mode() && std::env::var_os("CODEXBAR_PROOF_MODE").is_none();
    if std::mem::replace(&mut cx.default_global::<Flyout>().opening, true) {
        return;
    }
    if let Some(spare) = cx.default_global::<Flyout>().spare.take() {
        let system_accent = codexbar::system_accent::system_accent_color();
        let placed = cx.update_window(spare.into(), |_, window, cx| {
            window.replace_root(cx, |window, cx| {
                let mut panel = build_panel(
                    parts,
                    grows_up,
                    FlyoutMode::Live { blur_dismiss },
                    window,
                    cx,
                );
                panel.system_accent = system_accent;
                panel.bottom = Some(opened_bottom);
                panel
            });
            let s = target_dpi_scale(display, window);
            let phys = |v: gpui::Pixels| (f32::from(v) * s).round() as i32;
            let changed = (window_place::content_scale(window) - zoom).abs() > 0.001;
            window_place::raw_hwnd(window).map(|hwnd| {
                (
                    hwnd,
                    phys(bounds.origin.x),
                    phys(bounds.origin.y),
                    phys(bounds.size.width),
                    phys(bounds.size.height),
                    changed,
                )
            })
        });
        let flyout = cx.default_global::<Flyout>();
        flyout.opening = false;
        if let Ok(Some((hwnd, x, y, w, h, changed))) = placed {
            flyout.handle = Some(spare);
            // Win32 calls that send window messages run outside the update.
            cx.spawn(async move |cx| {
                window_place::set_content_scale(hwnd, zoom);
                window_place::show_at(hwnd, x, y, w, h);
                if changed {
                    let _ = cx.update(|cx| {
                        spare
                            .update(cx, |panel, window, cx| panel.fit_window(window, cx))
                            .ok()
                    });
                }
                if blur_dismiss {
                    let _ = cx.update(|cx| {
                        spare
                            .update(cx, |_, window, _| window.activate_window())
                            .ok()
                    });
                }
            })
            .detach();
            return;
        }
        spare.update(cx, |_, window, _| window.remove_window()).ok();
        return open_flyout(anchor, cx);
    }
    let primary_scale = cx
        .primary_display()
        .and_then(|d| window_place::display_dpi_scale(d.id()));
    let show_now = shows_at_creation(
        zoom,
        display.and_then(window_place::display_dpi_scale),
        primary_scale,
    );
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: None,
            kind: WindowKind::PopUp,
            is_resizable: false,
            is_minimizable: false,
            show: show_now,
            focus: show_now,
            display_id: display,
            ..Default::default()
        },
        move |window, cx| {
            if show_now {
                window_place::pin_origin_at_scale(
                    window,
                    target_dpi_scale(display, window),
                    bounds.origin,
                    cx,
                );
            }
            // Without this the first paint can find nothing dirty and show a
            // blank window until something else invalidates it (70-130 ms on
            // the first open after Settings prewarms).
            window.on_next_frame(|window, _| window.refresh());
            // A registry read (microseconds): read it here so the first frame
            // already has the accent. Fetching it async held the first real
            // paint until the task came back, ~130 ms on a cold open.
            let system_accent = codexbar::system_accent::system_accent_color();
            cx.new(|cx| {
                let mut panel = build_panel(
                    parts,
                    grows_up,
                    FlyoutMode::Live { blur_dismiss },
                    window,
                    cx,
                );
                panel.system_accent = system_accent;
                panel.bottom = Some(opened_bottom);
                panel
            })
        },
    );
    cx.spawn(async move |cx| {
        let opened = opened.await;
        let handle = match opened {
            Ok(handle) => handle,
            Err(e) => {
                cx.update(|cx| {
                    cx.default_global::<Flyout>().opening = false;
                });
                eprintln!("flyout: {e:#}");
                return;
            }
        };
        cx.update(|cx| {
            let flyout = cx.default_global::<Flyout>();
            flyout.opening = false;
            flyout.handle = Some(handle);
        });
        if !show_now {
            let placed = cx.update(|cx| {
                handle
                    .update(cx, |_, window, _| {
                        let hwnd = window_place::raw_hwnd(window)?;
                        let s = target_dpi_scale(display, window);
                        let phys = |v: gpui::Pixels| (f32::from(v) * s).round() as i32;
                        let changed = (window_place::content_scale(window) - zoom).abs() > 0.001;
                        Some((
                            hwnd,
                            phys(bounds.origin.x),
                            phys(bounds.origin.y),
                            phys(bounds.size.width),
                            phys(bounds.size.height),
                            changed,
                        ))
                    })
                    .ok()
                    .flatten()
            });
            if let Some((hwnd, x, y, w, h, changed)) = placed {
                window_place::set_content_scale(hwnd, zoom);
                window_place::show_at(hwnd, x, y, w, h);
                if changed {
                    let _ = cx.update(|cx| {
                        handle
                            .update(cx, |panel, window, cx| panel.fit_window(window, cx))
                            .ok()
                    });
                }
            }
        }
        if blur_dismiss {
            cx.update(|cx| {
                handle
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            });
        }
    })
    .detach();
}

/// Whether proof mode is requested, from the raw `CODEXBAR_PROOF_MODE` value.
/// A set but invalid value still counts, so a broken proof run cannot quietly
/// fall back to the real settings.
fn proof_mode_requested(raw: Option<&std::ffi::OsStr>) -> bool {
    raw.is_some_and(|raw| raw.to_str().is_none_or(|text| !text.trim().is_empty()))
}

/// Point settings at `CODEXBAR_CONFIG` only in proof mode, as the desktop shell
/// does, so proof runs never read or write the user's real settings.
fn settings_override_for_proof(
    proof: Option<&std::ffi::OsStr>,
) -> Option<&'static std::path::Path> {
    if !proof_mode_requested(proof) {
        return None;
    }
    codexbar::settings::apply_config_path_env()
}

/// Process start, for the launch marks below.
static LAUNCH: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();

/// One launch-timing line, only when `CODEXBAR_PAINT_TRACE` is set: `1` prints to stderr,
/// any other value is a file path to append to (a Windows GUI exe has no stderr).
pub(crate) fn launch_mark(step: &str) {
    let Some(dest) = std::env::var_os("CODEXBAR_PAINT_TRACE") else {
        return;
    };
    let ms = LAUNCH.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0;
    let wall = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or_default();
    let line = format!("launch: {step}: {ms:.1} ms @{wall:.1}\n");
    if dest == "1" {
        eprint!("{line}");
    } else if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dest)
    {
        use std::io::Write;
        let _ = f.write_all(line.as_bytes());
    }
}

/// Marks the first render of a surface and the frame after it, once per process.
pub(crate) fn first_frame_mark(
    flag: &'static std::sync::atomic::AtomicBool,
    name: &'static str,
    window: &Window,
) {
    if std::env::var_os("CODEXBAR_PAINT_TRACE").is_none()
        || flag.swap(true, std::sync::atomic::Ordering::Relaxed)
    {
        return;
    }
    launch_mark(&format!("{name} first render"));
    window.on_next_frame(move |_, _| launch_mark(&format!("{name} next frame")));
}

fn error_reporting_config(enabled: bool) -> codexbar::error_reporting::ErrorReportingConfig {
    codexbar::error_reporting::ErrorReportingConfig {
        enabled,
        dsn: option_env!("CODEXBAR_SENTRY_DSN"),
        release: codexbar::error_reporting::release_name(settings_window::app_version()),
    }
}

fn main() {
    // SAFETY: first statement in main; no other thread exists yet.
    unsafe { std::env::set_var("CODEXBAR_PROCESS", "desktop") };
    codexbar::cost_scanner::enable_claude_transcript_store();
    // Velopack runs the exe with --veloapp-* hook arguments during install,
    // update and uninstall; this answers them and exits before any UI starts.
    // A fresh install also retires the Inno-installed Tauri app (owner 2026-12-21).
    #[cfg(windows)]
    velopack::VelopackApp::build()
        .on_after_install_fast_callback(|_| println!("{}", inno_retire::retire()))
        .run();
    LAUNCH.get_or_init(Instant::now);
    launch_mark("main");
    settings_override_for_proof(std::env::var_os("CODEXBAR_PROOF_MODE").as_deref());
    #[cfg(feature = "snap")]
    if std::env::args().nth(1).as_deref() == Some("--snap") {
        let (Some(view), Some(out)) = (std::env::args().nth(2), std::env::args().nth(3)) else {
            eprintln!("usage: --snap <flyout|settings:<tab>> <out.png>");
            std::process::exit(2);
        };
        match snap::run(&view, std::path::Path::new(&out)) {
            Ok(()) => println!("wrote {out}"),
            Err(e) => {
                eprintln!("snap: {e}");
                std::process::exit(1);
            }
        }
        return;
    }
    // Hands off to a running CodexBar (either app) inside claim().
    if let single_instance::Launch::Secondary = single_instance::claim() {
        return;
    }
    codexbar::logging::install_panic_hook();
    codexbar::logging::init_with_error_reporting(false, false)
        .expect("failed to initialize logging");
    let settings = codexbar::settings::Settings::load();
    let _error_reporting_guard =
        codexbar::error_reporting::init(&error_reporting_config(settings.error_reporting_enabled));
    codexbar::error_reporting::set_shell_tag("gpui");
    let seeded = seed_mode();
    // Read the seed files on a side thread while the platform starts up;
    // the window still opens with the data, so the panel height is right.
    let seed_loads = seeded
        .then(|| std::thread::spawn(|| (load_providers(), load_spend(), load_seed_accounts())));
    launch_mark("platform start");
    application().with_assets(Assets).run(move |cx: &mut App| {
        #[cfg(windows)]
        flyout_placement::import_tauri();
        launch_mark("app ready");
        // A tray app lives on with no windows open; only Quit ends it.
        cx.set_quit_mode(gpui::QuitMode::Explicit);
        cx.bind_keys([
            KeyBinding::new("ctrl-r", RefreshAll, None),
            KeyBinding::new("ctrl-q", QuitApp, None),
            KeyBinding::new("right", NextProvider, None),
            KeyBinding::new("left", PrevProvider, None),
            KeyBinding::new("tab", FocusNextControl, None),
            KeyBinding::new("shift-tab", FocusPrevControl, None),
        ]);
        text_input::bind_keys(cx);
        let (providers, spend, sources) =
            seed_loads
                .and_then(|h| h.join().ok())
                .unwrap_or((Vec::new(), None, None));
        install_store(providers, spend, sources, cx);
        launch_mark("store installed");
        cx.set_global(Flyout::default());
        single_instance::listen(cx, show_flyout);
        stay_awake::install();
        cx.on_app_quit(|_| {
            codexbar::error_reporting::flush(Duration::from_secs(2));
            std::future::ready(())
        })
        .detach();
        // CODEXBAR_PROOF_MODE=floatbar opens only the float bar;
        // settings:<tab> opens only Settings on that tab.
        let proof = std::env::var("CODEXBAR_PROOF_MODE").ok();
        if proof.as_deref() == Some("floatbar") {
            floatbar::open(cx);
        } else if let Some(tab) = proof.as_deref().and_then(|p| p.strip_prefix("settings:")) {
            // settings:providers:<id> also picks that provider (proof runs).
            let pane = tab.split(':').next().unwrap_or(tab);
            settings_window::open(settings_window::Pane::from_id(pane), cx);
        } else if proof
            .as_deref()
            .is_some_and(|p| p.starts_with("settings-warm:"))
        {
            // Opened from the warm window after startup (below).
        } else {
            if seeded
                || proof.is_some()
                || single_instance::opens_flyout_at_launch(
                    std::env::args().skip(1),
                    codexbar::settings::Settings::load().start_minimized,
                )
            {
                open_flyout(None, cx);
            }
        }
        launch_mark("first window asked");
        // The tray icon, hotkey, HTTP server and saved float bar come after
        // the first window has been asked for, so they don't delay it.
        let bind_port = proof.is_none();
        let opens_floatbar = proof
            .as_deref()
            .is_none_or(|p| p != "floatbar" && !p.starts_with("settings"));
        if proof.is_none() {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let found = cx
                    .background_executor()
                    .spawn(async { settings_window::launch_check_blocking() })
                    .await;
                if let Some(v) = found {
                    cx.update(|cx| {
                        cx.set_global(UpdateNotice(v));
                        settings_changed(cx);
                    });
                }
            })
            .detach();
        }
        cx.spawn(async move |cx| {
            cx.background_executor()
                .timer(Duration::from_millis(1))
                .await;
            cx.update(|cx| {
                tray::install(cx);
                launch_mark("tray installed");
                cx.background_executor()
                    .spawn(async {
                        if let Err(e) =
                            codexbar::providers::claude::accounts::cleanup_abandoned_logins()
                        {
                            eprintln!("claude login cleanup: {e}");
                        }
                    })
                    .detach();
                if let Err(e) = hotkey::install(cx) {
                    eprintln!("hotkey: {e}");
                }
                // Proof runs never bind a port (as in the Tauri shell).
                if bind_port {
                    settings_window::advanced_pane::http_server::start_saved();
                    #[cfg(windows)]
                    powertoys::start();
                }
            });
            cx.background_executor()
                .spawn(async {
                    if codexbar::settings::Settings::load().promote_tray_icon {
                        codexbar::tray::visibility::apply_promotion(true);
                    }
                })
                .detach();
            // Keep a hidden flyout ready so a tray click only shows it.
            cx.background_executor()
                .timer(Duration::from_millis(600))
                .await;
            cx.update(prewarm_flyout);
            // Keep a hidden Settings window ready so opening it only shows it.
            // Proof mode settings-warm:<tab> opens it from warm 2 s later (timing runs).
            let warm_proof = warm_settings_proof();
            let no_warm = std::env::var_os("CODEXBAR_NO_WARM_SETTINGS").is_some();
            if (opens_floatbar && !no_warm) || warm_proof.is_some() {
                cx.background_executor()
                    .timer(Duration::from_millis(1000))
                    .await;
                cx.update(settings_window::prewarm);
            }
            if let Some(pane) = warm_proof {
                cx.background_executor()
                    .timer(Duration::from_millis(2000))
                    .await;
                cx.update(|cx| settings_window::open(pane, cx));
            }
            if opens_floatbar {
                let on = cx
                    .background_executor()
                    .spawn(async { codexbar::settings::Settings::load().float_bar_enabled })
                    .await;
                if on {
                    cx.update(floatbar::open);
                }
            }
        })
        .detach();
        if !seeded {
            refresh_in_background(cx);
            currency_rates::refresh_for_saved_preference(cx);
            // auto_refresh: the saved interval (none when Manual), floored
            // to 30 minutes under Low Power.
            cx.spawn(async move |cx| {
                let mut last = Instant::now();
                loop {
                    cx.background_executor().timer(REFRESH_TICK).await;
                    let interval = cx
                        .background_executor()
                        .spawn(async {
                            settings_window::refresh_interval(&codexbar::settings::Settings::load())
                        })
                        .await;
                    if interval.is_some_and(|d| last.elapsed() >= d) {
                        last = Instant::now();
                        cx.update(refresh_in_background);
                    }
                }
            })
            .detach();
            cx.spawn(async move |cx| {
                let mut last_fetch: Option<Instant> = None;
                loop {
                    cx.background_executor()
                        .timer(auto_resume::REFRESH_INTERVAL)
                        .await;
                    let (epochs, round) = cx
                        .update(|cx| (live::credential_epochs(), crate::store(cx).read(cx).round));
                    last_fetch = cx
                        .background_executor()
                        .spawn(async move {
                            let Some(interval) = auto_resume::watcher_interval(
                                &codexbar::settings::Settings::load(),
                            ) else {
                                // Forget the last fetch, so arming again fetches on the next wake.
                                return None;
                            };
                            let now = Instant::now();
                            let since_last = last_fetch.map(|last| now.duration_since(last));
                            if !auto_resume::watcher_fetch_is_due(since_last, interval) {
                                return last_fetch;
                            }
                            let fetched = live::fetch_all(
                                &epochs,
                                RefreshInteraction::Background,
                                |_, _, _| {},
                            );
                            let rows: Vec<Provider> = fetched
                                .rows
                                .into_iter()
                                .filter(|p| {
                                    ProviderId::from_cli_name(&p.id)
                                        .is_none_or(|id| !live::superseded(id, &epochs))
                                })
                                .collect();
                            auto_resume::observe_all(&rows, round);
                            Some(now)
                        })
                        .await;
                }
            })
            .detach();
        }
    });
}

#[cfg(test)]
mod value_places_tests;

#[cfg(test)]
mod provider_staleness_tests {
    use super::*;

    #[test]
    fn invalidated_provider_is_stale_on_the_next_check() {
        let base = Instant::now();
        let mut refreshed = HashMap::new();
        refreshed.insert(ProviderId::Codex, base);
        invalidate_provider_freshness(&mut refreshed, ProviderId::Codex);
        assert!(!provider_cache_is_fresh(
            &refreshed,
            &[ProviderId::Codex],
            base
        ));
    }

    #[test]
    fn stamp_exactly_at_the_limit_is_still_fresh() {
        let base = Instant::now();
        let mut refreshed = HashMap::new();
        refreshed.insert(ProviderId::Codex, base);
        let now = base + Duration::from_secs(30);
        assert!(provider_cache_is_fresh(
            &refreshed,
            &[ProviderId::Codex],
            now
        ));
    }

    fn provider(id: ProviderId) -> Provider {
        Provider {
            id: id.cli_name().to_string(),
            name: id.display_name().to_string(),
            plan: None,
            email: None,
            updated_at: None,
            error: None,
            pace_authoritative: true,
            windows: Vec::new(),
            hidden_windows: Vec::new(),
            source_label: String::new(),
            cost: None,
            error_state: codexbar::core::ProviderStateKind::Ready,
            token_account_id: None,
            organization: None,
            account_identity: None,
            balance_text: None,
            balance_label: None,
            has_successful_claude_cli_quota: false,
            retained: false,
            display_details: Vec::new(),
        }
    }

    #[test]
    fn filter_drops_superseded_and_disabled_providers_and_keeps_new_rows() {
        let superseded = ProviderId::Zed;
        let kept = ProviderId::Devin;
        live::forget_credentials(superseded);
        let snapshot = live::credential_epochs();
        live::forget_credentials(superseded);
        let round = live::FetchRound {
            rows: vec![provider(superseded), provider(kept)],
            details: vec![
                (
                    superseded.cli_name().to_string(),
                    model::LiveDetail::default(),
                ),
                (kept.cli_name().to_string(), model::LiveDetail::default()),
            ],
            stale: [
                superseded.cli_name().to_string(),
                kept.cli_name().to_string(),
            ]
            .into_iter()
            .collect(),
        };
        let pending = live::pending_provider(superseded);
        let current = [provider(kept), pending.clone()];
        let both = [superseded, kept];
        let kept_round = filter_fetch_round(round, &snapshot, &both, &both, &current);
        assert_eq!(kept_round.rows.len(), 2);
        // The pending row stays, in settings order, not the superseded result.
        assert_eq!(kept_round.rows[0].id, superseded.cli_name());
        assert_eq!(kept_round.rows[0].error, pending.error);
        assert_eq!(kept_round.rows[1].id, kept.cli_name());
        assert_eq!(kept_round.details.len(), 1);
        assert_eq!(kept_round.details[0].0, kept.cli_name());
        assert_eq!(kept_round.stale.len(), 1);
        assert!(kept_round.stale.contains(kept.cli_name()));

        let round = live::FetchRound {
            rows: vec![provider(superseded), provider(kept)],
            details: vec![(kept.cli_name().to_string(), model::LiveDetail::default())],
            stale: [kept.cli_name().to_string()].into_iter().collect(),
        };
        let kept_round = filter_fetch_round(round, &snapshot, &both, &[kept], &current);
        assert_eq!(kept_round.rows.len(), 1);
        assert_eq!(kept_round.rows[0].id, kept.cli_name());

        // Enabled after the round started: its pending row stays. Disabled: gone.
        let added = ProviderId::Zai;
        let current = [provider(kept), live::pending_provider(added)];
        let round = live::FetchRound {
            rows: vec![provider(kept)],
            ..Default::default()
        };
        let kept_round = filter_fetch_round(round, &snapshot, &[kept], &[added], &current);
        assert_eq!(kept_round.rows.len(), 1);
        assert_eq!(kept_round.rows[0].id, added.cli_name());
        assert!(kept_round.rows[0].error.is_some());
    }

    #[test]
    fn stamp_older_than_the_limit_is_stale() {
        let base = Instant::now();
        let mut refreshed = HashMap::new();
        refreshed.insert(ProviderId::Codex, base);
        let now = base + Duration::from_secs(31);
        assert!(!provider_cache_is_fresh(
            &refreshed,
            &[ProviderId::Codex],
            now
        ));
    }

    #[test]
    fn missing_stamp_is_stale() {
        let base = Instant::now();
        let refreshed = HashMap::new();
        assert!(!provider_cache_is_fresh(
            &refreshed,
            &[ProviderId::Codex],
            base
        ));
    }

    #[test]
    fn every_id_must_be_fresh() {
        let base = Instant::now();
        let mut refreshed = HashMap::new();
        refreshed.insert(ProviderId::Codex, base);
        refreshed.insert(ProviderId::Claude, base + Duration::from_secs(10));
        let now = base + Duration::from_secs(35);
        assert!(!provider_cache_is_fresh(
            &refreshed,
            &[ProviderId::Codex, ProviderId::Claude],
            now
        ));
        assert!(provider_cache_is_fresh(
            &refreshed,
            &[ProviderId::Claude],
            now
        ));
    }
}

#[cfg(test)]
mod flyout_height_tests {
    use super::*;
    use codexbar::settings::Settings;

    /// Screen-unit origin next to `anchor` (or the bottom-right corner) at `zoom`.
    fn anchor_origin(
        anchor: Option<tray::Anchor>,
        content: f32,
        zoom: f32,
        area: flyout_placement::Rect,
    ) -> (f32, f32) {
        let (width, height) = scaled_size(content, zoom, Some(area.h));
        place_in_area(anchor, width, height, area)
    }

    const WORK: flyout_placement::Rect = flyout_placement::Rect {
        x: 0.0,
        y: 0.0,
        w: 1000.0,
        h: 800.0,
    };

    fn anchor(x: f32, y: f32) -> Option<tray::Anchor> {
        Some(tray::Anchor {
            x,
            y,
            w: 32.0,
            h: 24.0,
        })
    }

    #[test]
    fn placed_panel_needs_a_known_display() {
        assert_eq!(
            placed_panel(&[], 500.0, 1.0, Some((10.0, 10.0)), None, None, None),
            None
        );
        let placed =
            placed_panel(&[WORK], 400.0, 1.0, Some((10.0, 10.0)), None, None, None).unwrap();
        assert_eq!(placed.display, 0);
        assert_eq!(placed.origin, (10.0, 10.0));
        assert_eq!(placed.size, (310.0, 400.0));
        assert_eq!(
            placed_panel(&[WORK], 400.0, 1.0, None, None, None, None),
            None
        );
    }

    #[test]
    fn placed_panel_caps_on_the_saved_position_display() {
        let tall = flyout_placement::Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1040.0,
        };
        let short = flyout_placement::Rect {
            x: 1920.0,
            y: 0.0,
            w: 1200.0,
            h: 600.0,
        };
        let areas = [tall, short];
        let stored = (2000.0, 100.0);
        let placed = placed_panel(&areas, 500.0, 2.0, Some(stored), None, None, None).unwrap();
        assert_eq!(placed.display, 1);
        assert_eq!(placed.size.1, 584.0);
        assert!(
            placed.origin.1 + placed.size.1 <= 600.0,
            "origin={:?} size={:?}",
            placed.origin,
            placed.size
        );
        let placed = placed_panel(&areas, 500.0, 1.0, Some(stored), None, None, None).unwrap();
        assert_eq!(placed.size.1, 500.0);
    }

    #[test]
    fn placed_panel_ignores_displays_below_the_saved_position() {
        let areas = [
            flyout_placement::Rect {
                x: 0.0,
                y: 0.0,
                w: 1920.0,
                h: 1040.0,
            },
            flyout_placement::Rect {
                x: 0.0,
                y: 1080.0,
                w: 1920.0,
                h: 1040.0,
            },
        ];
        let placed =
            placed_panel(&areas, 1200.0, 2.0, Some((100.0, 100.0)), None, None, None).unwrap();
        assert_eq!(placed.display, 0);
        assert_eq!(placed.origin, (100.0, 8.0));
    }

    #[test]
    fn placed_panel_names_the_display_when_displays_overlap() {
        // 1920 px at 100%, then 2560 px at 150% to its right: in screen units the second
        // starts at 1280, inside the first.
        let primary = flyout_placement::Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1040.0,
        };
        let secondary = flyout_placement::Rect {
            x: 1280.0,
            y: 0.0,
            w: 1706.7,
            h: 920.0,
        };
        let stored = (1460.0, 150.0);
        let placed = |areas: &[flyout_placement::Rect], saved: Option<usize>| {
            placed_panel(areas, 300.0, 1.0, Some(stored), None, None, saved)
                .map(|placed| (placed.display, placed.origin))
        };
        assert_eq!(placed(&[primary, secondary], None), Some((1, stored)));
        assert_eq!(placed(&[secondary, primary], None), Some((0, stored)));
        assert_eq!(placed(&[primary, secondary], Some(0)), Some((0, stored)));
        assert_eq!(placed(&[secondary, primary], Some(1)), Some((1, stored)));
        assert_eq!(placed(&[primary, secondary], Some(5)), Some((1, stored)));
    }

    #[test]
    fn content_below_the_cap_is_unchanged() {
        assert_eq!(capped_height(500.0, 1400.0), 500.0);
    }

    #[test]
    fn content_above_the_cap_is_clamped_to_the_work_area() {
        assert_eq!(capped_height(1500.0, 1400.0), 1384.0);
    }

    #[test]
    fn tiny_work_area_floors_at_200() {
        assert_eq!(capped_height(500.0, 100.0), 200.0);
    }

    #[test]
    fn panel_zoom_clamps_the_setting() {
        let mut settings = Settings::default();
        for (percent, zoom) in [(50, 1.0), (100, 1.0), (135, 1.35), (250, 2.0)] {
            settings.tray_scale_percent = percent;
            assert_eq!(panel_zoom(&settings), zoom);
        }
    }

    #[test]
    fn scaled_size_scales_and_caps_at_each_percent() {
        for (zoom, width, height) in [
            (1.0, 310.0, 500.0),
            (1.35, 418.5, 675.0),
            (2.0, 620.0, 1000.0),
        ] {
            let got = scaled_size(500.0, zoom, Some(1400.0));
            assert!((got.0 - width).abs() < 0.01, "width at {zoom}: {got:?}");
            assert!((got.1 - height).abs() < 0.01, "height at {zoom}: {got:?}");
        }
        let (_, screen_h) = scaled_size(900.0, 2.0, Some(1400.0));
        assert_eq!(screen_h, 1384.0);
        assert_eq!(screen_h / 2.0, 692.0);
    }

    #[test]
    fn origin_stays_inside_the_work_area_at_200_percent() {
        let bottom_tray = anchor(900.0, 770.0);
        let (x, y) = anchor_origin(bottom_tray, 400.0, 2.0, WORK);
        let (w, h) = scaled_size(400.0, 2.0, Some(WORK.h));
        assert!(x >= WORK.x && x + w <= WORK.x + WORK.w, "x={x} w={w}");
        assert!(y >= WORK.y && y + h <= WORK.y + WORK.h, "y={y} h={h}");

        let (x, y) = anchor_origin(None, 400.0, 2.0, WORK);
        assert!(
            x >= WORK.x && x + w <= WORK.x + WORK.w,
            "corner x={x} w={w}"
        );
        assert!(
            y >= WORK.y && y + h <= WORK.y + WORK.h,
            "corner y={y} h={h}"
        );
    }

    #[test]
    fn a_work_area_narrower_than_the_panel_keeps_the_left_edge() {
        let narrow = flyout_placement::Rect {
            x: 100.0,
            w: 200.0,
            ..WORK
        };
        let (x, _) = anchor_origin(None, 300.0, 2.0, narrow);
        assert_eq!(x, narrow.x);
        let (x, _) = anchor_origin(anchor(250.0, 770.0), 300.0, 2.0, narrow);
        assert_eq!(x, narrow.x);
    }

    #[test]
    fn origin_at_100_percent_matches_the_unscaled_numbers() {
        assert_eq!(
            anchor_origin(anchor(900.0, 770.0), 400.0, 1.0, WORK),
            (690.0, 362.0)
        );
        assert_eq!(anchor_origin(None, 400.0, 1.0, WORK), (682.0, 392.0));
    }

    #[test]
    fn rezoom_keeps_the_centre_when_it_fits() {
        let old = flyout_placement::Rect {
            x: 200.0,
            y: 100.0,
            w: 310.0,
            h: 400.0,
        };
        assert_eq!(rezoom_origin(old, 620.0, 500.0, WORK, None), (45.0, 100.0));
    }

    #[test]
    fn rezoom_clamps_near_the_right_and_bottom_edges() {
        let old = flyout_placement::Rect {
            x: 690.0,
            y: 600.0,
            w: 310.0,
            h: 200.0,
        };
        assert_eq!(rezoom_origin(old, 620.0, 500.0, WORK, None), (380.0, 300.0));
    }

    #[test]
    fn rezoom_growing_up_keeps_the_bottom_edge() {
        let area = flyout_placement::Rect {
            x: 40.0,
            y: 0.0,
            w: 1880.0,
            h: 1080.0,
        };
        let old = flyout_placement::Rect {
            x: 40.0,
            y: 492.0,
            w: 310.0,
            h: 400.0,
        };
        assert_eq!(
            rezoom_origin(old, 620.0, 800.0, area, Some(old.y + old.h)),
            (40.0, 92.0)
        );
        assert_eq!(rezoom_origin(old, 620.0, 800.0, area, None), (40.0, 280.0));
    }

    #[test]
    fn rezoom_growing_up_prefers_the_tracked_bottom() {
        let area = flyout_placement::Rect {
            x: 0.0,
            y: 0.0,
            w: 1920.0,
            h: 1400.0,
        };
        let old = flyout_placement::Rect {
            x: 40.0,
            y: 600.0,
            w: 310.0,
            h: 400.0,
        };
        assert_eq!(
            rezoom_origin(old, 620.0, 800.0, area, Some(1200.0)),
            (0.0, 400.0)
        );
        assert_eq!(
            rezoom_origin(old, 620.0, 800.0, area, Some(1000.0)),
            (0.0, 200.0)
        );
    }

    #[test]
    fn rezoom_pins_a_panel_taller_than_the_work_area_to_the_top() {
        let old = flyout_placement::Rect {
            x: 0.0,
            y: 100.0,
            w: 310.0,
            h: 400.0,
        };
        let area = flyout_placement::Rect { h: 300.0, ..WORK };
        assert_eq!(rezoom_origin(old, 620.0, 500.0, area, None), (0.0, 0.0));
    }

    fn display_info(
        physical: flyout_placement::Rect,
        scale: f32,
        work: flyout_placement::Rect,
    ) -> flyout_placement::DisplayInfo {
        flyout_placement::DisplayInfo {
            physical,
            scale,
            work,
        }
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> flyout_placement::Rect {
        flyout_placement::Rect { x, y, w, h }
    }

    fn inside(origin: (f32, f32), size: (f32, f32), area: flyout_placement::Rect) -> bool {
        let eps = 0.01;
        origin.0 >= area.x - eps
            && origin.0 + size.0 <= area.x + area.w + eps
            && origin.1 >= area.y - eps
            && origin.1 + size.1 <= area.y + area.h + eps
    }

    fn scaled_pair() -> (flyout_placement::DisplayInfo, flyout_placement::DisplayInfo) {
        (
            display_info(
                rect(0.0, 0.0, 1920.0, 1080.0),
                1.0,
                rect(0.0, 0.0, 1920.0, 1040.0),
            ),
            display_info(
                rect(1920.0, 0.0, 2560.0, 1440.0),
                1.5,
                rect(1280.0, 0.0, 1706.6667, 920.0),
            ),
        )
    }

    #[test]
    fn flyout_plan_uses_the_scaled_second_display_for_every_choice() {
        let (primary, secondary) = scaled_pair();
        let plan = plan_flyout_placement(
            &[primary, secondary],
            Some(0),
            anchor(4416.0, 1412.0),
            1000.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.display, 1);
        assert!(plan.grows_up);
        assert_eq!(plan.size.1, 904.0);
        assert!(inside(plan.origin, plan.size, secondary.work), "{plan:?}");
        assert!(plan.origin.1 + plan.size.1 <= 1412.0 / 1.5, "{plan:?}");
    }

    #[test]
    fn flyout_plan_grows_up_on_a_display_above_the_primary() {
        let (primary, _) = scaled_pair();
        let above_bottom = display_info(
            rect(0.0, -1080.0, 1920.0, 1080.0),
            1.0,
            rect(0.0, -1080.0, 1920.0, 1040.0),
        );
        let plan = plan_flyout_placement(
            &[primary, above_bottom],
            Some(0),
            anchor(1700.0, -80.0),
            500.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.display, 1);
        assert!(plan.grows_up);
        assert!(
            plan.origin.1 >= -1080.0 && plan.origin.1 <= -40.0,
            "{plan:?}"
        );
        let bottom = plan.origin.1 + plan.size.1;
        assert!(bottom <= -40.0 + 0.01, "{plan:?}");
        let taller = flyout_placement::reanchored_y(plan.origin.1, bottom, 700.0, plan.grows_up);
        assert_eq!(taller, bottom - 700.0);
        assert_eq!(taller + 700.0, bottom);
        assert!(taller >= -1080.0 && taller + 700.0 <= -40.0 + 0.01);

        let above_top = display_info(
            rect(0.0, -1080.0, 1920.0, 1080.0),
            1.0,
            rect(0.0, -1040.0, 1920.0, 1040.0),
        );
        let top = plan_flyout_placement(
            &[primary, above_top],
            Some(0),
            anchor(1700.0, -1060.0),
            500.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(top.display, 1);
        assert!(!top.grows_up);
        assert!(top.origin.1 > -1060.0, "{top:?}");
        assert!(top.origin.1 + top.size.1 <= 0.01, "{top:?}");
    }

    #[test]
    fn flyout_plan_picks_the_same_display_when_screen_rects_overlap() {
        let (primary, secondary) = scaled_pair();
        for physical_icon in [(2500.0, 1412.0), (1500.0, 1050.0)] {
            let first = plan_flyout_placement(
                &[primary, secondary],
                Some(0),
                anchor(physical_icon.0, physical_icon.1),
                500.0,
                1.0,
                None,
                None,
            )
            .unwrap();
            let second = plan_flyout_placement(
                &[secondary, primary],
                Some(1),
                anchor(physical_icon.0, physical_icon.1),
                500.0,
                1.0,
                None,
                None,
            )
            .unwrap();
            let first_id = [primary, secondary][first.display].physical;
            let second_id = [secondary, primary][second.display].physical;
            assert_eq!(first_id, second_id, "icon={physical_icon:?}");
            assert_eq!(first.origin, second.origin, "icon={physical_icon:?}");
            assert_eq!(first.size, second.size, "icon={physical_icon:?}");
            assert_eq!(first.grows_up, second.grows_up, "icon={physical_icon:?}");
        }
        let on_secondary = plan_flyout_placement(
            &[primary, secondary],
            Some(0),
            anchor(2500.0, 1412.0),
            500.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            [primary, secondary][on_secondary.display].physical,
            secondary.physical
        );
        let on_primary = plan_flyout_placement(
            &[secondary, primary],
            Some(1),
            anchor(1500.0, 1050.0),
            500.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            [secondary, primary][on_primary.display].physical,
            primary.physical
        );
    }

    #[test]
    fn flyout_plan_keeps_a_single_display_at_100_and_150_percent() {
        let only_100 = display_info(
            rect(0.0, 0.0, 1920.0, 1080.0),
            1.0,
            rect(0.0, 0.0, 1920.0, 1040.0),
        );
        let tray_anchor = tray::Anchor {
            x: 900.0,
            y: 770.0,
            w: 32.0,
            h: 24.0,
        };
        let plan = plan_flyout_placement(
            &[only_100],
            Some(0),
            Some(tray_anchor),
            400.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(plan.display, 0);
        assert_eq!(
            plan.origin,
            anchor_origin(Some(tray_anchor), 400.0, 1.0, only_100.work)
        );
        assert_eq!(plan.size, (310.0, 400.0));
        assert!(plan.grows_up);
        let corner =
            plan_flyout_placement(&[only_100], Some(0), None, 400.0, 1.0, None, None).unwrap();
        assert_eq!(
            corner.origin,
            anchor_origin(None, 400.0, 1.0, only_100.work)
        );
        assert_eq!(corner.display, 0);
        assert!(corner.grows_up);

        let only_150 = display_info(
            rect(0.0, 0.0, 2560.0, 1440.0),
            1.5,
            rect(0.0, 0.0, 1706.6667, 920.0),
        );
        for tray_anchor in [anchor(2400.0, 1388.0), None] {
            let plan =
                plan_flyout_placement(&[only_150], Some(0), tray_anchor, 1000.0, 1.0, None, None)
                    .unwrap();
            assert_eq!(plan.display, 0);
            assert_eq!(plan.size.1, 904.0);
            assert!(plan.grows_up);
            assert!(inside(plan.origin, plan.size, only_150.work), "{plan:?}");
        }
    }

    #[test]
    fn flyout_plan_restores_a_saved_display_and_falls_back_to_the_nearest() {
        let (primary, secondary) = scaled_pair();
        let saved = plan_flyout_placement(
            &[primary, secondary],
            Some(0),
            anchor(4416.0, 1412.0),
            300.0,
            1.0,
            Some((1460.0, 150.0)),
            Some(0),
        )
        .unwrap();
        assert_eq!(saved.display, 0);
        assert_eq!(saved.origin, (1460.0, 150.0));

        let offscreen = plan_flyout_placement(
            &[primary, secondary],
            Some(0),
            anchor(5000.0, 200.0),
            400.0,
            1.0,
            None,
            None,
        )
        .unwrap();
        assert_eq!(offscreen.display, 1);
    }

    #[test]
    fn cold_open_is_hidden_first_on_a_display_with_another_scale() {
        assert!(shows_at_creation(1.0, Some(1.0), Some(1.0)));
        assert!(shows_at_creation(1.0, Some(1.5), Some(1.5)));
        assert!(!shows_at_creation(1.0, Some(1.5), Some(1.0)));
        assert!(!shows_at_creation(1.0, Some(1.0), Some(1.5)));
        assert!(!shows_at_creation(1.25, Some(1.0), Some(1.0)));
        assert!(shows_at_creation(1.0, None, None));
        assert!(shows_at_creation(1.0, None, Some(1.0)));
    }
}

#[cfg(test)]
mod proof_config_tests {
    use super::*;
    use std::ffi::OsStr;

    #[test]
    fn proof_mode_needs_a_non_blank_value() {
        assert!(!proof_mode_requested(None));
        assert!(!proof_mode_requested(Some(OsStr::new(""))));
        assert!(!proof_mode_requested(Some(OsStr::new("  "))));
        assert!(proof_mode_requested(Some(OsStr::new("settings:menu"))));
    }

    #[test]
    fn no_proof_mode_leaves_the_settings_override_alone() {
        assert_eq!(settings_override_for_proof(None), None);
    }
}

#[cfg(test)]
mod error_reporting_tests {
    use super::*;

    #[test]
    fn error_reporting_stays_off_by_default() {
        let config = error_reporting_config(false);
        assert_eq!(
            config.release,
            codexbar::error_reporting::release_name(settings_window::app_version())
        );
        assert!(codexbar::error_reporting::init(&config).is_none());
        assert!(!codexbar::error_reporting::is_active());
    }
}

#[cfg(test)]
mod apply_settled_batch_tests {
    use super::*;
    use crate::view_tests::{save_lock, test_cx};
    use gpui::TestAppContext;

    fn provider(id: ProviderId) -> Provider {
        Provider {
            id: id.cli_name().to_string(),
            name: id.display_name().to_string(),
            plan: None,
            email: None,
            updated_at: None,
            error: None,
            pace_authoritative: true,
            windows: Vec::new(),
            hidden_windows: Vec::new(),
            source_label: String::new(),
            cost: None,
            error_state: codexbar::core::ProviderStateKind::Ready,
            token_account_id: None,
            organization: None,
            account_identity: None,
            balance_text: None,
            balance_label: None,
            has_successful_claude_cli_quota: false,
            retained: false,
            display_details: Vec::new(),
        }
    }

    fn save_enabled(ids: &[ProviderId]) {
        codexbar::settings::Settings {
            enabled_providers: ids.iter().map(|id| id.cli_name().to_string()).collect(),
            ..codexbar::settings::Settings::default()
        }
        .save()
        .expect("settings saved");
    }

    fn clear_model(id: ProviderId) {
        model::remove_live_detail(id.cli_name());
        model::remove_stale_provider(id.cli_name());
    }

    fn install(cx: &mut TestAppContext, providers: Vec<Provider>) {
        cx.update(|app| crate::install_store(providers, None, None, app));
    }

    fn set_round(cx: &mut TestAppContext, refreshing: bool, round: u64) {
        cx.update(|app| {
            store(app).update(app, |s, _| {
                s.refreshing = refreshing;
                s.round = round;
                s.fetch_round = round;
            });
        });
    }

    fn rows(cx: &mut TestAppContext) -> Vec<Provider> {
        cx.update(|app| store(app).read(app).providers.clone())
    }

    fn apply(
        cx: &mut TestAppContext,
        round: u64,
        epochs: &HashMap<ProviderId, u64>,
        batch: Vec<(Provider, model::LiveDetail, bool)>,
    ) {
        cx.update(|app| {
            let handle = store(app);
            apply_settled_batch(&handle, round, epochs, batch, app);
        });
    }

    fn publish(
        cx: &mut TestAppContext,
        rows: Vec<Provider>,
        epochs: &HashMap<ProviderId, u64>,
        ids: &[ProviderId],
    ) {
        cx.update(|app| {
            publish_round(
                live::FetchRound {
                    rows,
                    ..Default::default()
                },
                epochs,
                ids,
                app,
            );
        });
    }

    fn settled(id: ProviderId, plan: &str, stale: bool) -> (Provider, model::LiveDetail, bool) {
        let mut row = provider(id);
        row.plan = Some(plan.to_string());
        (row, model::LiveDetail::default(), stale)
    }

    fn row(rows: &[Provider], id: ProviderId) -> &Provider {
        rows.iter()
            .find(|p| p.id == id.cli_name())
            .expect("provider row")
    }

    #[test]
    fn settled_provider_lands_while_the_round_is_still_running() {
        let _guard = save_lock();
        let mut cx = test_cx();
        save_enabled(&[ProviderId::Mistral, ProviderId::Kiro]);
        clear_model(ProviderId::Mistral);
        install(
            &mut cx,
            vec![
                live::pending_provider(ProviderId::Mistral),
                live::pending_provider(ProviderId::Kiro),
            ],
        );
        set_round(&mut cx, true, 7);
        apply(
            &mut cx,
            7,
            &live::credential_epochs(),
            vec![settled(ProviderId::Mistral, "settled", false)],
        );
        let after = rows(&mut cx);
        assert!(!live::is_pending(row(&after, ProviderId::Mistral)));
        assert_eq!(
            row(&after, ProviderId::Mistral).plan.as_deref(),
            Some("settled")
        );
        assert!(live::is_pending(row(&after, ProviderId::Kiro)));
        assert!(cx.update(|app| store(app).read(app).refreshing));
        assert!(model::live_detail("mistral").is_some());
    }

    #[test]
    fn batch_after_the_round_ended_changes_nothing() {
        let _guard = save_lock();
        let mut cx = test_cx();
        save_enabled(&[ProviderId::Mistral]);
        clear_model(ProviderId::Mistral);
        install(&mut cx, vec![provider(ProviderId::Mistral)]);
        set_round(&mut cx, false, 7);
        let before = format!("{:?}", rows(&mut cx));
        apply(
            &mut cx,
            7,
            &live::credential_epochs(),
            vec![settled(ProviderId::Mistral, "from batch", true)],
        );
        assert_eq!(format!("{:?}", rows(&mut cx)), before);
        assert!(!model::is_stale("mistral"));
        assert!(model::live_detail("mistral").is_none());
    }

    #[test]
    fn batch_for_a_disabled_provider_changes_nothing() {
        let _guard = save_lock();
        let mut cx = test_cx();
        save_enabled(&[ProviderId::Kiro]);
        clear_model(ProviderId::Mistral);
        install(&mut cx, vec![provider(ProviderId::Kiro)]);
        set_round(&mut cx, true, 7);
        let before = format!("{:?}", rows(&mut cx));
        apply(
            &mut cx,
            7,
            &live::credential_epochs(),
            vec![settled(ProviderId::Mistral, "disabled", true)],
        );
        assert_eq!(format!("{:?}", rows(&mut cx)), before);
        assert!(!model::is_stale("mistral"));
        assert!(model::live_detail("mistral").is_none());
    }

    #[test]
    fn batch_with_a_superseded_epoch_changes_nothing() {
        let _guard = save_lock();
        let mut cx = test_cx();
        save_enabled(&[ProviderId::Mistral, ProviderId::Kiro]);
        clear_model(ProviderId::Mistral);
        install(&mut cx, vec![provider(ProviderId::Mistral)]);
        set_round(&mut cx, true, 7);
        let old_epochs = live::credential_epochs();
        live::forget_credentials(ProviderId::Mistral);
        let before = format!("{:?}", rows(&mut cx));
        apply(
            &mut cx,
            7,
            &old_epochs,
            vec![settled(ProviderId::Mistral, "superseded", false)],
        );
        assert_eq!(format!("{:?}", rows(&mut cx)), before);
        assert!(model::live_detail("mistral").is_none());
    }

    #[test]
    fn applying_every_provider_then_publishing_matches_publishing_alone() {
        let _guard = save_lock();
        let mut cx = test_cx();
        let enabled = [ProviderId::Mistral, ProviderId::Kiro];
        save_enabled(&enabled);
        clear_model(ProviderId::Mistral);
        clear_model(ProviderId::Kiro);
        let epochs = live::credential_epochs();
        let fetched = vec![
            {
                let mut r = provider(ProviderId::Mistral);
                r.plan = Some("a".to_string());
                r
            },
            {
                let mut r = provider(ProviderId::Kiro);
                r.plan = Some("b".to_string());
                r
            },
        ];

        install(&mut cx, Vec::new());
        set_round(&mut cx, true, 7);
        publish(&mut cx, fetched.clone(), &epochs, &enabled);
        let publish_alone = format!("{:?}", rows(&mut cx));

        install(&mut cx, Vec::new());
        set_round(&mut cx, true, 7);
        let batch = fetched
            .iter()
            .map(|p| (p.clone(), model::LiveDetail::default(), false))
            .collect();
        apply(&mut cx, 7, &epochs, batch);
        publish(&mut cx, fetched.clone(), &epochs, &enabled);
        let batch_then_publish = format!("{:?}", rows(&mut cx));

        assert_eq!(batch_then_publish, publish_alone);
    }

    #[test]
    fn batches_in_completion_order_land_in_settings_order() {
        let _guard = save_lock();
        let mut cx = test_cx();
        let saved = [ProviderId::Mistral, ProviderId::Kiro, ProviderId::Ollama];
        save_enabled(&saved);
        for id in saved {
            clear_model(id);
        }
        let enabled = codexbar::settings::Settings::load().get_enabled_provider_ids();
        install(&mut cx, Vec::new());
        set_round(&mut cx, true, 7);
        let batch = enabled
            .iter()
            .rev()
            .map(|id| settled(*id, "completion", false))
            .collect();
        apply(&mut cx, 7, &live::credential_epochs(), batch);
        let landed: Vec<String> = rows(&mut cx).into_iter().map(|p| p.id).collect();
        let expected: Vec<String> = enabled.iter().map(|id| id.cli_name().to_string()).collect();
        assert_eq!(landed, expected);
    }

    #[test]
    fn a_token_switch_drops_only_that_providers_batch() {
        let _guard = save_lock();
        let mut cx = test_cx();
        save_enabled(&[ProviderId::Mistral, ProviderId::Kiro]);
        clear_model(ProviderId::Mistral);
        clear_model(ProviderId::Kiro);
        install(
            &mut cx,
            vec![
                provider(ProviderId::Mistral),
                live::pending_provider(ProviderId::Kiro),
            ],
        );
        set_round(&mut cx, true, 7);
        let old_epochs = live::credential_epochs();
        cx.update(|app| account_changed(app, ProviderId::Mistral));
        apply(
            &mut cx,
            7,
            &old_epochs,
            vec![
                settled(ProviderId::Mistral, "old account", false),
                settled(ProviderId::Kiro, "settled", false),
            ],
        );
        let after = rows(&mut cx);
        assert!(live::is_pending(row(&after, ProviderId::Mistral)));
        assert!(model::live_detail("mistral").is_none());
        assert_eq!(
            row(&after, ProviderId::Kiro).plan.as_deref(),
            Some("settled")
        );
        assert!(cx.update(|app| store(app).read(app).refreshing));
    }
}

#[cfg(test)]
mod panel_sync_tests {
    use super::*;
    use codexbar::settings::{Language, Settings};

    /// Puts the shared settings back when a test ends, also after a failed assert.
    struct Restore(Settings);

    impl Drop for Restore {
        fn drop(&mut self) {
            if let Err(e) = self.0.save() {
                eprintln!("restore settings: {e:#}");
            }
        }
    }

    /// Saves English and returns the settings an older open flyout still holds: Chinese.
    /// Chinese is never saved, because other tests read the shared file at the same time
    /// and look for English labels.
    fn save_english_hold_chinese() -> (Restore, Settings) {
        let restore = Restore(Settings::load());
        let mut saved = Settings::load();
        saved.cost_usage_enabled = false;
        saved.agent_sessions_enabled = false;
        saved.ui_language_follows_system = false;
        saved.ui_language = Language::English;
        saved.save().expect("settings save");
        let mut held = saved;
        held.ui_language = Language::Chinese;
        (restore, held)
    }

    #[test]
    fn a_settings_change_updates_the_open_flyout_language() {
        let _guard = crate::view_tests::save_lock();
        let (_restore, held) = save_english_hold_chinese();
        let mut cx = crate::view_tests::test_cx();
        cx.update(|app| crate::install_store(model::load_providers_from("[]"), None, None, app));
        let window = cx.add_window(|window, cx| {
            let parts = flyout_parts(cx, &held);
            let mode = FlyoutMode::Live {
                blur_dismiss: false,
            };
            build_panel(parts, false, mode, window, cx)
        });
        cx.run_until_parked();
        let lang = window
            .update(&mut cx, |panel, _, _| panel.look.display.lang)
            .expect("the flyout stays open");
        assert_eq!(lang, Language::Chinese);
        cx.update(settings_changed);
        cx.run_until_parked();
        let lang = window
            .update(&mut cx, |panel, _, _| panel.look.display.lang)
            .expect("the flyout stays open");
        assert_eq!(lang, Language::English);
    }

    #[test]
    fn a_settings_change_updates_the_sessions_list_language() {
        let _guard = crate::view_tests::save_lock();
        let (_restore, held) = save_english_hold_chinese();
        let mut cx = crate::view_tests::test_cx();
        cx.update(|app| crate::install_store(model::load_providers_from("[]"), None, None, app));
        let window = cx.add_window(|window, cx| {
            let mut parts = flyout_parts(cx, &held);
            parts.sessions = Some(cx.new(|cx| agent_sessions_view::AgentSessions::new(&held, cx)));
            let mode = FlyoutMode::Live {
                blur_dismiss: false,
            };
            build_panel(parts, false, mode, window, cx)
        });
        cx.run_until_parked();
        let lang = window
            .update(&mut cx, |panel, _, cx| {
                panel.sessions.as_ref().map(|s| s.read(cx).lang_for_test())
            })
            .expect("the flyout stays open");
        assert_eq!(lang, Some(Language::Chinese));
        cx.update(settings_changed);
        cx.run_until_parked();
        let lang = window
            .update(&mut cx, |panel, _, cx| {
                panel.sessions.as_ref().map(|s| s.read(cx).lang_for_test())
            })
            .expect("the flyout stays open");
        assert_eq!(lang, Some(Language::English));
    }
}

#[cfg(test)]
mod card_rows_tests {
    use super::*;
    use codexbar::settings::Settings;
    use gpui::{TestAppContext, WindowHandle};

    /// Two providers, so Overview has two cards.
    const SEED: &str = r#"[
        { "providerId": "codex",
          "primary": { "usedPercent": 42.0, "windowMinutes": 300 },
          "secondary": { "usedPercent": 10.0, "windowMinutes": 10080 } },
        { "providerId": "claude",
          "primary": { "usedPercent": 20.0, "windowMinutes": 300 } }
    ]"#;

    /// Puts the shared settings back when a test ends, also after a failed assert.
    struct Restore(Settings);

    impl Drop for Restore {
        fn drop(&mut self) {
            if let Err(e) = self.0.save() {
                eprintln!("restore settings: {e:#}");
            }
        }
    }

    /// Opens an Overview flyout on `providers`, with the usage log scan off.
    fn open_flyout(providers: &str) -> (WindowHandle<Panel>, TestAppContext) {
        let mut s = Settings::load();
        s.cost_usage_enabled = false;
        s.save().expect("settings save");
        let mut cx = crate::view_tests::test_cx();
        let providers = model::load_providers_from(providers);
        cx.update(|app| crate::install_store(providers, None, None, app));
        let window = cx.add_window(|window, cx| {
            let parts = flyout_parts(cx, &Settings::load());
            let mode = FlyoutMode::Live {
                blur_dismiss: false,
            };
            build_panel(parts, false, mode, window, cx)
        });
        cx.run_until_parked();
        (window, cx)
    }

    #[test]
    fn an_open_panel_drops_a_detail_when_its_deadline_passes() {
        let _guard = crate::view_tests::save_lock();
        let _restore = Restore(Settings::load());
        let mut s = Settings::load();
        s.cost_usage_enabled = false;
        s.agent_sessions_enabled = false;
        s.save().expect("settings save");
        let deadline = chrono::Utc::now() + chrono::Duration::milliseconds(3000);
        let detail = codexbar::core::ProviderDisplayDetail::new("temp", "Temporary detail", "soon")
            .expect("valid detail")
            .with_hides_at(deadline);
        let result = codexbar::core::ProviderFetchResult::new(
            codexbar::core::UsageSnapshot::new(codexbar::core::RateWindow::informational("$5.00")),
            "test",
        )
        .with_display_detail(Some(detail));
        let p = crate::live::to_provider(ProviderId::Ollama, Ok(result), None, chrono::Utc::now());
        let mut cx = crate::view_tests::test_cx();
        cx.update(|app| crate::install_store(vec![p], None, None, app));
        let window = cx.add_window(|window, cx| {
            let parts = flyout_parts(cx, &Settings::load());
            let mode = FlyoutMode::Live {
                blur_dismiss: false,
            };
            build_panel(parts, false, mode, window, cx)
        });
        window
            .update(&mut cx, |panel, window, cx| panel.sync(window, cx))
            .expect("the flyout stays open");
        cx.run_until_parked();
        let has_detail = |cx: &mut TestAppContext| {
            window
                .update(cx, |panel, _, _| {
                    panel
                        .rows
                        .iter()
                        .flatten()
                        .any(|row| row.label == "Temporary detail")
                })
                .expect("the flyout stays open")
        };
        assert!(has_detail(&mut cx));
        std::thread::sleep(std::time::Duration::from_millis(3100));
        cx.executor()
            .advance_clock(std::time::Duration::from_secs(5));
        cx.run_until_parked();
        assert!(!has_detail(&mut cx));
    }

    #[test]
    fn redraws_reuse_the_rows() {
        let _guard = crate::view_tests::save_lock();
        let _restore = Restore(Settings::load());
        let (window, mut cx) = open_flyout(SEED);
        ROWS_BUILT.with(|built| built.set(0));
        for _ in 0..10 {
            window
                .update(&mut cx, |_, window, _| window.refresh())
                .expect("the flyout stays open");
            cx.run_until_parked();
        }
        assert_eq!(ROWS_BUILT.with(|built| built.get()), 0);
    }

    /// The stored rows equal rows built fresh for the same cards and tab.
    fn assert_rows_fresh(window: WindowHandle<Panel>, cx: &mut TestAppContext, step: &str) {
        window
            .update(cx, |panel, _, _| {
                assert_eq!(
                    panel.rows.len(),
                    panel.entries.len(),
                    "{step}: one row list per card"
                );
                let look = Look {
                    overview: panel.selected.is_none(),
                    ..panel.look.clone()
                };
                let fresh: Vec<Vec<Row>> = panel
                    .entries
                    .iter()
                    .map(|e| rows_of(&e.provider, &look))
                    .collect();
                assert_eq!(panel.rows, fresh, "{step}: the rows are stale");
            })
            .expect("the flyout stays open");
    }

    #[test]
    fn rows_follow_tab_settings_and_data() {
        let _guard = crate::view_tests::save_lock();
        let _restore = Restore(Settings::load());
        let (window, mut cx) = open_flyout(SEED);
        assert_rows_fresh(window, &mut cx, "open");

        window
            .update(&mut cx, |panel, window, cx| {
                panel.select(Some(0), window, cx)
            })
            .expect("the flyout stays open");
        assert_rows_fresh(window, &mut cx, "tab");

        window
            .update(&mut cx, |panel, window, cx| panel.select(None, window, cx))
            .expect("the flyout stays open");
        assert_rows_fresh(window, &mut cx, "overview");

        let mut s = Settings::load();
        s.show_as_used = !s.show_as_used;
        s.save().expect("settings save");
        cx.update(settings_changed);
        cx.run_until_parked();
        assert_rows_fresh(window, &mut cx, "settings");

        let extra = model::load_providers_from(
            r#"[{ "providerId": "ollama",
                  "primary": { "usedPercent": 5.0, "windowMinutes": 300 } }]"#,
        )
        .remove(0);
        cx.update(|app| {
            store(app).update(app, |store, cx| {
                store.providers.insert(0, extra);
                cx.notify();
            })
        });
        cx.run_until_parked();
        window
            .update(&mut cx, |panel, _, _| assert_eq!(panel.entries.len(), 3))
            .expect("the flyout stays open");
        assert_rows_fresh(window, &mut cx, "data");
    }
}
