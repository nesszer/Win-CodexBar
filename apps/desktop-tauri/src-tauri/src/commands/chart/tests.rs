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
