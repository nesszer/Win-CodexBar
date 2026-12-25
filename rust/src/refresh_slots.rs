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
