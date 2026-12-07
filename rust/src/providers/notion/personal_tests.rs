use super::*;
use serde_json::json;

fn bucket(id: &str, state: &str, used: Value, credits: Value) -> Value {
    json!({
        "bucketId": id,
        "cadence": "billing_period",
        "state": state,
        "used": used,
        "limit": 100,
        "periodStartMs": 1_793_196_000_000_i64,
        "periodEndMs": 1_795_874_400_000_i64,
        "credits": credits
    })
}

#[test]
fn migrated_fixture_rows_show_remaining_and_used_credits() {
    let json: Value = serde_json::from_str(include_str!(
        "fixtures/get-credit-rate-limit-status-migrated.json"
    ))
    .unwrap();
    let allowances = PersonalAllowances::parse(json.get("allowances"));
    let rows = allowances.remaining_rows();

    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].section_title(), Some("Personal credits"));
    assert_eq!(rows[0].title(), "Standard remaining");
    assert_eq!(rows[0].value(), "1,365.331 credits");
    assert_eq!(rows[0].secondary_value(), Some("134.669 / 1,500 used"));
    assert_eq!(rows[1].title(), "Select remaining");
    assert_eq!(rows[1].value(), "500 credits");
    assert_eq!(rows[1].secondary_value(), Some("0 / 500 used"));
}

#[test]
fn only_a_unique_resolved_numeric_bucket_counts() {
    let credits = json!({"used": 10, "limit": 100});
    let duplicate = PersonalAllowances::parse(Some(&json!([
        bucket("auto", "resolved", json!(5), credits.clone()),
        bucket("auto", "resolved", json!(6), credits.clone()),
    ])));
    assert!(duplicate.standard.is_none());
    assert!(duplicate.has_personal_schema);

    let unresolved = PersonalAllowances::parse(Some(&json!([bucket(
        "flex",
        "pending",
        json!(5),
        credits.clone()
    )])));
    assert!(!unresolved.is_usable());
    assert!(unresolved.has_personal_schema);

    let string_used = PersonalAllowances::parse(Some(&json!([bucket(
        "auto",
        "resolved",
        json!("5"),
        credits
    )])));
    assert!(string_used.standard.is_none());

    let legacy_only = PersonalAllowances::parse(Some(&json!([
        {"bucketId": "standard", "cadence": "billing_period", "state": "not_exposed"}
    ])));
    assert!(!legacy_only.has_personal_schema);
}

#[test]
fn missing_credits_fall_back_to_percent_fields_without_a_row() {
    let allowances = PersonalAllowances::parse(Some(&json!([bucket(
        "auto",
        "resolved",
        json!(8.98),
        json!(null)
    )])));
    let standard = allowances.standard.as_ref().expect("Standard");

    assert!((standard.window.used_percent - 8.98).abs() < 1e-9);
    assert_eq!(standard.window.quota_limit, None);
    assert!(allowances.remaining_rows().is_empty());
}

#[test]
fn notion_credits_balance_is_shown_only_when_finite() {
    let row = notion_credits_row(&json!({"premiumCredits": {"totalCreditBalance": 300}}))
        .expect("balance row");
    assert_eq!(row.section_title(), Some("Notion Credits"));
    assert_eq!(row.title(), "Remaining credits");
    assert_eq!(row.value(), "300");

    let zero = notion_credits_row(&json!({"premiumCredits": {"totalCreditBalance": 0}}));
    assert_eq!(
        zero.map(|row| row.value().to_string()).as_deref(),
        Some("0")
    );

    assert!(
        notion_credits_row(&json!({"premiumCredits": {"totalCreditBalance": "300"}})).is_none()
    );
    assert!(notion_credits_row(&json!({"premiumCredits": {}})).is_none());
    assert!(notion_credits_row(&json!({})).is_none());
}

#[test]
fn credits_format_groups_and_keeps_three_decimals() {
    assert_eq!(format_credits(1365.33131), "1,365.331");
    assert_eq!(format_credits(134.66869), "134.669");
    assert_eq!(format_credits(1500.0), "1,500");
    assert_eq!(format_credits(0.0), "0");
    assert_eq!(format_credits(1_234_567.5), "1,234,567.5");
}

/// A measured personal period (`billing_period` with its own start and end)
/// stays at its own length and still gets reset-window pace.
fn measured_personal_standard(start_ms: i64, end_ms: i64) -> RateWindow {
    let allowances = PersonalAllowances::parse(Some(&json!([{
        "bucketId": "auto",
        "cadence": "billing_period",
        "state": "resolved",
        "used": 10,
        "limit": 100,
        "periodStartMs": start_ms,
        "periodEndMs": end_ms,
    }])));
    allowances.standard.expect("Standard").window
}

#[test]
fn measured_month_end_period_keeps_its_thirty_days() {
    use chrono::TimeZone;
    // 2027-03-31T00:00Z to 2027-04-30T00:00Z is a measured 30-day period,
    // not a calendar month: it must not resolve to the 31-day March 30 span.
    let window = measured_personal_standard(1806451200000, 1809043200000);
    let now = Utc.with_ymd_and_hms(2027, 4, 10, 0, 0, 0).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;

    assert_eq!(window.window_minutes, Some(43_200));
    assert!(pace.supports_reset_window_pace(&window, now));
    assert_eq!(
        pace.resolved_reset_window_for_pace(&window).window_minutes,
        Some(43_200)
    );
}

#[test]
fn measured_periods_of_28_30_and_31_days_keep_their_own_length() {
    use chrono::TimeZone;
    let pace = crate::providers::notion::PACE_CAPABILITY;
    // (start_ms, end_ms, expected minutes): 2027-02-01..03-01, 2027-03-31..04-30,
    // 2027-01-01..02-01.
    let cases = [
        (1801440000000_i64, 1803859200000_i64, 40_320_u32),
        (1806451200000_i64, 1809043200000_i64, 43_200_u32),
        (1798761600000_i64, 1801440000000_i64, 44_640_u32),
    ];
    for (start_ms, end_ms, minutes) in cases {
        let window = measured_personal_standard(start_ms, end_ms);
        let now = Utc.with_ymd_and_hms(2027, 4, 10, 0, 0, 0).unwrap();
        assert_eq!(window.window_minutes, Some(minutes));
        assert!(
            pace.supports_reset_window_pace(&window, now),
            "{minutes} min"
        );
        assert_eq!(
            pace.resolved_reset_window_for_pace(&window).window_minutes,
            Some(minutes),
            "{minutes} min"
        );
    }
}

#[test]
fn legacy_sentinel_window_still_infers_the_calendar_month() {
    use chrono::TimeZone;
    // The legacy billing window now carries the real month ending at its reset:
    // 2027-03-31..2027-04-30 is 30 days by the sentinel, but the calendar month
    // ending 2027-04-30 is 31 days, so the legacy window reports 44_640.
    let status = crate::providers::notion::parse_rate_limit_status(&json!({
        "status": "ok",
        "billingPeriodWindow": {
            "used": 10.0,
            "limit": 40.0,
            "periodEndMs": 1809043200000_i64
        }
    }))
    .unwrap();
    let now = Utc.with_ymd_and_hms(2027, 4, 10, 0, 0, 0).unwrap();
    let snap = crate::providers::notion::build_usage_snapshot(&status, None, None, now).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;

    assert_eq!(snap.primary.window_minutes, Some(44_640));
    assert!(pace.supports_reset_window_pace(&snap.primary, now));
    assert_eq!(
        pace.resolved_reset_window_for_pace(&snap.primary)
            .window_minutes,
        Some(44_640)
    );
}

#[test]
fn legacy_window_without_reset_date_keeps_the_sentinel() {
    use chrono::TimeZone;
    // No reset date: the sentinel stays, pace is still supported (sentinel rule),
    // and nothing can be inferred, so the resolved window is unchanged.
    let status = crate::providers::notion::parse_rate_limit_status(&json!({
        "status": "ok",
        "billingPeriodWindow": { "used": 10.0, "limit": 40.0 }
    }))
    .unwrap();
    let now = Utc.with_ymd_and_hms(2027, 4, 10, 0, 0, 0).unwrap();
    let snap = crate::providers::notion::build_usage_snapshot(&status, None, None, now).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;

    assert_eq!(snap.primary.window_minutes, Some(43_200));
    assert!(snap.primary.resets_at.is_none());
    assert!(pace.supports_reset_window_pace(&snap.primary, now));
    assert_eq!(
        pace.resolved_reset_window_for_pace(&snap.primary)
            .window_minutes,
        Some(43_200)
    );
}

/// Measured 2027-01-31 to 2027-02-28: a 28-day (40_320 min) billing period.
/// Calendar-month resolution at the Feb 28 reset would be Jan 28..Feb 28
/// (44_640), so this window is outside the calendar-month rule.
#[test]
fn measured_january_31_to_february_28_period_gets_reset_window_pace() {
    use chrono::TimeZone;
    let window = measured_personal_standard(1801353600000, 1803772800000);
    let now = Utc.with_ymd_and_hms(2027, 2, 10, 0, 0, 0).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;

    assert_eq!(window.window_minutes, Some(40_320));
    assert!(pace.supports_reset_window_pace(&window, now));
    assert_eq!(
        pace.resolved_reset_window_for_pace(&window).window_minutes,
        Some(40_320)
    );
    assert!(pace.reset_window_pace(&window, now, None).is_some());
}

/// The CLI JSON primary pace (`usage_pace_json` in cli/usage/render.rs) is
/// built from this capability: it is kept when the reset-window pace clears
/// the 3% minimum. That builder is `pub(in crate::cli)`, so this asserts the
/// same capability and filter it applies.
#[test]
fn measured_january_31_to_february_28_period_has_json_primary_pace() {
    use chrono::TimeZone;
    let window = measured_personal_standard(1801353600000, 1803772800000);
    let now = Utc.with_ymd_and_hms(2027, 2, 10, 0, 0, 0).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;

    assert!(pace.supports_reset_window_pace(&window, now));
    let json_primary = pace
        .reset_window_pace(&window, now, None)
        .filter(|pace| pace.expected_used_percent >= 3.0);
    assert!(json_primary.is_some());
}

/// Rolling session and weekly windows never get Notion's reset-window pace.
#[test]
fn rolling_session_window_is_not_reset_window_pace() {
    use chrono::TimeZone;
    let now = Utc.with_ymd_and_hms(2027, 2, 10, 0, 0, 0).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;
    let reset = now + chrono::Duration::hours(3);
    for minutes in [300_u32, 360, 10_080] {
        let window = RateWindow::with_details(20.0, Some(minutes), Some(reset), None);
        assert!(
            !pace.supports_reset_window_pace(&window, now),
            "{minutes} min"
        );
    }
}
