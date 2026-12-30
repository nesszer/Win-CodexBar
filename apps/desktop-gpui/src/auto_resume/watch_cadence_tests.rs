//! Watcher fetch cadence: which of the watcher's wakes fetch under each power mode.

use super::*;

/// A wake at `at`, with the watcher interval it returned (None when unarmed).
type Wake = (Duration, Option<Duration>);

/// The fetch times the watch loop produces for these wakes.
fn fetch_times(wakes: &[Wake]) -> Vec<Duration> {
    let mut last: Option<Duration> = None;
    let mut fetched = Vec::new();
    for &(at, interval) in wakes {
        match interval {
            None => last = None,
            Some(interval) => {
                if watcher_fetch_is_due(last.map(|l| at - l), interval) {
                    fetched.push(at);
                    last = Some(at);
                }
            }
        }
    }
    fetched
}

/// The fetches the loop made before the interval rule: one per armed wake.
fn fetches_before_the_rule(wakes: &[Wake]) -> usize {
    wakes
        .iter()
        .filter(|(_, interval)| interval.is_some())
        .count()
}

fn interval(low_power: bool) -> Option<Duration> {
    Some(automatic_interval(REFRESH_INTERVAL, low_power))
}

/// Wakes every 60 s for 24 hours, armed.
fn day_of_minute_wakes(low_power: bool) -> Vec<Wake> {
    (1..=1440u32)
        .map(|k| (REFRESH_INTERVAL * k, interval(low_power)))
        .collect()
}

#[test]
fn low_power_day_fetches_48_times_not_1440() {
    let wakes = day_of_minute_wakes(true);
    assert_eq!(wakes.len(), 1440);
    assert_eq!(wakes.last().unwrap().0, Duration::from_secs(24 * 60 * 60));
    assert_eq!(fetches_before_the_rule(&wakes), 1440);
    assert_eq!(fetch_times(&wakes).len(), 48);
}

#[test]
fn normal_power_day_still_fetches_every_wake() {
    let wakes = day_of_minute_wakes(false);
    assert_eq!(fetches_before_the_rule(&wakes), 1440);
    assert_eq!(fetch_times(&wakes).len(), 1440);
}

#[test]
fn timer_jitter_never_skips_a_normal_power_fetch() {
    let jitter = Duration::from_millis(15);
    let wakes: Vec<Wake> = (1..=1440u32)
        .map(|k| {
            let on_time = REFRESH_INTERVAL * k;
            let at = if k % 2 == 0 {
                on_time - jitter
            } else {
                on_time + jitter
            };
            (at, interval(false))
        })
        .collect();
    assert_eq!(fetch_times(&wakes).len(), 1440);
}

#[test]
fn timer_jitter_keeps_low_power_at_one_fetch_per_thirty_minutes() {
    let jitter = Duration::from_millis(15);
    let wakes: Vec<Wake> = (1..=1440u32)
        .map(|k| {
            let on_time = REFRESH_INTERVAL * k;
            let at = if k % 2 == 0 {
                on_time - jitter
            } else {
                on_time + jitter
            };
            (at, interval(true))
        })
        .collect();
    let fetched = fetch_times(&wakes);
    assert_eq!(fetched.len(), 48);
    assert!(
        fetched
            .windows(2)
            .all(|pair| pair[1] - pair[0] >= Duration::from_secs(1799))
    );
}

#[test]
fn low_power_is_due_at_thirty_minutes_not_before() {
    let low_power = automatic_interval(REFRESH_INTERVAL, true);
    assert!(!watcher_fetch_is_due(
        Some(Duration::from_secs(29 * 60)),
        low_power
    ));
    assert!(watcher_fetch_is_due(
        Some(Duration::from_secs(30 * 60)),
        low_power
    ));
}

#[test]
fn turning_low_power_off_fetches_at_the_first_normal_wake() {
    let low_power = interval(true);
    let normal = interval(false);
    let wakes: Vec<Wake> = vec![
        (Duration::from_secs(60), low_power),
        (Duration::from_secs(120), low_power),
        (Duration::from_secs(180), normal),
    ];
    assert_eq!(
        fetch_times(&wakes),
        vec![Duration::from_secs(60), Duration::from_secs(180)]
    );
}

#[test]
fn arming_fetches_at_the_first_armed_wake_again_after_an_unarmed_wake() {
    let low_power = interval(true);
    let wakes: Vec<Wake> = vec![
        (Duration::from_secs(60), None),
        (Duration::from_secs(120), None),
        (Duration::from_secs(180), low_power),
        (Duration::from_secs(240), None),
        (Duration::from_secs(300), low_power),
    ];
    assert_eq!(
        fetch_times(&wakes),
        vec![Duration::from_secs(180), Duration::from_secs(300)]
    );
}

#[test]
fn slow_rounds_at_normal_power_fetch_on_every_wake() {
    // Each round takes 20 s and the next wake comes 60 s after it ends,
    // so wakes are 80 s apart and every one is at least 60 s after the last start.
    let wakes: Vec<Wake> = (0..20u32)
        .map(|k| (Duration::from_secs(80 * u64::from(k)), interval(false)))
        .collect();
    let expected: Vec<Duration> = wakes.iter().map(|(at, _)| *at).collect();
    assert_eq!(fetch_times(&wakes), expected);
}
