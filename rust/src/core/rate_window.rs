//! Rate window model - represents a usage limit window (e.g., 5-hour session, 7-day weekly)

use super::session_equivalent_forecast::{
    MONTHLY_WINDOW_MINUTES, SESSION_WINDOW_MINUTES, WEEKLY_WINDOW_MINUTES,
};
use chrono::{DateTime, Datelike, Utc};
use serde::{Deserialize, Serialize};

/// Duration cadence of a rate-limit window (upstream 0.48.0 F5).
///
/// Codex exposes three lanes: a 5-hour session, a 7-day weekly, and a 30-day
/// monthly window. Centralizing the cadence here keeps duration-first labels
/// and bucketing consistent across the ambient provider, the managed multi-
/// account stack, and the CLI/tray surfaces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RateWindowCadence {
    /// 5-hour session window (300 minutes).
    Session,
    /// 7-day weekly window (10 080 minutes).
    Weekly,
    /// 30-day monthly window (43 200 minutes).
    Monthly,
    /// Any other window length the upstream buckets don't recognize.
    Unknown,
}

impl RateWindowCadence {
    /// Classify a window length given in minutes into a cadence.
    ///
    /// Bucketing (upstream `RateLane` + `classifyRateWindow`):
    /// - exactly 300 → Session
    /// - 43 200+    → Monthly
    /// - 10 080..<43 200 → Weekly
    /// - anything else → Unknown
    pub fn from_minutes(minutes: u32) -> Self {
        if minutes == SESSION_WINDOW_MINUTES {
            Self::Session
        } else if minutes >= MONTHLY_WINDOW_MINUTES {
            Self::Monthly
        } else if minutes >= WEEKLY_WINDOW_MINUTES {
            Self::Weekly
        } else {
            Self::Unknown
        }
    }

    /// Classify from seconds (the API and `UsageWindowSnapshot` report seconds).
    pub fn from_seconds(seconds: i64) -> Self {
        if seconds <= 0 {
            return Self::Unknown;
        }
        // Window seconds are real reset deltas (session..monthly scale); the
        // rounded-up minute count fits u32 with huge margin.
        #[allow(
            clippy::cast_possible_truncation,
            reason = "window minutes from real reset deltas fit u32"
        )]
        let minutes = ((seconds + 59) / 60) as u32;
        Self::from_minutes(minutes)
    }

    /// Human-readable label key for this cadence (matches upstream lane names).
    pub fn label_key(&self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Weekly => "weekly",
            Self::Monthly => "monthly",
            Self::Unknown => "unknown",
        }
    }
}

/// Represents a rate limit window with usage percentage and reset time
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RateWindow {
    /// Percentage of the window that has been used (0-100)
    pub used_percent: f64,

    /// Duration of the window in minutes (e.g., 300 for 5-hour, 10080 for 7-day)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_minutes: Option<u32>,

    /// When the window resets
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<DateTime<Utc>>,

    /// Human-readable reset description (e.g., "Jan 15 at 3:00pm")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_description: Option<String>,

    /// Whether this row is an informational value rather than a quota.
    #[serde(default)]
    pub is_informational: bool,

    /// Whether `reset_description` is a detail line (for example spend
    /// amounts) rather than reset wording. Renderers show it as its own
    /// secondary line and never as a reset time. Provider-owned; kept out of
    /// serialized output so CLI JSON is unchanged.
    #[serde(default, skip_serializing)]
    pub description_is_detail: bool,

    /// The card counts down to the next quota regeneration ("Regenerates in
    /// 45m", upstream `syntheticRegenDetail`) instead of a reset.
    /// Provider-owned; kept out of serialized output so CLI JSON is unchanged.
    #[serde(default, skip_serializing)]
    pub reset_regenerates: bool,

    /// Not drawn as a card row: the window only carries a value for the tray
    /// and float bar, and the card shows that value elsewhere (a provider whose
    /// upstream snapshot has no window). Provider-owned; not serialized.
    #[serde(default, skip_serializing)]
    pub hidden_on_card: bool,

    /// A synthetic stand-in for a lane the provider did not measure (upstream
    /// `RateWindow.isSyntheticPlaceholder`), such as "No active 5h session".
    /// It is not a quota row, so a compact Overview card with only
    /// placeholders draws the full card. Provider-owned; not serialized.
    #[serde(default, skip_serializing)]
    pub is_placeholder: bool,

    /// Whether the provider explicitly supplied the usage percentage.
    /// Internal-only metadata prevents a missing value normalized to zero from
    /// becoming an exported quota measurement.
    #[serde(default = "rate_window_usage_known_default", skip_serializing)]
    pub(crate) usage_known: bool,

    /// Absolute allowance reported alongside the percentage (for example 250
    /// credits). Upstream `RateWindow.quotaLimit`; absent for percent-only
    /// windows, and kept out of payloads unless set.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_limit: Option<f64>,

    /// Unit of [`Self::quota_limit`]: `credits`, `requests`, or an ISO currency
    /// code. Upstream `RateWindow.quotaUnit`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quota_unit: Option<String>,
}

fn rate_window_usage_known_default() -> bool {
    true
}

impl RateWindow {
    /// Create a new rate window
    pub fn new(used_percent: f64) -> Self {
        Self {
            used_percent: Self::finite_percent(used_percent),
            window_minutes: None,
            resets_at: None,
            reset_description: None,
            is_informational: false,
            description_is_detail: false,
            reset_regenerates: false,
            hidden_on_card: false,
            is_placeholder: false,
            usage_known: true,
            quota_limit: None,
            quota_unit: None,
        }
    }

    /// Create an informational row without implying a percentage quota.
    pub fn informational(description: impl Into<String>) -> Self {
        Self {
            reset_description: Some(description.into()),
            is_informational: true,
            usage_known: false,
            ..Self::new(0.0)
        }
    }

    /// Informational placeholder for an absent 5-hour session lane.
    ///
    /// Weekly-only plans (Codex, Claude web) occasionally report no active
    /// session window. Informational primaries are omitted from quota math
    /// and rendered as unavailable, so one canonical shape keeps providers
    /// and downstream surfaces from diverging.
    pub fn no_active_session() -> Self {
        Self {
            window_minutes: Some(SESSION_WINDOW_MINUTES),
            ..Self::informational("No active 5h session").placeholder()
        }
    }

    /// Mark this row as a synthetic placeholder (see [`Self::is_placeholder`]).
    pub fn placeholder(mut self) -> Self {
        self.is_placeholder = true;
        self
    }

    /// Create a rate window with full details
    pub fn with_details(
        used_percent: f64,
        window_minutes: Option<u32>,
        resets_at: Option<DateTime<Utc>>,
        reset_description: Option<String>,
    ) -> Self {
        Self {
            used_percent: Self::finite_percent(used_percent),
            window_minutes,
            resets_at,
            reset_description,
            is_informational: false,
            description_is_detail: false,
            reset_regenerates: false,
            hidden_on_card: false,
            is_placeholder: false,
            usage_known: true,
            quota_limit: None,
            quota_unit: None,
        }
    }

    /// Mark `reset_description` as a detail line instead of reset wording.
    pub fn with_description_as_detail(mut self) -> Self {
        self.description_is_detail = true;
        self
    }

    /// Record the absolute allowance behind the percentage, in `unit`.
    pub fn with_quota(mut self, limit: f64, unit: impl Into<String>) -> Self {
        self.quota_limit = Some(limit);
        self.quota_unit = Some(unit.into());
        self
    }

    /// The reset is the next quota regeneration ("Regenerates in ...").
    pub fn with_regenerating_reset(mut self) -> Self {
        self.reset_regenerates = true;
        self
    }

    /// Keep the window for the tray and float bar but off the card.
    pub fn hidden_on_card(mut self) -> Self {
        self.hidden_on_card = true;
        self
    }

    pub(crate) fn with_usage_known(mut self, usage_known: bool) -> Self {
        self.usage_known = usage_known;
        self
    }

    pub(crate) fn usage_known(&self) -> bool {
        self.usage_known
    }

    /// Real UTC Gregorian month length ending at `resets_at`, in minutes.
    ///
    /// Mirrors upstream `ProviderPaceCapability.inferredMonthlyWindowMinutes`
    /// (reset − 1 calendar month). Used so monthly pace scores the actual cycle
    /// (28–31 days) instead of a flat 30-day sentinel.
    pub fn calendar_month_window_minutes(resets_at: DateTime<Utc>) -> Option<u32> {
        let start = subtract_one_calendar_month(resets_at)?;
        let minutes = (resets_at - start).num_minutes();
        if minutes > 0 {
            // A real calendar month is 28-31 days (~45k minutes), far below u32::MAX.
            #[allow(
                clippy::cast_possible_truncation,
                reason = "calendar month minutes fit u32"
            )]
            let minutes_u32 = minutes as u32;
            Some(minutes_u32)
        } else {
            None
        }
    }

    /// Monthly window minutes from a known reset. Returns `None` when there is
    /// no reset (upstream leaves windowMinutes unset in that case).
    pub fn monthly_window_minutes(resets_at: Option<DateTime<Utc>>) -> Option<u32> {
        resets_at.and_then(Self::calendar_month_window_minutes)
    }

    /// Get the remaining percentage (100 - used)
    pub fn remaining_percent(&self) -> f64 {
        100.0 - self.used_percent
    }

    /// Check if the window is exhausted (>= 100% used)
    pub fn is_exhausted(&self) -> bool {
        self.used_percent >= 100.0
    }

    /// Format the reset time as a countdown string
    pub fn format_countdown(&self) -> Option<String> {
        Some(format_countdown_until(self.resets_at?, Utc::now()))
    }

    fn finite_percent(value: f64) -> f64 {
        if value.is_finite() {
            value.clamp(0.0, 100.0)
        } else {
            0.0
        }
    }
}

/// Subtract one Gregorian calendar month in UTC (upstream Calendar.date(byAdding: .month, -1)).
fn subtract_one_calendar_month(dt: DateTime<Utc>) -> Option<DateTime<Utc>> {
    let y = dt.year();
    let m = dt.month();
    let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
    let max_day = days_in_month(py, pm);
    let day = dt.day().min(max_day);
    // Build the date in one step: chaining `with_month` on the 29th-31st fails
    // when the previous month is shorter (Mar 31 -> Feb 31).
    chrono::NaiveDate::from_ymd_opt(py, pm, day).map(|d| d.and_time(dt.time()).and_utc())
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if chrono::NaiveDate::from_ymd_opt(year, 2, 29).is_some() {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

impl Default for RateWindow {
    fn default() -> Self {
        Self::new(0.0)
    }
}

/// Canonical countdown formatting for any future deadline (`{d}d {h}h`,
/// `{h}h {m}m`, `{m}m`, or `"now"` once elapsed).
///
/// [`RateWindow::format_countdown`] delegates here so every surface (tray,
/// CLI, inventory rows) renders one countdown dialect; the 24-hour boundary
/// is intentionally `> 24` (exactly 24h renders `"24h 0m"`).
pub fn format_countdown_until(until: DateTime<Utc>, now: DateTime<Utc>) -> String {
    if until <= now {
        return "now".to_string();
    }

    let duration = until - now;
    // Hours and minutes both come from the rounded-up minutes, so 59m 1s
    // reads "1h 0m", not "0m".
    let total_minutes = ((duration.num_seconds() + 59) / 60).max(1);
    let hours = total_minutes / 60;
    let minutes = total_minutes % 60;

    if hours > 24 {
        let days = hours / 24;
        format!("{}d {}h", days, hours % 24)
    } else if hours > 0 {
        format!("{}h {}m", hours, minutes)
    } else {
        format!("{}m", minutes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn no_active_session_is_informational_five_hour_placeholder() {
        assert!(RateWindow::no_active_session().is_placeholder);
        assert!(!RateWindow::informational("Spend $5.00").is_placeholder);
        let window = RateWindow::no_active_session();

        assert!(window.is_informational);
        assert_eq!(window.window_minutes, Some(SESSION_WINDOW_MINUTES));
        assert_eq!(
            window.reset_description.as_deref(),
            Some("No active 5h session")
        );
        assert_eq!(window.used_percent, 0.0);
        assert_eq!(window.resets_at, None);
        assert!(!window.usage_known());
    }

    #[test]
    fn quota_allowance_serializes_only_when_reported() {
        let plain = RateWindow::with_details(10.0, Some(43_200), None, None);
        let plain_json = serde_json::to_value(&plain).expect("rate window JSON");
        assert!(plain_json.get("quota_limit").is_none());
        assert!(plain_json.get("quota_unit").is_none());

        let quoted = plain.with_quota(250.0, "credits");
        let json = serde_json::to_value(&quoted).expect("rate window JSON");
        assert_eq!(json["quota_limit"], serde_json::json!(250.0));
        assert_eq!(json["quota_unit"], serde_json::json!("credits"));

        let restored: RateWindow = serde_json::from_value(json).expect("round trip");
        assert_eq!(restored.quota_limit, Some(250.0));
        assert_eq!(restored.quota_unit.as_deref(), Some("credits"));
        let legacy: RateWindow =
            serde_json::from_value(serde_json::json!({ "used_percent": 5.0 })).expect("legacy");
        assert_eq!(legacy.quota_limit, None);
        assert_eq!(legacy.quota_unit, None);
    }

    #[test]
    fn internal_usage_known_metadata_is_not_serialized() {
        let window = RateWindow::with_details(0.0, Some(300), None, None).with_usage_known(false);
        let json = serde_json::to_value(window).expect("rate window JSON");

        assert!(json.get("usage_known").is_none());
        assert!(json.get("usageKnown").is_none());
    }

    #[test]
    fn test_clamping() {
        let window = RateWindow::new(150.0);
        assert!((window.used_percent - 100.0).abs() < f64::EPSILON);

        let window = RateWindow::new(-10.0);
        assert!(window.used_percent.abs() < f64::EPSILON);
    }

    #[test]
    fn test_exhausted() {
        assert!(RateWindow::new(100.0).is_exhausted());
        assert!(!RateWindow::new(99.0).is_exhausted());
    }

    #[test]
    fn countdown_uses_one_minute_for_sub_minute_future_reset() {
        let window = RateWindow::with_details(
            10.0,
            None,
            Some(Utc::now() + chrono::Duration::seconds(30)),
            None,
        );

        assert_eq!(window.format_countdown().as_deref(), Some("1m"));
    }

    #[test]
    fn calendar_month_window_uses_real_cycle_length() {
        // March 1 2026 ends a 28-day February cycle (upstream ProviderPaceCapabilityTests).
        let resets = Utc.with_ymd_and_hms(2026, 3, 1, 0, 0, 0).unwrap();
        assert_eq!(
            RateWindow::calendar_month_window_minutes(resets),
            Some(28 * 24 * 60)
        );
        // 31-day cycle ending Aug 1.
        let resets = Utc.with_ymd_and_hms(2026, 8, 1, 0, 0, 0).unwrap();
        assert_eq!(
            RateWindow::calendar_month_window_minutes(resets),
            Some(31 * 24 * 60)
        );
        assert_eq!(RateWindow::monthly_window_minutes(None), None);
    }

    #[test]
    fn calendar_month_window_clamps_the_day_into_a_shorter_month() {
        // Mar 31 minus one month is Feb 28 (Foundation clamps the day): 31 days.
        let resets = Utc.with_ymd_and_hms(2026, 3, 31, 0, 0, 0).unwrap();
        assert_eq!(
            RateWindow::calendar_month_window_minutes(resets),
            Some(44_640)
        );
        // May 31 minus one month is Apr 30: 31 days.
        let resets = Utc.with_ymd_and_hms(2026, 5, 31, 12, 0, 0).unwrap();
        assert_eq!(
            RateWindow::calendar_month_window_minutes(resets),
            Some(44_640)
        );
        // Mar 30 2028 minus one month is Feb 29 (leap year): 30 days.
        let resets = Utc.with_ymd_and_hms(2028, 3, 30, 0, 0, 0).unwrap();
        assert_eq!(
            RateWindow::calendar_month_window_minutes(resets),
            Some(43_200)
        );
    }

    #[test]
    fn cadence_boundary_session_exactly_300() {
        assert_eq!(
            RateWindowCadence::from_minutes(300),
            RateWindowCadence::Session
        );
    }

    #[test]
    fn cadence_boundary_weekly_10080() {
        assert_eq!(
            RateWindowCadence::from_minutes(10_080),
            RateWindowCadence::Weekly
        );
    }

    #[test]
    fn cadence_boundary_below_monthly_43199_is_weekly() {
        assert_eq!(
            RateWindowCadence::from_minutes(43_199),
            RateWindowCadence::Weekly
        );
    }

    #[test]
    fn cadence_boundary_monthly_43200() {
        assert_eq!(
            RateWindowCadence::from_minutes(43_200),
            RateWindowCadence::Monthly
        );
    }

    #[test]
    fn cadence_from_seconds_rounding() {
        // from_seconds rounds up: (seconds + 59) / 60
        // 300 min = 18000s exactly → Session
        assert_eq!(
            RateWindowCadence::from_seconds(18_000),
            RateWindowCadence::Session
        );
        // 18001s → (18001+59)/60 = 301 min → Unknown (not exactly 300)
        assert_eq!(
            RateWindowCadence::from_seconds(18_001),
            RateWindowCadence::Unknown
        );
        // 10080 min = 604800s → Weekly
        assert_eq!(
            RateWindowCadence::from_seconds(604_800),
            RateWindowCadence::Weekly
        );
        // 43200 min = 2592000s → Monthly
        assert_eq!(
            RateWindowCadence::from_seconds(2_592_000),
            RateWindowCadence::Monthly
        );
        // 0 or negative → Unknown
        assert_eq!(
            RateWindowCadence::from_seconds(0),
            RateWindowCadence::Unknown
        );
        assert_eq!(
            RateWindowCadence::from_seconds(-1),
            RateWindowCadence::Unknown
        );
    }

    #[test]
    fn cadence_label_keys() {
        assert_eq!(RateWindowCadence::Session.label_key(), "session");
        assert_eq!(RateWindowCadence::Weekly.label_key(), "weekly");
        assert_eq!(RateWindowCadence::Monthly.label_key(), "monthly");
        assert_eq!(RateWindowCadence::Unknown.label_key(), "unknown");
    }

    #[test]
    fn countdown_exactly_24h_renders_hours_not_days() {
        let now = Utc.with_ymd_and_hms(2026, 9, 20, 12, 0, 0).unwrap();
        let until = now + chrono::Duration::hours(24);

        assert_eq!(format_countdown_until(until, now), "24h 0m");
    }

    /// Bug #1286: in the last minute before a whole hour, the rounded-up
    /// minutes reach 60 and must carry into the hours.
    #[test]
    fn countdown_carries_rounded_minutes_into_hours() {
        let now = Utc.with_ymd_and_hms(2026, 9, 20, 12, 0, 0).unwrap();
        for (seconds_left, expected) in [
            (3_541, "1h 0m"),
            (2 * 3_600 - 59, "2h 0m"),
            (25 * 3_600 - 59, "1d 1h"),
            (59, "1m"),
            (3_600 - 60, "59m"),
        ] {
            let until = now + chrono::Duration::seconds(seconds_left);
            assert_eq!(
                format_countdown_until(until, now),
                expected,
                "{seconds_left}s"
            );
        }
    }

    #[test]
    fn countdown_elapsed_deadline_renders_now() {
        let now = Utc.with_ymd_and_hms(2026, 9, 20, 12, 0, 0).unwrap();
        let until = now - chrono::Duration::seconds(5);

        assert_eq!(format_countdown_until(until, now), "now");
    }
}
