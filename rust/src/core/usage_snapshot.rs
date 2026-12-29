//! Usage snapshot model - represents a point-in-time usage state for a provider

use chrono::{DateTime, Utc};
use serde::{Deserialize, Deserializer, Serialize};

use super::LastGoodOwner;
use super::ProviderDisplayDetail;
use super::RateWindow;
use crate::spend_contract::CostProvenance;
/// Subscription dates explicitly reported by an authenticated provider
/// dashboard or subscription endpoint.
///
/// These values are deliberately independent from quota-window reset times:
/// a reset is not evidence of a subscription boundary, and a missing date is
/// kept missing rather than inferred.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionMetadata {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub starts_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub expires_at: Option<DateTime<Utc>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub renews_at: Option<DateTime<Utc>>,
    /// The provider sent a calendar date (`YYYY-MM-DD`) for `renews_at`,
    /// stored as UTC midnight; display it in UTC so it stays on that day.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub renews_at_is_date_only: bool,
    /// Calendar-date precision for `expires_at`, as for `renews_at`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub expires_at_is_date_only: bool,
}

impl SubscriptionMetadata {
    pub const fn new(
        starts_at: Option<DateTime<Utc>>,
        expires_at: Option<DateTime<Utc>>,
        renews_at: Option<DateTime<Utc>>,
    ) -> Self {
        Self {
            starts_at,
            expires_at,
            renews_at,
            renews_at_is_date_only: false,
            expires_at_is_date_only: false,
        }
    }

    /// Mark which of the dates carry calendar-day precision only.
    #[must_use]
    pub const fn with_date_only(mut self, renews_at: bool, expires_at: bool) -> Self {
        self.renews_at_is_date_only = renews_at;
        self.expires_at_is_date_only = expires_at;
        self
    }

    pub const fn is_empty(&self) -> bool {
        self.starts_at.is_none() && self.expires_at.is_none() && self.renews_at.is_none()
    }
}

/// Provider-specific operational data reported by a Wayfinder gateway.
///
/// Serialized as camelCase because the frontend bridge (`WayfinderUsageSnapshot`
/// in `bridge.ts`) reads it that way.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct WayfinderUsageSnapshot {
    pub gateway_status: String,
    pub offline: bool,
    pub dry_run: bool,
    pub missing_keys: Vec<String>,
    pub model_count: usize,
    pub models: Vec<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub requests: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub estimated_requests: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tokens: u64,
    pub realized: f64,
    pub baseline: f64,
    pub saved: f64,
    pub saved_percent: f64,
    pub period_days: u32,
    pub unit: String,
    pub priced: bool,
    pub routes: Vec<WayfinderRouteSummary>,
    /// Mean router decision latency from `/metrics`, in milliseconds. `None`
    /// when the gateway exposes no latency histogram or has routed nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub avg_decision_ms: Option<f64>,
}

/// Per-route savings data reported by Wayfinder.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct WayfinderRouteSummary {
    pub name: String,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub requests: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tokens: u64,
    pub realized: f64,
    pub baseline: f64,
    pub saved: f64,
}

/// Per-UTC-day OpenAI Admin API usage behind the daily usage chart (upstream 0.66.0
/// `openAIAPIUsage`). It carries only what the two Admin endpoints report and stays
/// provider-siloed: it is never persisted and never mixed into quota math.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiApiUsageHistory {
    /// Length of the requested window in days (1-365).
    pub history_days: u32,
    /// Project the Admin queries were scoped to, when one is configured.
    pub project_id: Option<String>,
    /// One bucket per UTC day in the window, ascending by `start_time`. A day with no
    /// usage is a zero bucket once the fetch that produced the history has data.
    pub daily: Vec<OpenAiApiDailyUsage>,
}

/// One UTC-day bucket. `input_tokens` and `output_tokens` include audio tokens and
/// `cached_input_tokens` is a subset of input, so
/// `total_tokens == input_tokens + output_tokens` (cached is never added on top).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiApiDailyUsage {
    /// Bucket start, epoch seconds.
    pub start_time: i64,
    /// Bucket end, epoch seconds (always after `start_time`).
    pub end_time: i64,
    pub cost_usd: f64,
    pub requests: u64,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
    /// Descending by cost, then name.
    pub line_items: Vec<OpenAiApiLineItemCost>,
    /// Descending by total tokens, then name.
    pub models: Vec<OpenAiApiModelUsage>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiApiLineItemCost {
    pub name: String,
    pub cost_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiApiModelUsage {
    pub name: String,
    pub requests: u64,
    pub input_tokens: u64,
    pub cached_input_tokens: u64,
    pub output_tokens: u64,
    pub total_tokens: u64,
}

/// A labeled extra usage window surfaced by provider APIs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NamedRateWindow {
    pub id: String,
    pub title: String,
    pub window: RateWindow,
    /// Whether the provider explicitly reported usage for this lane.
    /// In-memory presentation metadata only; external snapshot JSON stays stable.
    #[serde(default = "named_rate_window_usage_known_default", skip_serializing)]
    pub usage_known: bool,
    /// Whether this lane is a fallback that only fills in when the provider
    /// reports no real (non-informational) core quota window. In-memory
    /// selection metadata only; external snapshot JSON stays stable.
    #[serde(default = "named_rate_window_fallback_lane_default", skip_serializing)]
    pub fallback_lane: bool,
    /// Tray-icon lane this window stands in for when the snapshot has no real
    /// core window in that lane. The snapshot's own lanes stay unchanged.
    /// In-memory selection metadata only; external snapshot JSON stays stable.
    #[serde(default, skip_serializing)]
    pub icon_fallback: Option<IconLane>,
}

/// Core lane of the tray icon that a provider-declared extra window may fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub enum IconLane {
    Primary,
    Secondary,
}

/// One display-only item of provider-issued discrete inventory.
///
/// This is deliberately separate from [`RateWindow`]: inventory does not
/// represent a percentage quota and must not participate in quota arithmetic,
/// tray metric selection, pace, notifications, or auto-resume decisions.
/// Provider-specific redemption identifiers stay private to the provider
/// parser and never enter this type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderInventoryItem {
    pub id: String,
    pub title: String,
    pub available_count: u32,
    pub next_expires_at: Option<DateTime<Utc>>,
}

/// Latest reset-credit inventory observation, kept for monitoring exports.
///
/// Unlike [`ProviderInventoryItem`] this is never rendered: a provider that
/// already shows reset credits in its own rows must not gain a second row,
/// and an exhausted inventory (`available_count == 0`) stays distinct from
/// no observation at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetCreditsObservation {
    pub available_count: u32,
    /// Soonest expiry among the available credits.
    pub next_expires_at: Option<DateTime<Utc>>,
    /// Available credits, for expiry notices. Transient like the rest of this struct.
    pub credits: Vec<ObservedResetCredit>,
}

/// One available reset credit, as far as expiry notices need it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObservedResetCredit {
    /// Provider credit id. `None` when the provider sent none; such credits never notify.
    pub id: Option<String>,
    pub expires_at: Option<DateTime<Utc>>,
}

/// The weekly quota lane fields the upcoming-reset notifier reads, computed
/// by the provider from its own fetch. Transient like
/// [`ProviderFetchResult::reset_credits`]: it never serializes and never
/// crosses the frontend bridge.
#[derive(Debug, Clone, Copy)]
pub struct UpcomingResetWeekly {
    pub window_minutes: Option<u32>,
    pub resets_at: Option<DateTime<Utc>>,
    /// Percent of the weekly quota still unused; `0` or non-finite is silent.
    pub remaining_percent: f64,
}

/// 登录凭据中明确记录的订阅周期，仅用于监控降级，不代表实时续费或取消状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CredentialSubscriptionPeriod {
    pub starts_at: Option<DateTime<Utc>>,
    pub ends_at: Option<DateTime<Utc>>,
    /// JWT iat 仅用于标记记录时间，绝不作为订阅周期边界。
    pub recorded_at: Option<DateTime<Utc>>,
}

fn named_rate_window_usage_known_default() -> bool {
    true
}

fn named_rate_window_fallback_lane_default() -> bool {
    false
}

impl NamedRateWindow {
    pub fn new(id: impl Into<String>, title: impl Into<String>, window: RateWindow) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            window,
            usage_known: true,
            fallback_lane: false,
            icon_fallback: None,
        }
    }

    pub fn with_icon_fallback(mut self, lane: IconLane) -> Self {
        self.icon_fallback = Some(lane);
        self
    }

    pub fn with_usage_known(mut self, usage_known: bool) -> Self {
        self.usage_known = usage_known;
        self
    }

    pub fn with_fallback_lane(mut self, fallback_lane: bool) -> Self {
        self.fallback_lane = fallback_lane;
        self
    }
}

/// Raw plan id a provider reported, with where it came from. Provenance only:
/// display plan labels stay in `login_method` and nothing is derived from this.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderPlanObservation {
    /// Trimmed provider plan id, such as `pro` or `team`.
    pub raw_plan: String,
    pub source: PlanSource,
    pub observed_at: DateTime<Utc>,
}

/// Where a [`ProviderPlanObservation`] came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanSource {
    /// The usage endpoint response (`plan_type`).
    UsageResponse,
    /// The OAuth id_token `chatgpt_plan_type` claim.
    OauthClaims,
    /// The PAT whoami response (`plan_type`).
    PatWhoami,
    /// A local app-server RPC. No Windows producer exists yet.
    LocalRpc,
}

impl PlanSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UsageResponse => "usage_response",
            Self::OauthClaims => "oauth_claims",
            Self::PatWhoami => "pat_whoami",
            Self::LocalRpc => "local_rpc",
        }
    }
}

impl ProviderPlanObservation {
    /// Records a raw plan id, or `None` when it is missing or blank.
    pub fn new(
        raw_plan: Option<&str>,
        source: PlanSource,
        observed_at: DateTime<Utc>,
    ) -> Option<Self> {
        let trimmed = raw_plan?.trim();
        if trimmed.is_empty() {
            return None;
        }
        Some(Self {
            raw_plan: trimmed.to_string(),
            source,
            observed_at,
        })
    }
}

/// Reads a plan observation leniently: an unknown source or malformed value
/// decodes to `None` instead of discarding the whole snapshot.
fn lenient_plan_observation<'de, D>(
    deserializer: D,
) -> Result<Option<ProviderPlanObservation>, D::Error>
where
    D: Deserializer<'de>,
{
    let value = Option::<serde_json::Value>::deserialize(deserializer)?;
    Ok(value.and_then(|value| serde_json::from_value(value).ok()))
}

/// A snapshot of usage data for a provider at a point in time
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UsageSnapshot {
    /// Primary rate window (usually session-based, e.g., 5-hour for Claude)
    pub primary: RateWindow,

    /// Provider-resolved label for the primary rate window when the stable
    /// provider metadata label is not specific enough for this snapshot.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_label: Option<String>,

    /// Secondary rate window (usually weekly/monthly)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secondary: Option<RateWindow>,

    /// Provider-resolved label for the secondary rate window when metadata
    /// describes a model family rather than this snapshot's cadence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secondary_label: Option<String>,

    /// Locale key for the secondary label, when the provider names its lane
    /// with an app string rather than a raw window label. Surfaces that
    /// localize at render time show this key instead of `secondary_label`.
    #[serde(skip)]
    pub secondary_label_key: Option<crate::locale::LocaleKey>,

    /// Model-specific rate window (e.g., Opus quota for Claude)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_specific: Option<RateWindow>,

    /// Whether `model_specific` came from Codex's explicit code-review lane.
    /// Internal-only metadata keeps generic positional fallbacks out of metrics.
    #[serde(skip)]
    pub(crate) model_specific_is_code_review: bool,

    /// Tertiary rate window (e.g., 30-day quota for Infini)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tertiary: Option<RateWindow>,

    /// Additional labeled windows that do not fit the primary/secondary/model slots.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extra_rate_windows: Vec<NamedRateWindow>,

    /// Antigravity quota-family windows, including the ones promoted to
    /// primary/secondary. Hook lane selection reads this list; display readers
    /// keep using `extra_rate_windows`, which excludes the promoted windows.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub quota_family_windows: Vec<NamedRateWindow>,

    /// When this snapshot was captured
    pub updated_at: DateTime<Utc>,

    /// Account email if available
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_email: Option<String>,

    /// Account organization if available
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account_organization: Option<String>,

    /// Login method/plan info (e.g., "Claude Pro", "Claude Max")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_method: Option<String>,

    /// Raw plan id and its source, for usage_updated hook provenance. Not shown in the UI.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_plan_observation"
    )]
    pub plan_observation: Option<ProviderPlanObservation>,

    /// Subscription dates explicitly reported by the provider's authenticated
    /// dashboard/API. These are not derived from quota reset windows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription: Option<SubscriptionMetadata>,

    /// 提供方显式准备的临时观测，不进入持久化或桌面桥接。
    #[serde(skip)]
    pub subscription_observation: Option<super::SubscriptionObservation>,
}

impl UsageSnapshot {
    /// Create a new usage snapshot with just primary window
    pub fn new(primary: RateWindow) -> Self {
        Self {
            primary,
            primary_label: None,
            secondary: None,
            secondary_label: None,
            secondary_label_key: None,
            model_specific: None,
            model_specific_is_code_review: false,
            tertiary: None,
            extra_rate_windows: Vec::new(),
            quota_family_windows: Vec::new(),
            updated_at: Utc::now(),
            account_email: None,
            account_organization: None,
            login_method: None,
            plan_observation: None,
            subscription: None,
            subscription_observation: None,
        }
    }

    /// Builder pattern: override the primary window label for this snapshot.
    pub fn with_primary_label(mut self, label: impl Into<String>) -> Self {
        self.primary_label = Some(label.into());
        self
    }

    /// Builder pattern: set secondary window
    pub fn with_secondary(mut self, secondary: RateWindow) -> Self {
        self.secondary = Some(secondary);
        self
    }

    /// Builder pattern: override the secondary window label for this snapshot.
    pub fn with_secondary_label(mut self, label: impl Into<String>) -> Self {
        self.secondary_label = Some(label.into());
        self
    }

    /// Builder pattern: name the secondary window with a locale key.
    pub fn with_secondary_label_key(mut self, key: crate::locale::LocaleKey) -> Self {
        self.secondary_label_key = Some(key);
        self
    }

    /// Builder pattern: set model-specific window
    pub fn with_model_specific(mut self, model_specific: RateWindow) -> Self {
        self.model_specific = Some(model_specific);
        self.model_specific_is_code_review = false;
        self
    }

    /// Mark a Codex window that came from the explicit `code_review_window` field.
    pub fn with_code_review(mut self, code_review: RateWindow) -> Self {
        self.model_specific = Some(code_review);
        self.model_specific_is_code_review = true;
        self
    }

    pub fn code_review_window(&self) -> Option<&RateWindow> {
        self.model_specific_is_code_review
            .then_some(self.model_specific.as_ref())
            .flatten()
    }

    /// Builder pattern: set tertiary window
    pub fn with_tertiary(mut self, tertiary: RateWindow) -> Self {
        self.tertiary = Some(tertiary);
        self
    }

    /// Builder pattern: append a labeled extra rate window
    pub fn with_extra_rate_window(
        mut self,
        id: impl Into<String>,
        title: impl Into<String>,
        window: RateWindow,
    ) -> Self {
        self.extra_rate_windows
            .push(NamedRateWindow::new(id, title, window));
        self
    }

    /// Builder pattern: set account email
    pub fn with_email(mut self, email: impl Into<String>) -> Self {
        self.account_email = Some(email.into());
        self
    }

    /// Builder pattern: set organization
    pub fn with_organization(mut self, org: impl Into<String>) -> Self {
        self.account_organization = Some(org.into());
        self
    }

    /// Builder pattern: set login method
    pub fn with_login_method(mut self, method: impl Into<String>) -> Self {
        self.login_method = Some(method.into());
        self
    }

    /// Attach an explicitly observed subscription payload. Passing `None`
    /// clears a previously attached payload when the provider has positively
    /// reported that no subscription dates are available.
    pub fn with_subscription(mut self, subscription: Option<SubscriptionMetadata>) -> Self {
        self.subscription = subscription;
        self
    }
}

#[cfg(test)]
mod internal_projection_tests {
    use super::*;

    #[test]
    fn code_review_source_marker_is_not_serialized() {
        let snapshot =
            UsageSnapshot::new(RateWindow::new(10.0)).with_code_review(RateWindow::new(20.0));
        let json = serde_json::to_value(snapshot).expect("usage snapshot JSON");

        assert!(json.get("model_specific_is_code_review").is_none());
        assert!(json.get("modelSpecificIsCodeReview").is_none());
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
pub struct CostDailyPoint {
    pub day: String,
    pub amount: f64,
}

/// Cost/credits snapshot for providers that support it
#[derive(Debug, Clone, Serialize, Deserialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
pub struct CostSnapshot {
    /// Amount used in the current period
    pub used: f64,

    /// Limit for the current period (if any)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub limit: Option<f64>,

    /// Currency code (e.g., "USD")
    pub currency_code: String,

    /// Optional currency symbol (e.g. "€", "$", "¥"). When present,
    /// surfaces carry it to the UI for localized currency rendering instead
    /// of deriving the symbol from the code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub currency_symbol: Option<String>,

    /// Period description (e.g., "Monthly", "Daily")
    pub period: String,

    /// When the period resets
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub resets_at: Option<DateTime<Utc>>,

    /// When this snapshot was captured
    #[cfg_attr(feature = "ts", ts(as = "String"))]
    pub updated_at: DateTime<Utc>,

    /// Remaining prepaid balance (currency units), separate from used/limit spend.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub balance: Option<f64>,

    /// When the prepaid balance was successfully observed. This is independent
    /// from `updated_at`, which belongs to the usage/limit observation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(as = "Option<String>", optional))]
    pub balance_updated_at: Option<DateTime<Utc>>,

    /// Provider account that owns this cost observation, when the provider
    /// exposes a stable account identifier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(optional))]
    pub account_id: Option<String>,

    /// Exact daily spend points when the provider supplies them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub daily: Vec<CostDailyPoint>,

    /// Provider-owned presentation hint for spend that is itself a primary
    /// usage signal and must remain visible when optional local summaries are hidden.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub always_visible: bool,

    /// Input-plus-output token total for the same reporting window as `used`,
    /// when the provider supplies one. Text rendering only: it is not part of
    /// the serialized cost payload, which keeps the ordinary usage JSON contract.
    #[serde(skip)]
    pub history_tokens: Option<u64>,

    /// How the `used` figure was produced, when the provider states it. Text
    /// rendering only; not serialized.
    #[serde(skip)]
    pub provenance: Option<CostProvenance>,

    /// Provider-owned title for the card's cost block (upstream
    /// `ProviderCostMenuCardStyle`, for example ClawRouter's "Monthly budget").
    /// `None` keeps the shared title. Presentation only; not serialized.
    #[serde(skip)]
    pub card_title_key: Option<crate::locale::LocaleKey>,

    /// Provider-owned presentation hint: the primary meter already shows this
    /// cap, so the card keeps the spend and balance as a caption without a
    /// second bar. Presentation only; not serialized.
    #[serde(skip)]
    pub folded_into_primary: bool,

    /// Provider-owned presentation hint (upstream `.payAsYouGoSpend`): the
    /// card shows the period spend and the prepaid balance as plain lines,
    /// with no bar even when a limit is set. Presentation only; not serialized.
    #[serde(skip)]
    pub pay_as_you_go: bool,

    /// Provider-owned presentation hint: `balance` is exported data (the
    /// JSON `cost.balance`) that the card does not draw, as with upstream's
    /// generic cost style. Presentation only; not serialized.
    #[serde(skip)]
    pub balance_off_card: bool,

    /// Provider-owned text hint (upstream's per-provider descriptor switch that
    /// turns off the generic cost line): the CLI text output prints no `Cost:`
    /// line for this snapshot, because the provider reports the amount another
    /// way. Text rendering only; not serialized.
    #[serde(skip)]
    pub hides_cli_cost_line: bool,
}

impl CostSnapshot {
    /// Create a new cost snapshot
    pub fn new(used: f64, currency_code: impl Into<String>, period: impl Into<String>) -> Self {
        Self {
            used: finite_amount(used).unwrap_or(0.0),
            limit: None,
            currency_code: currency_code.into(),
            currency_symbol: None,
            period: period.into(),
            resets_at: None,
            updated_at: Utc::now(),
            balance: None,
            balance_updated_at: None,
            account_id: None,
            daily: Vec::new(),
            always_visible: false,
            history_tokens: None,
            provenance: None,
            card_title_key: None,
            folded_into_primary: false,
            pay_as_you_go: false,
            balance_off_card: false,
            hides_cli_cost_line: false,
        }
    }

    /// Builder pattern: export the balance as data only, off the card.
    pub fn balance_off_card(mut self) -> Self {
        self.balance_off_card = true;
        self
    }

    /// Builder pattern: the CLI text output omits this cost's `Cost:` line.
    pub fn without_cli_cost_line(mut self) -> Self {
        self.hides_cli_cost_line = true;
        self
    }

    /// This cost as the card reads it: a balance the provider keeps off the
    /// card is dropped, so the card draws no balance line for it.
    pub fn for_card(&self) -> Self {
        let mut card = self.clone();
        if card.balance_off_card {
            card.balance = None;
            card.balance_updated_at = None;
        }
        card
    }

    /// Builder pattern: present this cost as pay-as-you-go spend plus balance.
    pub fn pay_as_you_go(mut self) -> Self {
        self.pay_as_you_go = true;
        self
    }

    /// Builder pattern: the provider's own title for the card's cost block.
    pub fn with_card_title(mut self, key: crate::locale::LocaleKey) -> Self {
        self.card_title_key = Some(key);
        self
    }

    /// Builder pattern: set limit
    pub fn with_limit(mut self, limit: f64) -> Self {
        self.limit = finite_amount(limit);
        self
    }

    /// Builder pattern: set remaining prepaid balance (finite, ≥ 0 only)
    pub fn with_balance(mut self, balance: f64) -> Self {
        self.balance = finite_amount(balance);
        self.balance_updated_at = self.balance.map(|_| self.updated_at);
        self
    }

    /// Record a balance observation, including a confirmed zero or absence.
    pub fn with_balance_observation(
        mut self,
        balance: Option<f64>,
        observed_at: DateTime<Utc>,
    ) -> Self {
        self.balance = balance.and_then(finite_amount);
        self.balance_updated_at = Some(observed_at);
        self
    }

    /// Builder pattern: scope this observation to a provider account.
    pub fn with_account_id(mut self, account_id: impl Into<String>) -> Self {
        let account_id = account_id.into();
        self.account_id = (!account_id.trim().is_empty()).then_some(account_id);
        self
    }

    /// Replace only the balance observation while preserving the usage/limit
    /// age and all provider presentation metadata.
    pub fn replacing_balance(
        &self,
        balance: Option<f64>,
        balance_updated_at: Option<DateTime<Utc>>,
    ) -> Self {
        let mut replacement = self.clone();
        replacement.balance = balance.and_then(finite_amount);
        replacement.balance_updated_at = balance_updated_at;
        replacement
    }

    /// Reconcile two same-account observations whose usage cap and purchased
    /// balance may have been fetched at different times.
    pub fn reconcile(live: Option<&Self>, attached: Option<&Self>) -> Option<Self> {
        let Some(live) = live else {
            return attached.cloned();
        };
        let Some(attached) = attached else {
            return Some(live.clone());
        };
        if !live
            .currency_code
            .eq_ignore_ascii_case(&attached.currency_code)
            || (live.account_id.is_some()
                && attached.account_id.is_some()
                && live.account_id != attached.account_id)
        {
            return Some(live.clone());
        }

        let balance_date = |cost: &Self| {
            cost.balance_updated_at
                .or_else(|| cost.balance.map(|_| cost.updated_at))
        };
        let live_balance_date = balance_date(live);
        let attached_balance_date = balance_date(attached);
        let balance_source = match live_balance_date {
            Some(live_date)
                if attached_balance_date.is_none_or(|attached_date| live_date >= attached_date) =>
            {
                live
            }
            _ => attached,
        };
        let cap_source = if attached.limit.is_some_and(|limit| limit > 0.0)
            && (live.limit.unwrap_or(0.0) <= 0.0 || attached.updated_at > live.updated_at)
        {
            attached
        } else {
            live
        };
        let mut result =
            cap_source.replacing_balance(balance_source.balance, balance_date(balance_source));
        if result.account_id.is_none() {
            result.account_id = live
                .account_id
                .clone()
                .or_else(|| attached.account_id.clone());
        }
        Some(result)
    }

    pub fn with_daily(mut self, daily: Vec<CostDailyPoint>) -> Self {
        self.daily = daily;
        self
    }

    /// Keep this provider-metered spend visible even when optional local cost summaries are hidden.
    pub fn always_visible(mut self) -> Self {
        self.always_visible = true;
        self
    }

    /// Attach the provider-supplied token total for this spend window.
    pub fn with_history_tokens(mut self, tokens: u64) -> Self {
        self.history_tokens = Some(tokens);
        self
    }

    /// Record how the spend figure was produced (reported, estimated, mixed).
    pub fn with_provenance(mut self, provenance: CostProvenance) -> Self {
        self.provenance = Some(provenance);
        self
    }

    /// Builder pattern: set currency symbol for localized rendering.
    pub fn with_currency_symbol(mut self, symbol: impl Into<String>) -> Self {
        self.currency_symbol = Some(symbol.into());
        self
    }

    /// Builder pattern: set reset time
    pub fn with_resets_at(mut self, resets_at: DateTime<Utc>) -> Self {
        self.resets_at = Some(resets_at);
        self
    }

    /// Get remaining amount if limit is set
    pub fn remaining(&self) -> Option<f64> {
        self.limit.map(|l| (l - self.used).max(0.0))
    }

    /// Get usage percentage if limit is set
    pub fn used_percent(&self) -> Option<f64> {
        self.limit.map(|l| {
            if l > 0.0 {
                (self.used / l * 100.0).min(100.0)
            } else {
                100.0
            }
        })
    }

    /// Format the cost as a currency string
    pub fn format_used(&self) -> String {
        format_currency(self.used, &self.currency_code)
    }

    /// Format the limit as a currency string
    pub fn format_limit(&self) -> Option<String> {
        self.limit.map(|l| format_currency(l, &self.currency_code))
    }

    /// Format the prepaid balance as a currency string
    pub fn format_balance(&self) -> Option<String> {
        self.balance
            .map(|b| format_currency(b, &self.currency_code))
    }
}

/// Format a value as currency
///
/// The single symbol table for native code paths: tray, CLI, and any Rust
/// renderer. The web UI formats through `Intl` instead, so the two agree on
/// codes both know (USD/EUR/GBP/TRY) and stay readable elsewhere.
pub fn format_currency(value: f64, currency_code: &str) -> String {
    let value = finite_amount(value).unwrap_or(0.0);
    match currency_code.to_uppercase().as_str() {
        "USD" => format!("${:.2}", value),
        "EUR" => format!("€{:.2}", value),
        "GBP" => format!("£{:.2}", value),
        "TRY" => format!("₺{:.2}", value),
        _ => format!("{:.2} {}", value, currency_code),
    }
}

fn finite_amount(value: f64) -> Option<f64> {
    value.is_finite().then_some(value.max(0.0))
}

/// Combined fetch result containing usage and optional cost data
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderFetchResult {
    /// Usage data
    pub usage: UsageSnapshot,

    /// Cost/credits data if available
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost: Option<CostSnapshot>,

    /// Provider-specific operational data that is not quota or identity data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub wayfinder_usage: Option<WayfinderUsageSnapshot>,

    /// Per-day OpenAI Admin API history for the daily usage chart. Set only by the
    /// Admin usage path; the balance fallback has no per-day data. It is projected
    /// through the frontend bridge and intentionally excluded from core serialization.
    #[serde(skip)]
    pub open_ai_api_usage: Option<OpenAiApiUsageHistory>,

    /// Last-hour tokens-per-minute grid (OpenAI Admin API 1-minute buckets). Transient
    /// like [`Self::open_ai_api_usage`]: projected through the bridge, never serialized.
    #[serde(skip)]
    pub throughput: Option<super::ProviderThroughput>,

    /// Transient non-quota inventory for provider-specific display.
    ///
    /// The field is intentionally skipped by serde: it belongs to the current
    /// fetch and must not change persisted `ProviderFetchResult` JSON.
    #[serde(skip)]
    pub inventory: Vec<ProviderInventoryItem>,

    /// Reset-credit observation for monitoring exports (`serve` metrics).
    /// Transient like [`Self::inventory`], but never rendered and never sent
    /// across the frontend bridge.
    #[serde(skip)]
    pub reset_credits: Option<ResetCreditsObservation>,

    /// Upcoming weekly-reset observation for pre-boundary warnings. Transient
    /// like [`Self::reset_credits`]: the provider computes it from this fetch's
    /// usage lanes, and it is never rendered or bridged.
    #[serde(skip)]
    pub upcoming_reset: Option<UpcomingResetWeekly>,

    /// Transient provider-specific detail rows for display only. They are not
    /// serialized by the core result; use [`Self::display_details`] for an
    /// explicit surface projection.
    #[serde(skip)]
    pub display_details: Vec<ProviderDisplayDetail>,

    /// Label describing the data source (e.g., "oauth", "web", "cli")
    pub source_label: String,

    /// True only for a live Claude CLI fetch with usable quota windows.
    #[serde(default)]
    pub has_successful_claude_cli_quota: bool,

    /// Whether quota data is authoritative enough for pace/run-out advice.
    #[serde(default = "default_pace_authoritative")]
    pub pace_authoritative: bool,

    /// Whether the quota percentages are a local estimate rather than
    /// provider-reported meters (upstream `dataConfidence == .estimated`).
    /// Surfaces mark estimated percentages with `~`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quota_estimated: bool,

    /// Stable provider-account identity used by safety-sensitive local session
    /// actions. It never crosses the frontend bridge.
    #[serde(skip)]
    pub account_identity: Option<String>,

    /// Live session that supplied this result, used only for owner-checked
    /// last-good retention. It is in memory only and never crosses the bridge.
    #[serde(skip)]
    pub last_good_owner: Option<LastGoodOwner>,

    /// The provider served an earlier answer again. It is fine to show, but it is
    /// not a new reading, so quota history skips it.
    #[serde(skip)]
    pub reused: bool,

    /// The weekly window is a previously published value retained across this
    /// fetch, not a new reading, so quota history skips it while the session
    /// window can still be recorded.
    #[serde(skip)]
    pub weekly_reused: bool,

    /// Provider-specific workspace key for quota history attribution. In memory
    /// only; it never crosses the frontend bridge.
    #[serde(skip)]
    pub quota_history_workspace: Option<String>,
}

fn default_pace_authoritative() -> bool {
    true
}

impl ProviderFetchResult {
    /// Create a new fetch result
    pub fn new(usage: UsageSnapshot, source_label: impl Into<String>) -> Self {
        Self {
            usage,
            cost: None,
            wayfinder_usage: None,
            open_ai_api_usage: None,
            throughput: None,
            inventory: Vec::new(),
            reset_credits: None,
            upcoming_reset: None,
            display_details: Vec::new(),
            source_label: source_label.into(),
            has_successful_claude_cli_quota: false,
            pace_authoritative: true,
            quota_estimated: false,
            account_identity: None,
            last_good_owner: None,
            reused: false,
            weekly_reused: false,
            quota_history_workspace: None,
        }
    }

    /// Record which live session supplied this result.
    pub fn with_last_good_owner(mut self, owner: Option<LastGoodOwner>) -> Self {
        self.last_good_owner = owner;
        self
    }

    /// Attach the provider's stable account identity without exposing it to
    /// serialized UI payloads.
    pub fn with_account_identity(mut self, account_identity: impl Into<String>) -> Self {
        let account_identity = account_identity.into().trim().to_string();
        if !account_identity.is_empty() {
            self.account_identity = Some(account_identity);
        }
        self
    }

    /// Return the stable account identity for internal correlation checks.
    pub fn account_identity(&self) -> Option<&str> {
        self.account_identity.as_deref()
    }

    /// Attach the provider's quota-history workspace key without exposing it to
    /// serialized UI payloads. Blank values are ignored.
    pub fn with_quota_history_workspace(mut self, workspace: impl Into<String>) -> Self {
        let workspace = workspace.into().trim().to_string();
        if !workspace.is_empty() {
            self.quota_history_workspace = Some(workspace);
        }
        self
    }

    /// Return the provider's quota-history workspace key, if any.
    pub fn quota_history_workspace(&self) -> Option<&str> {
        self.quota_history_workspace.as_deref()
    }

    /// Mark this result as unsuitable for derived pace/run-out advice.
    pub fn with_non_authoritative_pace(mut self) -> Self {
        self.pace_authoritative = false;
        self
    }

    /// Mark the quota percentages as a local estimate.
    pub fn with_estimated_quota(mut self) -> Self {
        self.quota_estimated = true;
        self
    }

    /// Builder pattern: set cost
    pub fn with_cost(mut self, cost: CostSnapshot) -> Self {
        self.cost = Some(cost);
        self
    }

    /// Builder pattern: set Wayfinder operational data.
    pub fn with_wayfinder_usage(mut self, usage: WayfinderUsageSnapshot) -> Self {
        self.wayfinder_usage = Some(usage);
        self
    }

    /// Attach the per-day OpenAI Admin API history.
    pub fn with_open_ai_api_usage(mut self, history: OpenAiApiUsageHistory) -> Self {
        self.open_ai_api_usage = Some(history);
        self
    }

    /// Attach the per-minute token throughput.
    pub fn with_throughput(mut self, throughput: super::ProviderThroughput) -> Self {
        self.throughput = Some(throughput);
        self
    }

    /// Attach one display-only inventory item without exposing redemption IDs.
    pub fn with_inventory_item(mut self, item: ProviderInventoryItem) -> Self {
        self.inventory.push(item);
        self
    }

    /// Record the reset-credit observation behind monitoring exports.
    pub fn with_reset_credits(mut self, observation: ResetCreditsObservation) -> Self {
        self.reset_credits = Some(observation);
        self
    }

    /// Record the upcoming weekly-reset observation behind pre-boundary notices.
    pub fn with_upcoming_reset(mut self, weekly: UpcomingResetWeekly) -> Self {
        self.upcoming_reset = Some(weekly);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fetch_result_pace_authority_defaults_true_and_can_be_disabled() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        assert!(ProviderFetchResult::new(usage.clone(), "api").pace_authoritative);
        assert!(
            !ProviderFetchResult::new(usage, "local estimate")
                .with_non_authoritative_pace()
                .pace_authoritative
        );
    }

    #[test]
    fn fetch_result_estimate_flag_defaults_off_and_round_trips() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let exact = ProviderFetchResult::new(usage.clone(), "api");
        assert!(!exact.quota_estimated);
        assert!(
            serde_json::to_value(&exact)
                .unwrap()
                .get("quota_estimated")
                .is_none()
        );

        let estimated = ProviderFetchResult::new(usage, "local estimate").with_estimated_quota();
        let encoded = serde_json::to_value(&estimated).unwrap();
        assert_eq!(encoded["quota_estimated"], true);
        let decoded: ProviderFetchResult = serde_json::from_value(encoded).unwrap();
        assert!(decoded.quota_estimated);
    }

    #[test]
    fn fetch_result_quota_history_fields_default_trim_and_skip_serialization() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let plain = ProviderFetchResult::new(usage.clone(), "api");
        assert!(!plain.weekly_reused);
        assert!(plain.quota_history_workspace().is_none());

        assert!(
            ProviderFetchResult::new(usage.clone(), "api")
                .with_quota_history_workspace("   ")
                .quota_history_workspace()
                .is_none()
        );
        let mut result =
            ProviderFetchResult::new(usage, "api").with_quota_history_workspace("  ws-123  ");
        result.weekly_reused = true;
        assert_eq!(result.quota_history_workspace(), Some("ws-123"));

        let encoded = serde_json::to_value(&result).unwrap();
        assert!(encoded.get("weekly_reused").is_none());
        assert!(encoded.get("quota_history_workspace").is_none());

        let decoded: ProviderFetchResult = serde_json::from_value(encoded).unwrap();
        assert!(!decoded.weekly_reused);
        assert!(decoded.quota_history_workspace().is_none());
    }

    #[test]
    fn fetch_result_inventory_is_transient_and_not_serialized() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let expiry = DateTime::<Utc>::from_timestamp(1_900_000_000, 0).unwrap();
        let result =
            ProviderFetchResult::new(usage, "api").with_inventory_item(ProviderInventoryItem {
                id: "reset-credits".to_string(),
                title: "Limit Reset Credits".to_string(),
                available_count: 2,
                next_expires_at: Some(expiry),
            });

        assert_eq!(result.inventory.len(), 1);
        let encoded = serde_json::to_value(&result).unwrap();
        assert!(encoded.get("inventory").is_none());
        assert!(encoded.get("reset-credits").is_none());

        let decoded: ProviderFetchResult = serde_json::from_value(encoded).unwrap();
        assert!(decoded.inventory.is_empty());
    }

    #[test]
    fn fetch_result_reset_credits_are_transient_and_not_displayed() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let expiry = DateTime::<Utc>::from_timestamp(1_900_000_000, 0).unwrap();
        let result =
            ProviderFetchResult::new(usage, "oauth").with_reset_credits(ResetCreditsObservation {
                available_count: 0,
                next_expires_at: Some(expiry),
                credits: Vec::new(),
            });

        assert!(result.inventory.is_empty());
        assert_eq!(
            result
                .reset_credits
                .as_ref()
                .map(|credits| credits.available_count),
            Some(0)
        );
        let encoded = serde_json::to_value(&result).unwrap();
        assert!(encoded.get("reset_credits").is_none());
        assert!(encoded.get("resetCredits").is_none());

        let decoded: ProviderFetchResult = serde_json::from_value(encoded).unwrap();
        assert!(decoded.reset_credits.is_none());
    }

    #[test]
    fn openai_api_history_is_transient_and_not_serialized() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let result = ProviderFetchResult::new(usage, "admin-api").with_open_ai_api_usage(
            OpenAiApiUsageHistory {
                history_days: 30,
                project_id: Some("proj_abc".to_string()),
                daily: Vec::new(),
            },
        );

        assert!(result.open_ai_api_usage.is_some());
        let encoded = serde_json::to_value(&result).unwrap();
        assert!(encoded.get("open_ai_api_usage").is_none());

        let decoded: ProviderFetchResult = serde_json::from_value(encoded).unwrap();
        assert!(decoded.open_ai_api_usage.is_none());
    }

    #[test]
    fn throughput_is_transient_and_not_serialized() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let result = ProviderFetchResult::new(usage, "admin-api").with_throughput(
            super::super::ProviderThroughput {
                minutes: Vec::new(),
                frontier: None,
                latest_tokens_per_minute: None,
                peak_tokens_per_minute: 0,
                peak_at: None,
                five_minute_average_tokens_per_minute: 0.0,
                models: Vec::new(),
                window_minutes: 60,
                fetched_at: 1_700_000_000,
                project_id: None,
            },
        );

        assert!(result.throughput.is_some());
        let encoded = serde_json::to_value(&result).unwrap();
        assert!(encoded.get("throughput").is_none());

        let decoded: ProviderFetchResult = serde_json::from_value(encoded).unwrap();
        assert!(decoded.throughput.is_none());
    }

    #[test]
    fn display_details_reject_invalid_shapes_and_duplicate_ids() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let result = ProviderFetchResult::new(usage, "web")
            .with_display_detail(ProviderDisplayDetail::new("credits", "Credits", "12"))
            .with_display_detail(ProviderDisplayDetail::new(
                "credits",
                "Credits duplicate",
                "13",
            ))
            .with_display_detail(ProviderDisplayDetail::new("", "", ""));

        let details = result.display_details();
        assert_eq!(details.len(), 1);
        assert_eq!(details[0].value(), "12");
    }

    #[test]
    fn display_details_validate_optional_section_titles() {
        let usage = UsageSnapshot::new(RateWindow::new(25.0));
        let row = ProviderDisplayDetail::new("budget", "Project", "$10 remaining")
            .and_then(|row| row.with_section_title("Applicable budgets"));
        let result = ProviderFetchResult::new(usage, "api").with_display_detail(row);

        assert_eq!(
            result.display_details()[0].section_title(),
            Some("Applicable budgets")
        );
        assert!(
            ProviderDisplayDetail::new("budget", "Project", "$10")
                .and_then(|row| row.with_section_title("\n"))
                .is_none()
        );
    }

    #[test]
    fn display_details_batch_keeps_order_and_skips_duplicate_ids() {
        let rows = ["a", "b", "a"]
            .into_iter()
            .filter_map(|id| ProviderDisplayDetail::new(id, id, "1"));
        let result = ProviderFetchResult::new(UsageSnapshot::new(RateWindow::new(1.0)), "api")
            .with_display_details(rows);
        let ids: Vec<_> = result
            .display_details()
            .iter()
            .map(|row| row.id())
            .collect();
        assert_eq!(ids, ["a", "b"]);
    }

    #[test]
    fn display_detail_section_titles_are_validated() {
        let row = ProviderDisplayDetail::new("a", "Alpha", "1").unwrap();
        assert_eq!(row.section_title(), None);
        assert!(row.clone().with_section_title("").is_none());
        assert!(row.clone().with_section_title("bad\nsection").is_none());
        assert!(row.clone().with_section_title("x".repeat(129)).is_none());
        assert_eq!(
            row.with_section_title("Model activity")
                .unwrap()
                .section_title(),
            Some("Model activity")
        );
        assert!(ProviderDisplayDetail::is_valid_title("fixture-alpha"));
        assert!(!ProviderDisplayDetail::is_valid_title(""));
    }

    #[test]
    fn cost_snapshot_ignores_non_finite_values() {
        let cost = CostSnapshot::new(f64::NAN, "USD", "Monthly").with_limit(f64::INFINITY);

        assert_eq!(cost.used, 0.0);
        assert_eq!(cost.limit, None);
        assert_eq!(cost.used_percent(), None);
        assert_eq!(cost.format_used(), "$0.00");
    }

    #[test]
    fn cost_reconcile_keeps_newer_cap_and_balance_observations_separate() {
        let at = |seconds| DateTime::<Utc>::from_timestamp(seconds, 0).unwrap();
        let mut attached = CostSnapshot::new(40.0, "Credits", "Monthly").with_limit(100.0);
        attached.updated_at = at(100);
        attached = attached.with_account_id("account-1");

        let live = CostSnapshot::new(0.0, "Credits", "Extra usage")
            .with_balance_observation(Some(0.0), at(200))
            .with_account_id("account-1");
        let resolved = CostSnapshot::reconcile(Some(&live), Some(&attached)).unwrap();

        assert_eq!(resolved.used, 40.0);
        assert_eq!(resolved.limit, Some(100.0));
        assert_eq!(resolved.balance, Some(0.0));
        assert_eq!(resolved.balance_updated_at, Some(at(200)));
        assert_eq!(resolved.updated_at, at(100));
        assert_eq!(resolved.account_id.as_deref(), Some("account-1"));
    }

    #[test]
    fn cost_reconcile_does_not_mix_account_scopes() {
        let mut attached = CostSnapshot::new(40.0, "Credits", "Monthly").with_limit(100.0);
        attached.account_id = Some("account-a".to_string());
        let live = CostSnapshot::new(0.0, "Credits", "Extra usage")
            .with_balance_observation(Some(7.0), Utc::now())
            .with_account_id("account-b");

        let resolved = CostSnapshot::reconcile(Some(&live), Some(&attached)).unwrap();
        assert_eq!(resolved.account_id.as_deref(), Some("account-b"));
        assert_eq!(resolved.used, 0.0);
        assert_eq!(resolved.limit, None);
        assert_eq!(resolved.balance, Some(7.0));
    }

    #[test]
    fn card_view_drops_only_a_balance_kept_off_the_card() {
        let cost = CostSnapshot::new(25.0, "USD", "API credits")
            .with_limit(100.0)
            .with_balance(75.0);
        assert_eq!(cost.for_card().balance, Some(75.0));

        let data_only = cost.balance_off_card();
        let card = data_only.for_card();
        assert_eq!((card.balance, card.balance_updated_at), (None, None));
        assert_eq!((card.used, card.limit), (25.0, Some(100.0)));
        assert_eq!(serde_json::to_value(&data_only).unwrap()["balance"], 75.0);
    }

    #[test]
    fn cost_provenance_survives_persistence_roundtrip() {
        let observed_at = DateTime::<Utc>::from_timestamp(123, 0).unwrap();
        let cost = CostSnapshot::new(2.0, "Credits", "Extra usage")
            .with_balance_observation(Some(0.0), observed_at)
            .with_account_id("account-1");
        let encoded = serde_json::to_value(&cost).unwrap();
        let decoded: CostSnapshot = serde_json::from_value(encoded).unwrap();

        assert_eq!(decoded.balance, Some(0.0));
        assert_eq!(decoded.balance_updated_at, Some(observed_at));
        assert_eq!(decoded.account_id.as_deref(), Some("account-1"));
    }

    /// Proof seeds (`CODEXBAR_SEED_USAGE_JSON`) hand this snapshot back in the
    /// bridge's camelCase shape; it must decode and re-encode unchanged.
    #[test]
    fn wayfinder_snapshot_round_trips_bridge_camel_case_json() {
        let bridge = serde_json::json!({
            "gatewayStatus": "degraded",
            "offline": false,
            "dryRun": true,
            "missingKeys": ["RIG_CLOUD_KEY"],
            "modelCount": 1,
            "models": ["cheap-local"],
            "requests": 12,
            "estimatedRequests": 2,
            "tokens": 3400,
            "realized": 0.5,
            "baseline": 1.5,
            "saved": 1.0,
            "savedPercent": 66.7,
            "periodDays": 30,
            "unit": "USD",
            "priced": true,
            "routes": [{
                "name": "cheap",
                "requests": 12,
                "tokens": 3400,
                "realized": 0.5,
                "baseline": 1.5,
                "saved": 1.0
            }]
        });

        let decoded: WayfinderUsageSnapshot = serde_json::from_value(bridge.clone()).unwrap();
        assert_eq!(decoded.gateway_status, "degraded");
        assert!(decoded.dry_run);
        assert_eq!(decoded.missing_keys, ["RIG_CLOUD_KEY"]);
        assert_eq!(decoded.model_count, 1);
        assert_eq!(decoded.estimated_requests, 2);
        assert_eq!(decoded.saved_percent, 66.7);
        assert_eq!(decoded.period_days, 30);
        assert_eq!(decoded.routes[0].name, "cheap");

        assert_eq!(serde_json::to_value(&decoded).unwrap(), bridge);
    }
}

#[cfg(test)]
mod plan_observation_tests {
    use super::*;
    use serde_json::json;

    fn observed_at() -> DateTime<Utc> {
        DateTime::from_timestamp(1_800_000_000, 0).unwrap()
    }

    #[test]
    fn plan_observation_trims_raw_plan_and_drops_empty_values() {
        let obs =
            ProviderPlanObservation::new(Some("  pro "), PlanSource::UsageResponse, observed_at())
                .expect("observation");
        assert_eq!(obs.raw_plan, "pro");
        assert_eq!(obs.source, PlanSource::UsageResponse);
        assert!(
            ProviderPlanObservation::new(None, PlanSource::OauthClaims, observed_at()).is_none()
        );
        assert!(
            ProviderPlanObservation::new(Some("   "), PlanSource::OauthClaims, observed_at())
                .is_none()
        );
    }

    #[test]
    fn plan_observation_round_trips_and_unknown_source_decodes_to_none() {
        let mut usage = UsageSnapshot::new(RateWindow::new(12.0));
        usage.plan_observation =
            ProviderPlanObservation::new(Some("pro"), PlanSource::UsageResponse, observed_at());
        let value = serde_json::to_value(&usage).unwrap();
        assert_eq!(value["plan_observation"]["source"], json!("usage_response"));

        let decoded: UsageSnapshot = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(decoded.plan_observation, usage.plan_observation);

        let mut without_key = value.clone();
        without_key
            .as_object_mut()
            .unwrap()
            .remove("plan_observation");
        let decoded: UsageSnapshot = serde_json::from_value(without_key).unwrap();
        assert!(decoded.plan_observation.is_none());

        let mut future = value;
        future["plan_observation"]["source"] = json!("future_source");
        let decoded: UsageSnapshot = serde_json::from_value(future).unwrap();
        assert!(decoded.plan_observation.is_none());
        assert_eq!(decoded.primary.used_percent, 12.0);
    }
}
