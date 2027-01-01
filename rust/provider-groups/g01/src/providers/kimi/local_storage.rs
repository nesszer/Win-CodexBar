//! Kimi web access tokens from Chromium local storage (upstream #3923).
//!
//! Upstream `KimiCookieImporter.localStorageTokens(region:)` reads `access_token` from each
//! Chromium profile's `Local Storage/leveldb` for the selected region's web origin and keeps only
//! current three-segment ASCII JWTs. It never reads or refreshes refresh tokens, and it runs after
//! cookie discovery, so a manual credential or a cookie session always takes precedence.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use super::KimiRegion;
use crate::browser::detection::BrowserDetector;
use crate::browser::leveldb::local_storage::{
    LocalStorageEntry, local_storage_dir, read_local_storage_entries_with_budget,
};
use crate::browser::leveldb::{FileStamp, LevelDbError, MAX_TOTAL_SCAN_BYTES, files_unchanged};
use crate::codex_accounts::api::jwt_payload;

const ACCESS_TOKEN_KEY: &str = "access_token";
const MAX_PROFILE_DIRECTORIES: usize = 128;
const MAX_STORED_TOKEN_BYTES: usize = 32 * 1024;
const MAX_JWT_BYTES: usize = 16 * 1024;

/// Earlier scans by `Local Storage/leveldb` directory. Holds tokens, so it stays in memory and
/// is never logged. Never locked during a disk read, so a slow disk does not make another lookup
/// wait; each lookup changes only the directory it just read.
type Scans = Mutex<BTreeMap<PathBuf, Arc<Scan>>>;

static SCANS: Scans = Mutex::new(BTreeMap::new());

fn locked(scans: &Scans) -> MutexGuard<'_, BTreeMap<PathBuf, Arc<Scan>>> {
    scans.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Drop every kept scan, including the tokens it holds.
pub(super) fn clear_kept_scans() {
    locked(&SCANS).clear();
}

/// One complete scan of a directory, reused while its database files are unchanged.
#[derive(Clone)]
struct Scan {
    origin: String,
    files: Vec<FileStamp>,
    tokens: Vec<AccessToken>,
    scanned_bytes: u64,
}

/// A well-formed access token of at most `MAX_JWT_BYTES`. It may have expired: that is checked on
/// every use.
#[derive(Clone)]
struct AccessToken {
    value: String,
    expires_unix: f64,
}

/// Current Kimi web access tokens stored by Chromium browsers for `region`, in browser and
/// profile detection order, without duplicates.
pub(super) fn local_storage_tokens(region: KimiRegion) -> Vec<String> {
    let Ok(elapsed) = SystemTime::now().duration_since(UNIX_EPOCH) else {
        return Vec::new();
    };
    let now = elapsed.as_secs_f64();
    tokens_from_profiles(&chromium_profile_dirs(), region.web_base_url(), now)
}

fn chromium_profile_dirs() -> Vec<PathBuf> {
    BrowserDetector::detect_all()
        .into_iter()
        .filter(|browser| browser.browser_type.is_chromium_based())
        .flat_map(|browser| browser.profiles)
        .take(MAX_PROFILE_DIRECTORIES)
        .map(|profile| profile.path)
        .collect()
}

fn tokens_from_profiles(profiles: &[PathBuf], origin: &str, now_unix: f64) -> Vec<String> {
    tokens_with_scans(&SCANS, profiles, origin, now_unix)
}

fn tokens_with_scans(
    scans: &Scans,
    profiles: &[PathBuf],
    origin: &str,
    now_unix: f64,
) -> Vec<String> {
    let dirs: Vec<PathBuf> = profiles
        .iter()
        .take(MAX_PROFILE_DIRECTORIES)
        .map(|profile| local_storage_dir(profile))
        .collect();
    forget_missing_directories(scans);

    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    let mut remaining_bytes = MAX_TOTAL_SCAN_BYTES;
    for dir in &dirs {
        if !dir.is_dir() {
            locked(scans).remove(dir);
            continue;
        }
        match directory_tokens(scans, dir, origin, remaining_bytes) {
            Ok((found, scanned_bytes)) => {
                remaining_bytes = remaining_bytes.saturating_sub(scanned_bytes);
                for token in found {
                    if token.expires_unix > now_unix && seen.insert(token.value.clone()) {
                        tokens.push(token.value);
                    }
                }
            }
            Err(LevelDbError::ResourceLimit) => {
                tracing::debug!("Kimi local storage scan limit reached");
                break;
            }
            Err(error) => tracing::debug!(%error, "Kimi local storage is not readable"),
        }
    }
    drop_expired_tokens(scans, now_unix);
    tokens
}

/// Drop the scans of directories that no longer exist. A directory missing from one lookup's
/// profile list may still belong to another lookup. The disk is checked without the lock.
fn forget_missing_directories(scans: &Scans) {
    let kept: Vec<PathBuf> = locked(scans).keys().cloned().collect();
    for dir in kept.iter().filter(|dir| !dir.is_dir()) {
        locked(scans).remove(dir);
    }
}

/// Remove expired tokens from every kept scan, also of directories this lookup did not read.
fn drop_expired_tokens(scans: &Scans, now_unix: f64) {
    for scan in locked(scans).values_mut() {
        if scan
            .tokens
            .iter()
            .any(|token| token.expires_unix <= now_unix)
        {
            Arc::make_mut(scan)
                .tokens
                .retain(|token| token.expires_unix > now_unix);
        }
    }
}

/// The access tokens of `dir` for `origin` and the bytes a full scan reads, from the last scan when
/// no database file changed since and its bytes still fit in `remaining_bytes`.
fn directory_tokens(
    scans: &Scans,
    dir: &Path,
    origin: &str,
    remaining_bytes: u64,
) -> Result<(Vec<AccessToken>, u64), LevelDbError> {
    let earlier = locked(scans).get(dir).cloned();
    if let Some(scan) = earlier
        && scan.origin == origin
        && scan.scanned_bytes <= remaining_bytes
        && files_unchanged(dir, &scan.files)
    {
        return Ok((scan.tokens.clone(), scan.scanned_bytes));
    }

    locked(scans).remove(dir);
    let read = read_local_storage_entries_with_budget(dir, origin, remaining_bytes)?;
    let tokens = access_tokens(&read.entries);
    if let Some(files) = read.files {
        let scan = Scan {
            origin: origin.to_string(),
            files,
            tokens: tokens.clone(),
            scanned_bytes: read.scanned_bytes,
        };
        locked(scans).insert(dir.to_path_buf(), Arc::new(scan));
    }
    Ok((tokens, read.scanned_bytes))
}

fn access_tokens(entries: &[LocalStorageEntry]) -> Vec<AccessToken> {
    entries
        .iter()
        .filter(|entry| entry.key == ACCESS_TOKEN_KEY)
        .filter(|entry| entry.value.len() <= MAX_STORED_TOKEN_BYTES)
        .filter_map(|entry| {
            let value = normalized_value(&entry.value);
            let expires_unix = jwt_expiry(&value)?;
            Some(AccessToken {
                value,
                expires_unix,
            })
        })
        .collect()
}

/// Web storage may hold the token as a JSON string (`"eyJ..."`) or as bare text.
fn normalized_value(value: &str) -> String {
    serde_json::from_str::<String>(value).unwrap_or_else(|_| value.trim().to_string())
}

/// The expiry of a three-segment ASCII JWT, or `None` for anything Kimi would not send.
fn jwt_expiry(token: &str) -> Option<f64> {
    let is_well_formed = token.len() <= MAX_JWT_BYTES
        && token.split('.').count() == 3
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'));
    if !is_well_formed {
        return None;
    }
    jwt_payload(token)?
        .get("exp")?
        .as_f64()
        .filter(|expiry| expiry.is_finite())
}

/// Keep an empty scan of `dir`, for tests outside this module.
#[cfg(test)]
pub(super) fn keep_scan_for_test(dir: &Path) {
    let scan = Scan {
        origin: String::new(),
        files: Vec::new(),
        tokens: Vec::new(),
        scanned_bytes: 0,
    };
    locked(&SCANS).insert(dir.to_path_buf(), Arc::new(scan));
}

#[cfg(test)]
pub(super) fn has_kept_scan(dir: &Path) -> bool {
    locked(&SCANS).contains_key(dir)
}

#[cfg(test)]
#[path = "local_storage_cache_tests.rs"]
mod cache_tests;

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: f64 = 1_800_000_000.0;
    // Fixture from upstream `KimiLocalStorageTests`: payload {"exp":1800003600}.
    const TOKEN: &str = "eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjE4MDAwMDM2MDB9.signature";
    // Payload {"exp":1}.
    const EXPIRED: &str = "eyJhbGciOiJIUzI1NiJ9.eyJleHAiOjF9.signature";

    fn entry(key: &str, value: &str) -> LocalStorageEntry {
        LocalStorageEntry {
            key: key.into(),
            value: value.into(),
        }
    }

    fn tokens(entries: &[LocalStorageEntry], now: f64) -> Vec<String> {
        access_tokens(entries)
            .into_iter()
            .filter(|token| token.expires_unix > now)
            .map(|token| token.value)
            .collect()
    }

    #[test]
    fn only_current_access_tokens_are_kept() {
        let entries = [
            entry("refresh_token", TOKEN),
            entry("access_token", EXPIRED),
            entry("access_token", "not-a-token"),
            entry("access_token", "a.b.c"),
            entry("access_token", &format!("{TOKEN}; kimi-auth=x")),
            entry("access_token", &format!(" {TOKEN}\n")),
            entry("access_token", &format!("\"{TOKEN}\"")),
        ];

        assert_eq!(tokens(&entries, NOW), vec![TOKEN, TOKEN]);
        assert!(tokens(&entries, NOW + 3600.0).is_empty());
    }

    #[test]
    fn non_finite_or_missing_expiry_is_rejected() {
        // Payloads {"exp":"soon"} and {"sub":"x"}.
        for payload in ["eyJleHAiOiJzb29uIn0", "eyJzdWIiOiJ4In0"] {
            let token = format!("eyJhbGciOiJIUzI1NiJ9.{payload}.signature");
            assert!(tokens(&[entry("access_token", &token)], NOW).is_empty());
        }
    }

    /// Build a one-record LevelDB write-ahead log holding one Local Storage `access_token`.
    fn write_log(origin: &str, value: &str) -> Vec<u8> {
        let mut key = format!("_{origin}\0").into_bytes();
        key.push(1);
        key.extend_from_slice(ACCESS_TOKEN_KEY.as_bytes());
        let mut value_bytes = vec![1];
        value_bytes.extend_from_slice(value.as_bytes());

        let mut batch = 1u64.to_le_bytes().to_vec();
        batch.extend_from_slice(&1u32.to_le_bytes());
        batch.push(1);
        batch.push(u8::try_from(key.len()).unwrap());
        batch.extend_from_slice(&key);
        batch.push(u8::try_from(value_bytes.len()).unwrap());
        batch.extend_from_slice(&value_bytes);

        let mut record = vec![0, 0, 0, 0];
        record.extend_from_slice(&u16::try_from(batch.len()).unwrap().to_le_bytes());
        record.push(1);
        record.extend_from_slice(&batch);
        record
    }

    fn profile_with(origin: &str, value: &str) -> tempfile::TempDir {
        let profile = tempfile::tempdir().unwrap();
        let dir = local_storage_dir(profile.path());
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("000003.log"), write_log(origin, value)).unwrap();
        profile
    }

    #[test]
    fn profiles_are_read_for_the_selected_region_only_and_deduplicated() {
        let first = profile_with(KimiRegion::International.web_base_url(), TOKEN);
        let second = profile_with(KimiRegion::International.web_base_url(), TOKEN);
        let china = profile_with(KimiRegion::China.web_base_url(), TOKEN);
        let empty = tempfile::tempdir().unwrap();
        let profiles = [
            empty.path().to_path_buf(),
            first.path().to_path_buf(),
            second.path().to_path_buf(),
            china.path().to_path_buf(),
        ];

        assert_eq!(
            tokens_from_profiles(&profiles, KimiRegion::International.web_base_url(), NOW),
            vec![TOKEN]
        );
        assert_eq!(
            tokens_from_profiles(&profiles, KimiRegion::China.web_base_url(), NOW),
            vec![TOKEN]
        );
        assert!(
            tokens_from_profiles(&profiles[..3], KimiRegion::China.web_base_url(), NOW).is_empty()
        );
    }
}
