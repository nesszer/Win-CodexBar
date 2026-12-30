//! Queue behavior of `run_with_slot` on a paused clock. These tests live here because
//! this crate already enables tokio's `test-util`.

use std::future::pending;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use codexbar::refresh_slots::{SLOT_HOLD, SlotRelease, run_with_slot};
use tokio::sync::Semaphore;
use tokio::time::Instant;

#[tokio::test(start_paused = true)]
async fn fetch_under_the_hold_keeps_the_slot() {
    let slots = Arc::new(Semaphore::new(1));
    let begin = Instant::now();
    let first = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || tokio::time::sleep(Duration::from_secs(2)),
    ));
    let second = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || async { Instant::now() },
    ));
    first.await.unwrap().unwrap();
    let second_started = second.await.unwrap().unwrap();
    assert_eq!(second_started.duration_since(begin), Duration::from_secs(2));
}

#[tokio::test(start_paused = true)]
async fn fetch_past_the_hold_releases_the_slot_and_still_returns() {
    let slots = Arc::new(Semaphore::new(1));
    let begin = Instant::now();
    let first = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || async {
            tokio::time::sleep(Duration::from_secs(10)).await;
            Instant::now()
        },
    ));
    let second = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || async { Instant::now() },
    ));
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
    let hung = run_with_slot(Arc::clone(&slots), SlotRelease::AfterHold, || async {
        tokio::time::timeout(Duration::from_secs(35), pending::<()>()).await
    });
    let outcome = tokio::spawn(hung);
    let second = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || async { Instant::now() },
    ));
    let second_started = second.await.unwrap().unwrap();
    assert_eq!(second_started.duration_since(begin), SLOT_HOLD);
    assert!(outcome.await.unwrap().unwrap().is_err());
    assert_eq!(begin.elapsed(), Duration::from_secs(35));
}

#[tokio::test(start_paused = true)]
async fn aborting_the_holder_releases_the_slot() {
    let slots = Arc::new(Semaphore::new(1));
    let begin = Instant::now();
    let holder = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        pending::<()>,
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    holder.abort();
    let started = run_with_slot(Arc::clone(&slots), SlotRelease::AfterHold, || async {
        Instant::now()
    })
    .await
    .unwrap();
    assert_eq!(started.duration_since(begin), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn panicking_fetch_releases_the_slot() {
    let slots = Arc::new(Semaphore::new(1));
    let begin = Instant::now();
    let holder = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || async {
            tokio::time::sleep(Duration::from_secs(1)).await;
            panic!("provider fetch panicked");
        },
    ));
    assert!(holder.await.unwrap_err().is_panic());
    let started = run_with_slot(Arc::clone(&slots), SlotRelease::AfterHold, || async {
        Instant::now()
    })
    .await
    .unwrap();
    assert_eq!(started.duration_since(begin), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn healthy_provider_behind_hung_ones_starts_at_the_hold() {
    let slots = Arc::new(Semaphore::new(8));
    let begin = Instant::now();
    for _ in 0..8 {
        tokio::spawn(run_with_slot(
            Arc::clone(&slots),
            SlotRelease::AfterHold,
            pending::<()>,
        ));
    }
    let healthy = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::AfterHold,
        || async { Instant::now() },
    ));
    let started = healthy.await.unwrap().unwrap();
    assert_eq!(started.duration_since(begin), SLOT_HOLD);
}

async fn peak_running_fetches(release: SlotRelease) -> usize {
    let slots = Arc::new(Semaphore::new(8));
    let running = Arc::new(AtomicUsize::new(0));
    let peak = Arc::new(AtomicUsize::new(0));
    let mut holders = Vec::new();
    for _ in 0..20 {
        let running = Arc::clone(&running);
        let peak = Arc::clone(&peak);
        holders.push(tokio::spawn(run_with_slot(
            Arc::clone(&slots),
            release,
            move || async move {
                let now = running.fetch_add(1, Ordering::SeqCst) + 1;
                peak.fetch_max(now, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_secs(10)).await;
                running.fetch_sub(1, Ordering::SeqCst);
            },
        )));
    }
    for holder in holders {
        holder.await.unwrap().unwrap();
    }
    peak.load(Ordering::SeqCst)
}

#[tokio::test(start_paused = true)]
async fn never_release_caps_running_fetches_at_the_slot_count() {
    assert_eq!(peak_running_fetches(SlotRelease::Never).await, 8);
    assert!(peak_running_fetches(SlotRelease::AfterHold).await > 8);
}

#[tokio::test(start_paused = true)]
async fn dropped_never_fetch_frees_its_slot() {
    let slots = Arc::new(Semaphore::new(1));
    let begin = Instant::now();
    let holder = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::Never,
        pending::<()>,
    ));
    tokio::time::sleep(Duration::from_secs(1)).await;
    holder.abort();
    let started = run_with_slot(Arc::clone(&slots), SlotRelease::Never, || async {
        Instant::now()
    })
    .await
    .unwrap();
    assert_eq!(started.duration_since(begin), Duration::from_secs(1));
}

#[tokio::test(start_paused = true)]
async fn hung_never_fetch_does_not_delay_a_healthy_one_with_a_spare_slot() {
    let slots = Arc::new(Semaphore::new(2));
    let begin = Instant::now();
    tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::Never,
        pending::<()>,
    ));
    let healthy = tokio::spawn(run_with_slot(
        Arc::clone(&slots),
        SlotRelease::Never,
        || async { Instant::now() },
    ));
    let started = healthy.await.unwrap().unwrap();
    assert_eq!(started.duration_since(begin), Duration::ZERO);
}
