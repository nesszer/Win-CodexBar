use std::num::NonZeroUsize;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, SystemTime};

use super::claude_transcript_cache::cached_transcript;
use super::is_cancelled;

const MAX_WORKERS: usize = 8;
const WAIT_SLICE: Duration = Duration::from_millis(10);

/// Read-ahead threads for the Claude transcript scan. One core stays free on
/// machines with more than two cores; a single core runs the serial path.
pub(super) fn worker_count() -> usize {
    let cores = thread::available_parallelism().map_or(1, NonZeroUsize::get);
    if cores <= 2 {
        cores
    } else {
        (cores - 1).min(MAX_WORKERS)
    }
}

#[derive(Default)]
struct Cursor {
    next: usize,
    consumed: usize,
    stopped: bool,
}

#[derive(Default)]
struct ReadAhead {
    cursor: Mutex<Cursor>,
    moved: Condvar,
}

impl ReadAhead {
    fn lock(&self) -> MutexGuard<'_, Cursor> {
        self.cursor.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Stops the read-ahead workers when the replay ends, including by panic.
struct StopOnDrop<'a>(&'a ReadAhead);

impl Drop for StopOnDrop<'_> {
    fn drop(&mut self) {
        self.0.lock().stopped = true;
        self.0.moved.notify_all();
    }
}

/// Parses one file into its transcript cache entry. Errors are left for the
/// replay to report, so a file fails the same way it does in the serial scan.
fn warm(path: &Path, cancel: Option<&AtomicBool>) {
    catch_unwind(AssertUnwindSafe(|| {
        let transcript = cached_transcript(path);
        let mut transcript = transcript.lock().unwrap_or_else(PoisonError::into_inner);
        transcript.refresh(path, SystemTime::now(), cancel).ok();
    }))
    .ok();
}

fn read_ahead_worker(
    paths: &[PathBuf],
    shared: &ReadAhead,
    window: usize,
    cancel: Option<&AtomicBool>,
) {
    loop {
        let index = {
            let mut cursor = shared.lock();
            loop {
                if cursor.stopped || is_cancelled(cancel) || cursor.next >= paths.len() {
                    return;
                }
                if cursor.next < cursor.consumed + window {
                    break;
                }
                cursor = shared
                    .moved
                    .wait_timeout(cursor, WAIT_SLICE)
                    .unwrap_or_else(PoisonError::into_inner)
                    .0;
            }
            let index = cursor.next;
            cursor.next += 1;
            index
        };
        warm(&paths[index], cancel);
    }
}

/// Calls `replay` for each path in order on the calling thread. With more than
/// one worker, other threads parse upcoming files into the transcript cache
/// while at most `2 * workers` files sit ahead of the replay.
pub(super) fn replay_in_order(
    paths: &[PathBuf],
    workers: usize,
    cancel: Option<&AtomicBool>,
    mut replay: impl FnMut(&Path),
) {
    if workers <= 1 || paths.len() < 2 {
        for path in paths {
            if is_cancelled(cancel) {
                break;
            }
            replay(path);
        }
        return;
    }
    let shared = ReadAhead::default();
    let window = 2 * workers;
    thread::scope(|scope| {
        let _stop = StopOnDrop(&shared);
        for _ in 0..workers {
            // A thread that fails to start only means less read-ahead.
            thread::Builder::new()
                .spawn_scoped(scope, || read_ahead_worker(paths, &shared, window, cancel))
                .ok();
        }
        for (index, path) in paths.iter().enumerate() {
            if is_cancelled(cancel) {
                break;
            }
            replay(path);
            shared.lock().consumed = index + 1;
            shared.moved.notify_all();
        }
    });
}
