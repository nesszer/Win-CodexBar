//! Codex reset-credit expiry notices, ported from upstream CodexBar's
//! `CodexResetCreditExpiryNotifier` (steipete/CodexBar #4838).
//!
//! The module decides and records only. It returns the notice that is due and
//! the receipts that would record it; the caller commits them once the toast
//! was actually shown, so a rejected toast stays retryable. Building the text
//! and showing the toast belongs to the caller.
//!
//! Receipts are SHA-256 hashes over a credit id and its expiry, so the store
//! never holds a raw credit id.

use std::path::PathBuf;

use chrono::{DateTime, Duration, Local, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::limit_reset::write_atomically;
use crate::core::{ObservedResetCredit, ProviderId, format_countdown_until};
use crate::locale::{self, LocaleKey};
use crate::secure_file;
use crate::settings::Settings;

/// Credits that expire within this many seconds (three days) are in scope.
const EXPIRY_WINDOW_SECONDS: i64 = 3 * 24 * 60 * 60;
/// Reminder stages, in seconds before expiry (one day, one hour).
const REMINDER_THRESHOLDS_SECONDS: [i64; 2] = [86_400, 3_600];
const MAX_RECEIPTS: usize = 192;
const STORE_VERSION: u32 = 1;
const STORE_RELATIVE_PATH: &str = "notifications/codex-reset-credit-expiry-v1.json";

/// Which notice is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetCreditNoticeKind {
    /// The set of expiring credits is new. The notice lists all of them.
    Summary,
    /// At least one credit reached a reminder stage.
    Reminder,
}

/// A notice for the caller to show. `expirations` lists the covered credits, soonest first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetCreditNotice {
    pub kind: ResetCreditNoticeKind,
    pub expirations: Vec<DateTime<Utc>>,
}

#[derive(Debug, Serialize, Deserialize)]
struct ReceiptFile {
    version: u32,
    #[serde(default)]
    receipts: Vec<String>,
}

/// A notice that is due, plus the receipts that record it. The caller commits
/// the receipts only after the toast was shown, so a rejected toast can retry.
#[derive(Debug)]
pub struct ResetCreditDecision {
    pub notice: ResetCreditNotice,
    pub receipts: Vec<String>,
}

/// Receipts already shown, persisted as hashes in a versioned JSON file.
#[derive(Debug)]
pub struct ResetCreditReceiptStore {
    path: Option<PathBuf>,
    receipts: Vec<String>,
    loaded: bool,
}

impl ResetCreditReceiptStore {
    /// `config_root` is the app config directory. `None` keeps receipts in memory only.
    pub fn new(config_root: Option<PathBuf>) -> Self {
        Self {
            path: config_root.map(|root| root.join(STORE_RELATIVE_PATH)),
            receipts: Vec::new(),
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
                tracing::warn!(%error, "failed to read Codex reset-credit expiry receipts; starting empty");
                return;
            }
        };
        match serde_json::from_str::<ReceiptFile>(&raw) {
            Ok(file) if file.version == STORE_VERSION => {
                self.receipts = file.receipts;
                self.trim();
            }
            Ok(file) => tracing::warn!(
                version = file.version,
                "unsupported Codex reset-credit expiry receipt version; starting empty"
            ),
            Err(error) => tracing::warn!(
                line = error.line(),
                column = error.column(),
                "failed to decode Codex reset-credit expiry receipts; starting empty"
            ),
        }
    }

    fn contains(&mut self, receipt: &str) -> bool {
        self.ensure_loaded();
        self.receipts.iter().any(|stored| stored == receipt)
    }

    /// Adds a receipt. The oldest receipts go first once the cap is reached.
    fn insert(&mut self, receipt: String) {
        self.ensure_loaded();
        if self.receipts.contains(&receipt) {
            return;
        }
        self.receipts.push(receipt);
        self.trim();
    }

    /// Commits the receipts a decision returned and persists them. Call only
    /// after the notice was actually shown; an unshown notice must stay due.
    pub fn commit(&mut self, receipts: &[String]) {
        for receipt in receipts {
            self.insert(receipt.clone());
        }
        self.save();
    }

    fn trim(&mut self) {
        if self.receipts.len() > MAX_RECEIPTS {
            let excess = self.receipts.len() - MAX_RECEIPTS;
            self.receipts.drain(..excess);
        }
    }

    fn save(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let file = ReceiptFile {
            version: STORE_VERSION,
            receipts: self.receipts.clone(),
        };
        let contents = match serde_json::to_string_pretty(&file) {
            Ok(contents) => contents,
            Err(error) => {
                tracing::warn!(%error, "failed to encode Codex reset-credit expiry receipts");
                return;
            }
        };
        if let Err(error) = write_atomically(path, &contents) {
            tracing::warn!(%error, "failed to persist Codex reset-credit expiry receipts");
        }
    }
}

/// Decides which notice is due for `credits` at `now`.
///
/// Returns `None` without reading or writing the store when `enabled` is false.
/// Also `None` when nothing new is due, or when no credit has time left.
/// Credits without an id or an expiry, credits outside the three-day window, and expired
/// credits never count. The summary fingerprint covers live credits only, matching
/// upstream's `availableInventory(at: now)`.
///
/// The returned receipts are not recorded yet; the caller commits them after
/// showing the toast so a rejected toast can be retried on the next observation.
pub fn decide_reset_credit_notice(
    credits: &[ObservedResetCredit],
    now: DateTime<Utc>,
    enabled: bool,
    store: &mut ResetCreditReceiptStore,
) -> Option<ResetCreditDecision> {
    if !enabled {
        return None;
    }
    let window = Duration::seconds(EXPIRY_WINDOW_SECONDS);
    let mut live: Vec<(&str, DateTime<Utc>)> = credits
        .iter()
        .filter_map(|credit| Some((credit.id.as_deref()?, credit.expires_at?)))
        .filter(|(_, expires_at)| {
            *expires_at > now && expires_at.signed_duration_since(now) <= window
        })
        .collect();
    if live.is_empty() {
        return None;
    }
    live.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(b.0)));

    let summary_receipt = receipt(&live, None);
    let summary_due = !store.contains(&summary_receipt);

    let mut due: Vec<DateTime<Utc>> = Vec::new();
    let mut stage_receipts: Vec<String> = Vec::new();
    for &(id, expires_at) in &live {
        let remaining_ms = expires_at.signed_duration_since(now).num_milliseconds();
        // The smallest stage that is still at or above the remaining time.
        let Some(threshold) = REMINDER_THRESHOLDS_SECONDS
            .iter()
            .copied()
            .filter(|&stage| remaining_ms <= stage * 1_000)
            .min()
        else {
            continue;
        };
        if store.contains(&receipt(&[(id, expires_at)], Some(threshold))) {
            continue;
        }
        due.push(expires_at);
        // Receipt this stage and every later one, so a late first sighting
        // cannot replay the earlier stages afterwards.
        for stage in REMINDER_THRESHOLDS_SECONDS
            .iter()
            .copied()
            .filter(|&stage| stage >= threshold)
        {
            stage_receipts.push(receipt(&[(id, expires_at)], Some(stage)));
        }
    }

    if summary_due {
        // Only the summary posts. The reminder stages above are consumed by it.
        let mut receipts = Vec::with_capacity(stage_receipts.len() + 1);
        receipts.push(summary_receipt);
        receipts.extend(stage_receipts);
        return Some(ResetCreditDecision {
            notice: ResetCreditNotice {
                kind: ResetCreditNoticeKind::Summary,
                expirations: live.iter().map(|(_, expires_at)| *expires_at).collect(),
            },
            receipts,
        });
    }
    if due.is_empty() {
        return None;
    }
    Some(ResetCreditDecision {
        notice: ResetCreditNotice {
            kind: ResetCreditNoticeKind::Reminder,
            expirations: due,
        },
        receipts: stage_receipts,
    })
}

/// Receipt for a summary of `credits` (`threshold` None), or for one credit at a reminder stage.
fn receipt(credits: &[(&str, DateTime<Utc>)], threshold: Option<i64>) -> String {
    let mut material = credits
        .iter()
        .map(|(id, expires_at)| format!("{id}\u{1f}{}", expires_at.timestamp()))
        .collect::<Vec<_>>()
        .join("\u{1e}");
    if let Some(threshold) = threshold {
        material.push('\u{1f}');
        material.push_str(&threshold.to_string());
    }
    Sha256::digest(material.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Title and body of a reset-credit expiry toast. The body has one line per
/// credit, soonest first. Each time follows the reset-time style: a countdown
/// when `reset_time_relative` is on, otherwise the local clock time.
pub fn reset_credit_notice_copy(
    settings: &Settings,
    provider: ProviderId,
    notice: &ResetCreditNotice,
    now: DateTime<Utc>,
) -> (String, String) {
    let language = settings.ui_language;
    let title = locale::format_locale(
        language,
        LocaleKey::ResetCreditExpiryNotificationTitle,
        &[provider.display_name()],
    );
    let lines: Vec<String> = notice
        .expirations
        .iter()
        .enumerate()
        .map(|(index, expires_at)| {
            let number = (index + 1).to_string();
            if settings.reset_time_relative {
                let countdown = format_countdown_until(*expires_at, now);
                locale::format_locale(
                    language,
                    LocaleKey::ResetCreditExpiryLineCountdown,
                    &[number.as_str(), countdown.as_str()],
                )
            } else {
                let clock = expires_at
                    .with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string();
                locale::format_locale(
                    language,
                    LocaleKey::ResetCreditExpiryLineAbsolute,
                    &[number.as_str(), clock.as_str()],
                )
            }
        })
        .collect();
    (title, lines.join("\n"))
}

#[cfg(test)]
mod tests;
