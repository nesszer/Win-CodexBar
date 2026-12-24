//! The [`Provider`] trait and the shell policies a provider can select.

use std::time::Duration;

use async_trait::async_trait;

use super::{FetchContext, ProviderError, ProviderId, ProviderMetadata, ProviderSetup, SourceMode};
use crate::core::ProviderFetchResult;
use crate::core::ProviderStateKind;
use crate::settings::Settings;

const DEFAULT_FETCH_TIMEOUT: Duration = Duration::from_secs(35);
const MAX_CONTEXT_FETCH_TIMEOUT: Duration = Duration::from_secs(65);

/// One API region a provider offers in Settings: the saved value and its
/// localized label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApiRegionOption {
    pub value: &'static str,
    pub label_key: crate::locale::LocaleKey,
    /// Literal label shown instead of localizing `label_key`, for labels that
    /// are not translated (such as a Gemini `/u/N` account slot).
    pub literal_label: Option<&'static str>,
}

/// Saved settings values that decide which environment credentials count for a
/// provider in diagnostics.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnvAuthConfig<'a> {
    pub api_region: Option<&'a str>,
    pub cookie_source: &'a str,
}

/// How the shell should treat a failed refresh when a prior good snapshot exists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastGoodFailurePolicy {
    Replace,
    Preserve,
    PreserveOnce,
    PreserveOnceThenSurface,
}

/// How the shell should treat a manual cookie source with no cookie present.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManualEmptyCookiePolicy {
    /// Remap to the shell's generic browser-cookie attempt.
    Fallback,
    /// Keep `SourceMode::Web` with no header so the provider fails closed
    /// instead of importing a browser account the user did not select.
    FailClosedWeb,
}

/// Trait that all providers must implement
#[allow(
    clippy::double_must_use,
    reason = "async-trait marks its boxed futures #[must_use]"
)]
#[async_trait]
pub trait Provider: Send + Sync {
    /// Get the provider's unique identifier
    fn id(&self) -> ProviderId;

    /// Get provider metadata
    fn metadata(&self) -> &ProviderMetadata {
        self.id().metadata()
    }

    /// Extra settings values, beyond the per-provider common ones, that this
    /// provider's fetch reads. Values are only compared, never logged.
    fn extra_fetch_inputs(&self, _settings: &Settings) -> Vec<String> {
        Vec::new()
    }

    /// Static CLI setup guidance for `config providers`. Names only; never reads
    /// credentials. Providers without declarations report `unknown`.
    fn setup(&self) -> ProviderSetup {
        ProviderSetup::UNKNOWN
    }

    /// Dashboard link for the signed-in account, given its cached login
    /// method. Providers whose consumer dashboard depends on the account plan
    /// override this; every other provider uses the static metadata link.
    fn dashboard_url_for_login_method(&self, _login_method: Option<&str>) -> Option<&'static str> {
        self.metadata().dashboard_url
    }

    /// Dashboard link for the region saved in Settings, for providers whose
    /// console depends on region. `None` (the default) falls through to
    /// `dashboard_url_for_login_method`.
    fn dashboard_url_for_region(&self, _region: &str) -> Option<String> {
        None
    }

    /// Fetch usage data from this provider
    async fn fetch_usage(&self, ctx: &FetchContext) -> Result<ProviderFetchResult, ProviderError>;

    /// Minimum wall-clock timeout this provider's fetch needs before the shell
    /// applies the request-context timeout floor (`ctx.web_timeout + 5s`,
    /// capped at 65s). Defaults to 35 seconds; slower authenticated or
    /// optional-details providers override this in their own module.
    fn fetch_timeout(&self, _ctx: &FetchContext) -> Duration {
        DEFAULT_FETCH_TIMEOUT
    }

    /// Wall-clock timeout the shell enforces around [`Self::fetch_usage`]: the
    /// larger of [`Self::fetch_timeout`] and `ctx.web_timeout + 5s` (capped at
    /// 65s).
    fn effective_fetch_timeout(&self, ctx: &FetchContext) -> Duration {
        let context_timeout =
            Duration::from_secs(ctx.web_timeout.saturating_add(5)).min(MAX_CONTEXT_FETCH_TIMEOUT);
        self.fetch_timeout(ctx).max(context_timeout)
    }

    /// Get the available source modes for this provider
    fn available_sources(&self) -> Vec<SourceMode> {
        vec![SourceMode::Auto]
    }

    /// Check if OAuth is supported
    fn supports_oauth(&self) -> bool {
        false
    }

    /// Check if web API (cookies) is supported. Defaults to whether
    /// [`Self::available_sources`] lists [`SourceMode::Web`].
    fn supports_web(&self) -> bool {
        self.available_sources().contains(&SourceMode::Web)
    }

    /// Check if CLI probe is supported. Defaults to whether
    /// [`Self::available_sources`] lists [`SourceMode::Cli`].
    fn supports_cli(&self) -> bool {
        self.available_sources().contains(&SourceMode::Cli)
    }

    /// Detect the version of the CLI tool (if applicable)
    fn detect_version(&self) -> Option<String> {
        None
    }

    /// Whether an explicitly selected manual cookie outranks a token-account override.
    fn manual_cookie_precedes_token_account(&self) -> bool {
        false
    }

    /// Whether a selected token account leaves an `Auto` usage source as `Auto`.
    ///
    /// The shell normally maps a token account with an environment override to
    /// the OAuth (API-only) lane. A provider whose `Auto` source adds an
    /// optional extra on top of the API credential, such as the Hugging Face
    /// prepaid wallet, opts in so the account token does not silently drop it.
    /// An explicitly chosen non-Auto usage source still maps to OAuth.
    fn token_account_preserves_auto_source(&self) -> bool {
        false
    }

    /// How the shell treats a manual cookie source with no cookie present.
    ///
    /// `Fallback` lets the shell remap to its generic browser-cookie attempt.
    /// `FailClosedWeb` keeps `SourceMode::Web` without any header, so the
    /// provider fails closed instead of importing a browser account the user
    /// did not select.
    fn manual_empty_cookie_policy(&self) -> ManualEmptyCookiePolicy {
        ManualEmptyCookiePolicy::Fallback
    }

    /// Whether Automatic metric selection should prefer an exhausted quota lane.
    fn automatic_metric_prioritizes_exhausted_window(&self) -> bool {
        true
    }

    /// Whether an explicit (non-Automatic) metric preference whose lane is
    /// unavailable should still fall through to Automatic selection. Providers
    /// with Automatic-only fallback lanes (seat credits) override this to
    /// `false` so an explicit choice is never silently replaced by fallback
    /// progress.
    fn explicit_preference_falls_through_to_automatic(&self) -> bool {
        true
    }

    /// Whether Automatic metric selection is a dead end when the primary lane
    /// is informational and no secondary lane exists. Providers with
    /// Automatic-only fallback lanes (seat credits) or a named extra lane that
    /// can be the only reported quota (Kimi's monthly pool) override this to
    /// `false` so that lane can still fill in.
    fn automatic_metric_missing_core_is_terminal(&self) -> bool {
        true
    }

    /// Whether Automatic metric selection shows the secondary lane whenever
    /// neither core lane is exhausted, instead of the fuller lane. An
    /// exhausted primary or secondary lane still wins, primary first.
    fn automatic_metric_prefers_secondary_window(&self) -> bool {
        false
    }

    /// Whether Automatic metric selection keeps the session window while it
    /// has room and otherwise uses the secondary window, so an exhausted
    /// session does not hide spare credits.
    fn automatic_prefers_window_with_room(&self) -> bool {
        false
    }

    /// Id prefix of extra rate windows that Automatic metric selection falls
    /// back to when the provider reports no core quota lane (an informational
    /// primary and no secondary, model-specific or tertiary lane). The most
    /// constrained matching window is selected instead of the placeholder.
    /// `None` keeps the placeholder.
    fn automatic_metric_absent_core_window_prefix(&self) -> Option<&'static str> {
        None
    }

    /// Whether Automatic metric selection follows the core lane order
    /// (primary, secondary, model-specific, tertiary) instead of ranking the
    /// lanes by depletion risk: the first exhausted lane wins, otherwise the
    /// first reported lane. For providers whose lanes are ordered tiers.
    fn automatic_metric_follows_lane_order(&self) -> bool {
        false
    }

    /// Whether Automatic metric selection follows the order the provider
    /// spends its credit pools: the primary lane while it has credits left,
    /// then the first tertiary, secondary or extra lane with credits left, in
    /// that order, then the first spent one of those. For providers whose
    /// lanes are pools drawn down one after another.
    fn automatic_metric_spends_pools_in_order(&self) -> bool {
        false
    }

    /// Named extra allowances this provider publishes as extra rate windows
    /// that may be chosen as the menu bar metric (upstream 0.73.0 #4269,
    /// `menuBarMetrics.namedExtras`). Static so the picker can offer them
    /// before the first refresh.
    fn named_extra_metrics(&self) -> &'static [crate::core::NamedExtraMetric] {
        &[]
    }

    /// Whether the provider sends a User-Agent saved with its manual Cookie
    /// header (`FetchContext::manual_user_agent`, upstream 0.84.0 #4940). Offers
    /// the User-Agent field under the Cookie header in Settings.
    fn accepts_manual_user_agent(&self) -> bool {
        false
    }

    /// Id of the extra rate window that holds this provider's monthly plan
    /// allowance. The `MonthlyPlan` menu bar metric selects that window
    /// (upstream 0.70.0 #4072). `None` means the provider offers no Monthly
    /// Plan metric.
    fn monthly_plan_window_id(&self) -> Option<&'static str> {
        None
    }

    /// Whether refreshes can carry per-minute token throughput, which offers
    /// the Tokens/min menu bar metric (upstream 0.75.0 #4495).
    fn reports_tokens_per_minute(&self) -> bool {
        self.id().reports_tokens_per_minute()
    }

    /// Label for the primary lane in the menu bar metric picker when the
    /// lane is not a session window (upstream `menuBarLayoutPrimaryLabel`).
    /// `None` keeps the generic session label.
    fn menu_bar_primary_label(&self) -> Option<&'static str> {
        None
    }

    /// Lane the menu bar pace is scored on, whatever metric the menu bar
    /// shows (upstream `menuBarPaceWindow`,
    /// StatusItemController+Animation.swift). `None` scores the window the
    /// tray icon draws.
    fn menu_bar_pace_lane(&self) -> Option<crate::core::IconLane> {
        None
    }

    /// Whether the shell's provider login button opens the provider's own CLI
    /// sign-in flow for this usage source instead of the dashboard URL.
    fn opens_cli_login(&self, _usage_source: &str) -> bool {
        false
    }

    /// Start the provider's CLI sign-in flow. Called only when
    /// [`Self::opens_cli_login`] returns true.
    fn launch_cli_login(&self) -> Result<(), String> {
        Err("CLI login is not available for this provider".to_string())
    }

    /// Whether cookies only enrich an API-backed result instead of being a
    /// usage source of their own. The shell then keeps the configured usage
    /// source, forwards a manual cookie as-is, and reads a browser only when
    /// the cookie source is Automatic (`FetchContext::browser_cookie_import`);
    /// the default manual state with no cookie never triggers a browser read.
    fn cookies_only_enrich_usage(&self) -> bool {
        false
    }

    /// Whether browser-cookie discovery/recovery is owned by the provider.
    fn owns_browser_cookie_resolution(&self) -> bool {
        false
    }

    /// Whether the provider picks between its API-key and cookie lanes itself.
    ///
    /// When true, the shell keeps the usage source for Auto and API (OAuth)
    /// under every cookie source instead of remapping it to Web or Cli. It
    /// forwards a stored or token-account cookie header when the cookie source
    /// is not `off`; `off` sets [`FetchContext::manual_cookie_missing`]. The
    /// shell never reads a browser for this provider, which does that only on
    /// its own cookie lane. A selected token account counts only under the
    /// `manual` cookie source, where Auto becomes Web with that session and
    /// the API source leaves it passive.
    fn owns_credential_lane_routing(&self) -> bool {
        false
    }

    /// Whether a stored API key selects the provider's API lane in Auto.
    ///
    /// When true, the shell keeps Auto when a key is stored and keeps the API
    /// (OAuth) source always, with no cookie header and no browser read. Auto
    /// without a stored key and Web follow the normal cookie routing.
    fn api_key_lane_precedes_cookies(&self) -> bool {
        false
    }

    /// API regions for the Settings region picker; the first is the default.
    /// Empty means the provider declares none here.
    fn api_region_options(&self) -> &'static [ApiRegionOption] {
        &[]
    }

    /// Credential modes visible from environment variables, for diagnostics.
    /// Returns mode names only; never the values.
    fn env_auth_modes(
        &self,
        _env: &std::collections::HashMap<String, String>,
        _config: EnvAuthConfig<'_>,
    ) -> Vec<&'static str> {
        Vec::new()
    }

    /// Whether a saved API key can be used as an API key. The default accepts
    /// any non-blank key.
    fn saved_key_is_usable(&self, key: &str) -> bool {
        !key.trim().is_empty()
    }

    /// Heading locale key for the Settings region picker.
    fn api_region_heading(&self) -> crate::locale::LocaleKey {
        crate::locale::LocaleKey::ProviderRegion
    }

    /// Whether the region picker applies to the current usage and cookie source.
    fn region_applies(&self, _usage_source: &str, _cookie_source: &str) -> bool {
        true
    }

    /// Local token history for the CLI cost reports, when the provider scans
    /// its own local session logs. `None` leaves the provider to the shared
    /// cost scanner or marks local cost scanning unsupported.
    fn local_token_history(
        &self,
        _days: u32,
    ) -> Option<crate::spend_contract::LocalTokenHistorySummary> {
        None
    }

    /// The region used when none is saved in Settings, for a provider whose
    /// default depends on its environment. `None` keeps the first
    /// `api_region_options()` entry as the default.
    fn default_api_region(&self) -> Option<&'static str> {
        None
    }

    /// Whether the web lane is used only when the usage source is explicitly
    /// `web`. A cookie domain otherwise lets the shell turn Auto into Web
    /// (manual cookie present or browser import), which would replace a
    /// provider's default non-web credential.
    fn web_is_opt_in(&self) -> bool {
        false
    }

    /// Whether an explicitly selected `web` usage source stays `web` when the
    /// cookie source is Off. The shell then passes `SourceMode::Web` with
    /// [`FetchContext::manual_cookie_missing`] set, instead of the usual
    /// cookie-off `Cli` mapping, for providers whose `Cli` source is a real
    /// credential lane that must not silently replace the web account.
    fn explicit_web_survives_cookie_off(&self) -> bool {
        false
    }

    /// Request host whose cookies browser import reads, for providers whose
    /// session cookies live on a parent domain shared with unrelated sites.
    /// `None` imports every cookie under [`ProviderId::cookie_domain`].
    fn cookie_request_scope(&self) -> Option<crate::browser::cookies::CookieRequestScope> {
        None
    }

    /// Header builder for providers whose session cookies are only valid as a
    /// set from one browser profile. When this returns `Some`, a browser
    /// import builds the header from one profile at a time with this function
    /// instead of merging cookies across profiles.
    fn profile_cookie_header(&self) -> Option<crate::browser::session_scan::CookieHeaderFn> {
        None
    }

    /// Whether the cookie source only scopes the browser session the
    /// provider may use, leaving the selected usage source in charge of
    /// routing.
    ///
    /// When true, the shell keeps the usage source for every cookie source:
    /// `off` and a `manual` source without a stored cookie pass no header and
    /// set [`FetchContext::manual_cookie_missing`], so the provider skips the
    /// session and Auto can still use an API key. Otherwise the shell remaps
    /// the source mode from the cookie source.
    fn cookie_source_scopes_session_only(&self) -> bool {
        false
    }

    /// Whether a present manual cookie keeps the configured usage source
    /// instead of forcing `SourceMode::Web`.
    ///
    /// When true, the shell passes the selected source (if the provider offers
    /// it) with the manual cookie, so the cookie only scopes the web session
    /// that source may use. Otherwise a manual cookie routes to Web.
    fn manual_cookie_keeps_usage_source(&self) -> bool {
        false
    }

    /// How the shell should treat a failed refresh when a prior good snapshot exists.
    fn last_good_failure_policy(&self, _error: &str) -> LastGoodFailurePolicy {
        LastGoodFailurePolicy::Replace
    }

    /// Whether this provider can safely retain its last good snapshot on a
    /// classified transport failure.
    fn retains_last_good_on_transport_failure(&self) -> bool {
        false
    }

    /// Typed variant used before an error is sanitized for the frontend.
    ///
    /// Providers that need message-based distinctions can keep overriding the
    /// string method. Transport retention is selected by the provider
    /// capability and the typed error classification above.
    fn last_good_failure_policy_for_error(&self, error: &ProviderError) -> LastGoodFailurePolicy {
        if matches!(error, ProviderError::OAuthTransient(_)) {
            return LastGoodFailurePolicy::Preserve;
        }
        if self.retains_last_good_on_transport_failure() && error.is_transport_failure() {
            return LastGoodFailurePolicy::Preserve;
        }
        self.last_good_failure_policy(&error.to_string())
    }

    /// Presentation-safe availability state for a refresh error. The default
    /// maps `ProviderError` variants, treating `NotInstalled` as a missing
    /// credential (most providers raise it for a missing API key or auth
    /// file). Override only when a variant carries provider-specific meaning
    /// that differs — e.g. a local language-server probe or CLI/binary
    /// presence check whose "not installed" means the runtime is simply
    /// not running; prefer a message-contains guard when the provider also
    /// raises credential-flavored `NotInstalled` errors.
    fn error_state_kind(&self, error: &ProviderError) -> ProviderStateKind {
        error.state_kind()
    }
}
