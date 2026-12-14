//! Forced `/usage` measurement spacing, kept at serve level and keyed by
//! provider (upstream `waitForRefreshInterval`). Only `/usage` starts
//! measurements through this state today; the dashboard snapshot is to join
//! it when PR #1194 lands, so both endpoints share one record per provider.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::future::{BoxFuture, FutureExt};
use tokio::time::Instant;

/// Least gap between two forced measurements of one provider (upstream
/// `serveForcedRefreshMinimumInterval`).
pub(super) const FORCED_USAGE_MIN_INTERVAL: Duration = Duration::from_secs(5);

/// The latest recorded measurement start per provider key. Clones share it.
#[derive(Debug, Clone, Default)]
pub(super) struct ForcedSpacing(Arc<Mutex<HashMap<String, Instant>>>);

impl ForcedSpacing {
    /// Reserve the start of a new measurement for `key` and return it. A forced
    /// start is at least [`FORCED_USAGE_MIN_INTERVAL`] after the latest
    /// recorded start; a normal start is immediate. The record only moves
    /// forward, so a normal start cannot pull back a forced start still waiting.
    /// This is stricter than upstream, which records the time after its wait:
    /// there, a normal start made during a forced wait resets the record, so
    /// two forced starts can land one second apart. Here they stay five
    /// seconds apart.
    fn reserve(&self, key: &str, force: bool) -> Instant {
        let now = Instant::now();
        let mut starts = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let latest = starts.get(key).copied();
        let start = match latest {
            Some(last) if force => (last + FORCED_USAGE_MIN_INTERVAL).max(now),
            _ => now,
        };
        let recorded = latest.map_or(start, |last| last.max(start));
        starts.insert(key.to_string(), recorded);
        start
    }

    /// The gate for a new measurement: resolves when its reserved start is due.
    /// Call it only when the measurement actually starts, never when a request
    /// joins a running one.
    pub(super) fn gate(&self, key: &str, force: bool) -> BoxFuture<'static, ()> {
        let start = self.reserve(key, force);
        async move { tokio::time::sleep_until(start).await }.boxed()
    }
}
