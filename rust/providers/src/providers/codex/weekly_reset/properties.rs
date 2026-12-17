//! Property tests for the Codex weekly-reset publication decisions.
//!
//! B157 (0.70.0): an unused rolling weekly reset needed a delayed candidate
//! confirmed on a later refresh before publishing, a near-zero confirmation
//! had to report the same plan on both fetches, and a plan change reset the
//! stored weekly baseline instead of pinning the old plan's window.

use super::*;
use chrono::TimeZone;
use proptest::prelude::*;

/// Fixed epoch keeps generated snapshots deterministic and far from "now",
/// so wall-clock reads and file mtimes can never coincide with a boundary.
fn epoch() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 8, 25, 12, 0, 0).unwrap()
}

/// Same normalization the decisions apply: trim, drop empties, lowercase.
fn norm_plan(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_lowercase)
}

fn weekly_snapshot(
    used_percent: f64,
    window_minutes: u32,
    captured_at: DateTime<Utc>,
    resets_at: DateTime<Utc>,
    plan: Option<&str>,
) -> UsageSnapshot {
    let weekly =
        RateWindow::with_details(used_percent, Some(window_minutes), Some(resets_at), None);
    let mut snapshot = UsageSnapshot::new(RateWindow::new(20.0)).with_secondary(weekly);
    snapshot.updated_at = captured_at;
    snapshot.login_method = plan.map(str::to_string);
    snapshot
}

fn one_credit_inventory(observed_at: DateTime<Utc>, credit_id: &str) -> CreditInventory {
    let reset = ResetCredits {
        available_count: 1,
        credits: vec![ResetCredit {
            id: Some(credit_id.to_string()),
            reset_type: Some("weekly".to_string()),
            status: Some("available".to_string()),
            expires_at: None,
        }],
        observed_at: None,
    };
    inventory(Some(&reset), observed_at).expect("single-credit inventory builds")
}

fn plan_strategy() -> impl Strategy<Value = Option<String>> {
    prop_oneof![
        4 => Just(Some("ChatGPT Pro".to_string())),
        2 => Just(Some("ChatGPT Plus".to_string())),
        2 => Just(Some("ChatGPT Team".to_string())),
        1 => Just(Some(" chatgpt pro ".to_string())),
        1 => Just(Some("CHATGPT PLUS".to_string())),
        1 => Just(Some(String::new())),
        1 => Just(Some("   ".to_string())),
        1 => Just(None),
    ]
}

#[derive(Debug)]
struct PlanChangeInput {
    stored_plan: Option<String>,
    fresh_plan: Option<String>,
    old_used: f64,
    new_used: f64,
    old_reset_days: i64,
    new_reset_days: i64,
    gap_minutes: i64,
    had_candidate: bool,
    had_inventory: bool,
}

proptest::prop_compose! {
    fn plan_change_input()(
        stored_plan in plan_strategy(),
        fresh_plan in plan_strategy(),
        old_used in 0.0f64..=100.0,
        new_used in 0.0f64..=100.0,
        old_reset_days in 1i64..=30,
        new_reset_days in 1i64..=30,
        gap_minutes in 1i64..=10_080,
        had_candidate in any::<bool>(),
        had_inventory in any::<bool>(),
    ) -> PlanChangeInput {
        PlanChangeInput {
            stored_plan,
            fresh_plan,
            old_used,
            new_used,
            old_reset_days,
            new_reset_days,
            gap_minutes,
            had_candidate,
            had_inventory,
        }
    }
}

proptest::prop_compose! {
    fn confirmation_pair()(
        initial_plan in plan_strategy(),
        confirmation_plan in plan_strategy(),
        initial_used in 0.0f64..=1.0,
        confirmation_used in 0.0f64..=1.0,
        confirmation_gap_secs in 1i64..=600,
        boundary_jitter_secs in -119i64..=119,
        window_minutes in prop_oneof![Just(10080u32), Just(43_200u32), Just(20_160u32)],
    ) -> (UsageSnapshot, UsageSnapshot) {
        let captured_initial = epoch();
        let captured_confirmation =
            captured_initial + chrono::Duration::seconds(confirmation_gap_secs);
        let base_boundary = captured_initial + chrono::Duration::days(3);
        let initial = weekly_snapshot(
            initial_used,
            window_minutes,
            captured_initial,
            base_boundary,
            initial_plan.as_deref(),
        );
        let confirmation = weekly_snapshot(
            confirmation_used,
            window_minutes,
            captured_confirmation,
            base_boundary + chrono::Duration::seconds(boundary_jitter_secs),
            confirmation_plan.as_deref(),
        );
        (initial, confirmation)
    }
}

/// Plan strings that all normalize to "chatgpt pro".
const ROLLING_PLANS: [&str; 3] = ["ChatGPT Pro", " chatgpt pro ", "CHATGPT PRO"];

proptest::prop_compose! {
    fn rolling_candidate_case()(
        offset_secs in 60i64..=1800,
        boundary_delta_secs in -110i64..=110,
        plan_index in 0usize..ROLLING_PLANS.len(),
        credit_id in prop_oneof![
            Just("credit-a".to_string()),
            Just("credit-b".to_string()),
            Just("reset-9".to_string()),
        ],
    ) -> (i64, i64, &'static str, String) {
        (
            offset_secs,
            boundary_delta_secs,
            ROLLING_PLANS[plan_index],
            credit_id,
        )
    }
}

proptest! {
    /// B157 (0.70.0): a plan change under exact OAuth drops the stored
    /// weekly baseline, pending candidate and credit inventory, so the old
    /// plan's window can never be pinned or shown again.
    #[test]
    fn plan_change_resets_the_weekly_baseline(input in plan_change_input()) {
        let stored_norm = norm_plan(input.stored_plan.as_deref());
        let fresh_norm = norm_plan(input.fresh_plan.as_deref());
        prop_assume!(
            stored_norm.is_some() && fresh_norm.is_some() && stored_norm != fresh_norm,
            "plan_changed needs two known, different plans"
        );

        let published_at = epoch();
        let old_weekly = RateWindow::with_details(
            input.old_used,
            Some(WEEKLY_WINDOW_MINUTES),
            Some(published_at + chrono::Duration::days(input.old_reset_days)),
            None,
        );
        let mut state = AccountState {
            published_weekly: Some(old_weekly),
            published_at,
            plan: input.stored_plan.clone(),
            credit_inventory: input
                .had_inventory
                .then(|| one_credit_inventory(published_at, "credit-a")),
            candidate: input.had_candidate.then(|| DelayedCandidate {
                evidence_version: EVIDENCE_VERSION,
                first_observed_at: published_at,
                created_at: published_at,
                snapshot_updated_at: published_at,
                weekly: RateWindow::new(0.0),
                plan: input.stored_plan.clone(),
                inventory: one_credit_inventory(published_at, "credit-a"),
            }),
        };

        let captured_at = published_at + chrono::Duration::minutes(input.gap_minutes);
        let current = weekly_snapshot(
            input.new_used,
            WEEKLY_WINDOW_MINUTES,
            captured_at,
            captured_at + chrono::Duration::days(input.new_reset_days),
            input.fresh_plan.as_deref(),
        );

        let decision = initial_decision(&mut state, &current, None, true, captured_at);

        prop_assert!(decision != InitialDecision::Preserve);
        prop_assert!(
            state.published_weekly.is_none(),
            "old plan baseline survived the plan change: {decision:?}"
        );
        prop_assert!(state.candidate.is_none());
        prop_assert!(state.credit_inventory.is_none());
        prop_assert!(state.plan.is_none());
        let shown = preserve_weekly(&state, current.clone());
        prop_assert_eq!(
            shown.secondary.as_ref().map(|window| window.used_percent),
            current.secondary.as_ref().map(|window| window.used_percent),
        );
    }

    /// B157 (0.70.0): a near-zero confirmation publishes only when both
    /// fetches report the same plan; a plan flip between them preserves the
    /// published baseline instead of confirming a reset.
    #[test]
    fn near_zero_confirmation_requires_matching_plans((initial, confirmation) in confirmation_pair()) {
        let mut state = AccountState::default();
        let decision = confirmation_decision(
            &mut state,
            &initial,
            None,
            &confirmation,
            None,
            true,
            confirmation.updated_at,
        );
        if norm_plan(initial.login_method.as_deref())
            != norm_plan(confirmation.login_method.as_deref())
        {
            prop_assert_eq!(decision, ConfirmationDecision::Preserve);
        } else {
            prop_assert_eq!(decision, ConfirmationDecision::Publish);
        }
    }

    /// B157 (0.70.0): an unused rolling weekly window (0% used, seven-day
    /// window, reset ~one week after capture) confirms a delayed candidate
    /// even though its boundary advances with every observation.
    #[test]
    fn unused_rolling_weekly_candidate_publishes(
        (offset_secs, boundary_delta_secs, plan, credit_id) in rolling_candidate_case(),
    ) {
        let t0 = epoch();
        let week = WEEKLY_WINDOW_SECONDS;
        let rolling = |captured: DateTime<Utc>, boundary: DateTime<Utc>| {
            weekly_snapshot(0.0, WEEKLY_WINDOW_MINUTES, captured, boundary, Some(plan))
        };

        // Published baseline: 45% used, reset in two days, one credit.
        let published = weekly_snapshot(
            45.0,
            WEEKLY_WINDOW_MINUTES,
            t0,
            t0 + chrono::Duration::days(2),
            Some("ChatGPT Pro"),
        );
        let mut state = AccountState {
            published_weekly: published.secondary.clone(),
            published_at: t0,
            plan: Some("ChatGPT Pro".to_string()),
            credit_inventory: Some(one_credit_inventory(t0, &credit_id)),
            candidate: None,
        };

        // Two unused observations whose boundaries both land on t0 + one
        // week admit a delayed candidate and preserve the baseline.
        let initial = rolling(
            t0 + chrono::Duration::seconds(1),
            t0 + chrono::Duration::seconds(week),
        );
        let confirmation = rolling(
            t0 + chrono::Duration::seconds(2),
            t0 + chrono::Duration::seconds(week),
        );
        let admission = confirmation_decision(
            &mut state,
            &initial,
            Some(&one_credit_inventory(t0, &credit_id)),
            &confirmation,
            Some(&one_credit_inventory(t0, &credit_id)),
            true,
            t0,
        );
        prop_assert_eq!(admission, ConfirmationDecision::Preserve);
        let candidate = state.candidate.clone().expect("delayed candidate admitted");

        // A later refresh sees the same unused window with its boundary
        // rolled forward by roughly one week; the mature candidate publishes.
        let captured = t0 + chrono::Duration::seconds(offset_secs);
        let current = rolling(
            captured,
            captured + chrono::Duration::seconds(week + boundary_delta_secs),
        );
        let decision = delayed_candidate_decision(
            &state,
            &candidate,
            &current,
            Some(&one_credit_inventory(captured, &credit_id)),
            true,
            captured,
        );
        prop_assert_eq!(decision, DelayedDecision::Publish);
    }
}
