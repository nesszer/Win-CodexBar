//! Concurrency slots for provider refreshes.
//!
//! A refresh holds a slot while it fetches. A provider that hangs keeps its slot
//! until its own timeout, so the rest of the queue waits behind it. `run_with_slot`
//! gives the slot back once the fetch has run for `SLOT_HOLD`; the fetch keeps
//! running to its own timeout.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{AcquireError, Semaphore};

/// How long a fetch may hold its slot before the slot passes to the next provider.
/// Fetches that finish sooner never see any difference.
pub const SLOT_HOLD: Duration = Duration::from_secs(3);

/// Runs `fetch` under one permit from `slots`. The permit is released when the fetch
/// finishes or has run for `SLOT_HOLD`, whichever comes first. Dropping the returned
/// future releases the permit.
pub async fn run_with_slot<F, Fut>(
    slots: Arc<Semaphore>,
    fetch: F,
) -> Result<Fut::Output, AcquireError>
where
    F: FnOnce() -> Fut,
    Fut: Future,
{
    let permit = slots.acquire_owned().await?;
    let fut = fetch();
    tokio::pin!(fut);
    tokio::select! {
        output = &mut fut => Ok(output),
        () = tokio::time::sleep(SLOT_HOLD) => {
            drop(permit);
            Ok(fut.await)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::future::pending;
    use tokio::time::Instant;

    #[tokio::test(start_paused = true)]
    async fn fetch_under_the_hold_keeps_the_slot() {
        let slots = Arc::new(Semaphore::new(1));
        let begin = Instant::now();
        let first = tokio::spawn(run_with_slot(Arc::clone(&slots), || {
            tokio::time::sleep(Duration::from_secs(2))
        }));
        let second = tokio::spawn(run_with_slot(Arc::clone(&slots), || async {
            Instant::now()
        }));
        first.await.unwrap().unwrap();
        let second_started = second.await.unwrap().unwrap();
        assert_eq!(second_started.duration_since(begin), Duration::from_secs(2));
    }

    #[tokio::test(start_paused = true)]
    async fn fetch_past_the_hold_releases_the_slot_and_still_returns() {
        let slots = Arc::new(Semaphore::new(1));
        let begin = Instant::now();
        let first = tokio::spawn(run_with_slot(Arc::clone(&slots), || async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            Instant::now()
        }));
        let second = tokio::spawn(run_with_slot(Arc::clone(&slots), || async {
            Instant::now()
        }));
        let first_finished = first.await.unwrap().unwrap();
        let second_started = second.await.unwrap().unwrap();
        assert_eq!(second_started.duration_since(begin), SLOT_HOLD);
        assert_eq!(
            first_finished.duration_since(begin),
            Duration::from_secs(10)
        );
    }

    #[tokio::test(start_paused = true)]
    async fn timeout_inside_the_fetch_fires_at_its_original_time() {
        let slots = Arc::new(Semaphore::new(1));
        let begin = Instant::now();
        let hung = run_with_slot(Arc::clone(&slots), || async {
            tokio::time::timeout(Duration::from_secs(35), pending::<()>()).await
        });
        let outcome = tokio::spawn(hung);
        let second = tokio::spawn(run_with_slot(Arc::clone(&slots), || async {
            Instant::now()
        }));
        let second_started = second.await.unwrap().unwrap();
        assert_eq!(second_started.duration_since(begin), SLOT_HOLD);
        assert!(outcome.await.unwrap().unwrap().is_err());
        assert_eq!(begin.elapsed(), Duration::from_secs(35));
    }

    #[tokio::test(start_paused = true)]
    async fn aborting_the_holder_releases_the_slot() {
        let slots = Arc::new(Semaphore::new(1));
        let begin = Instant::now();
        let holder = tokio::spawn(run_with_slot(Arc::clone(&slots), pending::<()>));
        tokio::time::sleep(Duration::from_secs(1)).await;
        holder.abort();
        let started = run_with_slot(Arc::clone(&slots), || async { Instant::now() })
            .await
            .unwrap();
        assert_eq!(started.duration_since(begin), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn panicking_fetch_releases_the_slot() {
        let slots = Arc::new(Semaphore::new(1));
        let begin = Instant::now();
        let holder = tokio::spawn(run_with_slot(Arc::clone(&slots), || async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            panic!("provider fetch panicked");
        }));
        assert!(holder.await.unwrap_err().is_panic());
        let started = run_with_slot(Arc::clone(&slots), || async { Instant::now() })
            .await
            .unwrap();
        assert_eq!(started.duration_since(begin), Duration::from_secs(1));
    }

    #[tokio::test(start_paused = true)]
    async fn healthy_provider_behind_hung_ones_starts_at_the_hold() {
        let slots = Arc::new(Semaphore::new(8));
        let begin = Instant::now();
        for _ in 0..8 {
            tokio::spawn(run_with_slot(Arc::clone(&slots), pending::<()>));
        }
        let healthy = tokio::spawn(run_with_slot(Arc::clone(&slots), || async {
            Instant::now()
        }));
        let started = healthy.await.unwrap().unwrap();
        assert_eq!(started.duration_since(begin), SLOT_HOLD);
    }
}
