//! Linear pace budget and chart projection for one rate window.
//!
//! The desktop shell attaches these values to the provider detail and the
//! settings pane only draws them. Every function takes `now` and the time zone
//! explicitly, so tests pin the clock.

use chrono::{DateTime, Duration, TimeZone, Utc};

use super::usage_pace::next_day_boundary;

/// Rate window inputs the pace math reads, taken from the bridge snapshot.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceWindowInput {
    pub used_percent: f64,
    pub remaining_percent: f64,
    pub window_minutes: Option<u32>,
    pub resets_at: Option<DateTime<Utc>>,
    pub is_exhausted: bool,
    pub reset_regenerates: bool,
}

/// Additional usage, in percent of the window, allowed at each horizon.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceBudget {
    pub now: f64,
    pub next_hour: f64,
    pub next_five_hours: f64,
    pub today: f64,
}

/// Percent-of-window coordinates for the pace chart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PaceChart {
    pub elapsed_percent: f64,
    pub used_percent: f64,
    pub projected_percent: f64,
}

/// Linear pace for one window: the reset-anchored start and the duration.
#[derive(Debug, Clone, Copy)]
struct PaceWindow {
    start: DateTime<Utc>,
    reset: DateTime<Utc>,
    duration_ms: f64,
}

impl PaceWindow {
    /// `None` for regenerating windows (no linear pace), missing or zero
    /// duration, a missing reset, or a reset at or before `now`.
    fn new(input: &PaceWindowInput, now: DateTime<Utc>) -> Option<Self> {
        if input.reset_regenerates {
            return None;
        }
        let minutes = input.window_minutes.filter(|minutes| *minutes > 0)?;
        let reset = input.resets_at.filter(|reset| *reset > now)?;
        let start = reset.checked_sub_signed(Duration::minutes(i64::from(minutes)))?;
        Some(Self {
            start,
            reset,
            duration_ms: f64::from(minutes) * 60_000.0,
        })
    }

    fn elapsed_ms(&self, at: DateTime<Utc>) -> f64 {
        (at - self.start).num_milliseconds() as f64
    }
}

/// Additional usage allowed at `now`, one hour and five hours ahead, and at
/// the start of tomorrow in `tz`. Each value is capped at the reset and at the
/// remaining quota. Returns `None` for exhausted or non-finite windows.
pub fn pace_budget_in<Tz: TimeZone>(
    input: &PaceWindowInput,
    now: DateTime<Utc>,
    tz: &Tz,
) -> Option<PaceBudget> {
    if input.is_exhausted || !input.used_percent.is_finite() || !input.remaining_percent.is_finite()
    {
        return None;
    }
    let window = PaceWindow::new(input, now)?;
    let used = input.used_percent;
    let remaining = input.remaining_percent.max(0.0);
    // Upstream "today" is the start of the next local day, capped at the reset.
    let start_of_tomorrow = next_day_boundary(now, tz).unwrap_or(window.reset);
    let budget_at = |target: DateTime<Utc>| {
        let capped = target.min(window.reset);
        let elapsed = window.elapsed_ms(capped).clamp(0.0, window.duration_ms);
        let expected_used = elapsed / window.duration_ms * 100.0;
        (expected_used - used).clamp(0.0, remaining)
    };
    Some(PaceBudget {
        now: budget_at(now),
        next_hour: budget_at(now + Duration::hours(1)),
        next_five_hours: budget_at(now + Duration::hours(5)),
        today: budget_at(start_of_tomorrow),
    })
}

/// Elapsed time, used quota and projected end-of-window usage, in percent.
/// Exhausted windows still get a chart.
pub fn pace_chart(input: &PaceWindowInput, now: DateTime<Utc>) -> Option<PaceChart> {
    if !input.used_percent.is_finite() {
        return None;
    }
    let window = PaceWindow::new(input, now)?;
    let elapsed_percent = (window.elapsed_ms(now) / window.duration_ms * 100.0).clamp(0.0, 100.0);
    let used_percent = input.used_percent.clamp(0.0, 100.0);
    let projected_percent = if elapsed_percent > 0.0 {
        (used_percent / elapsed_percent * 100.0).clamp(0.0, 100.0)
    } else {
        used_percent
    };
    Some(PaceChart {
        elapsed_percent,
        used_percent,
        projected_percent,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{DateTime, FixedOffset, Utc};

    fn at(value: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(value)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn utc() -> FixedOffset {
        FixedOffset::east_opt(0).unwrap()
    }

    /// A 10-hour window that resets at 10:00 UTC on Jun 12, 2026.
    fn input(used: f64, remaining: f64) -> PaceWindowInput {
        PaceWindowInput {
            used_percent: used,
            remaining_percent: remaining,
            window_minutes: Some(600),
            resets_at: Some(at("2026-06-12T10:00:00Z")),
            is_exhausted: false,
            reset_regenerates: false,
        }
    }

    const NOW: &str = "2026-06-12T04:00:00Z";

    fn budget(input: PaceWindowInput, now: &str) -> Option<PaceBudget> {
        pace_budget_in(&input, at(now), &utc())
    }

    fn assert_close(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    #[test]
    fn budget_returns_additional_usage_at_each_horizon() {
        let b = budget(input(20.0, 80.0), NOW).unwrap();
        assert_close(b.now, 20.0);
        assert_close(b.next_hour, 30.0);
        assert_close(b.next_five_hours, 70.0);
        assert_close(b.today, 80.0);
    }

    #[test]
    fn budget_never_recommends_negative_usage_when_ahead_of_pace() {
        let b = budget(input(65.0, 35.0), NOW).unwrap();
        assert_close(b.now, 0.0);
        assert_close(b.next_hour, 0.0);
    }

    #[test]
    fn budget_caps_horizons_at_reset_and_budgets_at_remaining_quota() {
        let mut w = input(10.0, 12.0);
        w.resets_at = Some(at("2026-06-12T05:00:00Z"));
        let b = budget(w, "2026-06-12T04:30:00Z").unwrap();
        assert_close(b.now, 12.0);
        assert_close(b.next_hour, 12.0);
        assert_close(b.next_five_hours, 12.0);
        assert_close(b.today, 12.0);
    }

    #[test]
    fn budget_is_none_for_incomplete_expired_or_exhausted_windows() {
        let mut no_reset = input(20.0, 80.0);
        no_reset.resets_at = None;
        assert!(budget(no_reset, NOW).is_none());

        let mut no_minutes = input(20.0, 80.0);
        no_minutes.window_minutes = None;
        assert!(budget(no_minutes, NOW).is_none());

        let mut zero_minutes = input(20.0, 80.0);
        zero_minutes.window_minutes = Some(0);
        assert!(budget(zero_minutes, NOW).is_none());

        let mut past_reset = input(20.0, 80.0);
        past_reset.resets_at = Some(at("2026-06-12T03:00:00Z"));
        assert!(budget(past_reset, NOW).is_none());

        let mut exhausted = input(100.0, 0.0);
        exhausted.is_exhausted = true;
        assert!(budget(exhausted, NOW).is_none());

        let mut non_finite = input(f64::NAN, 80.0);
        assert!(budget(non_finite, NOW).is_none());
        non_finite = input(20.0, f64::INFINITY);
        assert!(budget(non_finite, NOW).is_none());
    }

    #[test]
    fn budget_is_none_for_a_regenerating_window() {
        let plain = budget(input(20.0, 80.0), NOW).unwrap();
        assert_close(plain.today, 80.0);
        let mut regen = input(20.0, 80.0);
        regen.reset_regenerates = true;
        assert!(budget(regen, NOW).is_none());
    }

    #[test]
    fn budget_today_is_local_midnight_in_a_fixed_offset_zone() {
        // Weekly window resetting Jun 14 10:00 UTC. At +05:00 the local day
        // ends Jun 12 19:00 UTC, so 5 d 9 h of 168 h have elapsed.
        let mut w = input(20.0, 80.0);
        w.window_minutes = Some(10080);
        w.resets_at = Some(at("2026-06-14T10:00:00Z"));
        let plus_five = FixedOffset::east_opt(5 * 3600).unwrap();
        let b = pace_budget_in(&w, at(NOW), &plus_five).unwrap();
        assert_close(b.today, 129.0 / 168.0 * 100.0 - 20.0);
        // A UTC day boundary would give Jun 13 00:00 UTC (134 h elapsed).
        assert!((b.today - (134.0 / 168.0 * 100.0 - 20.0)).abs() > 1.0);
    }

    #[test]
    fn budget_today_is_local_midnight_in_a_dst_zone() {
        // Weekly window resetting Mar 10 00:00 PDT (07:00 UTC), so it starts
        // Mar 3 07:00 UTC. The clock is Mar 8 12:00 PDT, after the Mar 8
        // spring-forward. Local midnight Mar 9 is 07:00 UTC: 6 days = 144 h.
        let la = chrono_tz::America::Los_Angeles;
        let mut w = input(20.0, 80.0);
        w.window_minutes = Some(10080);
        w.resets_at = Some(at("2026-03-10T07:00:00Z"));
        let b = pace_budget_in(&w, at("2026-03-08T19:00:00Z"), &la).unwrap();
        assert_close(b.today, 144.0 / 168.0 * 100.0 - 20.0);
        assert_close(b.now, 132.0 / 168.0 * 100.0 - 20.0);
    }

    #[test]
    fn chart_projects_the_current_average_burn_rate_to_reset() {
        let c = pace_chart(&input(30.0, 70.0), at(NOW)).unwrap();
        assert_close(c.elapsed_percent, 40.0);
        assert_close(c.used_percent, 30.0);
        assert_close(c.projected_percent, 75.0);
    }

    #[test]
    fn chart_projects_ahead_of_pace_usage_above_the_ideal_endpoint() {
        let c = pace_chart(&input(50.0, 50.0), at(NOW)).unwrap();
        assert_close(c.elapsed_percent, 40.0);
        assert_close(c.used_percent, 50.0);
        assert_close(c.projected_percent, 100.0);
    }

    #[test]
    fn chart_clips_over_quota_usage_to_the_visible_bounds() {
        let c = pace_chart(&input(115.0, 0.0), at(NOW)).unwrap();
        assert_close(c.elapsed_percent, 40.0);
        assert_close(c.used_percent, 100.0);
        assert_close(c.projected_percent, 100.0);
    }

    #[test]
    fn chart_is_none_without_a_current_valid_window() {
        let mut no_reset = input(30.0, 70.0);
        no_reset.resets_at = None;
        assert!(pace_chart(&no_reset, at(NOW)).is_none());

        let mut no_minutes = input(30.0, 70.0);
        no_minutes.window_minutes = None;
        assert!(pace_chart(&no_minutes, at(NOW)).is_none());

        let mut past_reset = input(30.0, 70.0);
        past_reset.resets_at = Some(at("2026-06-12T03:00:00Z"));
        assert!(pace_chart(&past_reset, at(NOW)).is_none());
    }

    #[test]
    fn chart_is_none_for_a_regenerating_window() {
        assert!(pace_chart(&input(30.0, 70.0), at(NOW)).is_some());
        let mut regen = input(30.0, 70.0);
        regen.reset_regenerates = true;
        assert!(pace_chart(&regen, at(NOW)).is_none());
    }

    #[test]
    fn chart_survives_an_exhausted_window_while_the_budget_does_not() {
        let mut exhausted = input(100.0, 0.0);
        exhausted.is_exhausted = true;
        assert!(budget(exhausted, NOW).is_none());
        let c = pace_chart(&exhausted, at(NOW)).unwrap();
        assert_close(c.elapsed_percent, 40.0);
        assert_close(c.used_percent, 100.0);
        assert_close(c.projected_percent, 100.0);
    }
}
