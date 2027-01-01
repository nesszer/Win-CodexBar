//! Data model for the GPUI tray panel: reads bridge-shaped
//! `ProviderUsageSnapshot` seeds and ports the row presentation rules of
//! `apps/desktop-tauri/src/lib/metricRowModel.ts`. Window labels and provider text stay
//! English in the model; `row` puts them in `Display::lang` as it builds the text.
//! Ported to `Provider` for credential alerts and identity: the typed
//! `error_state` (bridge `errorState`), the organization (bridge
//! `accountOrganization`) and the token-account id. The bridge snapshot has no
//! provider-level token-account id, so seeds leave it `None`; live fetches set
//! it in `live.rs`. The detail fields the rows need beyond `Provider` (inventory, display
//! details, plan dates, cost limit, forecast, burndown) are parsed into a side
//! table keyed by provider id (`provider_detail`), so `Provider` literals
//! elsewhere stay unchanged. Per-account Codex lanes (needs-auth flag and last
//! good snapshot) are a registry keyed by account id (`set_codex_lanes`,
//! `codex_lane_needs_auth`), written by `live.rs` and read by `codex_accounts.rs`.

use codexbar::codex_accounts::AccountUsageSnapshot;
use codexbar::core::ProviderStateKind;
use codexbar::locale::dates::{self, Plural};
use codexbar::locale::provider_text::{localize_provider_text, localize_reset_description};
use codexbar::locale::window_labels::localize_window_label;
use codexbar::locale::{LocaleKey as K, format_locale, get_text};
use codexbar::settings::Language;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{OnceLock, RwLock};

pub const SESSION_MINUTES: f64 = 300.0;
pub const WEEK_MINUTES: f64 = 7.0 * 24.0 * 60.0;
/// Default quota warning thresholds (used %): high and critical.
const WARNING_USED: (f64, f64) = (70.0, 90.0);

/// Bridge `DailyTargetSnapshot`: the per-day share in the allowance's unit.
#[derive(Clone, Debug, PartialEq)]
pub struct DailyTarget {
    pub amount: f64,
    pub unit: String,
}

#[derive(Clone, Debug)]
pub struct Pace {
    pub stage: String,
    pub delta: f64,
    pub expected: f64,
    pub actual: f64,
    pub eta: Option<f64>,
    pub will_last: bool,
    pub reset_window: bool,
}

#[derive(Clone, Debug)]
pub struct RateWindow {
    pub used: f64,
    pub remaining: f64,
    pub minutes: Option<f64>,
    pub reset: Option<String>,
    /// Absolute reset time; the tray recomputes pace from it at draw time.
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
    pub regenerates: bool,
    pub hidden: bool,
    pub informational: bool,
    pub exhausted: bool,
    /// The extraRateWindows id, for extra lanes (claude-weekly-scoped-*).
    pub extra_id: Option<String>,
    pub pace: Option<Pace>,
    /// The description is a detail line, not a reset (bridge `descriptionIsDetail`).
    pub description_is_detail: bool,
    /// False when the provider sent the window without a usage number; `used` is then 0.
    pub usage_known: bool,
    pub daily_target: Option<DailyTarget>,
    /// Bridge `monthlyLimitBlock`: Some while a longer exhausted pool blocks
    /// this window; the inner value is the pool's reset (None holds the block).
    pub block: Option<Option<chrono::DateTime<chrono::Utc>>>,
}

impl Provider {
    /// The balance text when it has any content.
    pub fn balance(&self) -> Option<&str> {
        let text = self.balance_text.as_deref()?.trim();
        (!text.is_empty()).then_some(text)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    Primary,
    Secondary,
    Tertiary,
    Extra,
}

#[derive(Clone, Debug)]
pub struct Provider {
    pub id: String,
    pub name: String,
    pub plan: Option<String>,
    pub email: Option<String>,
    /// Short balance text for a provider whose headline is not a meter.
    pub balance_text: Option<String>,
    /// The balance row's own title when the text came from a detail row.
    pub balance_label: Option<String>,
    pub updated_at: Option<f64>,
    pub error: Option<String>,
    /// The fetch allows pace (bridge `paceAuthoritative`, default true).
    pub pace_authoritative: bool,
    pub windows: Vec<(String, RateWindow, Lane)>,
    /// Lanes kept off the card (`hiddenOnCard`); the PowerToys pipe still reports them.
    pub hidden_windows: Vec<(String, RateWindow, Lane)>,
    /// Fetch source (bridge `sourceLabel`), read by Usage & Spend.
    pub source_label: String,
    /// Provider-reported cost (bridge `cost`), read by Usage & Spend.
    pub cost: Option<crate::usage_spend::CostSnapshotBridge>,
    /// Typed failure kind (bridge `errorState`); `Ready` when no error.
    pub error_state: ProviderStateKind,
    /// Active token-account id as a string (`Uuid` text), for warning keys.
    pub token_account_id: Option<String>,
    /// Account organization (bridge `accountOrganization`), for warning keys.
    pub organization: Option<String>,
    /// Core account identity (`UsageSnapshot::account_identity`). Auto-resume binds to it and fails
    /// closed when absent. Not on the bridge, so JSON seeds leave it unset.
    pub account_identity: Option<String>,
    /// Core `has_successful_claude_cli_quota`: Claude's CLI quota was proven, so it may auto-resume.
    pub has_successful_claude_cli_quota: bool,
    /// This row is the kept last-good reading after a failed refresh. Set from the same result as
    /// the row, so an overlapping refresh round cannot change it.
    pub retained: bool,
    /// Provider display-detail rows from the last fetch or seed.
    pub display_details: Vec<DisplayDetail>,
}

#[derive(Clone, Debug)]
pub struct Spend {
    pub period: String,
    pub total: Option<f64>,
    pub included: usize,
    pub considered: usize,
    /// Some row's periodCost came from a partial scan (periodTokensLowerBound), so the total is a floor.
    pub lower_bound: bool,
}

/// Card display settings (TrayPanel's `display` prop).
#[derive(Clone, Debug)]
pub struct Display {
    /// The UI language every row text is written in.
    pub lang: Language,
    pub reset_relative: bool,
    /// Settings > Menu > Countdown + Clock time; the tray menu only.
    pub reset_show_both: bool,
    pub show_reset_when_exhausted: bool,
    pub show_pace: bool,
    pub show_as_used: bool,
    /// Settings overview layout is not "detailed"; Overview rows go compact.
    pub compact_overview: bool,
    pub markers_visible: bool,
    pub work_days: Option<u8>,
    pub workday_ticks: bool,
    pub high_contrast_ticks: bool,
    pub classic: bool,
    /// Global warning thresholds (used %).
    pub thresholds: (f64, f64),
    /// Per provider window: `(cli id, "session"|"weekly", thresholds or None when Off)`.
    pub provider_thresholds: Vec<ProviderThreshold>,
    /// Hidden usage-item ids per provider cli id, from Settings.
    pub hidden_usage_item_ids: HashMap<String, Vec<String>>,
}

/// `(cli id, "session"|"weekly", (warn, critical) or None when Off)`.
pub type ProviderThreshold = (String, &'static str, Option<(f64, f64)>);

impl Default for Display {
    fn default() -> Self {
        Self {
            lang: Language::English,
            reset_relative: true,
            reset_show_both: false,
            show_reset_when_exhausted: false,
            show_pace: true,
            show_as_used: false,
            compact_overview: false,
            markers_visible: true,
            work_days: None,
            workday_ticks: true,
            high_contrast_ticks: false,
            classic: false,
            thresholds: WARNING_USED,
            provider_thresholds: Vec::new(),
            hidden_usage_item_ids: HashMap::new(),
        }
    }
}

impl Display {
    /// Reads the same settings TrayPanel passes to each card.
    pub fn from_settings(s: &codexbar::settings::Settings, providers: &[Provider]) -> Self {
        use codexbar::core::ProviderId;
        use codexbar::settings::WorkdayTickStyle;
        let mut provider_thresholds = Vec::new();
        let mut hidden_usage_item_ids = HashMap::new();
        for p in providers {
            let Some(id) = ProviderId::from_cli_name(&p.id) else {
                continue;
            };
            hidden_usage_item_ids.insert(p.id.clone(), s.hidden_usage_item_ids(id));
            for window in ["session", "weekly"] {
                let t = s.usage_thresholds(id, window);
                let on = s.quota_warning_enabled(id, window);
                provider_thresholds.push((
                    p.id.clone(),
                    window,
                    on.then_some((t.high, t.critical)),
                ));
            }
        }
        Self {
            lang: s.ui_language,
            reset_relative: s.reset_time_relative,
            reset_show_both: s.reset_time_show_both,
            show_reset_when_exhausted: s.show_reset_when_exhausted,
            show_pace: s.show_pace,
            show_as_used: s.show_as_used,
            compact_overview: s.overview_layout != "detailed",
            markers_visible: s.quota_warning_markers_visible,
            work_days: s.weekly_progress_work_days,
            workday_ticks: s.workday_tick_style != WorkdayTickStyle::Hidden,
            high_contrast_ticks: s.workday_tick_style == WorkdayTickStyle::HighContrast,
            classic: s.tray_panel_style == "classic",
            thresholds: (s.high_usage_threshold, s.critical_usage_threshold),
            provider_thresholds,
            hidden_usage_item_ids,
        }
    }

    fn warning(&self, provider: &str, window: &str) -> Option<(f64, f64)> {
        self.provider_thresholds
            .iter()
            .find(|(p, w, _)| p == provider && *w == window)
            .map_or(Some(self.thresholds), |(_, _, t)| *t)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum RowKind {
    Metric,
    /// Title plus "Blocked by monthly limit".
    Blocked,
    /// Informational window: a primary text and an optional reset beside it.
    Info {
        primary: String,
        secondary: Option<String>,
    },
    /// One provider display-detail row; `section` is set on the first row of a group.
    Detail {
        section: Option<String>,
        value: String,
        secondary: Option<String>,
        percent: Option<f64>,
        chart: Vec<u64>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marker {
    pub percent: f64,
    pub workday: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub label: String,
    pub kind: RowKind,
    pub percent_text: Option<String>,
    pub reset_text: Option<String>,
    pub meta_text: Option<String>,
    pub detail_text: Option<String>,
    /// Draws the "Exhausted" line under the bar.
    pub exhausted: bool,
    pub fill: f64,
    pub pace_percent: Option<f64>,
    pub pace_deficit: bool,
    pub markers: Vec<Marker>,
    pub high_contrast_ticks: bool,
}

fn num(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(Value::as_f64)
}
fn string(v: &Value, k: &str) -> Option<String> {
    v.get(k)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}
fn flag(v: &Value, k: &str) -> bool {
    v.get(k).and_then(Value::as_bool).unwrap_or(false)
}

fn date(s: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|d| d.with_timezone(&chrono::Utc))
}

fn rate_window(v: &Value) -> Option<RateWindow> {
    if !v.is_object() {
        return None;
    }
    let used = num(v, "usedPercent").unwrap_or(0.0);
    let pace = v.get("pace").filter(|p| p.is_object()).map(|p| Pace {
        stage: string(p, "stage").unwrap_or_else(|| "on_track".into()),
        delta: num(p, "deltaPercent").unwrap_or(0.0),
        expected: num(p, "expectedUsedPercent").unwrap_or(f64::NAN),
        actual: num(p, "actualUsedPercent").unwrap_or(f64::NAN),
        eta: num(p, "etaSeconds"),
        will_last: flag(p, "willLastToReset"),
        reset_window: flag(p, "resetWindow"),
    });
    Some(RateWindow {
        used,
        remaining: num(v, "remainingPercent").unwrap_or(100.0),
        minutes: num(v, "windowMinutes"),
        reset: string(v, "resetDescription"),
        resets_at: string(v, "resetsAt").and_then(|s| date(&s)),
        regenerates: flag(v, "resetRegenerates"),
        hidden: flag(v, "hiddenOnCard"),
        informational: flag(v, "isInformational"),
        exhausted: flag(v, "isExhausted"),
        extra_id: None,
        pace,
        description_is_detail: flag(v, "descriptionIsDetail"),
        usage_known: true,
        daily_target: v.get("dailyTarget").and_then(|d| {
            Some(DailyTarget {
                amount: num(d, "amount")?,
                unit: string(d, "unit")?,
            })
        }),
        block: v
            .get("monthlyLimitBlock")
            .filter(|b| b.is_object())
            .map(|b| string(b, "resetsAt").and_then(|s| date(&s))),
    })
}

fn fallback_label(minutes: Option<f64>, default: &str) -> String {
    match minutes {
        Some(m) if m == SESSION_MINUTES => "Session".into(),
        Some(m) if m == WEEK_MINUTES => "Weekly".into(),
        Some(1440.0) => "Daily".into(),
        _ => default.into(),
    }
}

pub fn provider_from_value(v: &Value) -> Option<Provider> {
    let id = string(v, "providerId")?;
    let mut windows = Vec::new();
    if let Some(w) = v.get("primary").and_then(rate_window) {
        let label =
            string(v, "primaryLabel").unwrap_or_else(|| fallback_label(w.minutes, "Primary"));
        windows.push((label, w, Lane::Primary));
    }
    if let Some(w) = v.get("secondary").and_then(rate_window) {
        let label =
            string(v, "secondaryLabel").unwrap_or_else(|| fallback_label(w.minutes, "Secondary"));
        windows.push((label, w, Lane::Secondary));
    }
    if let Some(w) = v.get("modelSpecific").and_then(rate_window) {
        windows.push(("Model-specific".into(), w, Lane::Tertiary));
    }
    if let Some(w) = v.get("tertiary").and_then(rate_window) {
        let label = string(v, "tertiaryLabel").unwrap_or_else(|| "Tertiary".into());
        windows.push((label, w, Lane::Tertiary));
    }
    if let Some(extras) = v.get("extraRateWindows").and_then(Value::as_array) {
        for e in extras {
            if let Some(mut w) = e.get("window").and_then(rate_window) {
                w.extra_id = string(e, "id");
                let label =
                    string(e, "title").unwrap_or_else(|| fallback_label(w.minutes, "Extra"));
                windows.push((label, w, Lane::Extra));
            }
        }
    }
    let (hidden_windows, windows) = windows.into_iter().partition(|(_, w, _)| w.hidden);
    Some(Provider {
        hidden_windows,
        name: string(v, "displayName").unwrap_or_else(|| id.clone()),
        id,
        plan: string(v, "planName"),
        email: string(v, "accountEmail").or_else(|| string(v, "accountLabel")),
        balance_text: string(v, "balanceText"),
        balance_label: None,
        updated_at: string(v, "updatedAt").and_then(|s| parse_rfc3339(&s)),
        error: string(v, "error"),
        pace_authoritative: v
            .get("paceAuthoritative")
            .and_then(Value::as_bool)
            .unwrap_or(true),
        windows,
        source_label: string(v, "sourceLabel").unwrap_or_default(),
        cost: v
            .get("cost")
            .and_then(|c| serde_json::from_value(c.clone()).ok()),
        error_state: v
            .get("errorState")
            .and_then(|s| serde_json::from_value(s.clone()).ok())
            .unwrap_or_default(),
        token_account_id: None,
        organization: string(v, "accountOrganization"),
        account_identity: None,
        has_successful_claude_cli_quota: flag(v, "hasSuccessfulClaudeCliQuota"),
        retained: false,
        display_details: detail_from_value(v).display_details,
    })
}

/// Seed file: one snapshot object or an array of them. Also records the
/// detail fields (inventory, display details, plan dates, cost limit, session
/// forecast, burndown) for `provider_detail`.
pub fn load_providers_from(raw: &str) -> Vec<Provider> {
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return Vec::new();
    };
    let snapshots: Vec<&Value> = match &value {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    record_details(&snapshots);
    snapshots
        .into_iter()
        .filter_map(provider_from_value)
        .collect()
}

/// One inventory line, such as reset credits.
#[derive(Clone, Debug, PartialEq)]
pub struct InventoryItem {
    pub title: String,
    pub available_count: f64,
    pub next_expires_at: Option<f64>,
}

/// One point of a display-detail chart (for example daily request counts).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayChartPoint {
    pub label: String,
    pub value: u64,
}

/// One display-detail row. Progress is (used, total) when the seed has both.
#[derive(Clone, Debug, PartialEq)]
pub struct DisplayDetail {
    pub section_title: Option<String>,
    pub title: String,
    pub value: Option<String>,
    pub secondary_value: Option<String>,
    pub progress: Option<(f64, f64)>,
    pub chart: Option<Vec<DisplayChartPoint>>,
    pub hides_at: Option<chrono::DateTime<chrono::Utc>>,
}

impl From<&codexbar::core::ProviderDisplayDetail> for DisplayDetail {
    fn from(d: &codexbar::core::ProviderDisplayDetail) -> Self {
        Self {
            section_title: d.section_title().map(str::to_owned),
            title: d.title().to_owned(),
            value: Some(d.value().to_owned()),
            secondary_value: d.secondary_value().map(str::to_owned),
            progress: d.progress().map(|p| (p.used(), p.total())),
            chart: d.chart().map(|c| {
                c.points()
                    .iter()
                    .map(|point| DisplayChartPoint {
                        label: point.label().to_owned(),
                        value: point.value(),
                    })
                    .collect()
            }),
            hides_at: d.hides_at(),
        }
    }
}

/// Plan dates from the seed subscription block.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PlanDates {
    pub renews_at: Option<String>,
    pub renews_at_is_date_only: bool,
    pub expires_at: Option<String>,
    pub expires_at_is_date_only: bool,
}

/// Quota burndown chart inputs for one window, from the live fetch (Tauri
/// `QuotaBurndownSnapshot`, carried as the core model instead of strings).
#[derive(Clone, Debug)]
pub struct QuotaBurndown {
    /// Samples, ideal line, start and reset (Tauri `samples`, `ideal`, `start`, `reset`).
    pub model: codexbar::core::QuotaBurndownModel,
}

/// Live-fetch fields that the seed does not carry, keyed by provider id.
#[derive(Clone, Debug, Default)]
pub struct LiveDetail {
    pub burndown: Option<QuotaBurndown>,
    /// OpenAI API usage history (Tauri `openAiApiUsage`), taken from
    /// `ProviderFetchResult::open_ai_api_usage`.
    pub open_ai_api_usage: Option<codexbar::core::OpenAiApiUsageHistory>,
    /// Provider display-detail rows from the last fetch.
    pub display_details: Vec<DisplayDetail>,
}

/// Seed fields that `Provider` does not carry.
#[derive(Clone, Debug, Default)]
pub struct ProviderDetail {
    pub auth_type: Option<String>,
    pub organization: Option<String>,
    pub inventory: Vec<InventoryItem>,
    pub display_details: Vec<DisplayDetail>,
    pub subscription: Option<PlanDates>,
    pub cost_limit: Option<f64>,
    pub cost_resets_at: Option<String>,
    pub session_forecast: Option<f64>,
    /// Live burndown from the last fetch; `None` on the seed path.
    pub burndown: Option<QuotaBurndown>,
    /// OpenAI API usage history from the last fetch; `None` on the seed path.
    pub open_ai_api_usage: Option<codexbar::core::OpenAiApiUsageHistory>,
}

static DETAILS: OnceLock<RwLock<HashMap<String, ProviderDetail>>> = OnceLock::new();
static LIVE_DETAILS: OnceLock<RwLock<HashMap<String, LiveDetail>>> = OnceLock::new();

fn live_details() -> &'static RwLock<HashMap<String, LiveDetail>> {
    LIVE_DETAILS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Providers whose row is the retained last-good snapshot after a failed refresh.
static STALE_PROVIDERS: OnceLock<RwLock<HashSet<String>>> = OnceLock::new();

fn stale_providers() -> &'static RwLock<HashSet<String>> {
    STALE_PROVIDERS.get_or_init(|| RwLock::new(HashSet::new()))
}

/// Replaces the stale set after a fetch round, so a provider that recovered
/// drops its stale marker.
pub fn set_stale_providers(ids: HashSet<String>) {
    if let Ok(mut set) = stale_providers().write() {
        *set = ids;
    }
}

/// Whether this provider's row is a retained last-good snapshot.
pub fn is_stale(id: &str) -> bool {
    stale_providers().read().is_ok_and(|set| set.contains(id))
}

/// Drops one provider's stale marker after its credentials changed.
pub fn remove_stale_provider(id: &str) {
    if let Ok(mut set) = stale_providers().write() {
        set.remove(id);
    }
}

/// Replaces the live-fetch details after a fetch round, so a provider that
/// was disabled since the last round drops out.
pub fn set_live_details(entries: Vec<(String, LiveDetail)>) {
    if let Ok(mut map) = live_details().write() {
        *map = entries.into_iter().collect();
    }
}

/// Sets one provider's live detail as its fetch settles, before the round ends.
pub fn set_live_detail(id: &str, detail: LiveDetail) {
    if let Ok(mut map) = live_details().write() {
        map.insert(id.to_string(), detail);
    }
}

/// Sets or clears one provider's stale marker as its fetch settles, before the round ends.
pub fn set_stale_provider(id: &str, stale: bool) {
    if let Ok(mut set) = stale_providers().write() {
        if stale {
            set.insert(id.to_string());
        } else {
            set.remove(id);
        }
    }
}

/// Drops one provider's live detail after its credentials changed.
pub fn remove_live_detail(id: &str) {
    if let Ok(mut map) = live_details().write() {
        map.remove(id);
    }
}

/// Test-only read of one provider's live detail.
#[cfg(test)]
pub fn live_detail(id: &str) -> Option<LiveDetail> {
    live_details().read().ok()?.get(id).cloned()
}

/// Per-account Codex lane state from the last background refresh round.
#[derive(Debug, Clone, PartialEq)]
pub struct LaneState<T> {
    /// The lane's sign-in was rejected on its last fetch.
    pub needs_auth: bool,
    /// The last good snapshot, kept across failed rounds.
    pub snapshot: Option<T>,
}

/// Outcome of one account lane fetch in a refresh round.
#[derive(Debug, Clone, PartialEq)]
pub enum LaneOutcome<T> {
    Fetched(T),
    NeedsSignIn,
    Failed,
    /// Timed out, or returned a snapshot for another account. The lane keeps its previous state.
    Skipped,
}

/// Folds one fetch outcome into the lane's previous state, as Tauri's refresh
/// does. A fresh snapshot replaces the old one and clears the flag. A skipped
/// fetch keeps the whole previous state. A failure clears the flag and keeps the
/// old snapshot. A sign-in rejection sets the flag and keeps the old snapshot.
pub fn next_lane_state<T>(previous: Option<LaneState<T>>, outcome: LaneOutcome<T>) -> LaneState<T> {
    match outcome {
        LaneOutcome::Fetched(snapshot) => LaneState {
            needs_auth: false,
            snapshot: Some(snapshot),
        },
        LaneOutcome::Skipped => previous.unwrap_or(LaneState {
            needs_auth: false,
            snapshot: None,
        }),
        LaneOutcome::NeedsSignIn => LaneState {
            needs_auth: true,
            snapshot: previous.and_then(|state| state.snapshot),
        },
        LaneOutcome::Failed => LaneState {
            needs_auth: false,
            snapshot: previous.and_then(|state| state.snapshot),
        },
    }
}

#[derive(Default)]
struct CodexLanes {
    /// The fetch round the states came from.
    round: u64,
    lanes: HashMap<String, LaneState<AccountUsageSnapshot>>,
}

impl CodexLanes {
    fn replace(&mut self, round: u64, entries: Vec<(String, LaneState<AccountUsageSnapshot>)>) {
        if round < self.round {
            return;
        }
        self.round = round;
        self.lanes = entries.into_iter().collect();
    }
}

static CODEX_LANES: OnceLock<RwLock<CodexLanes>> = OnceLock::new();

fn codex_lanes() -> &'static RwLock<CodexLanes> {
    CODEX_LANES.get_or_init(Default::default)
}

/// Numbers fetch rounds in the order they start.
pub fn next_codex_lane_round() -> u64 {
    static ROUND: AtomicU64 = AtomicU64::new(1);
    ROUND.fetch_add(1, Ordering::Relaxed)
}

/// Replaces the per-account Codex lane states after a refresh round, so an
/// account removed since the last round drops out. Rounds can overlap: one that
/// started before the round already stored is ignored.
pub fn set_codex_lanes(round: u64, entries: Vec<(String, LaneState<AccountUsageSnapshot>)>) {
    if let Ok(mut lanes) = codex_lanes().write() {
        lanes.replace(round, entries);
    }
}

/// The last lane state for a Codex account, if a refresh round has set one.
pub fn codex_lane(account_id: &str) -> Option<LaneState<AccountUsageSnapshot>> {
    codex_lanes().read().ok()?.lanes.get(account_id).cloned()
}

/// Whether a Codex account's lane was rejected for sign-in on the last round.
pub fn codex_lane_needs_auth(account_id: &str) -> bool {
    codex_lanes().read().is_ok_and(|state| {
        state
            .lanes
            .get(account_id)
            .is_some_and(|lane| lane.needs_auth)
    })
}

fn details() -> &'static RwLock<HashMap<String, ProviderDetail>> {
    DETAILS.get_or_init(|| RwLock::new(HashMap::new()))
}

/// Detail fields for a provider: seed fields from the last seed load, merged
/// with the live-fetch fields from the last fetch round.
pub fn provider_detail(id: &str) -> Option<ProviderDetail> {
    let seed = details().read().ok()?.get(id).cloned();
    let live = live_details().read().ok()?.get(id).cloned();
    match (seed, live) {
        (None, None) => None,
        (seed, live) => {
            let mut detail = seed.unwrap_or_default();
            if let Some(live) = live {
                detail.burndown = live.burndown;
                detail.open_ai_api_usage = live.open_ai_api_usage;
                detail.display_details = live.display_details;
            }
            Some(detail)
        }
    }
}

fn record_details(snapshots: &[&Value]) {
    if let Ok(mut map) = details().write() {
        map.clear();
        for &v in snapshots {
            if let Some(id) = string(v, "providerId") {
                map.insert(id, detail_from_value(v));
            }
        }
    }
}

fn detail_from_value(v: &Value) -> ProviderDetail {
    let inventory = v
        .get("inventory")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(InventoryItem {
                title: string(item, "title")?,
                available_count: num(item, "availableCount")?,
                next_expires_at: string(item, "nextExpiresAt")
                    .as_deref()
                    .and_then(parse_rfc3339),
            })
        })
        .collect();
    let display_details = v
        .get("displayDetails")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| {
            Some(DisplayDetail {
                section_title: string(item, "sectionTitle"),
                title: string(item, "title")?,
                value: string(item, "value"),
                secondary_value: string(item, "secondaryValue"),
                progress: item
                    .get("progress")
                    .and_then(|p| Some((num(p, "used")?, num(p, "total")?))),
                chart: item
                    .get("chart")
                    .and_then(|chart| chart.get("points"))
                    .and_then(Value::as_array)
                    .map(|points| {
                        points
                            .iter()
                            .filter_map(|point| {
                                Some(DisplayChartPoint {
                                    label: string(point, "label")?,
                                    value: point.get("value")?.as_u64()?,
                                })
                            })
                            .take(31)
                            .collect::<Vec<_>>()
                    })
                    .filter(|points| !points.is_empty()),
                hides_at: None,
            })
        })
        .collect();
    let subscription = v
        .get("subscription")
        .filter(|s| s.is_object())
        .map(|s| PlanDates {
            renews_at: string(s, "renewsAt"),
            renews_at_is_date_only: flag(s, "renewsAtIsDateOnly"),
            expires_at: string(s, "expiresAt"),
            expires_at_is_date_only: flag(s, "expiresAtIsDateOnly"),
        });
    let cost = v.get("cost");
    ProviderDetail {
        auth_type: string(v, "authType"),
        organization: string(v, "accountOrganization"),
        inventory,
        display_details,
        subscription,
        cost_limit: cost.and_then(|c| num(c, "limit")),
        cost_resets_at: cost.and_then(|c| string(c, "resetsAt")),
        session_forecast: v
            .get("sessionEquivalentForecast")
            .and_then(|f| num(f, "estimatedWindowsToExhaustWeekly")),
        burndown: None,
        open_ai_api_usage: None,
    }
}

/// Session-quota estimate, following the Tauri formatter: one decimal at most,
/// whole numbers drop the fraction, and a value in (0, 1] takes the singular
/// unit. Returns (number text, singular).
pub fn session_estimate(raw: f64) -> Option<(String, bool)> {
    if !raw.is_finite() {
        return None;
    }
    let rounded = (raw.clamp(0.0, 1e6) * 10.0).round() / 10.0;
    let display = if (rounded - rounded.round()).abs() < 1e-9 {
        format!("{}", rounded.round() as i64)
    } else {
        format!("{rounded:.1}")
    };
    Some((display, rounded > 0.0 && rounded <= 1.0))
}

/// Relative expiry bucket, as the Tauri reset-time hook picks it.
#[derive(Debug, PartialEq)]
pub enum Expiry {
    DueNow,
    Minutes(i64),
    HoursMinutes(i64, i64),
    DaysHours(i64, i64),
}

/// Buckets the time left until `at_epoch` (epoch seconds) from `now_epoch`.
pub fn expiry(at_epoch: f64, now_epoch: f64) -> Expiry {
    let diff_ms = (at_epoch - now_epoch) * 1000.0;
    if diff_ms <= 0.0 {
        return Expiry::DueNow;
    }
    let total = (diff_ms / 60_000.0).floor() as i64;
    let days = total / 1440;
    let hours = (total % 1440) / 60;
    let minutes = total % 60;
    if days > 0 {
        Expiry::DaysHours(days, hours)
    } else if hours == 0 {
        Expiry::Minutes(minutes)
    } else {
        Expiry::HoursMinutes(hours, minutes)
    }
}

/// English plan date such as "Jan 1, 2027". Date-only values are read as their
/// calendar day; other timestamps are shown in local time.
pub fn format_plan_date_en(raw: &str, date_only: bool) -> Option<String> {
    let date = if date_only {
        chrono::NaiveDate::parse_from_str(raw.get(..10)?, "%Y-%m-%d").ok()?
    } else {
        chrono::DateTime::parse_from_rfc3339(raw)
            .ok()?
            .with_timezone(&chrono::Local)
            .date_naive()
    };
    Some(date.format("%b %-d, %Y").to_string())
}

/// Claude plan note: the renewal date, else the expiry date.
#[derive(Debug, PartialEq)]
pub enum PlanNote {
    Renews(String),
    Expires(String),
}

/// Plan note for a provider. Only Claude shows one.
pub fn claude_plan_note(provider_id: &str, plan: Option<&PlanDates>) -> Option<PlanNote> {
    if provider_id != "claude" {
        return None;
    }
    let plan = plan?;
    if let Some(at) = &plan.renews_at {
        return format_plan_date_en(at, plan.renews_at_is_date_only).map(PlanNote::Renews);
    }
    let at = plan.expires_at.as_deref()?;
    format_plan_date_en(at, plan.expires_at_is_date_only).map(PlanNote::Expires)
}

/// Spend seed: `{ "period": "30d", "rows": [{ "periodCost": 0.0 }, { "periodCost": null }] }`.
pub fn load_spend_from(raw: &str) -> Option<Spend> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let rows = v.get("rows")?.as_array()?;
    let costs: Vec<f64> = rows.iter().filter_map(|r| num(r, "periodCost")).collect();
    let lower_bound = rows
        .iter()
        .any(|r| num(r, "periodCost").is_some() && flag(r, "periodTokensLowerBound"));
    Some(Spend {
        period: string(&v, "period").unwrap_or_else(|| "30d".into()),
        total: if costs.is_empty() {
            None
        } else {
            Some(costs.iter().sum())
        },
        included: costs.len(),
        considered: rows.len(),
        lower_bound,
    })
}

/// Seconds since the Unix epoch for `YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`.
pub fn parse_rfc3339(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    if b.len() < 19 {
        return None;
    }
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, mo, d) = (n(0..4)?, n(5..7)?, n(8..10)?);
    let (h, mi, se) = (n(11..13)?, n(14..16)?, n(17..19)?);
    let mut rest = &s[19..];
    let mut frac = 0.0;
    if let Some(r) = rest.strip_prefix('.') {
        let end = r.find(|c: char| !c.is_ascii_digit()).unwrap_or(r.len());
        frac = format!("0.{}", &r[..end]).parse().unwrap_or(0.0);
        rest = &r[end..];
    }
    let offset = match rest {
        "Z" | "z" | "" => 0,
        o if o.len() == 6 => {
            let sign = if o.starts_with('-') { -1 } else { 1 };
            sign * (o[1..3].parse::<i64>().ok()? * 3600 + o[4..6].parse::<i64>().ok()? * 60)
        }
        _ => return None,
    };
    // days_from_civil (Howard Hinnant)
    let y2 = if mo <= 2 { y - 1 } else { y };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let mp = (mo + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some((days * 86400 + h * 3600 + mi * 60 + se - offset) as f64 + frac)
}

pub fn relative_updated(updated: Option<f64>, now: f64, lang: Language) -> String {
    let Some(t) = updated else {
        return get_text(lang, K::NeverUpdated);
    };
    let secs = (now - t).max(0.0).floor() as i64;
    let ago = |n: i64, [one, few, many, other]: [K; 4]| {
        let key = match dates::plural(lang, n) {
            Plural::One => one,
            Plural::Few => few,
            Plural::Many => many,
            Plural::Other => other,
        };
        format_locale(lang, key, &[&n.to_string()])
    };
    match secs {
        s if s < 60 => get_text(lang, K::UpdatedJustNow),
        s if s < 3600 => ago(
            s / 60,
            [
                K::UpdatedMinutesAgoOne,
                K::UpdatedMinutesAgoFew,
                K::UpdatedMinutesAgoMany,
                K::UpdatedMinutesAgo,
            ],
        ),
        s if s < 86400 => ago(
            s / 3600,
            [
                K::UpdatedHoursAgoOne,
                K::UpdatedHoursAgoFew,
                K::UpdatedHoursAgoMany,
                K::UpdatedHoursAgo,
            ],
        ),
        s => ago(
            s / 86400,
            [
                K::UpdatedDaysAgoOne,
                K::UpdatedDaysAgoFew,
                K::UpdatedDaysAgoMany,
                K::UpdatedDaysAgo,
            ],
        ),
    }
}

fn round_half_even(v: f64) -> f64 {
    let r = v.round();
    if (v % 1.0).abs() == 0.5 && r % 2.0 != 0.0 {
        r - 1.0
    } else {
        r
    }
}

/// Texts for days+hours, days+minutes, days, hours+minutes, hours and minutes.
type CountdownKeys = [K; 6];
const DURATION: CountdownKeys = [
    K::DurationDaysHours,
    K::DurationDaysMinutes,
    K::DurationDays,
    K::DurationHoursMinutes,
    K::DurationHours,
    K::DurationMinutes,
];
const RESETS_IN: CountdownKeys = [
    K::ResetsInDaysHours,
    K::ResetsInDaysMinutes,
    K::ResetsInDaysOnly,
    K::ResetsInHoursMinutes,
    K::ResetsInHoursOnly,
    K::ResetsInMinutes,
];

/// Compact localized duration countdown ("1h 57m"), or None when due.
pub(crate) fn duration_countdown(seconds: f64, lang: Language) -> Option<String> {
    countdown(seconds, DURATION, lang)
}

fn countdown(seconds: f64, keys: CountdownKeys, lang: Language) -> Option<String> {
    if seconds < 1.0 {
        return None;
    }
    let total = (seconds / 60.0).ceil().max(1.0) as i64;
    let (days, hours, minutes) = (total / 1440, (total / 60) % 24, total % 60);
    let [
        days_hours,
        days_minutes,
        days_only,
        hours_minutes,
        hours_only,
        minutes_only,
    ] = keys;
    let (key, a, b) = match (days, hours, minutes) {
        (0, 0, m) => (minutes_only, m, 0),
        (0, h, 0) => (hours_only, h, 0),
        (0, h, m) => (hours_minutes, h, m),
        (d, 0, 0) => (days_only, d, 0),
        (d, 0, m) => (days_minutes, d, m),
        (d, h, _) => (days_hours, d, h),
    };
    Some(format_locale(lang, key, &[&a.to_string(), &b.to_string()]))
}

#[derive(PartialEq)]
enum PaceKind {
    Session,
    Weekly,
}

fn pace_kind(lane: Lane, minutes: Option<f64>, reset_window: bool) -> Option<PaceKind> {
    if reset_window && lane != Lane::Extra {
        return Some(PaceKind::Weekly);
    }
    let m = minutes?;
    match lane {
        Lane::Tertiary => None,
        Lane::Extra if m == SESSION_MINUTES => Some(PaceKind::Session),
        Lane::Extra if m == WEEK_MINUTES => Some(PaceKind::Weekly),
        Lane::Extra => None,
        _ if m <= SESSION_MINUTES => Some(PaceKind::Session),
        _ => Some(PaceKind::Weekly),
    }
}

/// `"onPace" | "deficit" | "reserve"` as in `PACE_DIRECTION`.
fn pace_direction(stage: &str) -> &'static str {
    match stage {
        "slightly_ahead" | "ahead" | "far_ahead" => "deficit",
        "slightly_behind" | "behind" | "far_behind" => "reserve",
        _ => "onPace",
    }
}

/// The time left inside the `within` text, or the `now` text when it is due.
fn countdown_in(seconds: f64, within: K, now: K, lang: Language) -> String {
    countdown(seconds, DURATION, lang).map_or_else(
        || get_text(lang, now),
        |duration| format_locale(lang, within, &[&duration]),
    )
}

/// Local "3:45 PM", "tomorrow, 3:45 PM", "Thu 9:00 AM" or "Dec 18, 3:45 PM", in
/// the UI language's own formats.
pub(crate) fn absolute_reset(
    target: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
    lang: Language,
) -> String {
    use chrono::{Datelike, Days, Local, Timelike};
    let (t, n) = (target.with_timezone(&Local), now.with_timezone(&Local));
    let time = dates::clock_time(lang, t.hour(), t.minute());
    if t.date_naive() == n.date_naive() {
        time
    } else if n.date_naive().succ_opt() == Some(t.date_naive()) {
        format_locale(lang, K::ResetTomorrowAt, &[&time])
    } else if target > now && t.date_naive() < n.date_naive() + Days::new(7) {
        format!("{} {time}", dates::short_weekday(lang, t.weekday()))
    } else {
        let date = dates::short_date(lang, t.month(), t.day(), None);
        dates::with_time(lang, &date, &time)
    }
}

/// metricRowModel.ts `metricResetText`.
pub fn reset_text(
    w: &RateWindow,
    relative: bool,
    show_both: bool,
    now: chrono::DateTime<chrono::Utc>,
    lang: Language,
) -> Option<String> {
    let Some(target) = w.resets_at else {
        let description = w.reset.as_deref().filter(|_| !w.description_is_detail)?;
        return localize_reset_description(description, lang);
    };
    let secs = (target - now).num_milliseconds() as f64 / 1000.0;
    if w.regenerates {
        return Some(countdown_in(
            secs,
            K::RegeneratesCountdown,
            K::RegeneratesNow,
            lang,
        ));
    }
    let absolute = || absolute_reset(target, now, lang);
    if !relative && !show_both {
        return Some(format_locale(lang, K::ResetsAtLabel, &[&absolute()]));
    }
    Some(match countdown(secs, RESETS_IN, lang) {
        None => get_text(lang, K::ProviderTextResetsNow),
        Some(countdown) if show_both => format!("{countdown} ({})", absolute()),
        Some(countdown) => countdown,
    })
}

/// `Intl.NumberFormat` with a maximum of `digits` fraction digits.
fn format_amount(v: f64, digits: usize, lang: Language) -> String {
    // Intl rounds half away from zero.
    let scale = 10f64.powi(digits as i32);
    let s = format!("{:.*}", digits, (v.max(0.0) * scale).round() / scale);
    let (int, frac) = s.split_once('.').unwrap_or((&s, ""));
    let frac = frac.trim_end_matches('0');
    let (thousands, decimal) = dates::number_separators(lang);
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i) % 3 == 0 {
            grouped.push(thousands);
        }
        grouped.push(c);
    }
    if frac.is_empty() {
        grouped
    } else {
        format!("{grouped}{decimal}{frac}")
    }
}

fn daily_target_text(t: &DailyTarget, lang: Language) -> Option<String> {
    if !t.amount.is_finite() {
        return None;
    }
    let (key, digits) = match t.unit.as_str() {
        "%" => (K::PaceDailyTargetPercent, 1),
        "credits" => (K::PaceDailyTargetCredits, 2),
        "requests" => (K::PaceDailyTargetRequests, 2),
        _ => return None,
    };
    let amount = format_amount(t.amount, digits, lang);
    Some(format_locale(lang, key, &[&amount]))
}

fn normalized_markers(values: impl IntoIterator<Item = f64>) -> Vec<f64> {
    let mut kept: Vec<f64> = Vec::new();
    for v in values.into_iter().map(|v| v.clamp(0.0, 100.0)) {
        if v > 0.0 && v < 100.0 && !kept.iter().any(|k| (k - v).abs() < 0.001) {
            kept.push(v);
        }
    }
    kept
}

/// metricRowModel.ts `barMarkers`: warning cuts, then workday ticks on the weekly lane.
fn bar_markers(w: &RateWindow, lane: Lane, provider: &str, d: &Display) -> Vec<Marker> {
    let window = match lane {
        Lane::Primary => Some("session"),
        Lane::Secondary | Lane::Tertiary => Some("weekly"),
        Lane::Extra => None,
    };
    let warnings = window
        .filter(|_| d.markers_visible)
        .and_then(|win| d.warning(provider, win))
        .map(|(high, critical)| {
            normalized_markers([high, critical].map(|u| if d.show_as_used { u } else { 100.0 - u }))
        })
        .unwrap_or_default();
    let work_days = d.work_days.filter(|n| (2..=7).contains(n));
    let workdays = match work_days {
        Some(n)
            if lane == Lane::Secondary && d.workday_ticks && w.minutes == Some(WEEK_MINUTES) =>
        {
            normalized_markers((1..n).map(|i| f64::from(i) * 100.0 / f64::from(n)))
                .into_iter()
                .filter(|day| !warnings.iter().any(|x| (x - day).abs() < 0.001))
                .collect()
        }
        _ => Vec::new(),
    };
    let mut markers: Vec<Marker> = warnings
        .into_iter()
        .map(|percent| Marker {
            percent,
            workday: false,
        })
        .chain(workdays.into_iter().map(|percent| Marker {
            percent,
            workday: true,
        }))
        .collect();
    markers.sort_by(|a, b| a.percent.total_cmp(&b.percent));
    markers
}

/// monthlyLimitBlock.ts `isMonthlyLimitBlockActive`.
fn blocked(w: &RateWindow, now: chrono::DateTime<chrono::Utc>) -> bool {
    w.block.is_some_and(|reset| reset.is_none_or(|r| r > now))
}

fn bare(label: String, kind: RowKind, d: &Display) -> Row {
    Row {
        label,
        kind,
        percent_text: None,
        reset_text: None,
        meta_text: None,
        detail_text: None,
        exhausted: false,
        fill: 0.0,
        pace_percent: None,
        pace_deficit: false,
        markers: Vec::new(),
        high_contrast_ticks: d.high_contrast_ticks,
    }
}

/// A balance as its own row, when no other row shows the amount: the only window
/// is hidden (Proton Lumo), or the headline is text without it (Nous top-up credits).
pub fn balance_row(p: &Provider, d: &Display) -> Option<Row> {
    let primary = p.balance()?;
    let label = match (p.windows.as_slice(), p.balance_label.as_deref()) {
        ([], Some(title)) => title,
        ([], None) => &p.hidden_windows.first()?.0,
        ([(_, w, Lane::Primary)], Some(title))
            if w.informational
                && !w
                    .reset
                    .as_deref()
                    .is_some_and(|t| t.split_whitespace().any(|word| word == primary)) =>
        {
            title
        }
        _ => return None,
    };
    let kind = RowKind::Info {
        primary: localize_provider_text(primary, d.lang),
        secondary: None,
    };
    let label = localize_window_label(label, d.lang, None, None, None);
    Some(bare(label, kind, d))
}

/// A window's title in the UI language (MenuCard.tsx). The model keeps the English
/// one: `usage_key` and the Settings lists compare it.
fn window_label(label: &str, w: &RateWindow, lane: Lane, lang: Language) -> String {
    let key = match label {
        "Primary" => K::DetailWindowPrimary,
        "Secondary" => K::DetailWindowSecondary,
        "Tertiary" => K::DetailWindowTertiary,
        "Model-specific" => K::DetailWindowModelSpecific,
        _ => {
            // Only these two lanes name a session by its length.
            let (language, minutes) = match lane {
                Lane::Primary | Lane::Extra => (Some(lang), w.minutes),
                Lane::Secondary | Lane::Tertiary => (None, None),
            };
            return localize_window_label(label, lang, language, minutes, w.extra_id.as_deref());
        }
    };
    get_text(lang, key)
}

/// CardMetricRow.tsx plus metricRowModel.ts `metricRowPresentation`.
pub fn row(
    label: &str,
    w: &RateWindow,
    lane: Lane,
    provider: &str,
    d: &Display,
    compact: bool,
    now: chrono::DateTime<chrono::Utc>,
) -> Row {
    let lang = d.lang;
    let label = window_label(label, w, lane, lang);
    if blocked(w, now) {
        return bare(label, RowKind::Blocked, d);
    }
    let detail_text = (!compact && w.description_is_detail && !w.informational)
        .then_some(w.reset.as_deref())
        .flatten()
        .map(|text| localize_provider_text(text, lang));
    if w.informational {
        let formatted = w.resets_at.and_then(|_| {
            if d.reset_show_both && w.extra_id.as_deref() == Some("reset-credits") {
                // Reset-credit expiry keeps the countdown under Countdown + Clock time.
                reset_text(w, true, false, now, lang)
            } else {
                reset_text(w, d.reset_relative, d.reset_show_both, now, lang)
            }
        });
        let primary = w
            .reset
            .as_deref()
            .map(|text| localize_provider_text(text, lang))
            .or_else(|| formatted.clone())
            .unwrap_or_else(|| "—".into());
        let secondary = formatted.filter(|f| !compact && w.reset.is_some() && *f != primary);
        return bare(label, RowKind::Info { primary, secondary }, d);
    }

    let used = if w.used.is_finite() {
        w.used.max(0.0)
    } else {
        0.0
    };
    let shown = (if d.show_as_used { used } else { 100.0 - used }).clamp(0.0, 100.0);
    let suffix = get_text(
        lang,
        if d.show_as_used {
            K::PanelUsedSuffix
        } else {
            K::PanelLeftSuffix
        },
    );
    let reset = reset_text(w, d.reset_relative, d.reset_show_both, now, lang);
    let replaces_percent = d.show_reset_when_exhausted
        && w.exhausted
        && w.resets_at.is_some_and(|r| r > now)
        && reset.is_some();
    let percent_text = (!replaces_percent).then(|| {
        if shown > 0.0 && shown < 1.0 {
            format!("<1% {suffix}")
        } else {
            format!("{}% {suffix}", round_half_even(shown))
        }
    });

    let visible = w
        .pace
        .as_ref()
        .filter(|_| d.show_pace && used < 100.0 && !w.regenerates)
        .and_then(|p| {
            if !p.expected.is_finite() || !p.actual.is_finite() {
                return None;
            }
            let kind = pace_kind(lane, w.minutes, p.reset_window)?;
            let enough = p.expected >= 3.0;
            let hidden = match kind {
                PaceKind::Session => !enough,
                PaceKind::Weekly => !enough && p.eta != Some(0.0),
            };
            (!hidden).then_some((p, kind))
        });

    let pace_text = visible.as_ref().filter(|_| !compact).map(|(p, kind)| {
        let delta = p.delta.abs().round();
        let dir = pace_direction(&p.stage);
        let left = if delta == 0.0 || dir == "onPace" {
            get_text(lang, K::PaceOnPace)
        } else {
            let key = if dir == "deficit" {
                K::PaceInDeficit
            } else {
                K::PaceInReserve
            };
            format_locale(lang, key, &[&delta.to_string()])
        };
        let right = if p.will_last {
            Some(get_text(lang, K::PaceLastsUntilReset))
        } else {
            let (within, due) = match kind {
                PaceKind::Session => (K::PaceProjectedEmptyIn, K::PaceProjectedEmptyNow),
                PaceKind::Weekly => (K::PaceRunsOutIn, K::PaceRunsOutNow),
            };
            p.eta.map(|eta| countdown_in(eta, within, due, lang))
        };
        match right {
            Some(r) => format!("{left} · {r}"),
            None => left,
        }
    });
    let daily = w
        .daily_target
        .as_ref()
        .filter(|_| d.show_pace && !compact)
        .and_then(|target| daily_target_text(target, lang));
    let meta: Vec<String> = pace_text.into_iter().chain(daily).collect();

    let fill = match shown.round() {
        s if s <= 0.0 => 0.0,
        s if s >= 100.0 => 100.0,
        _ => shown,
    };
    let (pace_percent, pace_deficit) = match &visible {
        Some((p, _)) => (
            (pace_direction(&p.stage) != "onPace").then(|| {
                (if d.show_as_used {
                    p.expected
                } else {
                    100.0 - p.expected
                })
                .clamp(0.0, 100.0)
            }),
            p.actual > p.expected,
        ),
        None => (None, false),
    };
    Row {
        label,
        kind: RowKind::Metric,
        percent_text,
        reset_text: if compact && !replaces_percent {
            None
        } else {
            reset
        },
        meta_text: (!meta.is_empty()).then(|| meta.join(" · ")),
        detail_text,
        exhausted: !compact && w.exhausted,
        fill,
        pace_percent,
        pace_deficit,
        markers: bar_markers(w, lane, provider, d),
        high_contrast_ticks: d.high_contrast_ticks,
    }
}

/// `switcherWeeklyPercent`: the most-used weekly lane (else primary), as remaining %.
/// `None` when a balance-only provider's binary flag must not draw a meter
/// (upstream `IconRemainingResolver.usesNeutralGlyph`).
pub fn switcher_percent(p: &Provider) -> Option<f64> {
    let all = || p.windows.iter().chain(p.hidden_windows.iter());
    let primary = all()
        .find(|(_, _, l)| matches!(l, Lane::Primary))
        .map(|(_, w, _)| w);
    let has_other_lane = all().any(|(_, _, l)| !matches!(l, Lane::Primary));
    if let Some(primary) = primary
        && p.balance_text
            .as_deref()
            .map(str::trim)
            .is_some_and(|text| !text.is_empty())
        && primary.minutes.is_none()
        && primary.resets_at.is_none()
        && (primary.used <= 0.0 || primary.used >= 100.0)
        && !has_other_lane
    {
        return None;
    }
    let lanes = p
        .windows
        .iter()
        .filter(|(_, _, l)| matches!(l, Lane::Primary | Lane::Secondary));
    let weekly = lanes
        .clone()
        .filter(|(_, w, _)| w.minutes == Some(WEEK_MINUTES))
        .max_by(|a, b| a.1.used.total_cmp(&b.1.used));
    Some(
        weekly
            .or_else(|| lanes.clone().next())
            .map(|(_, w, _)| w.remaining.clamp(0.0, 100.0))
            .unwrap_or(0.0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(used: f64, minutes: f64, pace: Option<Pace>) -> RateWindow {
        RateWindow {
            used,
            remaining: 100.0 - used,
            minutes: Some(minutes),
            reset: Some("Resets in 2h 10m".into()),
            resets_at: None,
            regenerates: false,
            hidden: false,
            informational: false,
            exhausted: false,
            extra_id: None,
            pace,
            description_is_detail: false,
            usage_known: true,
            daily_target: None,
            block: None,
        }
    }
    fn now() -> chrono::DateTime<chrono::Utc> {
        date("2026-12-17T08:00:00Z").unwrap()
    }
    fn r1(label: &str, w: &RateWindow, lane: Lane) -> Row {
        row(label, w, lane, "codex", &Display::default(), false, now())
    }

    #[test]
    fn switcher_hides_balance_only_meter() {
        let seed = |used: f64, minutes: Option<f64>, balance: bool| {
            let mut v = serde_json::json!({
                "providerId": "deepseek",
                "displayName": "DeepSeek",
                "primary": {
                    "usedPercent": used,
                    "remainingPercent": 100.0 - used,
                    "windowMinutes": minutes,
                    "resetsAt": null,
                    "resetDescription": "$12.00",
                },
            });
            if balance {
                v["balanceText"] = serde_json::Value::String("$12.00".into());
            }
            provider_from_value(&v).expect("provider parses")
        };
        for used in [0.0, 100.0] {
            assert_eq!(switcher_percent(&seed(used, None, true)), None);
        }
        assert_eq!(
            switcher_percent(&seed(25.0, Some(WEEK_MINUTES), true)),
            Some(75.0)
        );
        assert_eq!(switcher_percent(&seed(0.0, None, false)), Some(100.0));
    }
    fn percents(r: &Row) -> Vec<f64> {
        r.markers.iter().map(|m| m.percent).collect()
    }
    fn pace(stage: &str, d: f64, e: f64, a: f64, eta: Option<f64>, last: bool) -> Pace {
        Pace {
            stage: stage.into(),
            delta: d,
            expected: e,
            actual: a,
            eta,
            will_last: last,
            reset_window: false,
        }
    }

    // Expected strings and positions are the Tauri panel's (tauri-dom.json, seed3.json).
    #[test]
    fn rows_match_tauri_reference() {
        let r = r1(
            "Session",
            &w(
                34.0,
                300.0,
                Some(pace("slightly_ahead", 6.0, 28.0, 34.0, None, true)),
            ),
            Lane::Primary,
        );
        assert_eq!(r.percent_text.as_deref(), Some("66% left"));
        assert_eq!(
            r.meta_text.as_deref(),
            Some("6% in deficit · Lasts until reset")
        );
        assert_eq!(r.pace_percent, Some(72.0));
        assert!(r.pace_deficit);
        assert_eq!(percents(&r), vec![10.0, 30.0]);

        let r = r1(
            "Weekly",
            &w(
                61.0,
                WEEK_MINUTES,
                Some(pace("behind", -9.0, 70.0, 61.0, None, true)),
            ),
            Lane::Secondary,
        );
        assert_eq!(
            r.meta_text.as_deref(),
            Some("9% in reserve · Lasts until reset")
        );
        assert_eq!(r.pace_percent, Some(30.0));
        assert!(!r.pace_deficit);

        let r = r1(
            "Session",
            &w(
                82.0,
                300.0,
                Some(pace("far_ahead", 31.0, 51.0, 82.0, Some(2400.0), false)),
            ),
            Lane::Primary,
        );
        assert_eq!(
            r.meta_text.as_deref(),
            Some("31% in deficit · Projected empty in 40m")
        );

        let r = r1(
            "Weekly",
            &w(
                45.0,
                WEEK_MINUTES,
                Some(pace("on_track", 1.0, 44.0, 45.0, None, true)),
            ),
            Lane::Secondary,
        );
        assert_eq!(r.meta_text.as_deref(), Some("On pace · Lasts until reset"));
        assert_eq!(r.pace_percent, None);

        let r = r1(
            "Model-specific",
            &w(12.0, WEEK_MINUTES, None),
            Lane::Tertiary,
        );
        assert_eq!(r.percent_text.as_deref(), Some("88% left"));
        assert_eq!(r.meta_text, None);
    }

    #[test]
    fn relative_and_dates() {
        let t = parse_rfc3339("2026-12-17T08:00:00+00:00").unwrap();
        assert_eq!(t, 1_797_494_400.0);
        assert_eq!(parse_rfc3339("2026-12-17T09:00:00+01:00"), Some(t));
        assert_eq!(
            relative_updated(Some(t), t + 4.0 * 3600.0 + 59.0, Language::English),
            "4 hours ago"
        );
        assert_eq!(
            relative_updated(Some(t), t + 61.0, Language::English),
            "1 minute ago"
        );
        assert_eq!(
            countdown(2400.0, DURATION, Language::English).as_deref(),
            Some("40m")
        );
        assert_eq!(
            countdown(90061.0, DURATION, Language::English).as_deref(),
            Some("1d 1h")
        );
    }
    // CardMetricRow.tsx branches: blocked, informational, detail, exhausted.
    #[test]
    fn row_kinds_match_card_metric_row() {
        let mut b = w(20.0, WEEK_MINUTES, None);
        b.block = Some(None);
        assert_eq!(r1("Weekly", &b, Lane::Secondary).kind, RowKind::Blocked);
        b.block = Some(Some(now() - chrono::Duration::minutes(1)));
        assert_eq!(r1("Weekly", &b, Lane::Secondary).kind, RowKind::Metric);

        let mut i = w(0.0, 43200.0, None);
        i.informational = true;
        i.reset = Some("Pay as you go".into());
        i.resets_at = Some(now() + chrono::Duration::minutes(130));
        let r = r1("Credits", &i, Lane::Tertiary);
        assert_eq!(
            r.kind,
            RowKind::Info {
                primary: "Pay as you go".into(),
                secondary: Some("Resets in 2h 10m".into())
            }
        );
        i.reset = None;
        assert_eq!(
            r1("Credits", &i, Lane::Tertiary).kind,
            RowKind::Info {
                primary: "Resets in 2h 10m".into(),
                secondary: None
            }
        );

        let mut dt = w(40.0, 300.0, None);
        dt.description_is_detail = true;
        dt.reset = Some("Includes 3 seats".into());
        let r = r1("Session", &dt, Lane::Primary);
        assert_eq!(r.detail_text.as_deref(), Some("Includes 3 seats"));
        assert_eq!(r.reset_text, None);

        let mut ex = w(100.0, 300.0, None);
        ex.exhausted = true;
        ex.resets_at = Some(now() + chrono::Duration::minutes(40));
        let r = r1("Session", &ex, Lane::Primary);
        assert!(r.exhausted);
        assert_eq!(r.percent_text.as_deref(), Some("0% left"));
        assert_eq!(r.reset_text.as_deref(), Some("Resets in 40m"));
        let d = Display {
            show_reset_when_exhausted: true,
            ..Display::default()
        };
        let r = row("Session", &ex, Lane::Primary, "codex", &d, false, now());
        assert_eq!(r.percent_text, None);
        let r = row("Session", &ex, Lane::Primary, "codex", &d, true, now());
        assert!(!r.exhausted);
        assert_eq!(r.reset_text.as_deref(), Some("Resets in 40m"));
    }

    #[test]
    fn daily_target_joins_the_meta_line() {
        let mut m = w(
            45.0,
            43200.0,
            Some(pace("on_track", 1.0, 44.0, 45.0, None, true)),
        );
        m.daily_target = Some(DailyTarget {
            amount: 1234.5678,
            unit: "credits".into(),
        });
        let r = r1("Monthly", &m, Lane::Secondary);
        assert_eq!(
            r.meta_text.as_deref(),
            Some("On pace · Lasts until reset · ≈ 1,234.57 credits / day to last until reset")
        );
        m.pace = None;
        m.daily_target = Some(DailyTarget {
            amount: 3.25,
            unit: "%".into(),
        });
        assert_eq!(
            r1("Monthly", &m, Lane::Secondary).meta_text.as_deref(),
            Some("≈ 3.3% / day to last until reset")
        );
        m.daily_target.as_mut().unwrap().unit = "USD".into();
        assert_eq!(r1("Monthly", &m, Lane::Secondary).meta_text, None);
        let off = Display {
            show_pace: false,
            ..Display::default()
        };
        m.daily_target.as_mut().unwrap().unit = "%".into();
        let r = row("Monthly", &m, Lane::Secondary, "codex", &off, false, now());
        assert_eq!(r.meta_text, None);
    }

    #[test]
    fn markers_follow_settings() {
        let weekly = w(30.0, WEEK_MINUTES, None);
        let d = Display {
            work_days: Some(5),
            show_as_used: true,
            ..Display::default()
        };
        let r = row(
            "Weekly",
            &weekly,
            Lane::Secondary,
            "codex",
            &d,
            false,
            now(),
        );
        assert_eq!(percents(&r), vec![20.0, 40.0, 60.0, 70.0, 80.0, 90.0]);
        assert_eq!(r.percent_text.as_deref(), Some("30% used"));
        assert!(r.markers[0].workday && !r.markers[3].workday);
        // Primary lane: no workday ticks; Off provider: no warnings.
        let off = Display {
            provider_thresholds: vec![("codex".into(), "session", None)],
            ..d.clone()
        };
        let r = row(
            "Session",
            &w(30.0, 300.0, None),
            Lane::Primary,
            "codex",
            &off,
            false,
            now(),
        );
        assert!(r.markers.is_empty());
        let hidden = Display {
            markers_visible: false,
            workday_ticks: false,
            ..d
        };
        let r = row(
            "Weekly",
            &weekly,
            Lane::Secondary,
            "codex",
            &hidden,
            false,
            now(),
        );
        assert!(r.markers.is_empty());
    }

    #[test]
    fn reset_text_matches_metric_reset_text() {
        let mut x = w(10.0, 300.0, None);
        x.resets_at = Some(now() + chrono::Duration::minutes(90));
        assert_eq!(
            reset_text(&x, true, false, now(), Language::English).as_deref(),
            Some("Resets in 1h 30m")
        );
        x.regenerates = true;
        assert_eq!(
            reset_text(&x, true, false, now(), Language::English).as_deref(),
            Some("Regenerates in 1h 30m")
        );
        x.resets_at = Some(now());
        assert_eq!(
            reset_text(&x, true, false, now(), Language::English).as_deref(),
            Some("Regenerates now")
        );
        x.regenerates = false;
        assert_eq!(
            reset_text(&x, true, false, now(), Language::English).as_deref(),
            Some("Resets now")
        );
        assert!(
            reset_text(&x, false, false, now(), Language::English)
                .unwrap()
                .starts_with("Resets ")
        );
    }

    /// Every text the panel builds for a row, plus the card's "updated" line.
    fn panel_texts(lang: Language) -> Vec<String> {
        let pace = |stage: &str, will_last: bool, eta: Option<f64>| Pace {
            stage: stage.into(),
            delta: 12.0,
            expected: 40.0,
            actual: 52.0,
            eta,
            will_last,
            reset_window: false,
        };
        let show = |label: &str, w: &RateWindow, lane, d: &Display| {
            let r = row(label, w, lane, "codex", d, false, now());
            let info = match r.kind {
                RowKind::Info { primary, secondary } => vec![Some(primary), secondary],
                _ => Vec::new(),
            };
            let mut texts = vec![Some(r.label), r.percent_text, r.reset_text, r.detail_text];
            texts.extend(info);
            let meta = r.meta_text.unwrap_or_default();
            let mut texts: Vec<String> = texts.into_iter().flatten().collect();
            texts.extend(meta.split(" · ").map(String::from));
            texts
        };
        let at = |minutes| Some(now() + chrono::Duration::minutes(minutes));
        let clock = Display {
            lang,
            show_as_used: true,
            reset_relative: false,
            ..Display::default()
        };
        let d = Display {
            lang,
            ..Display::default()
        };
        let mut texts = Vec::new();
        let paces = [
            pace("ahead", false, Some(4800.0)),
            pace("behind", true, None),
            pace("on_track", false, Some(0.0)),
        ];
        for (pace, minutes) in paces.into_iter().zip([90, 60 * 26, 1440 * 3]) {
            let mut x = w(52.0, 300.0, Some(pace));
            x.resets_at = at(minutes);
            x.daily_target = Some(DailyTarget {
                amount: 1234.5,
                unit: "credits".into(),
            });
            texts.extend(show("Session", &x, Lane::Primary, &d));
            x.minutes = Some(WEEK_MINUTES);
            texts.extend(show("Weekly", &x, Lane::Secondary, &clock));
            x.regenerates = true;
            texts.extend(show("Model-specific", &x, Lane::Tertiary, &d));
        }
        let mut x = w(10.0, 300.0, None);
        texts.extend(show("Secondary", &x, Lane::Secondary, &d));
        x.description_is_detail = true;
        x.reset = Some("5 of 50 credits".into());
        texts.extend(show("Tertiary", &x, Lane::Tertiary, &d));
        x.informational = true;
        x.resets_at = at(5);
        texts.extend(show("Credits", &x, Lane::Extra, &d));
        for age in [0.0, 60.0, 180.0, 7200.0, 86400.0 * 5.0] {
            texts.push(relative_updated(Some(0.0), age, lang));
        }
        texts.push(relative_updated(None, 0.0, lang));
        texts.retain(|text| !text.is_empty());
        texts
    }

    #[test]
    fn no_panel_text_stays_english_in_another_language() {
        let english = panel_texts(Language::English);
        for lang in Language::all() {
            if *lang == Language::English {
                continue;
            }
            let texts = panel_texts(*lang);
            assert_eq!(texts.len(), english.len(), "{lang:?}");
            for (text, english) in texts.iter().zip(&english) {
                assert_ne!(text, english, "{lang:?}");
                assert!(!text.contains("{}"), "{lang:?}: {text}");
            }
        }
    }

    #[test]
    fn a_chinese_row_reads_as_chinese() {
        let mut x = w(26.0, 300.0, None);
        x.resets_at = Some(now() + chrono::Duration::minutes(90));
        let d = Display {
            lang: Language::Chinese,
            ..Display::default()
        };
        let r = row("Session", &x, Lane::Primary, "codex", &d, false, now());
        assert_eq!(r.label, "5 小时");
        assert_eq!(r.percent_text.as_deref(), Some("74% 剩余"));
        assert_eq!(r.reset_text.as_deref(), Some("1 小时 30 分钟后重置"));
    }

    #[test]
    fn reset_text_combines_countdown_and_clock_for_the_menu() {
        let mut x = w(10.0, 300.0, None);
        let target = now() + chrono::Duration::minutes(120);
        x.resets_at = Some(target);
        let expected = format!(
            "Resets in 2h ({})",
            absolute_reset(target, now(), Language::English)
        );
        assert_eq!(
            reset_text(&x, true, true, now(), Language::English).as_deref(),
            Some(expected.as_str())
        );
        // A passed reset shows only the due-now wording.
        x.resets_at = Some(now());
        assert_eq!(
            reset_text(&x, true, true, now(), Language::English).as_deref(),
            Some("Resets now")
        );
        // No resetsAt keeps the provided description.
        x.resets_at = None;
        assert_eq!(
            reset_text(&x, true, true, now(), Language::English).as_deref(),
            Some("Resets in 2h 10m")
        );
        x.reset = None;
        assert_eq!(reset_text(&x, true, true, now(), Language::English), None);
    }

    #[test]
    fn absolute_reset_uses_weekdays_two_to_six_days_ahead() {
        use chrono::{Datelike, Days, TimeZone, Weekday};
        let absolute_reset = |target, now| super::absolute_reset(target, now, Language::English);
        let now = chrono::DateTime::from_timestamp(1_797_465_600, 0).unwrap();
        let today = now.with_timezone(&chrono::Local).date_naive();
        let at_date = |date: chrono::NaiveDate, hour: u32, minute: u32, second: u32| {
            chrono::Local
                .from_local_datetime(&date.and_hms_opt(hour, minute, second).unwrap())
                .earliest()
                .unwrap()
                .with_timezone(&chrono::Utc)
        };
        let weekday = |date: chrono::NaiveDate| match date.weekday() {
            Weekday::Mon => "Mon",
            Weekday::Tue => "Tue",
            Weekday::Wed => "Wed",
            Weekday::Thu => "Thu",
            Weekday::Fri => "Fri",
            Weekday::Sat => "Sat",
            Weekday::Sun => "Sun",
        };

        let two_days_date = today + Days::new(2);
        assert_eq!(
            absolute_reset(at_date(two_days_date, 9, 0, 0), now),
            format!("{} 9:00 AM", weekday(two_days_date))
        );
        let six_days_date = today + Days::new(6);
        assert_eq!(
            absolute_reset(at_date(six_days_date, 23, 59, 59), now),
            format!("{} 11:59 PM", weekday(six_days_date))
        );
        let yesterday = at_date(today - Days::new(1), 9, 0, 0);
        assert_eq!(
            absolute_reset(yesterday, now),
            yesterday
                .with_timezone(&chrono::Local)
                .format("%b %-d, 9:00 AM")
                .to_string()
        );
        let seven_days = at_date(today + Days::new(7), 9, 0, 0);
        assert_eq!(
            absolute_reset(seven_days, now),
            seven_days
                .with_timezone(&chrono::Local)
                .format("%b %-d, 9:00 AM")
                .to_string()
        );
        let now_local = now.with_timezone(&chrono::Local);
        assert_eq!(
            absolute_reset(now, now),
            now_local.format("%-I:%M %p").to_string()
        );
        assert_eq!(
            absolute_reset(at_date(today + Days::new(1), 9, 0, 0), now),
            "tomorrow, 9:00 AM"
        );
    }
}

#[cfg(test)]
mod detail_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn detail_parses_seed_fields() {
        let v = json!({
            "providerId": "codex",
            "authType": "oauth",
            "accountOrganization": "Acme",
            "inventory": [{"title": "reset-credit", "availableCount": 2, "nextExpiresAt": "2026-12-19T00:00:00+00:00"}],
            "displayDetails": [{"sectionTitle": "Details", "title": "Requests", "value": "120", "secondaryValue": "of 500", "progress": {"used": 120, "total": 500}}],
            "subscription": {"renewsAt": "2027-01-01T00:00:00+00:00", "renewsAtIsDateOnly": true},
            "cost": {"limit": 100, "resetsAt": "2026-12-01T00:00:00+00:00"},
            "sessionEquivalentForecast": {"estimatedWindowsToExhaustWeekly": 6.5},
            "quotaBurndown": {"samples": [{"remainingPercent": 70}, {"remainingPercent": 65}]}
        });
        let d = detail_from_value(&v);
        assert_eq!(d.auth_type.as_deref(), Some("oauth"));
        assert_eq!(d.organization.as_deref(), Some("Acme"));
        assert_eq!(d.inventory.len(), 1);
        assert_eq!(d.inventory[0].title, "reset-credit");
        assert_eq!(d.inventory[0].available_count, 2.0);
        assert!(d.inventory[0].next_expires_at.is_some());
        assert_eq!(d.display_details[0].progress, Some((120.0, 500.0)));
        assert_eq!(
            d.display_details[0].secondary_value.as_deref(),
            Some("of 500")
        );
        assert_eq!(d.cost_limit, Some(100.0));
        assert_eq!(
            d.cost_resets_at.as_deref(),
            Some("2026-12-01T00:00:00+00:00")
        );
        assert_eq!(d.session_forecast, Some(6.5));
        assert!(
            d.subscription
                .as_ref()
                .is_some_and(|s| s.renews_at_is_date_only)
        );
    }

    #[test]
    fn detail_parses_chart_points() {
        let v = json!({
            "providerId": "ollama",
            "displayDetails": [
                {
                    "title": "Daily requests (UTC)",
                    "value": "2",
                    "chart": {"points": [
                        {"label": "2026-12-20", "value": 3},
                        {"label": "2026-12-21", "value": 5}
                    ]}
                },
                {"title": "Plain", "value": "1"}
            ]
        });
        let d = detail_from_value(&v);
        assert_eq!(
            d.display_details[0].chart,
            Some(vec![
                DisplayChartPoint {
                    label: "2026-12-20".to_string(),
                    value: 3
                },
                DisplayChartPoint {
                    label: "2026-12-21".to_string(),
                    value: 5
                }
            ])
        );
        assert_eq!(d.display_details[1].chart, None);
    }

    #[test]
    fn session_estimate_rounds_and_picks_unit() {
        assert_eq!(session_estimate(3.04), Some(("3".to_string(), false)));
        assert_eq!(session_estimate(1.0), Some(("1".to_string(), true)));
        assert_eq!(session_estimate(0.6), Some(("0.6".to_string(), true)));
        assert_eq!(session_estimate(0.0), Some(("0".to_string(), false)));
        assert_eq!(session_estimate(f64::NAN), None);
    }

    #[test]
    fn expiry_buckets_match_tauri_thresholds() {
        let now = 1_000_000.0;
        assert_eq!(expiry(now - 5.0, now), Expiry::DueNow);
        assert_eq!(expiry(now + 45.0 * 60.0, now), Expiry::Minutes(45));
        assert_eq!(expiry(now + 90.0 * 60.0, now), Expiry::HoursMinutes(1, 30));
        assert_eq!(expiry(now + 26.0 * 3600.0, now), Expiry::DaysHours(1, 2));
    }

    #[test]
    fn plan_dates_format_en_and_claude_only() {
        assert_eq!(
            format_plan_date_en("2027-01-01T00:00:00+00:00", true).as_deref(),
            Some("Jan 1, 2027")
        );
        assert_eq!(
            format_plan_date_en("2026-12-31", true).as_deref(),
            Some("Dec 31, 2026")
        );
        assert_eq!(format_plan_date_en("not a date", true), None);
        let expires = PlanDates {
            expires_at: Some("2027-03-05".into()),
            expires_at_is_date_only: true,
            ..Default::default()
        };
        assert_eq!(claude_plan_note("codex", Some(&expires)), None);
        assert_eq!(
            claude_plan_note("claude", Some(&expires)),
            Some(PlanNote::Expires("Mar 5, 2027".into()))
        );
        let renews = PlanDates {
            renews_at: Some("2027-01-01".into()),
            renews_at_is_date_only: true,
            ..expires.clone()
        };
        assert_eq!(
            claude_plan_note("claude", Some(&renews)),
            Some(PlanNote::Renews("Jan 1, 2027".into()))
        );
    }
}

#[cfg(test)]
mod codex_lane_tests {
    use super::*;

    #[test]
    fn a_late_older_round_keeps_the_newer_lanes() {
        let lane = |needs_auth| LaneState {
            needs_auth,
            snapshot: None,
        };
        let (older, newer) = (next_codex_lane_round(), next_codex_lane_round());
        assert!(older < newer);
        let mut lanes = CodexLanes::default();
        lanes.replace(newer, vec![("new".into(), lane(false))]);
        lanes.replace(older, vec![("old".into(), lane(true))]);
        assert!(lanes.lanes.contains_key("new"));
        assert!(!lanes.lanes.contains_key("old"));
        lanes.replace(next_codex_lane_round(), Vec::new());
        assert!(lanes.lanes.is_empty());
    }

    #[test]
    fn lane_outcome_keeps_last_good_snapshot_unless_fetched() {
        let fetched = next_lane_state(None, LaneOutcome::Fetched(7u32));
        assert_eq!(
            fetched,
            LaneState {
                needs_auth: false,
                snapshot: Some(7)
            }
        );
        let rejected = next_lane_state(Some(fetched), LaneOutcome::NeedsSignIn);
        assert_eq!(
            rejected,
            LaneState {
                needs_auth: true,
                snapshot: Some(7)
            }
        );
        let skipped = next_lane_state(Some(rejected.clone()), LaneOutcome::Skipped);
        assert_eq!(skipped, rejected);
        let failed = next_lane_state(Some(skipped), LaneOutcome::Failed);
        assert_eq!(
            failed,
            LaneState {
                needs_auth: false,
                snapshot: Some(7)
            }
        );
        let recovered = next_lane_state(Some(failed), LaneOutcome::Fetched(9u32));
        assert_eq!(
            recovered,
            LaneState {
                needs_auth: false,
                snapshot: Some(9)
            }
        );
        assert_eq!(
            next_lane_state::<u32>(None, LaneOutcome::NeedsSignIn),
            LaneState {
                needs_auth: true,
                snapshot: None
            }
        );
        assert_eq!(
            next_lane_state::<u32>(None, LaneOutcome::Skipped),
            LaneState {
                needs_auth: false,
                snapshot: None
            }
        );
    }
}

#[cfg(test)]
mod live_detail_tests {
    use super::*;

    #[test]
    fn live_burndown_merges_into_provider_detail() {
        let _guard = crate::view_tests::save_lock();
        let id = "r4-live-merge-test";
        let start = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
            .expect("valid timestamp")
            .with_timezone(&chrono::Utc);
        let sample = |remaining_percent| codexbar::core::QuotaBurndownSample {
            captured_at: start,
            remaining_percent,
        };
        let model = codexbar::core::QuotaBurndownModel {
            start,
            reset: start + chrono::Duration::seconds(18_000),
            samples: vec![sample(80.0)],
            ideal: [sample(100.0), sample(0.0)],
        };
        set_live_details(vec![(
            id.to_string(),
            LiveDetail {
                burndown: Some(QuotaBurndown { model }),
                open_ai_api_usage: None,
                display_details: Vec::new(),
            },
        )]);
        let detail = provider_detail(id).expect("live detail is present");
        let burndown = detail.burndown.expect("burndown is merged");
        assert_eq!(burndown.model.samples.len(), 1);
        assert!(detail.subscription.is_none());
        set_live_details(Vec::new());
        assert!(provider_detail(id).is_none());
    }

    #[test]
    fn live_display_details_merge_into_provider_detail() {
        let _guard = crate::view_tests::save_lock();
        let id = "r4-live-display-details-test";
        set_live_details(vec![(
            id.to_string(),
            LiveDetail {
                display_details: vec![DisplayDetail {
                    section_title: Some("Section".into()),
                    title: "Live detail".into(),
                    value: Some("42".into()),
                    secondary_value: None,
                    progress: Some((1.0, 2.0)),
                    chart: None,
                    hides_at: None,
                }],
                ..Default::default()
            },
        )]);
        let detail = provider_detail(id).expect("live detail is present");
        assert_eq!(detail.display_details.len(), 1);
        assert_eq!(detail.display_details[0].title, "Live detail");
        assert_eq!(
            detail.display_details[0].section_title.as_deref(),
            Some("Section")
        );
        set_live_details(Vec::new());
    }

    #[test]
    fn spend_lower_bound_follows_partial_scan_rows() {
        let flagged = load_spend_from(
            r#"{"period":"30d","rows":[{"periodCost":1.5,"periodTokensLowerBound":true},{"periodCost":null}]}"#,
        )
        .expect("spend parses");
        assert!(flagged.lower_bound);
        assert_eq!(flagged.included, 1);
        assert_eq!(flagged.considered, 2);

        let unflagged = load_spend_from(
            r#"{"period":"30d","rows":[{"periodCost":1.5,"periodTokensLowerBound":false},{"periodCost":2.0}]}"#,
        )
        .expect("spend parses");
        assert!(!unflagged.lower_bound);

        let flag_without_cost = load_spend_from(
            r#"{"period":"30d","rows":[{"periodCost":null,"periodTokensLowerBound":true}]}"#,
        )
        .expect("spend parses");
        assert!(!flag_without_cost.lower_bound);
    }
}
