//! Per-provider reset-window pace declarations (upstream
//! `ProviderDescriptor.pace`, v0.70.0). Core dispatches on these through
//! `crate::core::provider::pace_dispatch::pace_capability` instead of reading
//! them back off provider instances; a provider upstream does not opt in uses
//! [`ProviderPaceCapability::UNSUPPORTED`].

use chrono::{DateTime, Utc};

use crate::core::{
    MONTHLY_WINDOW_SENTINEL_MINUTES, PaceDurationRule, PaceWindowRule, ProviderPaceCapability,
    RateWindow,
};

/// Reset-window pace (upstream `CopilotProviderDescriptor.pace`, v0.70.0): any
/// window with a reset date; a window without a length takes the calendar
/// month ending at the reset.
pub const COPILOT_PACE_CAPABILITY: ProviderPaceCapability = ProviderPaceCapability {
    reset_window_pace: PaceWindowRule::ResetDatePresent,
    inferred_monthly_duration: PaceDurationRule::WindowDurationMissing,
};

/// Reset-window pace (upstream `CursorProviderDescriptor.pace`, v0.70.0): any
/// window with a billing-cycle length.
pub const CURSOR_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::reset_window(PaceWindowRule::WindowDurationPresent);

/// Reset-window pace (upstream `GrokProviderDescriptor.pace`, v0.70.0): weekly
/// windows inside their length, see [`grok_reset_window_pace_matches`].
pub const GROK_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::reset_window(PaceWindowRule::Custom(grok_reset_window_pace_matches));

/// Reset-window pace (upstream `KimiProviderDescriptor.pace`, v0.70.0): the
/// weekly window only.
pub const KIMI_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::reset_window(PaceWindowRule::WindowDuration(7 * 24 * 60));

/// Reset-window pace (upstream `ZaiProviderDescriptor.pace`, v0.70.0): the
/// monthly MCP window, resolved to the calendar month ending at its reset.
pub const ZAI_PACE_CAPABILITY: ProviderPaceCapability = ProviderPaceCapability {
    reset_window_pace: PaceWindowRule::Custom(zai_reset_window_pace_matches),
    inferred_monthly_duration: PaceDurationRule::Custom(zai_is_monthly_mcp_window),
};

/// Reset-window pace (upstream `AmpProviderDescriptor.pace`, v0.70.0):
/// renewing subscription windows, see [`amp_reset_window_pace_matches`]. There
/// is no inferred monthly duration: the window already carries its length.
pub const AMP_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::reset_window(PaceWindowRule::Custom(amp_reset_window_pace_matches));

/// Reset-window pace (upstream `AlibabaCodingPlanProviderDescriptor.pace`,
/// v0.70.0): `.calendarMonthResetWindow`.
pub const ALIBABA_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `AlibabaTokenPlanProviderDescriptor.pace`,
/// v0.70.0): `.calendarMonthResetWindow`.
pub const ALIBABATOKENPLAN_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `CommandCodeProviderDescriptor.pace`, v0.70.0):
/// `.calendarMonthResetWindow`.
pub const COMMANDCODE_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `DoubaoProviderDescriptor.pace`, v0.70.0):
/// `.calendarMonthResetWindow`.
pub const DOUBAO_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `MiMoProviderDescriptor.pace`, v0.70.0):
/// `.calendarMonthResetWindow`.
pub const MIMO_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `StepFunProviderDescriptor.pace`, v0.70.0):
/// `.calendarMonthResetWindow`.
pub const STEPFUN_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `NotionProviderDescriptor.pace`, v0.70.0),
/// see [`notion_reset_window_pace_matches`]. The legacy window already carries
/// the real calendar-month length in `window_minutes`, and measured personal
/// periods keep theirs, so no monthly duration is inferred here.
pub const NOTION_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::reset_window(PaceWindowRule::Custom(notion_reset_window_pace_matches));

/// Reset-window pace (upstream `OllamaProviderDescriptor.pace`, v0.70.0):
/// `.calendarMonthResetWindow`.
pub const OLLAMA_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Reset-window pace (upstream `OpenCodeGoProviderDescriptor.pace`, v0.70.0):
/// `.calendarMonthResetWindow`.
pub const OPENCODEGO_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Upstream `ProviderPaceCapability.calendarMonthResetWindow`: the projected
/// meter is scored over the real month that ends at its reset.
pub const CLAUDE_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Upstream `KiroProviderDescriptor.pace` (`.calendarMonthResetWindow`): the
/// plan-credit window carries the calendar month ending at its reset.
pub const KIRO_PACE_CAPABILITY: ProviderPaceCapability =
    ProviderPaceCapability::CALENDAR_MONTH_RESET_WINDOW;

/// Upstream `CodexProviderDescriptor.pace` (#4766): a window reported with a
/// fixed 30-day length (`limit_window_seconds: 2592000`, seen on the Free
/// plan) gets reset-window pace. The reported length is kept; calendar-month
/// inference would change the pace.
pub const CODEX_PACE_CAPABILITY: ProviderPaceCapability = ProviderPaceCapability::reset_window(
    PaceWindowRule::WindowDuration(MONTHLY_WINDOW_SENTINEL_MINUTES),
);

/// Upstream Amp `ProviderPaceCapability.resetWindowPace`: subscription
/// windows with a known length and a "renews in ..." reset.
fn amp_reset_window_pace_matches(window: &RateWindow, _now: DateTime<Utc>) -> bool {
    amp_window_allows_pace(window)
}

/// Upstream Amp `ProviderPaceCapability.resetWindowPace` rule detail: only a
/// subscription window (a known length and a "renews in ..." reset) has a
/// pace. The Amp Free allowance refills hourly or daily, so a pace line under
/// it is noise.
pub(crate) fn amp_window_allows_pace(window: &RateWindow) -> bool {
    window.window_minutes.is_some()
        && window
            .reset_description
            .as_deref()
            .is_some_and(|text| text.starts_with("renews in "))
}

/// Classify Grok from the full billing-cycle duration, not time remaining.
/// This preserves the upstream #2431/#2566 invariant that a monthly plan near
/// its reset must not become a weekly plan.
pub(crate) fn grok_primary_label_for_cycle_minutes(minutes: u32) -> Option<&'static str> {
    const DAY_MINUTES: u32 = 24 * 60;
    if minutes <= 60 {
        return None;
    }
    let days = (minutes + DAY_MINUTES / 2) / DAY_MINUTES;
    if (4..=12).contains(&days) {
        Some("Weekly")
    } else if (20..=45).contains(&days) {
        Some("Monthly")
    } else {
        None
    }
}

/// Upstream `GrokProviderDescriptor.primaryLabel(window:now:)`: the label of
/// the window's duration, or of the distance to its reset when the duration
/// is unknown.
fn grok_primary_label_for_window(window: &RateWindow, now: DateTime<Utc>) -> Option<&'static str> {
    if let Some(minutes) = window.window_minutes {
        return grok_primary_label_for_cycle_minutes(minutes);
    }
    let resets_at = window.resets_at?;
    let seconds = (resets_at - now).num_milliseconds() as f64 / 1_000.0;
    if seconds <= 3_600.0 {
        return None;
    }
    let days = (seconds / 86_400.0).round();
    if (4.0..=12.0).contains(&days) {
        Some("Weekly")
    } else if (20.0..=45.0).contains(&days) {
        Some("Monthly")
    } else {
        None
    }
}

/// Upstream Grok `ProviderPaceCapability.resetWindowPace`: a window labelled
/// "Weekly" whose reset falls inside its length (7 days when unknown).
fn grok_reset_window_pace_matches(window: &RateWindow, now: DateTime<Utc>) -> bool {
    if grok_primary_label_for_window(window, now) != Some("Weekly") {
        return false;
    }
    let Some(resets_at) = window.resets_at else {
        return false;
    };
    let window_minutes = window.window_minutes.unwrap_or(7 * 24 * 60);
    let until_reset = resets_at - now;
    window_minutes > 0
        && until_reset > chrono::Duration::zero()
        && until_reset <= chrono::Duration::minutes(i64::from(window_minutes))
}

/// Shortest measured Notion billing period (28 days), less one hour for DST.
const NOTION_MEASURED_PERIOD_MIN_MINUTES: u32 = 28 * 24 * 60 - 60;
/// Longest measured Notion billing period (31 days), plus one hour for DST.
const NOTION_MEASURED_PERIOD_MAX_MINUTES: u32 = 31 * 24 * 60 + 60;

/// Notion's reset-window pace predicate. A window with a reset date counts
/// when its length is a measured billing period of 28 to 31 days, so
/// January 31 to February 28 (40_320 minutes) is accepted. A window without a
/// reset date counts only as the 30-day sentinel. The six-hour session window
/// and weekly windows never match.
fn notion_reset_window_pace_matches(window: &RateWindow, _now: DateTime<Utc>) -> bool {
    match (window.resets_at, window.window_minutes) {
        (Some(_), Some(minutes)) => (NOTION_MEASURED_PERIOD_MIN_MINUTES
            ..=NOTION_MEASURED_PERIOD_MAX_MINUTES)
            .contains(&minutes),
        (None, Some(minutes)) => minutes == MONTHLY_WINDOW_SENTINEL_MINUTES,
        (_, None) => false,
    }
}

/// Upstream `ZaiProviderDescriptor.isMonthlyMCPWindow`: the MCP window with
/// the 30-day sentinel duration. Both its reset-window pace and its inferred
/// monthly length follow this rule.
fn zai_is_monthly_mcp_window(window: &RateWindow) -> bool {
    window.window_minutes == Some(MONTHLY_WINDOW_SENTINEL_MINUTES)
        && window.reset_description.as_deref() == Some("MCP")
}

fn zai_reset_window_pace_matches(window: &RateWindow, _now: DateTime<Utc>) -> bool {
    zai_is_monthly_mcp_window(window)
}
