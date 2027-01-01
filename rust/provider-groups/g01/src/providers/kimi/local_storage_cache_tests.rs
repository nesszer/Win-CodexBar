//! Cache behaviour of the Kimi Local Storage token scan, tested from outside through
//! `tokens_with_scans`. All data is synthetic and lives in temporary folders.

use super::*;
use crate::browser::leveldb::MAX_DIRECTORY_ENTRIES;
use std::path::Path;
use std::time::Duration;

const NOW: f64 = 1_800_000_000.0;
// Both tokens carry the payload {"exp":1800003600} and differ only in the signature.
const TOKEN_A: &str = "eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjE4MDAwMDM2MDB9.signaturA";
const TOKEN_B: &str = "eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjE4MDAwMDM2MDB9.signaturB";
const LOG_FILE: &str = "000003.log";

/// One LevelDB log record holding one batch: a put of `value`, or a delete when `value` is None.
fn record(origin: &str, sequence: u64, value: Option<&str>) -> Vec<u8> {
    let mut key = format!("_{origin}").into_bytes();
    key.push(0);
    key.push(1);
    key.extend_from_slice(ACCESS_TOKEN_KEY.as_bytes());

    let mut batch = sequence.to_le_bytes().to_vec();
    batch.extend_from_slice(&1u32.to_le_bytes());
    batch.push(u8::from(value.is_some()));
    batch.push(u8::try_from(key.len()).unwrap());
    batch.extend_from_slice(&key);
    if let Some(value) = value {
        let mut value_bytes = vec![1];
        value_bytes.extend_from_slice(value.as_bytes());
        batch.push(u8::try_from(value_bytes.len()).unwrap());
        batch.extend_from_slice(&value_bytes);
    }

    let mut out = vec![0, 0, 0, 0];
    out.extend_from_slice(&u16::try_from(batch.len()).unwrap().to_le_bytes());
    out.push(1);
    out.extend_from_slice(&batch);
    out
}

fn write_log(profile: &Path, records: &[Vec<u8>]) -> PathBuf {
    let dir = local_storage_dir(profile);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(LOG_FILE);
    std::fs::write(&path, records.concat()).unwrap();
    path
}

fn append(path: &Path, record: &[u8]) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes.extend_from_slice(record);
    std::fs::write(path, bytes).unwrap();
}

fn modified(path: &Path) -> SystemTime {
    std::fs::metadata(path).unwrap().modified().unwrap()
}

/// Scans kept for one readable profile: none where the file system records no creation times.
fn kept_scans(path: &Path) -> usize {
    usize::from(std::fs::metadata(path).unwrap().created().is_ok())
}

fn set_modified(path: &Path, time: SystemTime) {
    std::fs::OpenOptions::new()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(time)
        .unwrap();
}

fn profile_with_token(origin: &str, token: &str) -> tempfile::TempDir {
    let profile = tempfile::tempdir().unwrap();
    write_log(profile.path(), &[record(origin, 1, Some(token))]);
    profile
}

#[test]
fn unchanged_file_is_not_read_again() {
    let origin = KimiRegion::International.web_base_url();
    let profile = tempfile::tempdir().unwrap();
    let profiles = [profile.path().to_path_buf()];
    let path = write_log(profile.path(), &[record(origin, 1, Some(TOKEN_A))]);
    let original = modified(&path);
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );

    assert_eq!(locked(&scans).len(), kept_scans(&path));

    // Same length and same modified time: the file is not read again while its scan is kept.
    std::fs::write(&path, record(origin, 1, Some(TOKEN_B))).unwrap();
    set_modified(&path, original);
    let expected = if locked(&scans).is_empty() {
        TOKEN_B
    } else {
        TOKEN_A
    };
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![expected]
    );

    set_modified(&path, original + Duration::from_secs(60));
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_B]
    );
}

#[test]
fn reused_scan_drops_tokens_that_have_expired() {
    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, TOKEN_A);
    let profiles = [profile.path().to_path_buf()];
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );
    assert!(tokens_with_scans(&scans, &profiles, origin, NOW + 3600.0).is_empty());
    assert!(locked(&scans).values().all(|scan| scan.tokens.is_empty()));
}

#[test]
fn expired_tokens_leave_scans_of_directories_outside_the_lookup() {
    let origin = KimiRegion::International.web_base_url();
    let profile = tempfile::tempdir().unwrap();
    let dir = local_storage_dir(profile.path());
    std::fs::create_dir_all(&dir).unwrap();
    let scans = Scans::default();
    locked(&scans).insert(
        dir.clone(),
        Arc::new(Scan {
            origin: origin.to_string(),
            files: Vec::new(),
            tokens: vec![
                AccessToken {
                    value: TOKEN_A.to_string(),
                    expires_unix: NOW,
                },
                AccessToken {
                    value: TOKEN_B.to_string(),
                    expires_unix: NOW + 3600.0,
                },
            ],
            scanned_bytes: 0,
        }),
    );

    assert!(tokens_with_scans(&scans, &[], origin, NOW).is_empty());
    let kept = locked(&scans);
    let scan = kept.get(&dir).expect("kept scan remains");
    let values: Vec<&str> = scan
        .tokens
        .iter()
        .map(|token| token.value.as_str())
        .collect();
    assert_eq!(values, vec![TOKEN_B]);
}

#[test]
fn a_lookup_with_a_shorter_profile_list_keeps_other_existing_scans() {
    let origin = KimiRegion::International.web_base_url();
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let removed = tempfile::tempdir().unwrap();
    let first_dir = local_storage_dir(first.path());
    let second_dir = local_storage_dir(second.path());
    let removed_dir = local_storage_dir(removed.path());
    for dir in [&first_dir, &second_dir, &removed_dir] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::remove_dir_all(&removed_dir).unwrap();
    let scans = Scans::default();
    for (dir, token) in [
        (&first_dir, TOKEN_A),
        (&second_dir, TOKEN_B),
        (&removed_dir, TOKEN_A),
    ] {
        locked(&scans).insert(
            dir.clone(),
            Arc::new(Scan {
                origin: origin.to_string(),
                files: Vec::new(),
                tokens: vec![AccessToken {
                    value: token.to_string(),
                    expires_unix: NOW + 3600.0,
                }],
                scanned_bytes: 0,
            }),
        );
    }

    assert_eq!(
        tokens_with_scans(&scans, &[first.path().to_path_buf()], origin, NOW),
        vec![TOKEN_A]
    );
    let kept = locked(&scans);
    assert!(kept.contains_key(&first_dir));
    assert!(kept.contains_key(&second_dir));
    assert!(!kept.contains_key(&removed_dir));
}

#[test]
fn sign_out_after_a_scan_returns_no_old_token() {
    let origin = KimiRegion::International.web_base_url();
    let profile = tempfile::tempdir().unwrap();
    let profiles = [profile.path().to_path_buf()];
    let path = write_log(profile.path(), &[record(origin, 1, Some(TOKEN_A))]);
    let original = modified(&path);
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );

    // The delete record changes the length, so the file is read again even with the old time.
    append(&path, &record(origin, 2, None));
    set_modified(&path, original);
    assert!(tokens_with_scans(&scans, &profiles, origin, NOW).is_empty());
}

#[test]
fn replaced_token_is_the_only_one_returned() {
    let origin = KimiRegion::International.web_base_url();
    let profile = tempfile::tempdir().unwrap();
    let profiles = [profile.path().to_path_buf()];
    let path = write_log(profile.path(), &[record(origin, 1, Some(TOKEN_A))]);
    let original = modified(&path);
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );

    append(&path, &record(origin, 2, Some(TOKEN_B)));
    set_modified(&path, original + Duration::from_secs(60));
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_B]
    );
}

#[test]
fn region_switch_never_returns_the_other_regions_token() {
    let international = KimiRegion::International.web_base_url();
    let china = KimiRegion::China.web_base_url();
    let profile = profile_with_token(international, TOKEN_A);
    let profiles = [profile.path().to_path_buf()];
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, international, NOW),
        vec![TOKEN_A]
    );
    assert!(tokens_with_scans(&scans, &profiles, china, NOW).is_empty());
    assert_eq!(
        tokens_with_scans(&scans, &profiles, international, NOW),
        vec![TOKEN_A]
    );
}

#[cfg(unix)]
#[test]
fn scan_with_an_uncheckable_file_is_not_remembered() {
    use std::os::unix::fs::symlink;

    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, TOKEN_A);
    let dir = local_storage_dir(profile.path());
    // A dangling table file makes this scan unreadable in part.
    symlink(dir.join("missing-target"), dir.join("000004.ldb")).unwrap();
    let profiles = [profile.path().to_path_buf()];
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );
    assert!(locked(&scans).is_empty());
}

#[cfg(unix)]
#[test]
fn partial_scan_is_not_remembered() {
    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, TOKEN_A);
    // A folder named like a table can be listed, but reading it as a file fails.
    let table = local_storage_dir(profile.path()).join("000004.ldb");
    std::fs::create_dir(&table).unwrap();
    std::fs::write(table.join("x"), b"x").unwrap();
    let profiles = [profile.path().to_path_buf()];
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );
    assert!(locked(&scans).is_empty());

    std::fs::remove_dir_all(&table).unwrap();
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );
    let log = local_storage_dir(profile.path()).join(LOG_FILE);
    assert_eq!(locked(&scans).len(), kept_scans(&log));
}

#[test]
fn too_many_directory_entries_stop_a_reused_scan() {
    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, TOKEN_A);
    let dir = local_storage_dir(profile.path());
    let scans = Scans::default();
    assert!(directory_tokens(&scans, &dir, origin, MAX_TOTAL_SCAN_BYTES).is_ok());

    // None of these is a database file, but the reader counts every entry.
    for index in 0..MAX_DIRECTORY_ENTRIES {
        std::fs::write(dir.join(format!("{index}.tmp")), b"").unwrap();
    }
    assert!(matches!(
        directory_tokens(&scans, &dir, origin, MAX_TOTAL_SCAN_BYTES),
        Err(LevelDbError::ResourceLimit)
    ));
    assert!(locked(&scans).is_empty());
}

#[test]
fn values_kimi_would_not_send_are_not_kept() {
    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, "not-a-token");
    let profiles = [profile.path().to_path_buf()];
    let scans = Scans::default();

    assert!(tokens_with_scans(&scans, &profiles, origin, NOW).is_empty());
    let log = local_storage_dir(profile.path()).join(LOG_FILE);
    assert_eq!(locked(&scans).len(), kept_scans(&log));
    assert!(locked(&scans).values().all(|scan| scan.tokens.is_empty()));

    // At the size limit a token is kept; one byte more and it is not.
    for (length, kept) in [(MAX_JWT_BYTES, 1), (MAX_JWT_BYTES + 1, 0)] {
        let value = format!("{TOKEN_A}{}", "a".repeat(length - TOKEN_A.len()));
        let entry = LocalStorageEntry {
            key: ACCESS_TOKEN_KEY.into(),
            value,
        };
        assert_eq!(access_tokens(&[entry]).len(), kept);
    }
}

#[cfg(windows)]
#[test]
fn file_that_can_no_longer_be_opened_returns_no_old_token() {
    use std::os::windows::fs::OpenOptionsExt;

    let origin = KimiRegion::International.web_base_url();
    let profile = tempfile::tempdir().unwrap();
    let profiles = [profile.path().to_path_buf()];
    let path = write_log(profile.path(), &[record(origin, 1, Some(TOKEN_A))]);
    let scans = Scans::default();
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );

    let locked = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    assert!(tokens_with_scans(&scans, &profiles, origin, NOW).is_empty());
    drop(locked);
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );
}

#[test]
fn byte_budget_applies_to_new_and_reused_scans() {
    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, TOKEN_A);
    let dir = local_storage_dir(profile.path());
    let scans = Scans::default();

    assert!(matches!(
        directory_tokens(&scans, &dir, origin, 1),
        Err(LevelDbError::ResourceLimit)
    ));
    assert!(locked(&scans).is_empty());

    let (_, bytes) = directory_tokens(&scans, &dir, origin, MAX_TOTAL_SCAN_BYTES).unwrap();
    assert_eq!(locked(&scans).len(), kept_scans(&dir.join(LOG_FILE)));
    assert!(matches!(
        directory_tokens(&scans, &dir, origin, bytes - 1),
        Err(LevelDbError::ResourceLimit)
    ));
    assert!(directory_tokens(&scans, &dir, origin, bytes).is_ok());
}

#[test]
fn removed_profile_returns_no_token_and_forgets_its_scan() {
    let origin = KimiRegion::International.web_base_url();
    let profile = profile_with_token(origin, TOKEN_A);
    let profiles = [profile.path().to_path_buf()];
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_A]
    );

    std::fs::remove_dir_all(local_storage_dir(profile.path())).unwrap();
    assert!(tokens_with_scans(&scans, &profiles, origin, NOW).is_empty());
    assert!(locked(&scans).is_empty());
}

#[test]
fn tokens_keep_profile_order_and_drop_duplicates() {
    let origin = KimiRegion::International.web_base_url();
    let first = profile_with_token(origin, TOKEN_B);
    let second = profile_with_token(origin, TOKEN_A);
    let third = profile_with_token(origin, TOKEN_B);
    let profiles = [
        first.path().to_path_buf(),
        second.path().to_path_buf(),
        third.path().to_path_buf(),
    ];
    let scans = Scans::default();

    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_B, TOKEN_A]
    );
    assert_eq!(
        tokens_with_scans(&scans, &profiles, origin, NOW),
        vec![TOKEN_B, TOKEN_A]
    );
}

/// A pipe holds the first lookup inside its first directory until the test lets go.
#[cfg(unix)]
#[test]
fn overlapping_lookups_keep_each_others_scans() {
    let origin = KimiRegion::International.web_base_url();
    let slow = tempfile::tempdir().unwrap();
    let slow_dir = local_storage_dir(slow.path());
    std::fs::create_dir_all(&slow_dir).unwrap();
    let pipe = slow_dir.join(LOG_FILE);
    let made = std::process::Command::new("mkfifo")
        .arg(&pipe)
        .status()
        .unwrap();
    assert!(made.success());
    let earlier = profile_with_token(origin, TOKEN_A);
    let other = profile_with_token(origin, TOKEN_B);
    let earlier_dir = local_storage_dir(earlier.path());
    let other_dir = local_storage_dir(other.path());
    let profiles = [slow.path().to_path_buf(), earlier.path().to_path_buf()];
    let scans = Scans::default();
    directory_tokens(&scans, &earlier_dir, origin, MAX_TOTAL_SCAN_BYTES).unwrap();
    if locked(&scans).is_empty() {
        return; // No creation times here, so no scan is ever kept.
    }

    std::thread::scope(|scope| {
        let lookup = scope.spawn(|| tokens_with_scans(&scans, &profiles, origin, NOW));
        // Returns once the lookup has the pipe open for reading.
        let writer = std::fs::OpenOptions::new().write(true).open(&pipe).unwrap();
        assert!(locked(&scans).contains_key(&earlier_dir));
        directory_tokens(&scans, &other_dir, origin, MAX_TOTAL_SCAN_BYTES).unwrap();
        drop(writer);
        assert_eq!(lookup.join().unwrap(), vec![TOKEN_A]);
    });

    let kept = locked(&scans);
    assert!(kept.contains_key(&earlier_dir));
    assert!(kept.contains_key(&other_dir));
}
