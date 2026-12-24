use crate::commands::is_provider_cache_fresh;
use codexbar::local_usage_summary::token_cost_cache_is_fresh;
use std::time::{Duration, Instant};

#[test]
fn token_cost_age_does_not_use_provider_quota_age() {
    let now = Instant::now();
    let token_loaded = now - Duration::from_secs(31);
    let provider_updated = now;
    assert!(!token_cost_cache_is_fresh(
        Some(token_loaded),
        now,
        Duration::from_secs(30)
    ));
    assert!(is_provider_cache_fresh(
        Some(provider_updated),
        Duration::from_secs(30)
    ));
}

#[test]
fn a_local_estimate_day_carries_its_unpriced_count_only_when_there_is_one() {
    let partial = super::DailyCostPoint::local_estimate("2026-12-20", Some(1.5), 2);
    assert_eq!(partial.value, Some(1.5));
    assert_eq!(partial.unpriced_request_count, Some(2));
    let whole = super::DailyCostPoint::local_estimate("2026-12-21", Some(1.5), 0);
    assert_eq!(whole.unpriced_request_count, None);
}

#[test]
fn only_grok_and_muse_report_incomplete_costs() {
    for id in codexbar::core::ProviderId::all() {
        let id = id.cli_name();
        assert_eq!(
            super::cost_history_incomplete(id, true),
            matches!(id, "grok" | "muse"),
            "{id}"
        );
        assert!(!super::cost_history_incomplete(id, false), "{id}");
    }
}
