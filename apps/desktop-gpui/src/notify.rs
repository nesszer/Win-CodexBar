//! Usage toasts and quota hooks through the shared codexbar notification
//! manager, as the Tauri shell's commands/providers/notify.rs does after each
//! refresh. Ported: session thresholds plus depleted and restored, weekly
//! thresholds, identity-gap dedupe across accounts (email and unresolved Claude
//! lanes, token account, then email, then organization), limit-reset
//! observation (batch persisted after the borrow), predictive pace for Claude
//! and Codex, quota threshold hooks, and credential toasts: a sign-in failure
//! (typed ProviderStateKind from live.rs) opens one episode per account key,
//! recovery closes it, and episodes of disabled providers are retired.
//! Not ported: Tauri's last-good snapshot fallback for a failed refresh. GPUI
//! fetches statelessly, so a failed row keys on its token account only (empty
//! wildcard key without one).
//! DeepSeek pricing transition toasts: the schedule is re-evaluated every 60 s
//! app-wide, as Tauri's App.tsx poll does; the core manager dedupes on a period change.
//! Seeded data never toasts: a seed env var short-circuits observe.
use chrono::{DateTime, Utc};
use codexbar::core::{ProviderId, UsagePace, emit_quota_threshold_hooks};
use codexbar::notifications::{
    CredentialAlertPolicy, LimitResetAccount, LimitResetObservation, LimitResetSample,
    NotificationManager, PredictiveWarningWindow, WarningScope,
};
use codexbar::providers::deepseek::pricing::{PricingPeriod, status_at};
use codexbar::settings::Settings;
use gpui::{App, Global};
use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::model::{Lane, Provider, RateWindow};

struct Manager(NotificationManager);

impl Global for Manager {}

pub fn observe(providers: &[Provider], cx: &mut App) {
    // Seeded (fixture) data must never toast, even if a caller forgets to skip it.
    if seed_data_present() {
        return;
    }
    ensure_manager(cx);
    start_deepseek_pricing_poll(cx);
    let settings = Settings::load();
    let now = Utc::now();
    let policy = CredentialAlertPolicy::from_settings(&settings);
    let persistence = {
        let manager = &mut cx.global_mut::<Manager>().0;
        let mut enabled = Vec::new();
        for p in providers {
            let Some(id) = ProviderId::from_cli_name(&p.id) else {
                continue;
            };
            enabled.push(id);
            if p.error.is_some() {
                if p.error_state.needs_sign_in() {
                    let account = credential_account(id, p);
                    manager.observe_credential_failure(policy, id, &account, p.error_state);
                }
                continue;
            }
            observe_provider(manager, id, p, &settings);
            manager.observe_credential_recovery(id, &credential_account(id, p));
        }
        manager.retire_credential_episodes_except(&enabled);
        manager.finish_limit_reset_batch(&settings, now)
    };
    // Write the limit-reset state only after the global borrow is released.
    if let Some(persistence) = persistence {
        persistence.apply();
    }
}

const PRICING_POLL: Duration = Duration::from_secs(60);

/// What a pricing check depends on: the schedule period and the settings file's change time and length.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PricingInputs {
    period: &'static str,
    settings_changed: SystemTime,
    settings_len: u64,
}

thread_local! {
    // Main-thread state: set once the DeepSeek pricing poll has started.
    static PRICING_POLL_STARTED: Cell<bool> = const { Cell::new(false) };
    // Main-thread state: the inputs of the last pricing check that read the settings.
    static LAST_PRICING_INPUTS: Cell<Option<PricingInputs>> = const { Cell::new(None) };
}

fn ensure_manager(cx: &mut App) {
    if !cx.has_global::<Manager>() {
        cx.set_global(Manager(NotificationManager::new()));
    }
}

/// Starts the app-wide DeepSeek pricing poll once. Tauri runs the same 60-second poll from
/// App.tsx, so the transition toast fires even when no DeepSeek pane is open.
fn start_deepseek_pricing_poll(cx: &mut App) {
    if PRICING_POLL_STARTED.with(|s| s.replace(true)) {
        return;
    }
    cx.spawn(async move |cx| {
        loop {
            cx.update(deepseek_pricing_tick);
            cx.background_executor().timer(PRICING_POLL).await;
        }
    })
    .detach();
}

/// The stamp of the settings file and the period a pricing check depends on. None when the
/// file is missing or its stamp cannot be read, so the check cannot be skipped.
fn pricing_inputs(period: &'static str, settings_file: Option<&Path>) -> Option<PricingInputs> {
    let file = std::fs::metadata(settings_file?).ok()?;
    Some(PricingInputs {
        period,
        settings_changed: file.modified().ok()?,
        settings_len: file.len(),
    })
}

/// The settings for this check, or None when its inputs match the last one's.
/// The inputs are taken before and after the load and remembered only when both match, so a file
/// replaced meanwhile is read again by the next check. So is a file that was missing or could not
/// be read. An edit that keeps the file's length and change time is not seen until either of them
/// or the period changes.
fn settings_if_changed(
    last: &Cell<Option<PricingInputs>>,
    inputs: impl Fn() -> Option<PricingInputs>,
    load: impl FnOnce() -> Settings,
) -> Option<Settings> {
    let before = inputs();
    if before.is_some() && before == last.get() {
        return None;
    }
    let settings = load();
    let state = settings.load_state;
    let loaded = !state.is_unreadable_file() && !state.is_missing_file();
    last.set(before.filter(|_| loaded && inputs() == before));
    Some(settings)
}

/// One pricing check. When DeepSeek is enabled it reports the current schedule period to the
/// core manager, which toasts only when the period differs from the previous check.
/// A check whose inputs match the last one would change nothing, so it is skipped.
fn deepseek_pricing_tick(cx: &mut App) {
    if seed_data_present() {
        return;
    }
    let period = pricing_period_key(status_at(Utc::now()).period);
    let inputs = || pricing_inputs(period, Settings::settings_path().as_deref());
    let Some(settings) =
        LAST_PRICING_INPUTS.with(|last| settings_if_changed(last, inputs, Settings::load))
    else {
        return;
    };
    if !settings.enabled_providers.contains("deepseek") {
        return;
    }
    ensure_manager(cx);
    cx.global_mut::<Manager>()
        .0
        .notify_pricing_transition(period, &settings);
}

/// The period string Tauri's pricing status passes to notify_pricing_transition.
fn pricing_period_key(period: PricingPeriod) -> &'static str {
    match period {
        PricingPeriod::Standard => "standard",
        PricingPeriod::Peak => "peak",
        PricingPeriod::OffPeak => "offPeak",
    }
}

/// Credential episode key for a provider row: token account, else email, else
/// organization (see WarningIdentity::threshold_key).
fn credential_account(id: ProviderId, p: &Provider) -> String {
    WarningIdentity::from_provider(id, p).threshold_key()
}

fn observe_provider(
    manager: &mut NotificationManager,
    id: ProviderId,
    p: &Provider,
    settings: &Settings,
) {
    let primary = lane_window(p, Lane::Primary);
    let secondary = lane_window(p, Lane::Secondary);
    let identity = WarningIdentity::from_provider(id, p);
    let scope = identity.scope();
    let account = identity.threshold_key();
    let observed_at = epoch_to_utc(p.updated_at);

    let session_account = match primary {
        Some(w) => toast_account(manager, id, &scope, "session", w, settings),
        None => scope.key().to_string(),
    };
    if let Some(w) = primary
        && manager.check_session_lane(id, &session_account, w.used, w.informational, settings)
    {
        dispatch_quota_hooks(settings, id, &account, "session", w.used);
    }

    if let Some(w) = secondary.filter(|w| !w.informational) {
        let weekly_account = toast_account(manager, id, &scope, "weekly", w, settings);
        manager.check_and_notify(id, &weekly_account, "weekly", w.used, settings);
        dispatch_quota_hooks(settings, id, &account, "weekly", w.used);
    }

    let limit_account =
        identity.limit_reset_account(p.email.as_deref(), settings.hide_personal_info);
    let session = primary
        .filter(|w| is_session_reset_window(w.informational, window_minutes(w)))
        .and_then(|w| reset_observation(w, observed_at));
    let weekly = secondary
        .filter(|w| is_weekly_reset_window(w.informational, window_minutes(w)))
        .or_else(|| primary.filter(|w| is_weekly_reset_window(w.informational, window_minutes(w))))
        .and_then(|w| reset_observation(w, observed_at));
    manager.observe_limit_reset(
        LimitResetSample {
            provider: id,
            account: limit_account,
            session_transition_account: &session_account,
            session,
            weekly,
        },
        settings,
    );

    observe_predictive_pace(
        manager,
        id,
        &identity,
        primary,
        secondary,
        observed_at,
        settings,
    );
}

/// Dedupe key for one toast lane. Informational placeholders keep the plain key,
/// matching the Tauri shell's resolve_toast_account.
fn toast_account(
    manager: &mut NotificationManager,
    id: ProviderId,
    scope: &WarningScope,
    window: &str,
    w: &RateWindow,
    settings: &Settings,
) -> String {
    if w.informational {
        return scope.key().to_string();
    }
    manager.resolve_warning_account(id, scope, window, w.used, w.resets_at, settings)
}

fn observe_predictive_pace(
    manager: &mut NotificationManager,
    id: ProviderId,
    identity: &WarningIdentity,
    primary: Option<&RateWindow>,
    secondary: Option<&RateWindow>,
    observed_at: Option<DateTime<Utc>>,
    settings: &Settings,
) {
    let enabled = settings.show_notifications && settings.predictive_pace_warning_enabled;
    manager.set_predictive_warnings_enabled(id, enabled);
    if !enabled || !matches!(id, ProviderId::Claude | ProviderId::Codex) {
        return;
    }
    let Some(key) = identity.predictive_key() else {
        return;
    };
    let lanes = [
        (PredictiveWarningWindow::Session, primary, 300u32),
        (PredictiveWarningWindow::Weekly, secondary, 10080u32),
    ];
    for (warning_window, window, default_minutes) in lanes {
        let Some(w) = window.filter(|w| !w.informational) else {
            continue;
        };
        let rate_window = to_rate_window(w);
        let Some(pace) = UsagePace::weekly(
            &rate_window,
            observed_at,
            default_minutes,
            settings.weekly_progress_work_days,
        ) else {
            continue;
        };
        manager.check_predictive_pace(id, &key, warning_window, &rate_window, &pace, settings);
    }
}

fn dispatch_quota_hooks(
    settings: &Settings,
    id: ProviderId,
    account: &str,
    window: &str,
    used: f64,
) {
    if !settings.hooks_enabled {
        return;
    }
    let thresholds = settings.usage_thresholds(id, window);
    let account = (!settings.hide_personal_info)
        .then_some(account)
        .filter(|account| !account.is_empty());
    emit_quota_threshold_hooks(
        true,
        id.cli_name(),
        window,
        used,
        thresholds.high,
        thresholds.critical,
        account,
    );
}

fn lane_window(p: &Provider, lane: Lane) -> Option<&RateWindow> {
    p.windows
        .iter()
        .find(|(_, _, l)| *l == lane)
        .map(|(_, w, _)| w)
}

fn window_minutes(w: &RateWindow) -> Option<u32> {
    w.minutes
        .filter(|m| m.is_finite() && *m >= 0.0)
        .map(|m| m.round() as u32)
}

fn to_rate_window(w: &RateWindow) -> codexbar::core::RateWindow {
    codexbar::core::RateWindow::with_details(
        w.used,
        window_minutes(w),
        w.resets_at,
        w.reset.clone(),
    )
}

fn reset_observation(
    w: &RateWindow,
    observed_at: Option<DateTime<Utc>>,
) -> Option<LimitResetObservation> {
    Some(LimitResetObservation {
        used_percent: w.used,
        observed_at: observed_at?,
        reset_boundary: w.resets_at,
    })
}

/// Session limit-reset lane: a short window of 1 to 360 minutes that is not informational.
fn is_session_reset_window(informational: bool, minutes: Option<u32>) -> bool {
    !informational && matches!(minutes, Some(1..=360))
}

/// Weekly limit-reset lane: a 10080-minute window that is not informational.
fn is_weekly_reset_window(informational: bool, minutes: Option<u32>) -> bool {
    !informational && minutes == Some(10080)
}

/// Provider update time arrives as epoch seconds (live.rs).
fn epoch_to_utc(secs: Option<f64>) -> Option<DateTime<Utc>> {
    let secs = secs.filter(|s| s.is_finite())?;
    let whole = secs.floor();
    let nanos = ((secs - whole) * 1e9) as u32;
    DateTime::from_timestamp(whole as i64, nanos)
}

/// True when a fixture seed is driving the run; its numbers are not real usage.
fn seed_data_present() -> bool {
    std::env::var_os("CODEXBAR_SEED_USAGE_JSON").is_some()
        || std::env::var_os("CODEXBAR_SEED_ACCOUNTS_JSON").is_some()
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SourceLane {
    ClaudeOauth,
    ClaudeCli,
    Named(String),
}

impl SourceLane {
    fn from_label(provider: ProviderId, label: &str) -> Option<Self> {
        let source = label.trim().to_ascii_lowercase();
        if source.is_empty() {
            return None;
        }
        if provider == ProviderId::Claude {
            if source == "oauth" {
                return Some(Self::ClaudeOauth);
            }
            if source == "cli" || source.starts_with("cli ") {
                return Some(Self::ClaudeCli);
            }
        }
        Some(Self::Named(source))
    }

    fn key(&self) -> &str {
        match self {
            Self::ClaudeOauth => "oauth",
            Self::ClaudeCli => "cli",
            Self::Named(source) => source,
        }
    }

    fn supports_unresolved_account(&self) -> bool {
        matches!(self, Self::ClaudeOauth | Self::ClaudeCli)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AccountState {
    Token(String),
    Email(String),
    Organization(String),
    Unresolved,
    Missing,
}

/// Pure identity keys for toast dedupe, quota hooks, limit reset and predictive
/// pace. Port of the Tauri shell's WarningIdentity (commands/warning_identity.rs).
#[derive(Debug, Clone, PartialEq, Eq)]
struct WarningIdentity {
    provider: ProviderId,
    lane: Option<SourceLane>,
    email: Option<String>,
    organization: Option<String>,
    token_account_id: Option<String>,
}

impl WarningIdentity {
    fn from_provider(id: ProviderId, p: &Provider) -> Self {
        Self::new(
            id,
            &p.source_label,
            p.email.as_deref(),
            p.organization.as_deref(),
            p.token_account_id.as_deref(),
        )
    }

    fn new(
        provider: ProviderId,
        source_label: &str,
        account_email: Option<&str>,
        account_organization: Option<&str>,
        token_account_id: Option<&str>,
    ) -> Self {
        let email = account_email
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_ascii_lowercase);
        let organization = account_organization
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        let token_account_id = token_account_id
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string);
        Self {
            provider,
            lane: SourceLane::from_label(provider, source_label),
            email,
            organization,
            token_account_id,
        }
    }

    /// Precedence matches the Tauri shell: token account, email, organization.
    fn account(&self) -> AccountState {
        if let Some(id) = &self.token_account_id {
            AccountState::Token(id.clone())
        } else if let Some(email) = &self.email {
            AccountState::Email(email.clone())
        } else if let Some(org) = &self.organization {
            AccountState::Organization(org.clone())
        } else if self.unresolved_key().is_some() {
            AccountState::Unresolved
        } else {
            AccountState::Missing
        }
    }

    /// Claude with an oauth or cli lane: "{cli}:{lane}:unknown".
    fn unresolved_key(&self) -> Option<String> {
        if self.provider != ProviderId::Claude {
            return None;
        }
        let lane = self.lane.as_ref()?;
        lane.supports_unresolved_account()
            .then(|| format!("{}:{}:unknown", self.provider.cli_name(), lane.key()))
    }

    fn threshold_key(&self) -> String {
        match self.account() {
            AccountState::Token(id) => format!("token-account:{id}"),
            AccountState::Email(email) => email,
            AccountState::Organization(org) => format!("org:{org}"),
            AccountState::Unresolved => self.unresolved_key().unwrap_or_default(),
            AccountState::Missing => String::new(),
        }
    }

    /// Dedupe scope for toast lanes: an email that shares a Claude lane with an
    /// unresolved account is resolved against it.
    fn scope(&self) -> WarningScope {
        let key = self.threshold_key();
        match (self.account(), self.unresolved_key()) {
            (AccountState::Unresolved, _) => WarningScope::Unresolved(key),
            (AccountState::Email(_), Some(unresolved)) => WarningScope::Resolved {
                account: key,
                unresolved,
            },
            _ => WarningScope::Independent(key),
        }
    }

    /// Limit-reset account. None skips detection: an unresolved oauth sample or
    /// a missing identity that the provider policy skips.
    fn limit_reset_account(
        &self,
        label: Option<&str>,
        hide_personal_info: bool,
    ) -> Option<LimitResetAccount> {
        let (key, requires_low_confirmation) = match self.account() {
            AccountState::Token(_) | AccountState::Email(_) | AccountState::Organization(_) => {
                (self.threshold_key(), false)
            }
            AccountState::Unresolved => match self.lane {
                Some(SourceLane::ClaudeCli) => (self.unresolved_key()?, true),
                _ => return None,
            },
            AccountState::Missing => match self.provider.limit_reset_policy().missing_identity {
                codexbar::core::MissingIdentityRule::Skip => return None,
                codexbar::core::MissingIdentityRule::Track {
                    requires_low_confirmation,
                } => (
                    self.provider.cli_name().to_string(),
                    requires_low_confirmation,
                ),
            },
        };
        let label = label
            .map(str::trim)
            .filter(|label| !label.is_empty() && !hide_personal_info)
            .map(str::to_string);
        Some(LimitResetAccount {
            key,
            label,
            requires_low_confirmation,
        })
    }

    /// Predictive-pace key: "{lane}:{email}" when both are known, else the unresolved key.
    fn predictive_key(&self) -> Option<String> {
        match self.account() {
            AccountState::Token(id) => Some(format!("token-account:{id}")),
            AccountState::Email(email) => self
                .lane
                .as_ref()
                .map(|lane| format!("{}:{email}", lane.key())),
            AccountState::Unresolved => self.unresolved_key(),
            AccountState::Organization(_) | AccountState::Missing => None,
        }
    }
}

#[cfg(test)]
mod pricing_check_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pricing_periods_use_tauris_period_strings() {
        assert_eq!(pricing_period_key(PricingPeriod::Standard), "standard");
        assert_eq!(pricing_period_key(PricingPeriod::Peak), "peak");
        assert_eq!(pricing_period_key(PricingPeriod::OffPeak), "offPeak");
    }

    fn scope_shape(scope: &WarningScope) -> (&'static str, &str, Option<&str>) {
        match scope {
            WarningScope::Independent(key) => ("independent", key, None),
            WarningScope::Resolved {
                account,
                unresolved,
            } => ("resolved", account, Some(unresolved)),
            WarningScope::Unresolved(key) => ("unresolved", key, None),
        }
    }

    #[test]
    fn claude_cli_email_dedupes_against_unresolved_lane() {
        let id = WarningIdentity::new(
            ProviderId::Claude,
            "CLI",
            Some(" Person@Example.com "),
            None,
            None,
        );
        let scope = id.scope();
        assert_eq!(
            scope_shape(&scope),
            ("resolved", "person@example.com", Some("claude:cli:unknown"))
        );
    }

    #[test]
    fn claude_oauth_without_email_is_unresolved_scope() {
        let id = WarningIdentity::new(ProviderId::Claude, "oauth", None, None, None);
        let scope = id.scope();
        assert_eq!(
            scope_shape(&scope),
            ("unresolved", "claude:oauth:unknown", None)
        );
    }

    #[test]
    fn email_without_lane_is_independent() {
        let id = WarningIdentity::new(
            ProviderId::Claude,
            "",
            Some("person@example.com"),
            None,
            None,
        );
        let scope = id.scope();
        assert_eq!(
            scope_shape(&scope),
            ("independent", "person@example.com", None)
        );
        assert_eq!(id.predictive_key(), None);
    }

    #[test]
    fn no_identity_is_independent_empty_key() {
        let id = WarningIdentity::new(ProviderId::Codex, "", None, None, None);
        let scope = id.scope();
        assert_eq!(scope_shape(&scope), ("independent", "", None));
        assert_eq!(id.threshold_key(), "");
    }

    #[test]
    fn predictive_key_uses_lane_and_email() {
        let id = WarningIdentity::new(
            ProviderId::Claude,
            "oauth",
            Some("Person@Example.com"),
            None,
            None,
        );
        assert_eq!(
            id.predictive_key().as_deref(),
            Some("oauth:person@example.com")
        );
        let cli = WarningIdentity::new(ProviderId::Claude, "cli", None, None, None);
        assert_eq!(cli.predictive_key().as_deref(), Some("claude:cli:unknown"));
    }

    #[test]
    fn limit_reset_account_for_email_and_label_rules() {
        let id = WarningIdentity::new(
            ProviderId::Claude,
            "oauth",
            Some("person@example.com"),
            None,
            None,
        );
        let shown = id
            .limit_reset_account(Some(" Team "), false)
            .expect("email tracked");
        assert_eq!(shown.key, "person@example.com");
        assert_eq!(shown.label.as_deref(), Some("Team"));
        assert!(!shown.requires_low_confirmation);
        let hidden = id
            .limit_reset_account(Some("Team"), true)
            .expect("email tracked");
        assert_eq!(hidden.label, None);
    }

    #[test]
    fn limit_reset_unresolved_only_for_cli_lane() {
        let cli = WarningIdentity::new(ProviderId::Claude, "cli", None, None, None);
        let account = cli
            .limit_reset_account(None, false)
            .expect("cli lane tracked");
        assert_eq!(account.key, "claude:cli:unknown");
        assert!(account.requires_low_confirmation);
        let oauth = WarningIdentity::new(ProviderId::Claude, "oauth", None, None, None);
        assert_eq!(oauth.limit_reset_account(None, false), None);
    }

    #[test]
    fn token_account_id_beats_email_and_organization() {
        let id = WarningIdentity::new(
            ProviderId::Claude,
            "oauth",
            Some("Person@Example.com"),
            Some("Acme"),
            Some(" 1234 "),
        );
        assert_eq!(id.threshold_key(), "token-account:1234");
        assert_eq!(id.predictive_key().as_deref(), Some("token-account:1234"));
        let shown = id
            .limit_reset_account(Some("Person@Example.com"), false)
            .expect("token account tracked");
        assert_eq!(shown.key, "token-account:1234");
        assert!(!shown.requires_low_confirmation);
    }

    #[test]
    fn organization_is_the_identity_without_email_or_token() {
        let id = WarningIdentity::new(ProviderId::Codex, "", None, Some(" Acme "), None);
        assert_eq!(id.threshold_key(), "org:Acme");
        assert_eq!(id.predictive_key(), None);
        let shown = id
            .limit_reset_account(None, false)
            .expect("organization tracked");
        assert_eq!(shown.key, "org:Acme");
    }

    #[test]
    fn email_beats_organization_without_token() {
        let id = WarningIdentity::new(
            ProviderId::Codex,
            "",
            Some("person@example.com"),
            Some("Acme"),
            None,
        );
        assert_eq!(id.threshold_key(), "person@example.com");
    }

    #[test]
    fn blank_token_account_id_is_ignored() {
        let id = WarningIdentity::new(
            ProviderId::Codex,
            "",
            Some("person@example.com"),
            None,
            Some("  "),
        );
        assert_eq!(id.threshold_key(), "person@example.com");
    }

    #[test]
    fn session_and_weekly_reset_lanes_by_window_length() {
        assert!(is_session_reset_window(false, Some(300)));
        assert!(is_session_reset_window(false, Some(1)));
        assert!(is_session_reset_window(false, Some(360)));
        assert!(!is_session_reset_window(false, Some(0)));
        assert!(!is_session_reset_window(false, Some(361)));
        assert!(!is_session_reset_window(true, Some(300)));
        assert!(!is_session_reset_window(false, None));
        assert!(is_weekly_reset_window(false, Some(10080)));
        assert!(!is_weekly_reset_window(false, Some(300)));
        assert!(!is_weekly_reset_window(true, Some(10080)));
    }

    #[test]
    fn epoch_seconds_convert_with_fraction() {
        let t = epoch_to_utc(Some(1.5)).expect("finite epoch");
        assert_eq!(t.timestamp(), 1);
        assert_eq!(t.timestamp_subsec_nanos(), 500_000_000);
        assert_eq!(epoch_to_utc(None), None);
        assert_eq!(epoch_to_utc(Some(f64::NAN)), None);
    }

    #[test]
    fn source_lane_labels() {
        assert_eq!(
            SourceLane::from_label(ProviderId::Claude, " OAuth "),
            Some(SourceLane::ClaudeOauth)
        );
        assert_eq!(
            SourceLane::from_label(ProviderId::Claude, "cli 2.1"),
            Some(SourceLane::ClaudeCli)
        );
        assert_eq!(
            SourceLane::from_label(ProviderId::Codex, "oauth"),
            Some(SourceLane::Named("oauth".to_string()))
        );
        assert_eq!(SourceLane::from_label(ProviderId::Claude, "  "), None);
    }
}
