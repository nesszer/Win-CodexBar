//! Reuse of paid Cost Explorer results (upstream #4874,
//! `BedrockCostExplorerCache`).

use std::future::Future;
use std::sync::{Mutex, MutexGuard, PoisonError};

use chrono::{DateTime, Duration, Utc};

use crate::core::{CostDailyPoint, ProviderError};

/// How long a successful Cost Explorer result is reused.
const COST_CACHE_TTL: Duration = Duration::hours(6);

/// The process-wide cache. Each refresh builds a new provider, so the cache
/// cannot live on it.
pub(super) static SHARED_COST_CACHE: CostExplorerCache = CostExplorerCache {
    monthly: CostSlot::new(),
    daily: CostSlot::new(),
};

/// One monthly total and one daily history, in memory only.
pub(super) struct CostExplorerCache {
    pub(super) monthly: CostSlot<f64>,
    pub(super) daily: CostSlot<Vec<CostDailyPoint>>,
}

/// What one Cost Explorer query was asked for: the resolved credentials, the
/// configured region and the requested UTC period. The secret and session token
/// are kept only as a digest, so a changed secret never reuses an old cost.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct CostCacheKey {
    pub(super) access_key_id: String,
    pub(super) secret_digest: String,
    pub(super) region: String,
    pub(super) start: String,
    pub(super) end: String,
}

struct CostEntry<T> {
    key: CostCacheKey,
    value: T,
    measured_at: DateTime<Utc>,
}

/// One Cost Explorer result. A query for another key replaces it.
pub(super) struct CostSlot<T> {
    entry: Mutex<Option<CostEntry<T>>>,
}

impl<T: Clone> CostSlot<T> {
    pub(super) const fn new() -> Self {
        Self {
            entry: Mutex::new(None),
        }
    }

    /// The result for `key` and when it was measured. `reuse` allows a
    /// result measured for the same key less than six hours before `now`;
    /// otherwise Cost Explorer is called and a success replaces the entry.
    /// Failures are never stored.
    pub(super) async fn load_or_fetch<F, Fut>(
        &self,
        key: CostCacheKey,
        now: DateTime<Utc>,
        reuse: bool,
        fetch: F,
    ) -> Result<(T, DateTime<Utc>), ProviderError>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T, ProviderError>>,
    {
        if reuse && let Some(hit) = self.load(&key, now) {
            return Ok(hit);
        }
        let value = fetch().await?;
        *self.lock() = Some(CostEntry {
            key,
            value: value.clone(),
            measured_at: now,
        });
        Ok((value, now))
    }

    fn load(&self, key: &CostCacheKey, now: DateTime<Utc>) -> Option<(T, DateTime<Utc>)> {
        let entry = self.lock();
        let entry = entry.as_ref()?;
        (entry.key == *key && entry.measured_at <= now && now < entry.measured_at + COST_CACHE_TTL)
            .then(|| (entry.value.clone(), entry.measured_at))
    }

    fn lock(&self) -> MutexGuard<'_, Option<CostEntry<T>>> {
        self.entry.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use chrono::{Duration, TimeZone};

    use super::*;

    fn key(access_key_id: &str, region: &str) -> CostCacheKey {
        CostCacheKey {
            access_key_id: access_key_id.into(),
            secret_digest: "digest".into(),
            region: region.into(),
            start: "2026-04-01".into(),
            end: "2026-04-07".into(),
        }
    }

    fn t0() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 4, 6, 12, 0, 0).single().unwrap()
    }

    /// A fake Cost Explorer that counts its calls and reports the call
    /// number as the measured amount.
    #[derive(Default)]
    struct FakeCostExplorer {
        calls: AtomicUsize,
    }

    impl FakeCostExplorer {
        async fn measure(
            &self,
            slot: &CostSlot<f64>,
            key: CostCacheKey,
            now: DateTime<Utc>,
        ) -> (f64, DateTime<Utc>) {
            self.measure_with(slot, key, now, true).await
        }

        async fn measure_with(
            &self,
            slot: &CostSlot<f64>,
            key: CostCacheKey,
            now: DateTime<Utc>,
            reuse: bool,
        ) -> (f64, DateTime<Utc>) {
            slot.load_or_fetch(key, now, reuse, || async {
                Ok((self.calls.fetch_add(1, Ordering::SeqCst) + 1) as f64)
            })
            .await
            .unwrap()
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[tokio::test]
    async fn a_second_refresh_within_six_hours_reuses_the_measurement_and_its_time() {
        let slot = CostSlot::new();
        let explorer = FakeCostExplorer::default();
        explorer
            .measure(&slot, key("account-a", "us-east-1"), t0())
            .await;

        let later = t0() + Duration::hours(6) - Duration::seconds(1);
        let cached = explorer
            .measure(&slot, key("account-a", "us-east-1"), later)
            .await;

        assert_eq!(cached, (1.0, t0()));
        assert_eq!(explorer.calls(), 1);
    }

    #[tokio::test]
    async fn a_refresh_six_hours_later_calls_cost_explorer_again() {
        let slot = CostSlot::new();
        let explorer = FakeCostExplorer::default();
        explorer
            .measure(&slot, key("account-a", "us-east-1"), t0())
            .await;

        let later = t0() + Duration::hours(6);
        let fresh = explorer
            .measure(&slot, key("account-a", "us-east-1"), later)
            .await;

        assert_eq!(fresh, (2.0, later));
        assert_eq!(explorer.calls(), 2);
    }

    #[tokio::test]
    async fn a_different_account_scope_calls_cost_explorer_again() {
        let slot = CostSlot::new();
        let explorer = FakeCostExplorer::default();
        explorer
            .measure(&slot, key("account-a", "us-east-1"), t0())
            .await;
        explorer
            .measure(&slot, key("account-b", "us-east-1"), t0())
            .await;
        explorer
            .measure(&slot, key("account-b", "us-west-2"), t0())
            .await;
        let mut next_period = key("account-b", "us-west-2");
        next_period.end = "2026-04-08".into();
        explorer.measure(&slot, next_period, t0()).await;
        assert_eq!(explorer.calls(), 4);

        explorer
            .measure(&slot, key("account-a", "us-east-1"), t0())
            .await;
        assert_eq!(explorer.calls(), 5);
    }

    #[tokio::test]
    async fn a_clock_earlier_than_the_measurement_calls_again() {
        let slot = CostSlot::new();
        let explorer = FakeCostExplorer::default();
        explorer
            .measure(&slot, key("account-a", "us-east-1"), t0())
            .await;
        explorer
            .measure(
                &slot,
                key("account-a", "us-east-1"),
                t0() + Duration::seconds(60),
            )
            .await;
        assert_eq!(explorer.calls(), 1);

        explorer
            .measure(
                &slot,
                key("account-a", "us-east-1"),
                t0() - Duration::seconds(1),
            )
            .await;
        assert_eq!(explorer.calls(), 2);
    }

    #[tokio::test]
    async fn a_refresh_that_may_not_reuse_calls_again_and_refreshes_the_entry() {
        let slot = CostSlot::new();
        let explorer = FakeCostExplorer::default();
        explorer
            .measure(&slot, key("account-a", "us-east-1"), t0())
            .await;

        let later = t0() + Duration::seconds(60);
        let forced = explorer
            .measure_with(&slot, key("account-a", "us-east-1"), later, false)
            .await;
        assert_eq!(forced, (2.0, later));

        let cached = explorer
            .measure(
                &slot,
                key("account-a", "us-east-1"),
                later + Duration::seconds(60),
            )
            .await;
        assert_eq!(cached, (2.0, later));
        assert_eq!(explorer.calls(), 2);
    }

    #[tokio::test]
    async fn failures_are_not_reused_and_a_measured_zero_is() {
        let slot = CostSlot::<f64>::new();
        let calls = AtomicUsize::new(0);
        let fetch = |result: Result<f64, ProviderError>| {
            calls.fetch_add(1, Ordering::SeqCst);
            async move { result }
        };

        let failed = slot
            .load_or_fetch(key("account-a", "us-east-1"), t0(), true, || {
                fetch(Err(ProviderError::Parse("bad page".into())))
            })
            .await;
        assert!(failed.is_err());

        let measured = slot
            .load_or_fetch(key("account-a", "us-east-1"), t0(), true, || fetch(Ok(0.0)))
            .await
            .unwrap();
        let cached = slot
            .load_or_fetch(
                key("account-a", "us-east-1"),
                t0() + Duration::seconds(60),
                true,
                || fetch(Ok(9.0)),
            )
            .await
            .unwrap();

        assert_eq!(measured, (0.0, t0()));
        assert_eq!(cached, (0.0, t0()));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }
}
