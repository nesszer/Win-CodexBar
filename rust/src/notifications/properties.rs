//! Property tests for `NotificationManager::check_session_transition`.
//! Regression net for 0.85.0 upstream #4138 (fix 09047b05e): a session
//! depleted/restored baseline belongs to one account owner at a time, so an
//! owner change — including missing identity `""` versus a named account —
//! re-baselines silently and never surfaces another owner's pending edges.

use super::*;
use crate::settings::Language;
use proptest::prelude::*;

/// Toast edge kinds `check_session_transition` can produce.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SessionEdge {
    Depleted,
    Restored,
}

/// Reference model of the intended owner-scoped transition semantics.
///
/// The first sample for a provider is a normal edge against a 0% baseline.
/// Every later owner change (per `session_owner_of`, so Claude's two
/// unresolved source keys share one owner) re-baselines silently and drops
/// the pending depleted marker. While session alerts are off the owner is
/// still observed and owner changes still re-baseline, but the baseline
/// percent is not updated until alerts are back on.
#[derive(Debug)]
struct SessionModel {
    owner: Option<String>,
    previous: f64,
    depleted_pending: bool,
}

impl SessionModel {
    fn new() -> Self {
        Self {
            owner: None,
            previous: 0.0,
            depleted_pending: false,
        }
    }

    fn observe(
        &mut self,
        provider: ProviderId,
        account: &str,
        used_percent: f64,
        alerts_on: bool,
    ) -> Option<SessionEdge> {
        const DEPLETED_THRESHOLD: f64 = 99.99;
        let owner = super::identity_gaps::session_owner_of(provider, account);
        let owner_changed = self
            .owner
            .as_deref()
            .is_some_and(|previous| previous != owner);
        if owner_changed {
            self.owner = Some(owner.to_string());
            self.previous = used_percent;
            self.depleted_pending = false;
            return None;
        }
        self.owner = Some(owner.to_string());
        if !alerts_on {
            return None;
        }
        let edge = if self.previous < DEPLETED_THRESHOLD && used_percent >= DEPLETED_THRESHOLD {
            self.depleted_pending = true;
            Some(SessionEdge::Depleted)
        } else if self.previous >= DEPLETED_THRESHOLD
            && used_percent < DEPLETED_THRESHOLD
            && self.depleted_pending
        {
            self.depleted_pending = false;
            Some(SessionEdge::Restored)
        } else {
            None
        };
        self.previous = used_percent;
        edge
    }
}

fn provider_strategy() -> impl Strategy<Value = ProviderId> {
    prop_oneof![
        3 => Just(ProviderId::Claude),
        1 => Just(ProviderId::Codex),
        1 => Just(ProviderId::Cursor),
    ]
}

fn account_strategy() -> impl Strategy<Value = String> {
    prop_oneof![
        8 => prop::sample::select(vec![
            String::new(),
            "account-a@example.com".to_string(),
            "account-b@example.com".to_string(),
            "account-c@example.com".to_string(),
            "claude:oauth:unknown".to_string(),
            "claude:cli:unknown".to_string(),
        ]),
        1 => proptest::string::string_regex("[ -~]{0,24}").expect("account regex"),
    ]
}

/// Percent readings biased toward the 99.99% depletion boundary so owner
/// changes and restored edges actually occur.
fn percent_strategy() -> impl Strategy<Value = f64> {
    prop_oneof![
        2 => Just(0.0),
        2 => Just(50.0),
        3 => Just(99.98),
        3 => Just(99.99),
        3 => Just(99.995),
        3 => Just(100.0),
        6 => 0.0f64..=100.0,
    ]
}

fn session_edge_of(toast: &str) -> SessionEdge {
    if toast.starts_with(&NotificationType::SessionDepleted.title(Language::English)) {
        SessionEdge::Depleted
    } else if toast.starts_with(&NotificationType::SessionRestored.title(Language::English)) {
        SessionEdge::Restored
    } else {
        panic!("unexpected session toast: {toast}");
    }
}

proptest! {
    /// B140 (0.85.0, upstream #4138; fix 09047b05e): an account owner change,
    /// including missing identity versus a named account, never fires
    /// SessionDepleted or a restore on its first sample; later samples for
    /// the new owner produce normal edges again.
    #[test]
    fn session_owner_change_rebaselines_without_edges(
        (provider, samples) in (
            provider_strategy(),
            prop::collection::vec(
                (account_strategy(), percent_strategy(), any::<bool>()),
                1..=32,
            ),
        )
    ) {
        let settings_on = Settings {
            session_quota_notifications_enabled: true,
            sound_enabled: false,
            ..Settings::default()
        };
        let settings_off = Settings {
            session_quota_notifications_enabled: false,
            sound_enabled: false,
            ..Settings::default()
        };
        let mut manager = NotificationManager::new();
        let mut model = SessionModel::new();
        for (account, used_percent, alerts_on) in &samples {
            let settings = if *alerts_on {
                &settings_on
            } else {
                &settings_off
            };
            let expected: Vec<SessionEdge> =
                model.observe(provider, account, *used_percent, *alerts_on).into_iter().collect();
            let before = manager.toasts.borrow().len();
            manager.check_session_transition(provider, account, *used_percent, settings);
            let actual: Vec<SessionEdge> = manager.toasts.borrow()[before..]
                .iter()
                .map(|toast| session_edge_of(toast))
                .collect();
            prop_assert_eq!(
                actual,
                expected,
                "provider={:?} account={:?} used={} alerts_on={}",
                provider,
                account,
                used_percent,
                alerts_on
            );
        }
    }
}
