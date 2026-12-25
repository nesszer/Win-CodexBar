//! Queue behavior of `run_with_slot` on a paused clock. These tests live here because
//! this crate already enables tokio's `test-util`.

use std::future::pending;
use std::sync::Arc;
use std::time::Duration;

use codexbar::refresh_slots::{SLOT_HOLD, run_with_slot};
use tokio::sync::Semaphore;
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
