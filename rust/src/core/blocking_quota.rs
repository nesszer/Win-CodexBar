//! Longer-window quota that blocks shorter windows (upstream 0.69.0 #4091).
//!
//! When a provider's known longer pool (Kimi's monthly membership) is
//! exhausted, its shorter windows still report fresh capacity from their own
//! counters even though nothing can be used. Surfaces mark those rows as
//! blocked while the raw percentages stay untouched, so notifications, the tray
//! icon, and explicit menu-bar selections keep reading the provider's data.
//! Mirrors upstream `RateWindow.bindingQuotaProjection` plus
//! `MenuCardView.blockingQuotaMetrics`; the blocker's own reset owns the reset
//! text, so no projected reset is computed here. Upstream evaluates the block
//! whenever it builds the card, so [`BlockedWindows::resets_at`] carries the
//! blocker's reset for surfaces that show a snapshot after it was fetched.

use chrono::{DateTime, Utc};

use super::{ProviderId, RateWindow, SESSION_WINDOW_MINUTES, UsageSnapshot};

/// Which windows of one snapshot a longer exhausted quota blocks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BlockedWindows {
    pub primary: bool,
    pub secondary: bool,
    pub model_specific: bool,
    pub tertiary: bool,
    /// Parallel to [`UsageSnapshot::extra_rate_windows`].
    pub extra: Vec<bool>,
    /// Reset of the exhausted blocker; the block lifts then. `None` when the
    /// reset is unknown (the block holds) or nothing is blocked.
    pub resets_at: Option<DateTime<Utc>>,
}

impl BlockedWindows {
    /// Evaluate `usage` against the provider's declared blocking quota.
    pub fn evaluate(id: ProviderId, usage: &UsageSnapshot, now: DateTime<Utc>) -> Self {
        let mut blocked = Self {
            extra: vec![false; usage.extra_rate_windows.len()],
            ..Self::default()
        };
        let Some(blocker_id) = id.blocking_quota_window_id() else {
            return blocked;
        };
        let Some(blocker) = usage
            .extra_rate_windows
            .iter()
            .find(|extra| extra.id == blocker_id && extra.usage_known)
            .map(|extra| &extra.window)
        else {
            return blocked;
        };
        let blocks = |window: &RateWindow| is_blocked_by(window, blocker, now);
        blocked.primary = blocks(&usage.primary);
        blocked.secondary = usage.secondary.as_ref().is_some_and(blocks);
        blocked.model_specific = usage.model_specific.as_ref().is_some_and(blocks);
        blocked.tertiary = usage.tertiary.as_ref().is_some_and(blocks);
        for (flag, extra) in blocked.extra.iter_mut().zip(&usage.extra_rate_windows) {
            *flag = extra.usage_known && blocks(&extra.window);
        }
        if blocked.any() {
            blocked.resets_at = blocker.resets_at;
        }
        blocked
    }

    /// True when at least one window is blocked.
    pub fn any(&self) -> bool {
        self.primary
            || self.secondary
            || self.model_specific
            || self.tertiary
            || self.extra.iter().any(|flag| *flag)
    }
}

/// True when `blocker` is a longer, actively exhausted lane than `window`.
/// A window without duration metadata counts as the 5-hour session lane.
fn is_blocked_by(window: &RateWindow, blocker: &RateWindow, now: DateTime<Utc>) -> bool {
    if window.is_informational {
        return false;
    }
    let window_minutes = window.window_minutes.unwrap_or(SESSION_WINDOW_MINUTES);
    blocker
        .window_minutes
        .is_some_and(|minutes| minutes > window_minutes)
        && blocker.remaining_percent() <= 0.0
        && blocker.resets_at.is_none_or(|reset| reset > now)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Duration, TimeZone};

    const MONTH: u32 = 30 * 24 * 60;

    fn now() -> DateTime<Utc> {
        Utc.timestamp_opt(1_788_000_000, 0).single().unwrap()
    }

    fn window(used: f64, minutes: Option<u32>, reset: Option<DateTime<Utc>>) -> RateWindow {
        RateWindow::with_details(used, minutes, reset, None)
    }

    fn kimi_snapshot(monthly: RateWindow) -> UsageSnapshot {
        let mut usage = UsageSnapshot::new(window(0.0, Some(10_080), None))
            .with_extra_rate_window("kimi-monthly", "Total usage", monthly)
            .with_extra_rate_window(
                "kimi-code-7d",
                "Code 7-day",
                window(25.0, Some(10_080), None),
            );
        usage.secondary = Some(window(0.0, None, None));
        usage
    }

    #[test]
    fn exhausted_monthly_blocks_shorter_windows_but_not_itself() {
        let usage = kimi_snapshot(window(100.0, Some(MONTH), Some(now() + Duration::days(30))));
        let blocked = BlockedWindows::evaluate(ProviderId::Kimi, &usage, now());
        assert!(blocked.primary && blocked.secondary);
        assert_eq!(blocked.extra, vec![false, true]);
        assert!(!blocked.tertiary && !blocked.model_specific);
        // The block lifts at the pool's reset, not at the shorter windows' resets.
        assert_eq!(blocked.resets_at, Some(now() + Duration::days(30)));

        // Tertiary and model-specific lanes follow the same rule as the primary.
        let mut usage = usage;
        usage.tertiary = Some(window(10.0, Some(10_080), None));
        usage.model_specific = Some(window(10.0, Some(60), None));
        let blocked = BlockedWindows::evaluate(ProviderId::Kimi, &usage, now());
        assert!(blocked.tertiary && blocked.model_specific);
        // Evaluation never rewrites the raw percentages.
        assert_eq!(usage.primary.used_percent, 0.0);
    }

    #[test]
    fn unknown_reset_still_blocks() {
        let mut usage = kimi_snapshot(window(100.0, Some(MONTH), None));
        usage.primary.resets_at = Some(now() + Duration::hours(1));
        let blocked = BlockedWindows::evaluate(ProviderId::Kimi, &usage, now());
        // Upstream: an unknown monthly reset does not promise the shorter reset.
        assert!(blocked.primary && blocked.any());
        assert_eq!(blocked.resets_at, None);
    }

    #[test]
    fn available_expired_or_unknown_usage_never_blocks() {
        let unblocked = BlockedWindows {
            extra: vec![false, false],
            ..Default::default()
        };
        for monthly in [
            window(99.9, Some(MONTH), Some(now() + Duration::days(30))),
            window(100.0, Some(MONTH), Some(now())),
            window(100.0, Some(MONTH), Some(now() - Duration::days(1))),
        ] {
            let usage = kimi_snapshot(monthly);
            let blocked = BlockedWindows::evaluate(ProviderId::Kimi, &usage, now());
            // Nothing blocked: no reset is carried either.
            assert_eq!(blocked, unblocked);
            assert!(!blocked.any());
        }

        let mut usage = kimi_snapshot(window(100.0, Some(MONTH), None));
        usage.extra_rate_windows[0].usage_known = false;
        assert_eq!(
            BlockedWindows::evaluate(ProviderId::Kimi, &usage, now()),
            unblocked
        );
    }

    #[test]
    fn missing_minutes_default_to_the_session_lane_and_informational_rows_are_skipped() {
        let mut usage = kimi_snapshot(window(100.0, Some(MONTH), None));
        usage.secondary = Some(RateWindow::informational("No active session"));
        let blocked = BlockedWindows::evaluate(ProviderId::Kimi, &usage, now());
        assert!(blocked.primary && !blocked.secondary);

        // A blocker no longer than the window (or without minutes) cannot block it.
        let usage = kimi_snapshot(window(100.0, Some(10_080), None));
        assert!(!BlockedWindows::evaluate(ProviderId::Kimi, &usage, now()).primary);
        let usage = kimi_snapshot(window(100.0, None, None));
        assert!(!BlockedWindows::evaluate(ProviderId::Kimi, &usage, now()).primary);
    }

    #[test]
    fn providers_without_a_declared_blocker_are_untouched() {
        let usage = kimi_snapshot(window(100.0, Some(MONTH), None));
        let blocked = BlockedWindows::evaluate(ProviderId::Codex, &usage, now());
        assert!(!blocked.primary && blocked.extra.iter().all(|flag| !flag));
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use chrono::{Duration, TimeZone};
    use proptest::prelude::*;

    fn ts(secs: i64) -> DateTime<Utc> {
        Utc.timestamp_opt(secs, 0).single().unwrap()
    }

    /// Window lengths covering None (the 5-hour session default), shorter,
    /// equal and longer-than-blocker cases around the canonical cadences.
    fn window_minutes_strategy() -> impl Strategy<Value = Option<u32>> {
        prop_oneof![
            2 => Just(None),
            8 => prop::sample::select(vec![
                30u32, 60, 299, 300, 301, 600, 10_079, 10_080, 10_081, 43_199, 43_200,
                43_201, 86_400,
            ])
            .prop_map(Some),
        ]
    }

    /// Used percentages including values that clamp, sit just under 100 and
    /// non-finite input (normalized to 0 by `RateWindow`).
    fn used_percent_strategy() -> impl Strategy<Value = f64> {
        prop_oneof![
            1 => Just(f64::NAN),
            1 => Just(f64::INFINITY),
            2 => Just(-5.0),
            1 => Just(0.0),
            2 => Just(99.999),
            3 => Just(100.0),
            1 => Just(100.4),
            1 => Just(150.0),
            6 => (0u32..=10_000).prop_map(|v| f64::from(v) / 100.0),
        ]
    }

    /// Blocker reset offsets around `now`, including the exact boundary and
    /// the unknown-reset case.
    fn reset_offset_strategy() -> impl Strategy<Value = Option<i64>> {
        prop_oneof![
            2 => Just(None),
            3 => prop::sample::select(vec![-1i64, 0, 1, -120, 120]).prop_map(Some),
            5 => (-200_000i64..=200_000).prop_map(Some),
        ]
    }

    #[derive(Debug)]
    struct BlockCase {
        window_minutes: Option<u32>,
        window_used: f64,
        informational: bool,
        blocker_minutes: Option<u32>,
        blocker_used: f64,
        blocker_reset_offset: Option<i64>,
    }

    fn block_case() -> impl Strategy<Value = BlockCase> {
        (
            window_minutes_strategy(),
            used_percent_strategy(),
            any::<bool>(),
            window_minutes_strategy(),
            used_percent_strategy(),
            reset_offset_strategy(),
        )
            .prop_map(
                |(
                    window_minutes,
                    window_used,
                    informational,
                    blocker_minutes,
                    blocker_used,
                    blocker_reset_offset,
                )| BlockCase {
                    window_minutes,
                    window_used,
                    informational,
                    blocker_minutes,
                    blocker_used,
                    blocker_reset_offset,
                },
            )
    }

    proptest! {
        /// B191 (0.61.0): while the monthly membership pool is exhausted, the
        /// shorter Kimi windows read "Blocked by monthly limit"; a window is
        /// blocked exactly when a strictly longer blocker lane is exhausted
        /// (used >= 100%) and its reset is still in the future or unknown.
        #[test]
        fn shorter_window_blocked_exactly_while_longer_blocker_is_exhausted_and_unexpired(
            case in block_case(),
        ) {
            let now = ts(1_800_000_000);
            let mut window = RateWindow::with_details(
                case.window_used,
                case.window_minutes,
                None,
                None,
            );
            window.is_informational = case.informational;
            let blocker_reset = case
                .blocker_reset_offset
                .map(|offset| now + Duration::seconds(offset));
            let blocker = RateWindow::with_details(
                case.blocker_used,
                case.blocker_minutes,
                blocker_reset,
                None,
            );

            let got = is_blocked_by(&window, &blocker, now);
            let window_minutes = case.window_minutes.unwrap_or(SESSION_WINDOW_MINUTES);
            let expected = !case.informational
                && case
                    .blocker_minutes
                    .is_some_and(|minutes| minutes > window_minutes)
                && 100.0 - blocker.used_percent <= 0.0
                && blocker_reset.is_none_or(|reset| reset > now);
            prop_assert_eq!(
                got,
                expected,
                "window_minutes={:?} window_used={} informational={} \
                 blocker_minutes={:?} blocker_used={} reset_offset={:?}",
                case.window_minutes,
                case.window_used,
                case.informational,
                case.blocker_minutes,
                case.blocker_used,
                case.blocker_reset_offset,
            );
        }

        /// B191 (0.61.0): the block lifts at the exhausted blocker's own
        /// reset — strictly before it the shorter window is blocked, at and
        /// after it the block is gone.
        #[test]
        fn exhausted_longer_blocker_blocks_strictly_until_its_reset(
            offset in prop_oneof![
                2 => prop::sample::select(vec![-7200i64, -121, -120, -1, 0, 1, 120, 121, 7200])
                    .prop_map(Some),
                1 => Just(None),
                3 => (-100_000i64..=100_000).prop_map(Some),
            ],
        ) {
            let now = ts(1_800_000_000);
            let window = RateWindow::with_details(10.0, Some(10_080), None, None);
            let blocker_reset = offset.map(|seconds| now + Duration::seconds(seconds));
            let blocker = RateWindow::with_details(100.0, Some(43_200), blocker_reset, None);

            // Boundary offsets are asserted deterministically first.
            for edge in [-1i64, 0, 1] {
                let edge_reset = now + Duration::seconds(edge);
                let edge_blocker =
                    RateWindow::with_details(100.0, Some(43_200), Some(edge_reset), None);
                assert_eq!(
                    is_blocked_by(&window, &edge_blocker, now),
                    edge > 0,
                    "edge offset {edge}"
                );
            }

            let got = is_blocked_by(&window, &blocker, now);
            let expected = blocker_reset.is_none_or(|reset| reset > now);
            prop_assert_eq!(got, expected, "offset={:?}", offset);
        }
    }
}
