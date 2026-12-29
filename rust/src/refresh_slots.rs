//! Concurrency slots for provider refreshes.
//!
//! A refresh holds a slot while it fetches. A provider that hangs keeps its slot
//! until its own timeout, so the rest of the queue waits behind it. `run_with_slot`
//! gives the slot back once an `AfterHold` fetch has run for `SLOT_HOLD`; the fetch keeps
//! running to its own timeout. A `Never` fetch keeps its slot until it finishes, because
//! it starts a child process that keeps running after the hold.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{AcquireError, Semaphore};

/// How long a fetch may hold its slot before the slot passes to the next provider.
/// Fetches that finish sooner never see any difference.
pub const SLOT_HOLD: Duration = Duration::from_secs(3);

/// When a fetch gives its slot back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotRelease {
    /// Release the slot after `SLOT_HOLD` even if the fetch is still running.
    AfterHold,
    /// Keep the slot until the fetch finishes. Used by providers that start a CLI child.
    Never,
}

/// Runs `fetch` under one permit from `slots`. With `AfterHold`, the permit is released
/// when the fetch finishes or has run for `SLOT_HOLD`, whichever comes first. With
/// `Never`, it is released only when the fetch finishes. Dropping the returned future
/// releases the permit.
pub async fn run_with_slot<F, Fut>(
    slots: Arc<Semaphore>,
    release: SlotRelease,
    fetch: F,
) -> Result<Fut::Output, AcquireError>
where
    F: FnOnce() -> Fut,
    Fut: Future,
{
    let permit = slots.acquire_owned().await?;
    let fut = fetch();
    tokio::pin!(fut);
    match release {
        SlotRelease::Never => Ok(fut.await),
        SlotRelease::AfterHold => {
            tokio::select! {
                output = &mut fut => Ok(output),
                () = tokio::time::sleep(SLOT_HOLD) => {
                    drop(permit);
                    Ok(fut.await)
                }
            }
        }
    }
}
