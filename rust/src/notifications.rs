//! System notifications for CodexBar
//!
//! Provides Windows toast notifications for usage alerts

use crate::core::{ProviderId, ResetCreditsObservation};
use crate::core::{RateWindow, UsagePace};
use crate::locale::{self, LocaleKey};
use crate::settings::Settings;
use crate::sound::{NotificationSoundEvent, play_alert};
use chrono::{DateTime, Utc};

pub mod codex_reset_credit_expiry;
mod credential;
mod identity_gaps;
mod limit_reset;
mod upcoming_reset;

pub use crate::core::UpcomingResetWeekly;
pub use credential::CredentialAlertPolicy;
use credential::CredentialEpisodes;
pub use identity_gaps::WarningScope;
pub use limit_reset::{
    LimitResetAccount, LimitResetObservation, LimitResetPersistence, LimitResetSample,
    LimitResetWindow, limit_reset_notification_copy, limit_reset_supported,
};

/// Notification types
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NotificationType {
    /// Usage is approaching limit (high threshold)
    HighUsage,
    /// Usage is critical (critical threshold)
    CriticalUsage,
    /// Usage limit exhausted
    Exhausted,
    /// Provider status issue
    StatusIssue,
    /// Session quota depleted (at 100% usage)
    SessionDepleted,
    /// Session quota restored (back from 100%)
    SessionRestored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PredictiveWarningWindow {
    Session,
    Weekly,
}

impl PredictiveWarningWindow {
    fn localized_label(self, language: crate::settings::Language) -> String {
        locale::get_text(
            language,
            match self {
                Self::Session => LocaleKey::ProviderSession,
                Self::Weekly => LocaleKey::ProviderWeekly,
            },
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PredictiveResetWindow {
    window_minutes: Option<u32>,
    resets_at: DateTime<Utc>,
}

impl PredictiveResetWindow {
    fn belongs_to_same_cycle(&self, other: &Self) -> bool {
        if self.window_minutes != other.window_minutes {
            return false;
        }
        let tolerance_secs = self
            .window_minutes
            .map(|minutes| i64::from(minutes) * 30)
            .unwrap_or(300)
            .max(300);
        (self.resets_at - other.resets_at).num_seconds().abs() < tolerance_secs
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PredictiveWarningKey {
    provider: ProviderId,
    identity: String,
    window: PredictiveWarningWindow,
    reset: PredictiveResetWindow,
}

impl NotificationType {
    pub fn title(&self, language: crate::settings::Language) -> String {
        locale::get_text(
            language,
            match self {
                NotificationType::HighUsage => LocaleKey::NotificationHighUsageTitle,
                NotificationType::CriticalUsage => LocaleKey::NotificationCriticalUsageTitle,
                NotificationType::Exhausted => LocaleKey::NotificationExhaustedTitle,
                NotificationType::StatusIssue => LocaleKey::NotificationStatusIssueTitle,
                NotificationType::SessionDepleted => LocaleKey::NotificationSessionDepletedTitle,
                NotificationType::SessionRestored => LocaleKey::NotificationSessionRestoredTitle,
            },
        )
    }

    fn is_threshold_toast(self) -> bool {
        matches!(
            self,
            NotificationType::HighUsage
                | NotificationType::CriticalUsage
                | NotificationType::Exhausted
        )
    }
}

/// Dedupe identity for threshold toasts.
/// - `account`: stable per-account discriminator (email, token-account id, …).
///   Empty string is the legacy single-account lane.
/// - `window`: rate window id (`"session"`, `"weekly"`, …) so budgets arm independently.
type ThresholdKey = (
    ProviderId,
    String, /* account */
    String, /* window */
    NotificationType,
);

/// Session-transition tracking key: provider + session owner (see
/// `identity_gaps::session_owner_of`). Threshold keys stay per account.
type SessionTransitionKey = (ProviderId, String /* session owner */);

/// Session-transition key for a sample's account, normalized to its session owner.
fn session_transition_key(provider: ProviderId, account: &str) -> SessionTransitionKey {
    (
        provider,
        identity_gaps::session_owner_of(provider, account).to_string(),
    )
}

/// Depleted marker for a session owner. Shares `sent_notifications` with threshold keys.
fn session_depleted_key(provider: ProviderId, owner: &str) -> ThresholdKey {
    (
        provider,
        owner.to_string(),
        "session".to_string(),
        NotificationType::SessionDepleted,
    )
}

/// Notification manager
pub struct NotificationManager {
    /// Track which notifications have been sent to avoid spam
    sent_notifications: std::collections::HashSet<ThresholdKey>,
    /// Track previous session percent for depleted/restored transitions (per account)
    previous_session_percent: std::collections::HashMap<SessionTransitionKey, f64>,
    /// Account that produced the last session transition sample per provider. A change
    /// (including missing identity `""` versus a named account) starts a fresh baseline.
    session_owner: std::collections::HashMap<ProviderId, String>,
    predictive_warning_keys: std::collections::HashSet<PredictiveWarningKey>,
    deepseek_pricing_period: Option<String>,
    identity_gaps: identity_gaps::IdentityGapState,
    /// Open credential-expiry episodes (in memory; reset on restart).
    credential_episodes: CredentialEpisodes,
    /// Session restored toasts held for the reset detector this batch (only
    /// while limit reset notifications are on).
    deferred_restored: std::collections::HashSet<SessionTransitionKey>,
    limit_reset: limit_reset::LimitResetTracker,
    /// Codex reset-credit expiry receipts (hashed), under the same config root.
    codex_reset_credits: codex_reset_credit_expiry::ResetCreditReceiptStore,
    /// Codex upcoming weekly-reset state (hashed owners), same config root.
    upcoming_reset: upcoming_reset::UpcomingResetStore,
    /// Toasts that would have been shown; tests assert on this instead of popping real toasts.
    #[cfg(test)]
    toasts: std::cell::RefCell<Vec<String>>,
    /// Upcoming `show_toast` calls that report failure; tests inject a rejected toast.
    #[cfg(test)]
    toast_failures: std::cell::Cell<usize>,
}

impl NotificationManager {
    pub fn new() -> Self {
        Self {
            sent_notifications: std::collections::HashSet::new(),
            previous_session_percent: std::collections::HashMap::new(),
            session_owner: std::collections::HashMap::new(),
            predictive_warning_keys: std::collections::HashSet::new(),
            deepseek_pricing_period: None,
            identity_gaps: identity_gaps::IdentityGapState::default(),
            credential_episodes: CredentialEpisodes::default(),
            deferred_restored: std::collections::HashSet::new(),
            limit_reset: limit_reset::LimitResetTracker::new(
                limit_reset::LimitResetTracker::default_config_root(),
            ),
            codex_reset_credits: codex_reset_credit_expiry::ResetCreditReceiptStore::new(
                limit_reset::LimitResetTracker::default_config_root(),
            ),
            upcoming_reset: upcoming_reset::UpcomingResetStore::new(
                limit_reset::LimitResetTracker::default_config_root(),
            ),
            #[cfg(test)]
            toasts: std::cell::RefCell::new(Vec::new()),
            #[cfg(test)]
            toast_failures: std::cell::Cell::new(0),
        }
    }

    /// Feed one fresh Codex reset-credit observation into the expiry notifier and
    /// show a toast when a summary or reminder is due. Receipts keep each due
    /// notice to one toast; they are committed only after the toast was shown,
    /// so a rejected toast stays due for the next observation.
    pub fn observe_reset_credits(
        &mut self,
        provider: ProviderId,
        observation: &ResetCreditsObservation,
        settings: &Settings,
    ) {
        // `show_notifications` mutes every alert except Quota depleted &
        // restored, and a muted notice must not consume its receipts.
        if !settings.show_notifications {
            return;
        }
        let now = Utc::now();
        let Some(decision) = codex_reset_credit_expiry::decide_reset_credit_notice(
            &observation.credits,
            now,
            settings.codex_reset_credit_expiry_notifications_enabled,
            &mut self.codex_reset_credits,
        ) else {
            return;
        };
        let (title, body) = codex_reset_credit_expiry::reset_credit_notice_copy(
            settings,
            provider,
            &decision.notice,
            now,
        );
        if self.show_toast(&title, &body) {
            self.codex_reset_credits.commit(&decision.receipts);
        }
    }

    /// Feed one fresh Codex weekly observation into the upcoming-reset
    /// notifier and show a toast when the 24 h or 1 h stage is due with quota
    /// unused. Receipts commit only after `show_toast` accepts the toast —
    /// our receipt model keeps a rejected toast due for the next observation,
    /// where upstream persists state before posting.
    pub fn observe_upcoming_reset(
        &mut self,
        provider: ProviderId,
        weekly: Option<UpcomingResetWeekly>,
        owner: Option<&LimitResetAccount>,
        settings: &Settings,
        now: DateTime<Utc>,
    ) {
        if !settings.show_notifications || !settings.upcoming_reset_notifications_enabled {
            return;
        }
        let Some(owner) = owner else {
            return;
        };
        let state_key = upcoming_reset::state_key(provider, &owner.key);
        let previous = self.upcoming_reset.state(&state_key);
        let Some((_, new_state)) =
            upcoming_reset::decide_upcoming_reset(previous.as_ref(), weekly, now)
        else {
            return;
        };
        let remaining = weekly.map_or(0.0, |weekly| weekly.remaining_percent);
        let (title, body) = upcoming_reset::upcoming_reset_notification_copy(
            settings,
            provider,
            new_state.resets_at,
            remaining,
            owner.label.as_deref(),
            now,
        );
        if self.show_toast(&title, &body) {
            self.upcoming_reset.commit(state_key, new_state);
        }
    }

    /// Observe a DeepSeek pricing period and notify once per observed transition.
    /// Intentionally silent; this advisory must not play a notification sound.
    pub fn notify_pricing_transition(&mut self, period: &str, settings: &Settings) {
        let changed = self
            .deepseek_pricing_period
            .as_deref()
            .is_some_and(|previous| previous != period);
        self.deepseek_pricing_period = Some(period.to_string());
        if !settings.show_notifications || !changed {
            return;
        }
        let label = match period {
            "peak" => "peak",
            "offPeak" => "off-peak",
            _ => "standard/pre-schedule",
        };
        self.show_toast(
            "DeepSeek pricing schedule",
            &format!("DeepSeek is currently in {label} hours."),
        );
    }

    pub fn record_predictive_observation(
        &mut self,
        enabled: bool,
        provider: ProviderId,
        identity: &str,
        window: PredictiveWarningWindow,
        rate_window: &RateWindow,
        pace: &UsagePace,
    ) -> bool {
        self.record_predictive_observation_within(
            enabled,
            provider,
            identity,
            window,
            rate_window,
            pace,
            None,
        )
    }

    /// Like [`Self::record_predictive_observation`], but with `lead_seconds`
    /// the warning waits until the estimated run-out is that close. An
    /// observation further out is not a warning and does not arm the
    /// once-per-cycle dedupe, so the warning still fires later in the same
    /// cycle once the run-out comes within the lead.
    #[allow(
        clippy::too_many_arguments,
        reason = "mirrors record_predictive_observation plus the lead"
    )]
    pub fn record_predictive_observation_within(
        &mut self,
        enabled: bool,
        provider: ProviderId,
        identity: &str,
        window: PredictiveWarningWindow,
        rate_window: &RateWindow,
        pace: &UsagePace,
        lead_seconds: Option<f64>,
    ) -> bool {
        if !enabled {
            self.predictive_warning_keys
                .retain(|key| key.provider != provider);
            return false;
        }
        if !matches!(provider, ProviderId::Claude | ProviderId::Codex) || identity.is_empty() {
            return false;
        }
        let Some(resets_at) = rate_window.resets_at else {
            return false;
        };
        let key = PredictiveWarningKey {
            provider,
            identity: identity.to_string(),
            window,
            reset: PredictiveResetWindow {
                window_minutes: rate_window.window_minutes,
                resets_at,
            },
        };

        let warned_this_cycle = self.predictive_warning_keys.iter().any(|existing| {
            existing.provider == key.provider
                && existing.identity == key.identity
                && existing.window == key.window
                && existing.reset.belongs_to_same_cycle(&key.reset)
        });

        let valid_eta = pace.eta_seconds.filter(|eta| eta.is_finite() && *eta > 0.0);

        // Still heading for a run-out, but further out than the lead: not a
        // warning yet. Return before the key is touched, so a warning already
        // sent this cycle stays armed and a pace that drifts out of the lead
        // and back in does not toast twice. Recovery (`will_last_to_reset`)
        // and a new cycle still clear it below.
        if !pace.will_last_to_reset
            && let (Some(lead), Some(eta)) = (lead_seconds, valid_eta)
            && eta > lead
        {
            return false;
        }

        self.predictive_warning_keys.retain(|existing| {
            existing.provider != key.provider
                || existing.identity != key.identity
                || existing.window != key.window
        });

        if pace.will_last_to_reset {
            return false;
        }
        if valid_eta.is_none() {
            return false;
        }

        self.predictive_warning_keys.insert(key);
        !warned_this_cycle
    }

    pub fn set_predictive_warnings_enabled(&mut self, provider: ProviderId, enabled: bool) {
        if !enabled {
            self.predictive_warning_keys
                .retain(|key| key.provider != provider);
        }
    }

    pub fn check_predictive_pace(
        &mut self,
        provider: ProviderId,
        identity: &str,
        window: PredictiveWarningWindow,
        rate_window: &RateWindow,
        pace: &UsagePace,
        settings: &Settings,
    ) {
        if !self.record_predictive_observation_within(
            settings.show_notifications && settings.predictive_pace_warning_enabled,
            provider,
            identity,
            window,
            rate_window,
            pace,
            settings.predictive_pace_warning_lead_seconds(),
        ) {
            return;
        }

        let eta = format_duration(pace.eta_seconds.unwrap_or_default());
        let provider_name = provider.display_name();
        let window_label = window.localized_label(settings.ui_language);
        let title = locale::format_locale(
            settings.ui_language,
            LocaleKey::PredictivePaceWarningTitle,
            &[provider_name, &window_label],
        );
        let body = locale::format_locale(
            settings.ui_language,
            LocaleKey::PredictivePaceWarningBody,
            &[&eta],
        );
        self.show_toast(&title, &body);
        Self::play_notification_sound(NotificationSoundEvent::PredictiveWarning, settings);
    }

    /// Check usage and send notifications if thresholds are crossed.
    ///
    /// `account` is a stable account discriminator (email, token-account id, …).
    /// Pass `""` for single-account providers when no identity is available.
    pub fn check_and_notify(
        &mut self,
        provider: ProviderId,
        account: &str,
        window: &str,
        used_percent: f64,
        settings: &Settings,
    ) {
        if !settings.quota_warning_enabled(provider, window) {
            // Quota warnings set to Off for this provider window: forget its
            // sent state so turning them back on starts fresh (Mac parity).
            self.clear_threshold_toasts(provider, account, window);
            return;
        }
        if !settings.show_notifications {
            return;
        }

        let thresholds = settings.usage_thresholds(provider, window);
        let notification_type = if used_percent >= 100.0 {
            Some(NotificationType::Exhausted)
        } else if used_percent >= thresholds.critical {
            Some(NotificationType::CriticalUsage)
        } else if used_percent >= thresholds.high {
            Some(NotificationType::HighUsage)
        } else {
            // Clear only this provider+account+window's threshold toasts so a cool
            // session on one account cannot re-arm another account's weekly (or
            // another window on the same account) on the next poll.
            self.clear_threshold_toasts(provider, account, window);
            None
        };

        if let Some(notif_type) = notification_type {
            let key = (
                provider,
                account.to_string(),
                window.to_string(),
                notif_type,
            );
            if !self.sent_notifications.contains(&key) {
                self.send_notification(provider, window, used_percent, notif_type, settings);
                self.sent_notifications.insert(key);
            }
        }
    }

    fn clear_threshold_toasts(&mut self, provider: ProviderId, account: &str, window: &str) {
        self.sent_notifications.retain(|(p, a, w, t)| {
            *p != provider || a != account || w != window || !t.is_threshold_toast()
        });
    }

    /// Observe a session lane across all session consumers. Informational
    /// placeholders represent missing data and must not clear or re-arm
    /// threshold, transition, or hook state in the caller.
    pub fn check_session_lane(
        &mut self,
        provider: ProviderId,
        account: &str,
        used_percent: f64,
        is_informational: bool,
        settings: &Settings,
    ) -> bool {
        if is_informational {
            return false;
        }

        self.check_and_notify(provider, account, "session", used_percent, settings);
        self.check_session_transition(provider, account, used_percent, settings);
        true
    }

    /// Check session quota transitions (depleted/restored)
    /// Call this with each usage update to detect transitions.
    ///
    /// `account` scopes depleted/restored state so multi-account providers do not
    /// cross-arm session transitions.
    pub fn check_session_transition(
        &mut self,
        provider: ProviderId,
        account: &str,
        current_percent: f64,
        settings: &Settings,
    ) {
        const DEPLETED_THRESHOLD: f64 = 99.99; // Consider depleted at 99.99%+

        // Upstream `ownerChanged`: a different account (or missing identity versus a named
        // one) re-baselines and drops every session edge for this provider. Recovery seen
        // while another account owned the lane must not surface as a restore on return.
        // Owner tracking runs even while session alerts are off, so a switch made while
        // they are off cannot leave a depletion for the next owner to restore.
        let transition_key = session_transition_key(provider, account);
        let owner_changed = self.observe_session_owner(provider, account);
        if owner_changed {
            self.reset_session_transition_state(provider);
            self.previous_session_percent
                .insert(transition_key, current_percent);
            return;
        }
        if !settings.session_quota_notifications_enabled {
            return;
        }

        let previous_percent = self
            .previous_session_percent
            .get(&transition_key)
            .copied()
            .unwrap_or(0.0);

        // Check for depleted transition: was not depleted, now is
        if previous_percent < DEPLETED_THRESHOLD && current_percent >= DEPLETED_THRESHOLD {
            let title = NotificationType::SessionDepleted.title(settings.ui_language);
            let body = locale::format_locale(
                settings.ui_language,
                LocaleKey::NotificationSessionDepletedBody,
                &[provider.display_name()],
            );
            self.show_toast(&title, &body);
            Self::play_notification_sound(NotificationSoundEvent::SessionDepleted, settings);
            self.sent_notifications
                .insert(session_depleted_key(provider, &transition_key.1));
        }
        // Check for restored transition: was depleted, now is not
        else if previous_percent >= DEPLETED_THRESHOLD && current_percent < DEPLETED_THRESHOLD {
            // Only notify restored if we previously sent a depleted notification
            let depleted_key = session_depleted_key(provider, &transition_key.1);
            if self.sent_notifications.contains(&depleted_key) {
                if settings.limit_reset_notifications_enabled {
                    // The reset detector decides whether this restored toast or a
                    // reset banner announces the session reset.
                    self.deferred_restored.insert(transition_key.clone());
                } else {
                    self.post_session_restored(provider, settings);
                }
                self.sent_notifications.remove(&depleted_key);
            }
        }

        // Update the tracked previous percent for this session owner
        self.previous_session_percent
            .insert(transition_key, current_percent);
    }

    /// Record the session owner for `account` and report whether it differs from the
    /// previous sample's owner for this provider.
    fn observe_session_owner(&mut self, provider: ProviderId, account: &str) -> bool {
        let owner = identity_gaps::session_owner_of(provider, account);
        self.session_owner
            .insert(provider, owner.to_string())
            .is_some_and(|previous| previous != owner)
    }

    /// Forget every session edge for `provider` (all accounts): the baseline, pending
    /// depleted flags, and deferred restored confirmations. Threshold toasts are kept.
    fn reset_session_transition_state(&mut self, provider: ProviderId) {
        self.previous_session_percent
            .retain(|(p, _), _| *p != provider);
        self.sent_notifications.retain(|(p, _, w, t)| {
            *p != provider || w != "session" || *t != NotificationType::SessionDepleted
        });
        self.deferred_restored.retain(|(p, _)| *p != provider);
    }

    fn post_session_restored(&self, provider: ProviderId, settings: &Settings) {
        let title = NotificationType::SessionRestored.title(settings.ui_language);
        let body = locale::format_locale(
            settings.ui_language,
            LocaleKey::NotificationSessionRestoredBody,
            &[provider.display_name()],
        );
        self.show_toast(&title, &body);
        Self::play_notification_sound(NotificationSoundEvent::SessionRestored, settings);
    }

    /// Send a Windows toast notification with sound
    fn send_notification(
        &self,
        provider: ProviderId,
        window: &str,
        used_percent: f64,
        notif_type: NotificationType,
        settings: &Settings,
    ) {
        let title = notif_type.title(settings.ui_language);
        let body = Self::notification_body(
            provider,
            window,
            used_percent,
            notif_type,
            settings.ui_language,
        );
        self.show_toast(&title, &body);
        Self::play_notification_sound(Self::sound_event_for(notif_type), settings);
    }

    fn window_label(window: &str, language: crate::settings::Language) -> String {
        let key = match window {
            "session" => LocaleKey::NotificationWindowSession,
            "weekly" => LocaleKey::NotificationWindowWeekly,
            other if !other.is_empty() => return other.to_string(),
            _ => LocaleKey::NotificationWindowUsage,
        };
        locale::get_text(language, key)
    }

    fn notification_body(
        provider: ProviderId,
        window: &str,
        used_percent: f64,
        notif_type: NotificationType,
        language: crate::settings::Language,
    ) -> String {
        let provider_name = provider.display_name();
        let window_label = Self::window_label(window, language);
        let percent = format!("{used_percent:.0}");
        let usage_args = [provider_name, window_label.as_str(), percent.as_str()];
        let provider_args = [provider_name];
        let (key, args): (LocaleKey, &[&str]) = match notif_type {
            NotificationType::HighUsage => (LocaleKey::NotificationHighUsageBody, &usage_args),
            NotificationType::CriticalUsage => {
                (LocaleKey::NotificationCriticalUsageBody, &usage_args)
            }
            NotificationType::Exhausted => (LocaleKey::NotificationExhaustedBody, &usage_args),
            NotificationType::StatusIssue => {
                (LocaleKey::NotificationStatusIssueBody, &provider_args)
            }
            NotificationType::SessionDepleted => {
                (LocaleKey::NotificationSessionDepletedBody, &provider_args)
            }
            NotificationType::SessionRestored => {
                (LocaleKey::NotificationSessionRestoredBody, &provider_args)
            }
        };
        locale::format_locale(language, key, args)
    }

    fn sound_event_for(notif_type: NotificationType) -> NotificationSoundEvent {
        match notif_type {
            NotificationType::HighUsage => NotificationSoundEvent::HighUsage,
            NotificationType::CriticalUsage => NotificationSoundEvent::CriticalUsage,
            NotificationType::Exhausted => NotificationSoundEvent::Exhausted,
            NotificationType::StatusIssue => NotificationSoundEvent::StatusIssue,
            NotificationType::SessionDepleted => NotificationSoundEvent::SessionDepleted,
            NotificationType::SessionRestored => NotificationSoundEvent::SessionRestored,
        }
    }

    fn play_notification_sound(event: NotificationSoundEvent, settings: &Settings) {
        if let Err(error) = play_alert(event, settings) {
            tracing::warn!(?event, %error, "notification sound failed to play");
        }
    }

    /// Tests record the toast and report it as handed to the OS.
    #[cfg(test)]
    fn show_toast(&self, title: &str, body: &str) -> bool {
        let failures = self.toast_failures.get();
        if failures > 0 {
            self.toast_failures.set(failures - 1);
            return false;
        }
        self.toasts.borrow_mut().push(format!("{title}: {body}"));
        true
    }

    /// Returns whether Windows accepted the toast. A failure logs a warning the
    /// first time in this run and at debug level after that, so a persistent
    /// failure (for example a broken notification registration) cannot fill the
    /// log on every refresh. Callers that retry, such as credential alerts, still
    /// see `false`.
    #[cfg(all(target_os = "windows", not(test)))]
    fn show_toast(&self, title: &str, body: &str) -> bool {
        use std::sync::Once;
        use std::sync::atomic::{AtomicBool, Ordering};

        // Register our AUMID (App User Model ID) exactly once per process so that
        // CreateToastNotifierWithId("CodexBar") finds a valid registration.
        static AUMID_INIT: Once = Once::new();
        AUMID_INIT.call_once(ensure_aumid_registered);
        static FAILURE_WARNED: AtomicBool = AtomicBool::new(false);

        match show_native_toast(&toast_xml(title, body)) {
            Ok(()) => {
                tracing::debug!("Toast notification shown: {}", title);
                true
            }
            Err(error) => {
                if FAILURE_WARNED.swap(true, Ordering::Relaxed) {
                    tracing::debug!(%error, "Toast notification '{}' failed", title);
                } else {
                    tracing::warn!(%error, "Toast notification '{}' failed", title);
                }
                false
            }
        }
    }

    #[cfg(all(not(target_os = "windows"), not(test)))]
    fn show_toast(&self, title: &str, body: &str) -> bool {
        use std::process::Command;

        // Try notify-send first (works on most Linux distros including WSL with WSLg)
        if let Ok(output) = Command::new("notify-send")
            .args([
                "--app-name=CodexBar",
                "--icon=dialog-information",
                title,
                body,
            ])
            .output()
            && output.status.success()
        {
            tracing::debug!("Sent notification via notify-send: {}", title);
            return true;
        }

        tracing::info!("Notification: {} - {}", title, body);
        false
    }
}

fn format_duration(seconds: f64) -> String {
    // Display-only duration label; the value is ceiled to whole minutes and
    // clamped to at least 1, so only astronomically large inputs could truncate.
    #[allow(
        clippy::cast_possible_truncation,
        reason = "whole-minutes display label; ceil/max bound the value to realistic durations"
    )]
    let total_minutes = (seconds / 60.0).ceil().max(1.0) as i64;
    let days = total_minutes / 1440;
    let hours = (total_minutes % 1440) / 60;
    let minutes = total_minutes % 60;
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{minutes}m")
    }
}

impl Default for NotificationManager {
    fn default() -> Self {
        Self::new()
    }
}

/// Toast XML for a title and body: the Windows 10+ generic template with
/// silent audio (CodexBar plays its own alert sounds).
#[cfg(any(target_os = "windows", test))]
fn toast_xml(title: &str, body: &str) -> String {
    format!(
        r#"<toast><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text></binding></visual><audio silent="true"/></toast>"#,
        xml_escape(title),
        xml_escape(body)
    )
}

/// Escape text for an XML element so a title or body cannot change the toast markup.
#[cfg(any(target_os = "windows", test))]
fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// Show a toast through the WinRT notification API in-process. This replaces a
/// PowerShell script that called the same API and could flash a console (#1079).
/// windows-rs joins the process MTA itself when the calling thread has no COM
/// apartment, so this works from any thread.
#[cfg(target_os = "windows")]
fn show_native_toast(xml: &str) -> windows::core::Result<()> {
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::UI::Notifications::{ToastNotification, ToastNotificationManager};
    use windows::core::HSTRING;

    let document = XmlDocument::new()?;
    document.LoadXml(&HSTRING::from(xml))?;
    let toast = ToastNotification::CreateToastNotification(&document)?;
    let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from("CodexBar"))?;
    notifier.Show(&toast)
}

/// Register the CodexBar App User Model ID (AUMID) in the Windows registry so that
/// `CreateToastNotifier("CodexBar")` resolves to a valid notifier instead of returning
/// null.  Must be called at least once before the first toast.  Safe to call multiple
/// times (idempotent registry write).
#[cfg(target_os = "windows")]
fn ensure_aumid_registered() {
    use winreg::RegKey;
    use winreg::enums::*;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    // HKCU\SOFTWARE\Classes\AppUserModelId\<AUMID> is the documented path for
    // registering Win32 desktop app AUMIDs without a COM server or Start Menu shortcut.
    let result = hkcu
        .create_subkey(r"SOFTWARE\Classes\AppUserModelId\CodexBar")
        .and_then(|(key, _)| key.set_value("DisplayName", &"CodexBar"));

    match result {
        Ok(()) => tracing::debug!("CodexBar AUMID registered for Windows toast notifications"),
        Err(e) => tracing::warn!("Failed to register CodexBar AUMID: {}", e),
    }
}

#[cfg(test)]
mod properties;
#[cfg(test)]
mod tests;
