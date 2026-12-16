//! Property tests for threshold-warning continuity across account-identity
//! gaps (`resolve_warning_account` / `IdentityGapState`). Regression net for
//! 0.70.0 #667 (fix e611646f5): Claude samples that cannot resolve an account
//! must continue the resolved account's warning episode — keyed independently
//! they would duplicate every threshold toast — while a genuine discontinuity
//! still starts a fresh episode.

use super::*;
use crate::notifications::NotificationType;
use crate::settings::Language;
use proptest::prelude::*;

/// Threshold band a `check_and_notify` sample falls into, mirroring the
/// high/critical/exhausted if-chain in `check_and_notify`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ThresholdBand {
    High,
    Critical,
    Exhausted,
}

fn band_of(used_percent: f64) -> Option<ThresholdBand> {
    if used_percent >= 100.0 {
        Some(ThresholdBand::Exhausted)
    } else if used_percent >= 80.0 {
        Some(ThresholdBand::Critical)
    } else if used_percent >= 50.0 {
        Some(ThresholdBand::High)
    } else {
        None
    }
}

fn band_rank(band: ThresholdBand) -> u8 {
    match band {
        ThresholdBand::High => 1,
        ThresholdBand::Critical => 2,
        ThresholdBand::Exhausted => 3,
    }
}

fn band_of_toast(toast: &str) -> ThresholdBand {
    if toast.starts_with(&NotificationType::HighUsage.title(Language::English)) {
        ThresholdBand::High
    } else if toast.starts_with(&NotificationType::CriticalUsage.title(Language::English)) {
        ThresholdBand::Critical
    } else if toast.starts_with(&NotificationType::Exhausted.title(Language::English)) {
        ThresholdBand::Exhausted
    } else {
        panic!("unexpected threshold toast: {toast}");
    }
}

fn account_strategy() -> impl Strategy<Value = String> {
    prop::sample::select(vec![
        "person@example.com".to_string(),
        "dev@example.com".to_string(),
        "ops@example.com".to_string(),
    ])
}

fn lane_strategy() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("cli"), Just("oauth")]
}

fn window_strategy() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("session"), Just("weekly")]
}

/// Percent readings biased toward the 50/80/100 threshold boundaries so
/// crossings actually occur.
fn percent_strategy() -> impl Strategy<Value = f64> {
    prop_oneof![
        1 => Just(0.0),
        1 => Just(30.0),
        2 => Just(50.0),
        1 => Just(55.0),
        1 => Just(79.0),
        2 => Just(80.0),
        1 => Just(85.0),
        1 => Just(99.0),
        2 => Just(100.0),
        6 => 0.0f64..=100.0,
    ]
}

proptest! {
    /// B151 (0.70.0, #667; fix e611646f5): a threshold warning crossed under
    /// one account is still reported after an identity-missing gap; the gap
    /// never drops or duplicates a warning. Within one continuing episode
    /// (one resolved account, one unresolved lane, a fixed window reset and
    /// non-decreasing usage) each threshold band fires exactly once, in
    /// ascending order — independent per-identity keys would fire it twice.
    #[test]
    fn identity_gaps_never_drop_or_duplicate_threshold_warnings(
        (account, lane, window, reset_secs, raw_samples) in (
            account_strategy(),
            lane_strategy(),
            window_strategy(),
            1_800_000_000i64..1_900_000_000,
            prop::collection::vec((any::<bool>(), percent_strategy()), 1..=24),
        )
    ) {
        let settings = Settings {
            high_usage_threshold: 50.0,
            critical_usage_threshold: 80.0,
            sound_enabled: false,
            ..Settings::default()
        };
        let unresolved = format!("claude:{lane}:unknown");
        let reset_at =
            DateTime::<Utc>::from_timestamp(reset_secs, 0).expect("generated reset is valid");
        let mut manager = NotificationManager::new();
        let mut actual: Vec<ThresholdBand> = Vec::new();
        // Usage that drops across a gap is a discontinuity by design and may
        // legitimately start a new episode, so the property only covers the
        // continuing regime: generated readings are clamped to a running max.
        let mut peak = 0.0f64;
        let mut expected: Vec<ThresholdBand> = Vec::new();
        let mut highest_band = 0u8;
        for (resolved, raw_used) in &raw_samples {
            peak = peak.max(*raw_used);
            let used = peak;
            let scope = if *resolved {
                WarningScope::Resolved {
                    account: account.clone(),
                    unresolved: unresolved.clone(),
                }
            } else {
                WarningScope::Unresolved(unresolved.clone())
            };
            let key = manager.resolve_warning_account(
                ProviderId::Claude,
                &scope,
                window,
                used,
                Some(reset_at),
                &settings,
            );
            let before = manager.toasts.borrow().len();
            manager.check_and_notify(ProviderId::Claude, &key, window, used, &settings);
            actual.extend(
                manager.toasts.borrow()[before..]
                    .iter()
                    .map(|toast| band_of_toast(toast)),
            );
            if let Some(band) = band_of(used)
                && band_rank(band) > highest_band
            {
                highest_band = band_rank(band);
                expected.push(band);
            }
        }
        prop_assert_eq!(
            actual,
            expected,
            "account={} lane={} window={} samples={:?}",
            account,
            lane,
            window,
            raw_samples
        );
    }
}
