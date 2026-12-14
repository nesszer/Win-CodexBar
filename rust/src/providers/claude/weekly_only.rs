//! Weekly-only plans (upstream #4914).
//!
//! Anthropic dropped the 5-hour session limit for some plans: `five_hour` is
//! null and only weekly limits are reported, so Claude Code's own `/usage`
//! shows no "Current session" row. The card hides the missing-session
//! placeholder whenever a measured weekly quota stands in for it. The
//! placeholder stays informational, so the tray icon draws one meter and quota
//! warnings keep the session lane's fired thresholds.

use super::scoped_weekly::SCOPED_WEEKLY_ID_PREFIX;
use super::web_api::OAUTH_APPS_WINDOW_ID;
use crate::core::{RateWindow, UsageSnapshot};

/// Hide an informational primary on the card when a weekly, model-specific,
/// scoped-weekly or OAuth-apps lane is measured. Daily Routines is not an
/// account quota, so on its own it leaves the placeholder row visible.
pub(super) fn hide_missing_session_row(usage: &mut UsageSnapshot) {
    if has_measured_weekly_quota(usage) {
        hide_session_placeholder(usage);
    }
}

/// Whether a weekly, model-specific, scoped-weekly or OAuth-apps lane is
/// measured (see [`hide_missing_session_row`]).
pub(super) fn has_measured_weekly_quota(usage: &UsageSnapshot) -> bool {
    let measured = |window: &RateWindow| !window.is_informational && window.usage_known;
    usage.secondary.as_ref().is_some_and(measured)
        || usage.model_specific.as_ref().is_some_and(measured)
        || usage.extra_rate_windows.iter().any(|extra| {
            (extra.id.starts_with(SCOPED_WEEKLY_ID_PREFIX) || extra.id == OAUTH_APPS_WINDOW_ID)
                && measured(&extra.window)
        })
}

/// Hide an informational primary on the card.
pub(super) fn hide_session_placeholder(usage: &mut UsageSnapshot) {
    if usage.primary.is_informational {
        usage.primary.hidden_on_card = true;
    }
}
