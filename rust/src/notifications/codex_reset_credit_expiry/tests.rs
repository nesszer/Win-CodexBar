use super::*;
use crate::secure_file;

const EXPIRY: i64 = 1_900_000_000;
const DAY: i64 = 86_400;

fn at(seconds: i64) -> DateTime<Utc> {
    DateTime::<Utc>::from_timestamp(seconds, 0).expect("valid timestamp")
}

fn credit(id: &str, expires_at: i64) -> ObservedResetCredit {
    ObservedResetCredit {
        id: Some(id.to_string()),
        expires_at: Some(at(expires_at)),
    }
}

/// A store read from disk on every call, as after a restart.
fn store_in(dir: &tempfile::TempDir) -> ResetCreditReceiptStore {
    ResetCreditReceiptStore::new(Some(dir.path().to_path_buf()))
}

/// Decides and commits the receipts, as `observe_reset_credits` does after a
/// shown toast. Returns the notice, or `None` when nothing is due.
fn decide_and_commit(
    credits: &[ObservedResetCredit],
    now: DateTime<Utc>,
    enabled: bool,
    dir: &tempfile::TempDir,
) -> Option<ResetCreditNotice> {
    let mut store = store_in(dir);
    let decision = decide_reset_credit_notice(credits, now, enabled, &mut store)?;
    store.commit(&decision.receipts);
    Some(decision.notice)
}

fn store_file(dir: &tempfile::TempDir) -> PathBuf {
    dir.path().join(STORE_RELATIVE_PATH)
}

/// Upstream's countdown schedule, with the setting on from the first sighting.
///
/// Upstream reaches [summary, countdown, countdown] because its summary runs with
/// countdowns off. Here the first-sighting summary also consumes the one-day stage,
/// so the 86300 s and 43200 s calls stay silent and only the one-hour reminder posts.
#[test]
fn countdown_schedule_posts_summary_then_one_hour_reminder() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("synthetic-credit", EXPIRY)];
    let mut posts = Vec::new();
    for remaining in [86_400, 86_300, 43_200, 3_600, 3_599, 1_800, 600, 0, -1] {
        let notice = decide_and_commit(&credits, at(EXPIRY - remaining), true, &dir);
        if let Some(notice) = notice {
            posts.push((remaining, notice));
        }
    }
    let kinds: Vec<(i64, ResetCreditNoticeKind)> = posts
        .iter()
        .map(|(remaining, notice)| (*remaining, notice.kind))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (86_400, ResetCreditNoticeKind::Summary),
            (3_600, ResetCreditNoticeKind::Reminder),
        ]
    );
    assert_eq!(posts[1].1.expirations, vec![at(EXPIRY)]);
}

#[test]
fn late_first_sighting_posts_one_notice_and_consumes_earlier_stages() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("late", EXPIRY)];
    let mut posts = 0;
    for remaining in [1_800, 1_700, 7_200, 1_600] {
        let notice = decide_and_commit(&credits, at(EXPIRY - remaining), true, &dir);
        posts += usize::from(notice.is_some());
    }
    assert_eq!(posts, 1);
}

#[test]
fn setting_off_writes_nothing_and_on_posts_once_at_the_same_time() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("opt-in", EXPIRY)];
    let now = at(EXPIRY - 3_600);
    assert!(decide_reset_credit_notice(&credits, now, false, &mut store_in(&dir)).is_none());
    assert!(!store_file(&dir).exists());

    let mut posts = 0;
    for _ in 0..2 {
        let notice = decide_and_commit(&credits, now, true, &dir);
        posts += usize::from(notice.is_some());
    }
    assert_eq!(posts, 1);
}

/// Several credits on first sighting: one summary, no burst of per-credit reminders.
#[test]
fn first_run_with_several_credits_posts_one_summary_not_a_burst() {
    let dir = tempfile::tempdir().unwrap();
    let now = 1_800_000_000;
    let (far, mid, soon) = (now + 70 * 3_600, now + 20 * 3_600, now + 1_800);
    let credits = [
        credit("far-70h", far),
        credit("mid-20h", mid),
        credit("soon-30m", soon),
    ];

    let notice = decide_and_commit(&credits, at(now), true, &dir).expect("one summary");
    assert_eq!(notice.kind, ResetCreditNoticeKind::Summary);
    assert_eq!(notice.expirations, vec![at(soon), at(mid), at(far)]);

    // Summary fingerprint over the window in soonest-first order, then the stage receipts:
    // 86400 for the 20 h credit, and 3600 and 86400 for the 30 min credit.
    let expected = [
        receipt(
            &[
                ("soon-30m", at(soon)),
                ("mid-20h", at(mid)),
                ("far-70h", at(far)),
            ],
            None,
        ),
        receipt(&[("mid-20h", at(mid))], Some(DAY)),
        receipt(&[("soon-30m", at(soon))], Some(3_600)),
        receipt(&[("soon-30m", at(soon))], Some(DAY)),
    ];
    let mut store = store_in(&dir);
    store.ensure_loaded();
    assert_eq!(store.receipts.len(), expected.len());
    for expected_receipt in &expected {
        assert!(store.receipts.contains(expected_receipt));
    }

    // The same moment again posts nothing.
    assert!(decide_and_commit(&credits, at(now), true, &dir).is_none());

    // The 30 min and 20 h credits have expired, so the live set is new. This matches
    // upstream: once one of two credits expires, the remaining set is new, so a Summary
    // posts again. That summary also consumes the 70 h credit's one-day stage, so no
    // separate Reminder follows.
    let later = at(now + 47 * 3_600);
    let summary = decide_and_commit(&credits, later, true, &dir)
        .expect("summary for the remaining 70 h credit");
    assert_eq!(summary.kind, ResetCreditNoticeKind::Summary);
    assert_eq!(summary.expirations, vec![at(far)]);
    assert!(decide_and_commit(&credits, later, true, &dir).is_none());
}

/// A single credit: the summary comes first, then its one-day reminder when it reaches 23 h.
#[test]
fn single_credit_reminder_follows_its_summary() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("solo", EXPIRY)];
    // 70 h before expiry is inside the three-day window and above the reminder stages.
    let summary =
        decide_and_commit(&credits, at(EXPIRY - 70 * 3_600), true, &dir).expect("summary");
    assert_eq!(summary.kind, ResetCreditNoticeKind::Summary);

    // Same live set, so no second summary. The one-day stage is new.
    let reminder =
        decide_and_commit(&credits, at(EXPIRY - DAY), true, &dir).expect("one-day reminder");
    assert_eq!(reminder.kind, ResetCreditNoticeKind::Reminder);
    assert_eq!(reminder.expirations, vec![at(EXPIRY)]);
}

#[test]
fn credits_without_id_expired_undated_or_ending_now_stay_silent() {
    let dir = tempfile::tempdir().unwrap();
    let now = at(EXPIRY - 3_600);
    let no_id = ObservedResetCredit {
        id: None,
        expires_at: Some(at(EXPIRY)),
    };
    let undated = ObservedResetCredit {
        id: Some("undated".to_string()),
        expires_at: None,
    };
    let expired = credit("expired", EXPIRY - 7_200);
    let ends_now = credit("ends-now", EXPIRY - 3_600);
    let silent = [no_id.clone(), undated, expired, ends_now];
    assert!(decide_reset_credit_notice(&silent, now, true, &mut store_in(&dir)).is_none());
    assert!(!store_file(&dir).exists());

    // An id-less credit beside a real one is ignored, and the real one is listed alone.
    let mixed = [no_id, credit("real", EXPIRY)];
    let notice = decide_and_commit(&mixed, now, true, &dir).expect("summary for the real credit");
    assert_eq!(notice.expirations, vec![at(EXPIRY)]);
}

#[test]
fn stored_receipts_are_hashes_and_never_hold_a_raw_credit_id() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("private-credit-id-42", EXPIRY)];
    decide_and_commit(&credits, at(EXPIRY - DAY), true, &dir).expect("summary");
    decide_and_commit(&credits, at(EXPIRY - 3_600), true, &dir).expect("reminder");

    // The file is DPAPI-wrapped on Windows, so check the decrypted payload.
    let contents = secure_file::read_string(&store_file(&dir)).unwrap();
    assert!(!contents.contains("private-credit-id-42"));
    let mut store = store_in(&dir);
    store.ensure_loaded();
    // Summary, the one-day stage (from the summary), and the one-hour reminder.
    assert_eq!(store.receipts.len(), 3);
    for receipt in &store.receipts {
        assert_eq!(receipt.len(), 64);
        assert!(
            receipt
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        );
    }
}

#[test]
fn receipts_survive_a_reload_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("reload", EXPIRY)];
    let now = at(EXPIRY - DAY);
    assert!(decide_and_commit(&credits, now, true, &dir).is_some());
    assert!(store_file(&dir).exists());

    // A new store reads the file back, so the same moment is silent.
    assert!(decide_and_commit(&credits, now, true, &dir).is_none());
    let file: serde_json::Value =
        serde_json::from_str(&secure_file::read_string(&store_file(&dir)).unwrap()).unwrap();
    assert_eq!(file["version"], STORE_VERSION);
    // Summary and the one-day stage.
    assert_eq!(file["receipts"].as_array().unwrap().len(), 2);
}

/// Deciding alone records nothing: the notice stays due until the caller
/// commits the receipts after showing the toast.
#[test]
fn decide_without_commit_writes_nothing_and_stays_due() {
    let dir = tempfile::tempdir().unwrap();
    let credits = [credit("pending", EXPIRY)];
    let now = at(EXPIRY - DAY);

    let decision =
        decide_reset_credit_notice(&credits, now, true, &mut store_in(&dir)).expect("summary");
    assert_eq!(decision.notice.kind, ResetCreditNoticeKind::Summary);
    assert!(!decision.receipts.is_empty());
    assert!(!store_file(&dir).exists());
    assert!(decide_reset_credit_notice(&credits, now, true, &mut store_in(&dir)).is_some());
}

#[test]
fn receipt_cap_drops_the_oldest_first() {
    let mut store = ResetCreditReceiptStore::new(None);
    for index in 0..MAX_RECEIPTS + 3 {
        store.insert(format!("{index:064x}"));
    }
    assert_eq!(store.receipts.len(), MAX_RECEIPTS);
    assert_eq!(store.receipts.first(), Some(&format!("{:064x}", 3)));
    assert_eq!(
        store.receipts.last(),
        Some(&format!("{:064x}", MAX_RECEIPTS + 2))
    );
}

use crate::core::ResetCreditsObservation;
use crate::notifications::NotificationManager;

fn settings_with_clock_style(relative: bool) -> Settings {
    Settings {
        reset_time_relative: relative,
        ..Default::default()
    }
}

fn two_credit_notice(now: DateTime<Utc>) -> ResetCreditNotice {
    ResetCreditNotice {
        kind: ResetCreditNoticeKind::Summary,
        expirations: vec![now + Duration::minutes(150), now + Duration::hours(26)],
    }
}

#[test]
fn reset_credit_copy_titles_the_provider_and_lists_credits_soonest_first() {
    let now = at(EXPIRY - DAY);
    let (title, body) = reset_credit_notice_copy(
        &settings_with_clock_style(true),
        ProviderId::Codex,
        &two_credit_notice(now),
        now,
    );
    assert_eq!(title, "Codex limit reset credits");
    assert_eq!(body, "1. Expires in 2h 30m\n2. Expires in 1d 2h");
}

#[test]
fn reset_credit_copy_uses_local_clock_time_when_countdowns_are_off() {
    let now = at(EXPIRY - DAY);
    let notice = two_credit_notice(now);
    let (title, body) = reset_credit_notice_copy(
        &settings_with_clock_style(false),
        ProviderId::Codex,
        &notice,
        now,
    );
    let clock = |time: DateTime<Utc>| {
        time.with_timezone(&Local)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    };
    assert_eq!(title, "Codex limit reset credits");
    assert_eq!(
        body,
        format!(
            "1. Expires {}\n2. Expires {}",
            clock(notice.expirations[0]),
            clock(notice.expirations[1])
        )
    );
}

fn two_hour_observation(now: DateTime<Utc>) -> ResetCreditsObservation {
    ResetCreditsObservation {
        available_count: 1,
        next_expires_at: None,
        credits: vec![ObservedResetCredit {
            id: Some("credit-a".to_string()),
            expires_at: Some(now + Duration::hours(2)),
        }],
    }
}

#[test]
fn observe_reset_credits_toasts_each_due_notice_once() {
    let dir = tempfile::tempdir().unwrap();
    let mut manager = NotificationManager::with_config_root(dir.path());
    let observation = two_hour_observation(Utc::now());
    let settings = Settings::default();

    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);
    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);

    let toasts = manager.toasts.borrow();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
    assert!(
        toasts[0].starts_with("Codex limit reset credits: 1. Expires in "),
        "{}",
        toasts[0]
    );
}

#[test]
fn observe_reset_credits_is_silent_when_the_toggle_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut manager = NotificationManager::with_config_root(dir.path());
    let settings = Settings {
        codex_reset_credit_expiry_notifications_enabled: false,
        ..Default::default()
    };

    manager.observe_reset_credits(
        ProviderId::Codex,
        &two_hour_observation(Utc::now()),
        &settings,
    );

    assert!(manager.toasts.borrow().is_empty());
}

#[test]
fn observe_reset_credits_is_muted_while_show_notifications_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let mut manager = NotificationManager::with_config_root(dir.path());
    let observation = two_hour_observation(Utc::now());
    let muted = Settings {
        show_notifications: false,
        ..Default::default()
    };

    manager.observe_reset_credits(ProviderId::Codex, &observation, &muted);
    manager.observe_reset_credits(ProviderId::Codex, &observation, &muted);

    assert!(manager.toasts.borrow().is_empty());
    assert!(!store_file(&dir).exists());

    // Unmuting later posts the still-due notice once.
    let settings = Settings::default();
    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);
    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);

    let toasts = manager.toasts.borrow();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
}

#[test]
fn observe_reset_credits_retries_a_rejected_toast() {
    let dir = tempfile::tempdir().unwrap();
    let mut manager = NotificationManager::with_config_root(dir.path());
    let observation = two_hour_observation(Utc::now());
    let settings = Settings::default();

    manager.toast_failures.set(1);
    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);
    assert!(manager.toasts.borrow().is_empty());
    assert!(!store_file(&dir).exists());

    // The rejected notice stays due, and a shown one is not repeated.
    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);
    manager.observe_reset_credits(ProviderId::Codex, &observation, &settings);

    let toasts = manager.toasts.borrow();
    assert_eq!(toasts.len(), 1, "{toasts:?}");
}
