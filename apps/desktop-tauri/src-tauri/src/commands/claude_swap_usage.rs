//! Last usage read from the claude-swap or tcr account pool, so Overview can
//! show one row per pool account without starting a fetch.
//!
//! Every successful pool read records each listed account: the Settings list,
//! and a background read during full provider refreshes while Show all
//! accounts in Overview is on (see [`spawn_background_pool_read`]).
//! An account whose read carries no live usage keeps its last good entry. A
//! read of the pool replaces the account list, so accounts that left the pool
//! drop out, and a read that started before a newer one never overwrites it.
//!
//! Entries hold the pool slot, the label Settings already shows (the email, or
//! the email with its organization when two accounts share one), and the rate
//! windows with their update time. Tokens and organization IDs are never stored.
//! The store also holds whether some pool account was active at the last read.
//! Hide personal information is applied when the cache is read.

use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, FixedOffset, Utc};
use codexbar::providers::claude::claude_swap::{
    self, ClaudeSwapAccount, ClaudeSwapAccountList, ClaudeSwapAccountSource, project_accounts,
};
use codexbar::settings::Settings;
use codexbar::{atomic_file, secure_file};
use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use super::ordered_save::write_in_order;
use super::provider_account_usage::{AccountUsageEntry, AccountUsageWindow};
use crate::state::AppState;

const STORE_VERSION: u32 = 1;
const STORE_RELATIVE_PATH: &str = "claude-swap-usage-v1.json";
const FIVE_HOUR_MINUTES: u32 = 300;
const SEVEN_DAY_MINUTES: u32 = 10_080;
/// Shortest gap between background pool reads, so a burst of refreshes runs the
/// pool helper at most once.
const BACKGROUND_READ_MIN_INTERVAL: Duration = Duration::from_secs(5 * 60);

/// One pool account as Overview needs it. `label` is the unmasked label that
/// Settings shows; the read path masks it when personal information is hidden.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapAccountRecord {
    pub slot: u32,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<AccountUsageEntry>,
}

/// The cached pool: which tool it came from, and its accounts keyed by
/// `<source>:<slot>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClaudeSwapUsageCache {
    pub source: Option<ClaudeSwapAccountSource>,
    pub accounts: BTreeMap<String, ClaudeSwapAccountRecord>,
    /// Whether some pool account was active at the last read. None when unknown.
    pub has_active_account: Option<bool>,
}

/// Cache plus the counters that keep writes and reads in order. Lives in
/// `AppState` and is changed only under its lock.
#[derive(Debug, Default)]
pub struct ClaudeSwapUsageState {
    pub cache: ClaudeSwapUsageCache,
    /// Bumped on every change, so disk writes apply in change order.
    pub revision: u64,
    /// Pool reads begun so far. Each read takes the next number when it starts.
    pub reads_started: u64,
    /// Highest read number applied so far. An older read that finishes late is
    /// ignored, so it cannot bring back an account a newer read dropped.
    pub reads_applied: u64,
    /// A background read is running; another one waits for it to finish.
    pub background_read_in_flight: bool,
    /// When the last background read started.
    pub last_background_read_at: Option<Instant>,
}

/// What one pool read saw.
#[derive(Clone, Debug)]
pub(crate) enum PoolObservation {
    /// The integration is off or has no executable, so no pool can be read.
    Inactive,
    /// A pool read succeeded. Accounts come unmasked, in the adapter's order.
    Pool {
        source: ClaudeSwapAccountSource,
        accounts: Vec<ClaudeSwapAccount>,
    },
}

/// Rows and usage for Overview, read from the cache without fetching.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapOverviewAccount {
    pub id: String,
    pub slot: u32,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export, export_to = "../../src/types/generated/")]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapOverviewAccountsBridge {
    pub accounts: Vec<ClaudeSwapOverviewAccount>,
    pub usage: BTreeMap<String, AccountUsageEntry>,
    /// Show a "Claude · Current" row: no pool account is active and no saved
    /// Claude token account is either.
    pub show_current_login: bool,
}

/// On-disk form. Holds pool slots, labels and rate windows only.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeSwapUsageStore {
    version: u32,
    #[serde(default)]
    source: Option<ClaudeSwapAccountSource>,
    #[serde(default)]
    accounts: BTreeMap<String, ClaudeSwapAccountRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    has_active_account: Option<bool>,
}

fn window(
    window: &codexbar::providers::claude::claude_swap::ClaudeSwapUsageWindowDto,
    minutes: u32,
) -> AccountUsageWindow {
    AccountUsageWindow {
        used_percent: window.used_percent.clamp(0.0, 100.0),
        window_minutes: Some(minutes),
        resets_at: window.resets_at.map(|at| at.to_rfc3339()),
    }
}

fn entry_from_windows(
    five_hour: Option<&codexbar::providers::claude::claude_swap::ClaudeSwapUsageWindowDto>,
    seven_day: Option<&codexbar::providers::claude::claude_swap::ClaudeSwapUsageWindowDto>,
    fetched_at: chrono::DateTime<chrono::Utc>,
) -> Option<AccountUsageEntry> {
    if five_hour.is_none() && seven_day.is_none() {
        return None;
    }
    Some(AccountUsageEntry {
        primary: five_hour.map(|w| window(w, FIVE_HOUR_MINUTES)),
        secondary: seven_day.map(|w| window(w, SEVEN_DAY_MINUTES)),
        updated_at: fetched_at.to_rfc3339(),
    })
}

/// The usage this read reported for one account: the live windows when they
/// carry a fetch time, otherwise the adapter's last good usage. `None` when
/// neither has windows. Live windows without a fetch time cannot say how old
/// they are, so they are never recorded.
fn usage_from_read(account: &ClaudeSwapAccount) -> Option<AccountUsageEntry> {
    let live = account.usage_fetched_at.and_then(|fetched_at| {
        entry_from_windows(
            account.five_hour.as_ref(),
            account.seven_day.as_ref(),
            fetched_at,
        )
    });
    live.or_else(|| {
        let historical = account.historical_usage.as_ref()?;
        entry_from_windows(
            historical.five_hour.as_ref(),
            historical.seven_day.as_ref(),
            historical.fetched_at,
        )
    })
}

/// Parse an entry's update time for comparison. An unreadable time sorts first.
fn updated_key(entry: &AccountUsageEntry) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(&entry.updated_at).ok()
}

/// Keep whichever entry was fetched later, so an adapter-side cache that is
/// older than an earlier read never replaces newer data.
fn newer_entry(
    fresh: Option<AccountUsageEntry>,
    kept: Option<AccountUsageEntry>,
) -> Option<AccountUsageEntry> {
    match (fresh, kept) {
        (Some(fresh), Some(kept)) => {
            if updated_key(&fresh) >= updated_key(&kept) {
                Some(fresh)
            } else {
                Some(kept)
            }
        }
        (fresh, kept) => fresh.or(kept),
    }
}

/// Build the cache entries for one pool read. Accounts absent from the read are
/// not carried over, which is how removed accounts leave the cache.
fn next_accounts(
    accounts: &[ClaudeSwapAccount],
    previous: &BTreeMap<String, ClaudeSwapAccountRecord>,
) -> BTreeMap<String, ClaudeSwapAccountRecord> {
    accounts
        .iter()
        .map(|account| {
            let kept = previous.get(&account.id).and_then(|r| r.usage.clone());
            let record = ClaudeSwapAccountRecord {
                slot: account.slot,
                label: account.label.clone(),
                usage: newer_entry(usage_from_read(account), kept),
            };
            (account.id.clone(), record)
        })
        .collect()
}

/// Start a pool read. Call under the state lock before the read runs.
pub(crate) fn begin_read(usage: &mut ClaudeSwapUsageState) -> u64 {
    usage.reads_started += 1;
    usage.reads_started
}

/// Apply one read's observation. Returns whether the cache changed. A read
/// numbered at or below the last applied read is ignored.
pub(crate) fn apply_observation(
    usage: &mut ClaudeSwapUsageState,
    read: u64,
    observation: &PoolObservation,
) -> bool {
    if read <= usage.reads_applied {
        return false;
    }
    usage.reads_applied = read;
    match observation {
        PoolObservation::Inactive => {
            if usage.cache == ClaudeSwapUsageCache::default() {
                return false;
            }
            usage.cache = ClaudeSwapUsageCache::default();
            true
        }
        PoolObservation::Pool { source, accounts } => {
            let same_source = usage.cache.source == Some(*source);
            let previous = if same_source {
                usage.cache.accounts.clone()
            } else {
                BTreeMap::new()
            };
            let has_active = Some(accounts.iter().any(|a| a.is_active));
            let next = next_accounts(accounts, &previous);
            if same_source && next == previous {
                usage.cache.has_active_account = has_active;
                return false;
            }
            usage.cache = ClaudeSwapUsageCache {
                source: Some(*source),
                accounts: next,
                has_active_account: has_active,
            };
            true
        }
    }
}

/// A rate window is dropped once its reset time is at or before `now`. A
/// window with no parseable reset time is dropped once `now` is at least its
/// length in minutes past the entry's fetch time. Returns `None` when dropped.
fn expire_window(
    window: Option<AccountUsageWindow>,
    updated_at: Option<DateTime<FixedOffset>>,
    now: DateTime<Utc>,
) -> Option<AccountUsageWindow> {
    let window = window?;
    if let Some(reset) = window
        .resets_at
        .as_deref()
        .and_then(|at| DateTime::parse_from_rfc3339(at).ok())
    {
        return (reset.with_timezone(&Utc) > now).then_some(window);
    }
    let aged_out = match (window.window_minutes, updated_at) {
        (Some(minutes), Some(updated)) => {
            (now - updated.with_timezone(&Utc)).num_seconds() >= i64::from(minutes) * 60
        }
        _ => false,
    };
    (!aged_out).then_some(window)
}

/// The entry with its expired windows removed. The entry and its
/// `updated_at` stay, so the account still shows when it was last read.
fn live_entry(entry: &AccountUsageEntry, now: DateTime<Utc>) -> AccountUsageEntry {
    let updated_at = DateTime::parse_from_rfc3339(&entry.updated_at).ok();
    AccountUsageEntry {
        primary: expire_window(entry.primary.clone(), updated_at, now),
        secondary: expire_window(entry.secondary.clone(), updated_at, now),
        updated_at: entry.updated_at.clone(),
    }
}

/// Overview rows for the pool the integration is configured to read. A cache
/// from another source, or from an integration that is now off, shows nothing.
/// `token_account_active` says whether a saved Claude token account is active.
pub(crate) fn overview_accounts(
    cache: &ClaudeSwapUsageCache,
    active_source: Option<ClaudeSwapAccountSource>,
    now: DateTime<Utc>,
    token_account_active: bool,
) -> ClaudeSwapOverviewAccountsBridge {
    let matches_active = active_source.is_some_and(|source| cache.source == Some(source));
    if !matches_active {
        return ClaudeSwapOverviewAccountsBridge {
            accounts: Vec::new(),
            usage: BTreeMap::new(),
            show_current_login: false,
        };
    }
    let mut accounts: Vec<ClaudeSwapOverviewAccount> = cache
        .accounts
        .iter()
        .map(|(id, record)| ClaudeSwapOverviewAccount {
            id: id.clone(),
            slot: record.slot,
            label: record.label.clone(),
        })
        .collect();
    accounts.sort_by_key(|account| account.slot);
    let usage: BTreeMap<String, AccountUsageEntry> = cache
        .accounts
        .iter()
        .filter_map(|(id, record)| {
            record
                .usage
                .as_ref()
                .map(|entry| (id.clone(), live_entry(entry, now)))
        })
        .collect();
    // The tcr pool never gets the current-login row; nor does a pool that
    // already marks an active account.
    let show_current_login = cache.source != Some(ClaudeSwapAccountSource::Tcr)
        && cache.has_active_account == Some(false)
        && !token_account_active;
    ClaudeSwapOverviewAccountsBridge {
        accounts,
        usage,
        show_current_login,
    }
}

fn encode_cache(cache: &ClaudeSwapUsageCache) -> serde_json::Result<String> {
    serde_json::to_string_pretty(&ClaudeSwapUsageStore {
        version: STORE_VERSION,
        source: cache.source,
        accounts: cache.accounts.clone(),
        has_active_account: cache.has_active_account,
    })
}

/// An unreadable or unsupported store is ignored so it never blocks startup.
fn decode_cache(raw: &str) -> Option<ClaudeSwapUsageCache> {
    let store: ClaudeSwapUsageStore = serde_json::from_str(raw).ok()?;
    (store.version == STORE_VERSION).then_some(ClaudeSwapUsageCache {
        source: store.source,
        accounts: store.accounts,
        has_active_account: store.has_active_account,
    })
}

fn cache_store_path() -> Option<PathBuf> {
    codexbar::logging::config_root().map(|root| root.join(STORE_RELATIVE_PATH))
}

/// Last-known pool usage, restored at launch so Overview rows can show it
/// before the Settings list is opened again.
pub(crate) fn load_claude_swap_usage() -> ClaudeSwapUsageCache {
    let Some(path) = cache_store_path() else {
        return ClaudeSwapUsageCache::default();
    };
    match secure_file::read_string(&path) {
        Ok(raw) => decode_cache(&raw).unwrap_or_else(|| {
            tracing::warn!("ignoring unreadable claude-swap usage cache");
            ClaudeSwapUsageCache::default()
        }),
        Err(error) => {
            if error.kind() != io::ErrorKind::NotFound {
                tracing::warn!("failed to read claude-swap usage cache: {error}");
            }
            ClaudeSwapUsageCache::default()
        }
    }
}

fn save_claude_swap_usage(cache: &ClaudeSwapUsageCache) -> io::Result<()> {
    let Some(path) = cache_store_path() else {
        return Ok(());
    };
    let raw = encode_cache(cache).map_err(io::Error::other)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Saves are serialized by SAVE_GATE, so one fixed staging name is never
    // written by two saves at once.
    let staged = path.with_extension("json.tmp");
    secure_file::write_string(&staged, &raw)?;
    atomic_file::replace_staged(&staged, &path)
}

/// Highest revision accepted for a disk write, held for the whole write.
static SAVE_GATE: Mutex<u64> = Mutex::new(0);

/// A cache copy taken under the state lock, tagged with its revision.
pub(crate) struct ClaudeSwapCacheSnapshot {
    revision: u64,
    cache: ClaudeSwapUsageCache,
}

/// Call under the state lock right after the cache changes.
fn claude_swap_snapshot_after_change(usage: &mut ClaudeSwapUsageState) -> ClaudeSwapCacheSnapshot {
    usage.revision += 1;
    ClaudeSwapCacheSnapshot {
        revision: usage.revision,
        cache: usage.cache.clone(),
    }
}

/// Write a snapshot taken under the state lock. Runs after the lock is released.
fn persist_claude_swap_usage(snapshot: &ClaudeSwapCacheSnapshot) {
    let result = write_in_order(&SAVE_GATE, snapshot.revision, || {
        save_claude_swap_usage(&snapshot.cache)
    });
    if let Err(error) = result {
        tracing::warn!("failed to persist claude-swap usage: {error}");
    }
}

/// Start a pool read on the shared state. Returns `None` if the state is
/// unavailable, in which case the read is not recorded.
pub(crate) fn begin_pool_read(app: &tauri::AppHandle) -> Option<u64> {
    let state = app.try_state::<Mutex<AppState>>()?;
    let mut state = state.lock().ok()?;
    Some(begin_read(&mut state.claude_swap_usage))
}

/// Apply one read. Returns the snapshot to persist when the saved state changed:
/// the entries, or whether some pool account was active. `None` otherwise.
fn apply_and_snapshot(
    usage: &mut ClaudeSwapUsageState,
    read: u64,
    observation: &PoolObservation,
) -> Option<ClaudeSwapCacheSnapshot> {
    let had_active = usage.cache.has_active_account;
    let changed = apply_observation(usage, read, observation);
    (changed || usage.cache.has_active_account != had_active)
        .then(|| claude_swap_snapshot_after_change(usage))
}

/// Record one pool read's observation, persist the change, and tell open
/// windows to reload their Overview rows.
pub(crate) fn record_observation(
    app: &tauri::AppHandle,
    read: Option<u64>,
    observation: &PoolObservation,
) {
    let Some(read) = read else {
        return;
    };
    let snapshot = {
        let Some(state) = app.try_state::<Mutex<AppState>>() else {
            return;
        };
        let Ok(mut state) = state.lock() else {
            return;
        };
        apply_and_snapshot(&mut state.claude_swap_usage, read, observation)
    };
    let Some(snapshot) = snapshot else {
        return;
    };
    persist_claude_swap_usage(&snapshot);
    let _ = app.emit(crate::events::CLAUDE_SWAP_USAGE_UPDATED, ());
}

/// Build the observation for a successful list read. The projection is taken
/// unmasked so the stored label survives a later change to personal-info hiding.
pub(crate) fn observe_list(
    list: &ClaudeSwapAccountList,
    source: ClaudeSwapAccountSource,
) -> PoolObservation {
    PoolObservation::Pool {
        source,
        accounts: project_accounts(list, source, false),
    }
}

/// What a background read needs. Present only when Overview shows pool rows:
/// Show all accounts in Overview is on, Claude is enabled, and the claude-swap
/// or tcr integration is on with an executable configured.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BackgroundPoolConfig {
    executable_path: String,
    source: ClaudeSwapAccountSource,
}

impl BackgroundPoolConfig {
    pub(crate) fn from_settings(settings: &Settings) -> Option<Self> {
        if !settings.merged_overview_all_accounts || !settings.claude_swap_active() {
            return None;
        }
        let executable_path = settings.claude_swap_executable_path().trim();
        if executable_path.is_empty() {
            return None;
        }
        Some(Self {
            executable_path: executable_path.to_string(),
            source: settings.claude_swap_source(),
        })
    }
}

/// Reserve a background read and return its read number, or `None` when one
/// is already running or the last one started less than
/// [`BACKGROUND_READ_MIN_INTERVAL`] ago. `force` skips only the interval.
pub(crate) fn begin_background_read(
    usage: &mut ClaudeSwapUsageState,
    now: Instant,
    force: bool,
) -> Option<u64> {
    if usage.background_read_in_flight {
        return None;
    }
    let recent = usage
        .last_background_read_at
        .is_some_and(|at| now.saturating_duration_since(at) < BACKGROUND_READ_MIN_INTERVAL);
    if recent && !force {
        return None;
    }
    usage.background_read_in_flight = true;
    usage.last_background_read_at = Some(now);
    Some(begin_read(usage))
}

pub(crate) fn finish_background_read(usage: &mut ClaudeSwapUsageState) {
    usage.background_read_in_flight = false;
}

/// Run one read-only list through `read`. A failed read returns `None`, so the
/// last good cache stays. The error text is not logged: it can carry helper
/// output.
fn background_observation<E>(
    config: &BackgroundPoolConfig,
    read: impl FnOnce(&str, ClaudeSwapAccountSource) -> Result<ClaudeSwapAccountList, E>,
) -> Option<PoolObservation> {
    match read(&config.executable_path, config.source) {
        Ok(list) => Some(observe_list(&list, config.source)),
        Err(_) => {
            tracing::debug!(
                source = config.source.label(),
                "background pool read failed; keeping the cached pool"
            );
            None
        }
    }
}

/// Fill the Overview pool cache without the Settings pane: runs the same
/// read-only list the Settings pane runs (`cswap --list --json` or
/// `tcr list --json`, bounded by the runner's timeout) on a blocking thread.
/// Does nothing unless [`BackgroundPoolConfig::from_settings`] allows it, and
/// never starts a second read while one runs.
pub(crate) fn spawn_background_pool_read(app: &tauri::AppHandle, settings: &Settings, force: bool) {
    let Some(config) = BackgroundPoolConfig::from_settings(settings) else {
        return;
    };
    let read = {
        let Some(state) = app.try_state::<Mutex<AppState>>() else {
            return;
        };
        let Ok(mut state) = state.lock() else {
            return;
        };
        begin_background_read(&mut state.claude_swap_usage, Instant::now(), force)
    };
    let Some(read) = read else {
        return;
    };
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let observation = tauri::async_runtime::spawn_blocking(move || {
            background_observation(&config, claude_swap::read_account_list)
        })
        .await
        .ok()
        .flatten();
        if let Some(observation) = observation {
            record_observation(&app, Some(read), &observation);
        }
        if let Some(state) = app.try_state::<Mutex<AppState>>()
            && let Ok(mut state) = state.lock()
        {
            finish_background_read(&mut state.claude_swap_usage);
        }
    });
}

/// Cache-only read for Overview account rows. Never fetches.
#[tauri::command]
pub fn get_claude_swap_overview_accounts(
    app: tauri::AppHandle,
) -> Result<ClaudeSwapOverviewAccountsBridge, String> {
    let settings = codexbar::settings::Settings::load();
    let active_source = (settings.claude_swap_enabled()
        && !settings.claude_swap_executable_path().trim().is_empty())
    .then(|| settings.claude_swap_source());
    // A load error reads as "no saved token account is active".
    let token_account_active = codexbar::core::TokenAccountStore::new()
        .load_provider(codexbar::core::ProviderId::Claude)
        .is_ok_and(|data| {
            settings
                .selected_token_account(codexbar::core::ProviderId::Claude, Some(&data))
                .is_some()
        });
    let state = app.state::<Mutex<AppState>>();
    let state = state.lock().map_err(|e| e.to_string())?;
    Ok(overview_accounts(
        &state.claude_swap_usage.cache,
        active_source,
        Utc::now(),
        token_account_active,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use codexbar::providers::claude::claude_swap::parse_account_list;
    use serde_json::json;

    fn pool(source: ClaudeSwapAccountSource, rows: serde_json::Value) -> PoolObservation {
        // The list's active slot must agree with the rows' `active` flags.
        let active = rows
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["active"] == json!(true)))
            .map(|row| row["number"].clone())
            .unwrap_or(serde_json::Value::Null);
        let raw = json!({
            "schemaVersion": 1,
            "activeAccountNumber": active,
            "accounts": rows,
        });
        let list = parse_account_list(&raw.to_string()).unwrap();
        observe_list(&list, source)
    }

    fn ok_row(number: u32, five_hour: f64, fetched_at: &str) -> serde_json::Value {
        json!({
            "number": number,
            "email": format!("user{number}@example.com"),
            "organizationName": "Org",
            "active": number == 1,
            "usageStatus": "ok",
            "usage": {
                "fiveHour": { "pct": five_hour, "resetsAt": "2026-09-12T01:00:00Z" },
                "sevenDay": { "pct": 18.0 }
            },
            "usageFetchedAt": fetched_at
        })
    }

    fn expired_row(number: u32) -> serde_json::Value {
        json!({
            "number": number,
            "email": format!("user{number}@example.com"),
            "active": false,
            "usageStatus": "token_expired"
        })
    }

    /// Apply one read the way the command does: begin, then record.
    fn apply(usage: &mut ClaudeSwapUsageState, observation: &PoolObservation) -> bool {
        let read = begin_read(usage);
        apply_observation(usage, read, observation)
    }

    #[test]
    fn records_live_usage_and_label_for_each_listed_account() {
        let mut usage = ClaudeSwapUsageState::default();
        let observation = pool(
            ClaudeSwapAccountSource::ClaudeSwap,
            json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z"), expired_row(2)]),
        );
        assert!(apply(&mut usage, &observation));

        let cache = &usage.cache;
        assert_eq!(cache.source, Some(ClaudeSwapAccountSource::ClaudeSwap));
        assert_eq!(cache.accounts.len(), 2);
        let first = &cache.accounts["claude-swap:1"];
        assert_eq!(first.slot, 1);
        assert_eq!(first.label, "user1@example.com");
        let entry = first.usage.as_ref().unwrap();
        let primary = entry.primary.as_ref().unwrap();
        assert_eq!(primary.used_percent, 40.0);
        assert_eq!(primary.window_minutes, Some(FIVE_HOUR_MINUTES));
        assert_eq!(
            primary.resets_at.as_deref(),
            Some("2026-09-12T01:00:00+00:00")
        );
        assert_eq!(
            entry.secondary.as_ref().unwrap().window_minutes,
            Some(SEVEN_DAY_MINUTES)
        );
        assert_eq!(entry.updated_at, "2026-09-12T00:30:00+00:00");
        assert!(cache.accounts["claude-swap:2"].usage.is_none());
    }

    #[test]
    fn account_without_live_usage_keeps_its_last_good_entry() {
        let mut usage = ClaudeSwapUsageState::default();
        let first = pool(
            ClaudeSwapAccountSource::ClaudeSwap,
            json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
        );
        apply(&mut usage, &first);

        let failed = pool(ClaudeSwapAccountSource::ClaudeSwap, json!([expired_row(1)]));
        assert!(!apply(&mut usage, &failed));
        let kept = usage.cache.accounts["claude-swap:1"].usage.clone().unwrap();
        assert_eq!(kept.primary.unwrap().used_percent, 40.0);
        assert_eq!(kept.updated_at, "2026-09-12T00:30:00+00:00");
    }

    #[test]
    fn account_without_live_usage_records_the_adapter_last_good_usage() {
        let mut row = expired_row(1);
        row["lastGoodUsage"] = json!({
            "fiveHour": { "pct": 44.0 },
            "sevenDay": { "pct": 19.0 }
        });
        row["lastGoodFetchedAt"] = json!("2026-09-12T00:45:00Z");
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(ClaudeSwapAccountSource::ClaudeSwap, json!([row])),
        );

        let entry = usage.cache.accounts["claude-swap:1"].usage.clone().unwrap();
        assert_eq!(entry.primary.unwrap().used_percent, 44.0);
        assert_eq!(entry.secondary.unwrap().used_percent, 19.0);
        assert_eq!(entry.updated_at, "2026-09-12T00:45:00+00:00");
    }

    #[test]
    fn older_adapter_cache_never_replaces_newer_recorded_usage() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T01:00:00.000Z")]),
            ),
        );
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 5.0, "2026-09-12T00:00:00.000Z")]),
            ),
        );
        let entry = usage.cache.accounts["claude-swap:1"].usage.clone().unwrap();
        assert_eq!(entry.primary.unwrap().used_percent, 40.0);
    }

    #[test]
    fn account_that_leaves_the_pool_drops_its_row_and_usage() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([
                    ok_row(1, 40.0, "2026-09-12T00:30:00.000Z"),
                    ok_row(2, 10.0, "2026-09-12T00:30:00.000Z")
                ]),
            ),
        );
        assert!(apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        ));
        assert!(!usage.cache.accounts.contains_key("claude-swap:2"));
        let bridge = overview_accounts(
            &usage.cache,
            Some(ClaudeSwapAccountSource::ClaudeSwap),
            test_now(),
            false,
        );
        assert_eq!(bridge.accounts.len(), 1);
        assert!(!bridge.usage.contains_key("claude-swap:2"));
    }

    #[test]
    fn stale_read_started_earlier_cannot_bring_back_a_removed_account() {
        let mut usage = ClaudeSwapUsageState::default();
        let older = begin_read(&mut usage);
        let newer = begin_read(&mut usage);
        let without_second = pool(
            ClaudeSwapAccountSource::ClaudeSwap,
            json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
        );
        assert!(apply_observation(&mut usage, newer, &without_second));

        let with_second = pool(
            ClaudeSwapAccountSource::ClaudeSwap,
            json!([
                ok_row(1, 40.0, "2026-09-12T00:30:00.000Z"),
                ok_row(2, 10.0, "2026-09-12T00:30:00.000Z")
            ]),
        );
        assert!(!apply_observation(&mut usage, older, &with_second));
        assert!(!usage.cache.accounts.contains_key("claude-swap:2"));
    }

    #[test]
    fn inactive_integration_clears_the_cache_once() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        );
        assert!(apply(&mut usage, &PoolObservation::Inactive));
        assert_eq!(usage.cache, ClaudeSwapUsageCache::default());
        assert!(!apply(&mut usage, &PoolObservation::Inactive));
    }

    #[test]
    fn switching_source_replaces_the_other_pool() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        );
        assert!(apply(
            &mut usage,
            &pool(ClaudeSwapAccountSource::Tcr, json!([expired_row(7)])),
        ));
        assert_eq!(usage.cache.source, Some(ClaudeSwapAccountSource::Tcr));
        assert_eq!(
            usage.cache.accounts.keys().cloned().collect::<Vec<_>>(),
            vec!["tcr:7".to_string()]
        );
    }

    #[test]
    fn overview_shows_nothing_for_another_or_disabled_source() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        );
        let other = overview_accounts(
            &usage.cache,
            Some(ClaudeSwapAccountSource::Tcr),
            test_now(),
            false,
        );
        assert!(other.accounts.is_empty() && other.usage.is_empty());
        let disabled = overview_accounts(&usage.cache, None, test_now(), false);
        assert!(disabled.accounts.is_empty() && disabled.usage.is_empty());
        let active = overview_accounts(
            &usage.cache,
            Some(ClaudeSwapAccountSource::ClaudeSwap),
            test_now(),
            false,
        );
        assert_eq!(active.accounts[0].id, "claude-swap:1");
        assert!(active.usage.contains_key("claude-swap:1"));
    }

    fn at(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn test_now() -> DateTime<Utc> {
        at("2026-09-12T00:45:00Z")
    }

    #[test]
    fn overview_drops_windows_past_their_reset_and_keeps_the_entry() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        );
        let source = Some(ClaudeSwapAccountSource::ClaudeSwap);
        let before = overview_accounts(&usage.cache, source, at("2026-09-12T00:59:59Z"), false);
        let entry = &before.usage["claude-swap:1"];
        assert!(entry.primary.is_some() && entry.secondary.is_some());

        // The five-hour window resets at 01:00 and goes at that instant.
        let reset = overview_accounts(&usage.cache, source, at("2026-09-12T01:00:00Z"), false);
        let entry = &reset.usage["claude-swap:1"];
        assert!(entry.primary.is_none());
        assert_eq!(entry.updated_at, "2026-09-12T00:30:00+00:00");
        // The seven-day window has no reset time, so it lasts 10,080 minutes
        // past the 00:30 read.
        assert!(entry.secondary.is_some());
        assert_eq!(reset.accounts.len(), 1);

        let just_before =
            overview_accounts(&usage.cache, source, at("2026-09-19T00:29:59Z"), false);
        assert!(just_before.usage["claude-swap:1"].secondary.is_some());
        let aged = overview_accounts(&usage.cache, source, at("2026-09-19T00:30:00Z"), false);
        let entry = &aged.usage["claude-swap:1"];
        assert!(entry.primary.is_none() && entry.secondary.is_none());
        assert_eq!(entry.updated_at, "2026-09-12T00:30:00+00:00");
        assert_eq!(aged.accounts.len(), 1);
    }

    #[test]
    fn current_login_row_needs_no_active_pool_account_or_token_account() {
        let source = Some(ClaudeSwapAccountSource::ClaudeSwap);
        let mut none_active = ClaudeSwapUsageState::default();
        apply(
            &mut none_active,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([expired_row(1), expired_row(2)]),
            ),
        );
        assert!(
            overview_accounts(&none_active.cache, source, test_now(), false).show_current_login
        );
        assert!(
            !overview_accounts(&none_active.cache, source, test_now(), true).show_current_login
        );

        let mut one_active = ClaudeSwapUsageState::default();
        apply(
            &mut one_active,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z"), expired_row(2)]),
            ),
        );
        assert!(
            !overview_accounts(&one_active.cache, source, test_now(), false).show_current_login
        );

        let mut tcr = ClaudeSwapUsageState::default();
        apply(
            &mut tcr,
            &pool(ClaudeSwapAccountSource::Tcr, json!([expired_row(7)])),
        );
        let tcr_bridge = overview_accounts(
            &tcr.cache,
            Some(ClaudeSwapAccountSource::Tcr),
            test_now(),
            false,
        );
        assert!(!tcr_bridge.show_current_login);
        assert_eq!(tcr_bridge.accounts.len(), 1);

        let off = overview_accounts(&none_active.cache, None, test_now(), false);
        assert!(!off.show_current_login);
    }

    #[test]
    fn store_round_trips_and_rejects_other_versions() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::Tcr,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z"), expired_row(2)]),
            ),
        );
        let raw = encode_cache(&usage.cache).unwrap();
        assert_eq!(decode_cache(&raw), Some(usage.cache.clone()));

        let other_version = raw.replace("\"version\": 1", "\"version\": 2");
        assert_eq!(decode_cache(&other_version), None);
    }

    #[test]
    fn stored_entries_hold_only_slot_label_and_windows() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        );
        let value: serde_json::Value =
            serde_json::from_str(&encode_cache(&usage.cache).unwrap()).unwrap();
        let record = &value["accounts"]["claude-swap:1"];
        let mut keys: Vec<&str> = record
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, vec!["label", "slot", "usage"]);
        assert_eq!(record["label"], "user1@example.com");
        assert!(!record.to_string().contains("organization"));
        assert!(!record.to_string().contains("Org"));
    }

    fn overview_pool_settings() -> Settings {
        let mut settings = Settings {
            merged_overview_all_accounts: true,
            ..Settings::default()
        };
        settings.enabled_providers = ["claude".to_string()].into_iter().collect();
        settings.set_claude_swap_enabled(true);
        settings.set_claude_swap_executable_path(" C:\\tools\\tcr.exe ");
        settings.set_claude_swap_source(ClaudeSwapAccountSource::Tcr);
        settings
    }

    #[test]
    fn background_read_runs_only_when_overview_shows_pool_rows() {
        let settings = overview_pool_settings();
        assert_eq!(
            BackgroundPoolConfig::from_settings(&settings),
            Some(BackgroundPoolConfig {
                executable_path: "C:\\tools\\tcr.exe".to_string(),
                source: ClaudeSwapAccountSource::Tcr,
            })
        );

        let mut overview_off = overview_pool_settings();
        overview_off.merged_overview_all_accounts = false;
        assert_eq!(BackgroundPoolConfig::from_settings(&overview_off), None);

        let mut claude_off = overview_pool_settings();
        claude_off.enabled_providers = ["codex".to_string()].into_iter().collect();
        assert_eq!(BackgroundPoolConfig::from_settings(&claude_off), None);

        let mut integration_off = overview_pool_settings();
        integration_off.set_claude_swap_enabled(false);
        assert_eq!(BackgroundPoolConfig::from_settings(&integration_off), None);

        let mut no_executable = overview_pool_settings();
        no_executable.set_claude_swap_executable_path("  ");
        assert_eq!(BackgroundPoolConfig::from_settings(&no_executable), None);
    }

    #[test]
    fn background_reads_wait_for_the_interval_and_never_overlap() {
        let mut usage = ClaudeSwapUsageState::default();
        let start = Instant::now();
        let first = begin_background_read(&mut usage, start, false).unwrap();
        assert!(begin_background_read(&mut usage, start, true).is_none());

        finish_background_read(&mut usage);
        let soon = start + Duration::from_secs(60);
        assert!(begin_background_read(&mut usage, soon, false).is_none());
        let forced = begin_background_read(&mut usage, soon, true).unwrap();
        assert!(forced > first);

        finish_background_read(&mut usage);
        let later = soon + BACKGROUND_READ_MIN_INTERVAL;
        assert!(begin_background_read(&mut usage, later, false).unwrap() > forced);
    }

    #[test]
    fn background_read_records_the_listed_pool_through_the_runner() {
        let config = BackgroundPoolConfig::from_settings(&overview_pool_settings()).unwrap();
        let mut calls = Vec::new();
        let observation = background_observation(&config, |path, source| {
            calls.push((path.to_string(), source));
            let raw = json!({
                "schemaVersion": 1,
                "activeAccountNumber": 1,
                "accounts": [ok_row(1, 40.0, "2026-09-12T00:30:00.000Z"), expired_row(2)],
            });
            parse_account_list(&raw.to_string())
        })
        .unwrap();
        assert_eq!(
            calls,
            vec![(
                "C:\\tools\\tcr.exe".to_string(),
                ClaudeSwapAccountSource::Tcr
            )]
        );

        let mut usage = ClaudeSwapUsageState::default();
        let read = begin_background_read(&mut usage, Instant::now(), false).unwrap();
        assert!(apply_observation(&mut usage, read, &observation));
        let bridge = overview_accounts(
            &usage.cache,
            Some(ClaudeSwapAccountSource::Tcr),
            test_now(),
            false,
        );
        assert_eq!(bridge.accounts.len(), 2);
        assert_eq!(bridge.accounts[0].id, "tcr:1");
        assert!(bridge.usage.contains_key("tcr:1"));
    }

    #[test]
    fn failed_background_read_keeps_the_cached_pool() {
        let config = BackgroundPoolConfig::from_settings(&overview_pool_settings()).unwrap();
        let observation =
            background_observation(&config, |_, _| Err::<ClaudeSwapAccountList, _>("timed out"));
        assert!(observation.is_none());
    }

    #[test]
    fn revisions_rise_with_each_change() {
        let mut usage = ClaudeSwapUsageState::default();
        apply(
            &mut usage,
            &pool(
                ClaudeSwapAccountSource::ClaudeSwap,
                json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
            ),
        );
        let first = claude_swap_snapshot_after_change(&mut usage).revision;
        apply(&mut usage, &PoolObservation::Inactive);
        let second = claude_swap_snapshot_after_change(&mut usage).revision;
        assert!(second > first);
    }

    #[test]
    fn active_flag_is_saved_with_the_cache() {
        let source = Some(ClaudeSwapAccountSource::ClaudeSwap);
        let mut usage = ClaudeSwapUsageState::default();

        let read = begin_read(&mut usage);
        let active = pool(
            ClaudeSwapAccountSource::ClaudeSwap,
            json!([ok_row(1, 40.0, "2026-09-12T00:30:00.000Z")]),
        );
        assert!(apply_and_snapshot(&mut usage, read, &active).is_some());
        assert!(!overview_accounts(&usage.cache, source, test_now(), false).show_current_login);

        let read = begin_read(&mut usage);
        let idle = pool(ClaudeSwapAccountSource::ClaudeSwap, json!([expired_row(1)]));
        assert!(apply_and_snapshot(&mut usage, read, &idle).is_some());
        assert!(overview_accounts(&usage.cache, source, test_now(), false).show_current_login);

        let read = begin_read(&mut usage);
        assert!(apply_and_snapshot(&mut usage, read, &idle).is_none());

        let cache = usage.cache.clone();
        assert_eq!(decode_cache(&encode_cache(&cache).unwrap()), Some(cache));

        let legacy = decode_cache(r#"{"version":1,"source":"claude-swap","accounts":{}}"#).unwrap();
        assert!(!overview_accounts(&legacy, source, test_now(), false).show_current_login);
    }
}
