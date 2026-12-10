//! Codex upcoming weekly-reset warnings, ported from upstream CodexBar's
//! `UpcomingResetNotifications` (steipete/CodexBar #4849).
//!
//! Two stages lead the weekly boundary: an early warning 24 hours out and a
//! last call 1 hour out. A stage fires only while the weekly quota still has
//! unused remainder; an exhausted window is silent. State is one entry per
//! hashed account owner, so accounts never share receipts and a changed
//! boundary re-arms every stage.
//!
//! The module decides and records only. It returns the stage due and the
//! state that records it; the caller commits the state once the toast was
//! actually shown, so a rejected toast stays retryable — our receipt model,
//! where upstream persists state before posting.

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};

use super::NotificationManager;
use super::limit_reset::{hashed_state_key, write_atomically};
use crate::core::{ProviderId, format_countdown_until};
use crate::locale::{self, LocaleKey};
use crate::secure_file;
use crate::settings::Settings;

/// The weekly window length this notifier watches (7 days).
const WEEKLY_WINDOW_MINUTES: u32 = 10_080;
const EARLY_WARNING_LEAD: Duration = Duration::hours(24);
const LAST_CALL_LEAD: Duration = Duration::hours(1);

const STORE_VERSION: u32 = 1;
const STORE_RELATIVE_PATH: &str = "notifications/upcoming-reset-state-v1.json";

/// Which reminder is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum UpcomingResetStage {
    /// 24 hours before the boundary.
    EarlyWarning,
    /// 1 hour before the boundary.
    LastCall,
}

impl UpcomingResetStage {
    /// Lead time before the reset boundary at which this stage fires.
    fn lead(self) -> Duration {
        match self {
            Self::EarlyWarning => EARLY_WARNING_LEAD,
            Self::LastCall => LAST_CALL_LEAD,
        }
    }

    /// Firing order, earliest stage first.
    const ALL: [Self; 2] = [Self::EarlyWarning, Self::LastCall];
}

/// Fired stages for one reset boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpcomingResetState {
    pub resets_at: DateTime<Utc>,
    #[serde(default)]
    pub fired: Vec<UpcomingResetStage>,
}

/// The weekly quota lane fields the notifier reads, lifted off the bridge
/// snapshot by the caller.
#[derive(Debug, Clone, Copy)]
pub struct UpcomingResetWeekly {
    pub window_minutes: Option<u32>,
    pub resets_at: Option<DateTime<Utc>>,
    /// Percent of the weekly quota still unused; `0` or non-finite is silent.
    pub remaining_percent: f64,
}

/// Disk key for one owner's state: the same SHA-256 owner hash the limit
/// reset detector uses, so raw account identifiers never reach the file.
pub fn state_key(provider: ProviderId, account_key: &str) -> String {
    hashed_state_key(provider, account_key)
}

/// Deepest stage due at `now` for boundary `resets_at`, plus the state that
/// records it. `previous` only counts when it describes the same boundary —
/// a changed `resets_at` re-arms every stage. A boundary at or before `now`
/// never fires. When a stage fires, every stage at or before it (longer or
/// equal lead) is recorded as fired, so a late first refresh sends only the
/// closest reminder and never replays the earlier one.
pub fn crossed_stage(
    previous: Option<&UpcomingResetState>,
    resets_at: DateTime<Utc>,
    now: DateTime<Utc>,
) -> Option<(UpcomingResetStage, UpcomingResetState)> {
    if resets_at <= now {
        return None;
    }
    let remaining = resets_at.signed_duration_since(now);
    let fired: &[UpcomingResetStage] = previous
        .filter(|state| state.resets_at == resets_at)
        .map(|state| state.fired.as_slice())
        .unwrap_or(&[]);
    // Deepest first: the 1 h stage wins when both leads have elapsed.
    for stage in [
        UpcomingResetStage::LastCall,
        UpcomingResetStage::EarlyWarning,
    ] {
        if remaining > stage.lead() || fired.contains(&stage) {
            continue;
        }
        let mut recorded = fired.to_vec();
        for earlier in UpcomingResetStage::ALL {
            if earlier.lead() >= stage.lead() && !recorded.contains(&earlier) {
                recorded.push(earlier);
            }
        }
        return Some((
            stage,
            UpcomingResetState {
                resets_at,
                fired: recorded,
            },
        ));
    }
    None
}

/// Stage due for `weekly` at `now`, or `None` for every silent case: no
/// weekly lane, a non-weekly window, a missing `resets_at`, exhausted or
/// non-finite quota, or a boundary already past.
pub fn decide_upcoming_reset(
    previous: Option<&UpcomingResetState>,
    weekly: Option<UpcomingResetWeekly>,
    now: DateTime<Utc>,
) -> Option<(UpcomingResetStage, UpcomingResetState)> {
    let weekly = weekly?;
    if weekly.window_minutes != Some(WEEKLY_WINDOW_MINUTES) {
        return None;
    }
    let resets_at = weekly.resets_at?;
    if !weekly.remaining_percent.is_finite() || weekly.remaining_percent <= 0.0 {
        return None;
    }
    crossed_stage(previous, resets_at, now)
}

/// Title and body of the upcoming-reset toast. The account label is omitted
/// when personal info is hidden or the label is blank.
pub fn upcoming_reset_notification_copy(
    settings: &Settings,
    provider: ProviderId,
    resets_at: DateTime<Utc>,
    remaining_percent: f64,
    account_label: Option<&str>,
    now: DateTime<Utc>,
) -> (String, String) {
    let language = settings.ui_language;
    let window_label = NotificationManager::window_label("weekly", language);
    let title = locale::format_locale(
        language,
        LocaleKey::UpcomingResetNotificationTitle,
        &[provider.display_name(), &window_label],
    );
    let remaining = format!("{remaining_percent:.0}%");
    let countdown = format_countdown_until(resets_at, now);
    let label = account_label
        .map(str::trim)
        .filter(|label| !label.is_empty() && !settings.hide_personal_info);
    let body = match label {
        Some(label) => locale::format_locale(
            language,
            LocaleKey::UpcomingResetNotificationBodyWithAccount,
            &[label, remaining.as_str(), countdown.as_str()],
        ),
        None => locale::format_locale(
            language,
            LocaleKey::UpcomingResetNotificationBody,
            &[remaining.as_str(), countdown.as_str()],
        ),
    };
    (title, body)
}

#[derive(Debug, Serialize, Deserialize)]
struct UpcomingResetStoreFile {
    version: u32,
    #[serde(default)]
    states: BTreeMap<String, UpcomingResetState>,
}

/// Per-owner upcoming-reset state, persisted as hashes in a versioned JSON
/// file under the config root. One entry per `(provider, account)` pair.
#[derive(Debug)]
pub struct UpcomingResetStore {
    path: Option<PathBuf>,
    states: BTreeMap<String, UpcomingResetState>,
    loaded: bool,
}

impl UpcomingResetStore {
    /// `config_root` is the app config directory. `None` keeps state in memory only.
    pub fn new(config_root: Option<PathBuf>) -> Self {
        Self {
            path: config_root.map(|root| root.join(STORE_RELATIVE_PATH)),
            states: BTreeMap::new(),
            loaded: false,
        }
    }

    fn ensure_loaded(&mut self) {
        if self.loaded {
            return;
        }
        self.loaded = true;
        let Some(path) = &self.path else {
            return;
        };
        let raw = match secure_file::read_string(path) {
            Ok(raw) => raw,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
            Err(error) => {
                tracing::warn!(%error, "failed to read upcoming reset notification state; starting empty");
                return;
            }
        };
        match serde_json::from_str::<UpcomingResetStoreFile>(&raw) {
            Ok(file) if file.version == STORE_VERSION => {
                self.states = file.states;
            }
            Ok(file) => tracing::warn!(
                version = file.version,
                "unsupported upcoming reset notification state version; starting empty"
            ),
            Err(error) => tracing::warn!(
                line = error.line(),
                column = error.column(),
                "failed to decode upcoming reset notification state; starting empty"
            ),
        }
    }

    /// Stored state for `key`, if this boundary already fired stages.
    pub fn state(&mut self, key: &str) -> Option<UpcomingResetState> {
        self.ensure_loaded();
        self.states.get(key).cloned()
    }

    /// Records `state` for `key` and persists the file. Call only after the
    /// toast was shown; an unshown stage must stay due.
    pub fn commit(&mut self, key: String, state: UpcomingResetState) {
        self.ensure_loaded();
        self.states.insert(key, state);
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let file = UpcomingResetStoreFile {
            version: STORE_VERSION,
            states: self.states.clone(),
        };
        let contents = match serde_json::to_string_pretty(&file) {
            Ok(contents) => contents,
            Err(error) => {
                tracing::warn!(%error, "failed to encode upcoming reset notification state");
                return;
            }
        };
        if let Err(error) = write_atomically(path, &contents) {
            tracing::warn!(%error, "failed to persist upcoming reset notification state");
        }
    }
}

#[cfg(test)]
mod tests;
