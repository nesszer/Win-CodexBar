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

#[test]
fn measured_month_end_period_keeps_its_thirty_days() {
    use chrono::TimeZone;
    // 2027-03-31T00:00Z to 2027-04-30T00:00Z is a measured 30-day period,
    // not a calendar month: it must not resolve to the 31-day March 30 span.
    let allowances = PersonalAllowances::parse(Some(&json!([{
        "bucketId": "auto",
        "cadence": "billing_period",
        "state": "resolved",
        "used": 10,
        "limit": 100,
        "periodStartMs": 1806451200000_i64,
        "periodEndMs": 1809043200000_i64,
    }])));
    let standard = allowances.standard.as_ref().expect("Standard");
    let now = Utc.with_ymd_and_hms(2027, 4, 10, 0, 0, 0).unwrap();
    let pace = crate::providers::notion::PACE_CAPABILITY;

    assert_eq!(standard.window.window_minutes, Some(43_200));
    assert!(pace.supports_reset_window_pace(&standard.window, now));
    assert_eq!(
        pace.resolved_reset_window_for_pace(&standard.window)
            .window_minutes,
        Some(43_200)
    );
}

#[test]
fn legacy_sentinel_window_still_infers_the_calendar_month() {
    use chrono::TimeZone;
    let resets = Utc.with_ymd_and_hms(2027, 4, 30, 0, 0, 0).unwrap();
    let legacy = RateWindow::with_details(
        10.0,
        Some(crate::core::MONTHLY_WINDOW_SENTINEL_MINUTES),
        Some(resets),
        None,
    );
    assert_eq!(
        crate::providers::notion::PACE_CAPABILITY
            .resolved_reset_window_for_pace(&legacy)
            .window_minutes,
        Some(44_640)
    );
}
