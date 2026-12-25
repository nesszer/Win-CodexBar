//! Kimi web access tokens from Chromium local storage (upstream #3923).
//!
//! Upstream `KimiCookieImporter.localStorageTokens(region:)` reads `access_token` from each
//! Chromium profile's `Local Storage/leveldb` for the selected region's web origin and keeps only
//! current three-segment ASCII JWTs. It never reads or refreshes refresh tokens, and it runs after
//! cookie discovery, so a manual credential or a cookie session always takes precedence.

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use super::KimiRegion;
use crate::browser::detection::BrowserDetector;
use crate::browser::leveldb::local_storage::{
    LocalStorageEntry, local_storage_dir, read_local_storage_entries_with_budget,
};
use crate::browser::leveldb::{
    LevelDbError, MAX_DIRECTORY_ENTRIES, MAX_FILE_BYTES, MAX_TOTAL_SCAN_BYTES,
};
use crate::codex_accounts::api::jwt_payload;

const ACCESS_TOKEN_KEY: &str = "access_token";
const MAX_PROFILE_DIRECTORIES: usize = 128;
const MAX_STORED_TOKEN_BYTES: usize = 32 * 1024;
const MAX_JWT_BYTES: usize = 16 * 1024;

/// Earlier scans by `Local Storage/leveldb` directory. Holds tokens, so it stays in memory and
/// is never logged.
type Scans = BTreeMap<PathBuf, Scan>;

static SCANS: Mutex<Scans> = Mutex::new(Scans::new());

/// One complete scan of a directory, reused while its database files are unchanged.
struct Scan {
    origin: String,
    files: Vec<DatabaseFile>,
    /// `access_token` items only. Expiry is checked on every use, not here.
    entries: Vec<LocalStorageEntry>,
    scanned_bytes: u64,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
struct DatabaseFile {
    name: OsString,
    len: u64,
    modified: SystemTime,
    /// Differs when another file took this name.
    created: SystemTime,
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
    // Taken out, not held, so a slow disk never makes another lookup wait: that one scans by itself.
    let mut scans = std::mem::take(&mut *SCANS.lock().unwrap_or_else(PoisonError::into_inner));
    let tokens = tokens_with_scans(&mut scans, profiles, origin, now_unix);
    *SCANS.lock().unwrap_or_else(PoisonError::into_inner) = scans;
    tokens
}

fn tokens_with_scans(
    scans: &mut Scans,
    profiles: &[PathBuf],
    origin: &str,
    now_unix: f64,
) -> Vec<String> {
    let dirs: Vec<PathBuf> = profiles
        .iter()
        .take(MAX_PROFILE_DIRECTORIES)
        .map(|profile| local_storage_dir(profile))
        .filter(|dir| dir.is_dir())
        .collect();
    scans.retain(|dir, _| dirs.contains(dir));

    let mut seen = HashSet::new();
    let mut tokens = Vec::new();
    let mut remaining_bytes = MAX_TOTAL_SCAN_BYTES;
    for dir in &dirs {
        match access_token_entries(scans, dir, origin, remaining_bytes) {
            Ok((entries, scanned_bytes)) => {
                remaining_bytes = remaining_bytes.saturating_sub(scanned_bytes);
                for token in access_tokens(&entries, now_unix) {
                    if seen.insert(token.clone()) {
                        tokens.push(token);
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
    tokens
}

/// The `access_token` items of `dir` for `origin` and the bytes a full scan reads, from the last
/// scan when no database file changed since.
fn access_token_entries(
    scans: &mut Scans,
    dir: &Path,
    origin: &str,
    remaining_bytes: u64,
) -> Result<(Vec<LocalStorageEntry>, u64), LevelDbError> {
    // Listed before the scan: a write during the scan makes the next listing differ.
    let files = database_files(dir);
    if let Some(scan) = scans.get(dir)
        && scan.origin == origin
        && files.as_ref() == Some(&scan.files)
    {
        if scan.scanned_bytes > remaining_bytes {
            return Err(LevelDbError::ResourceLimit);
        }
        return Ok((scan.entries.clone(), scan.scanned_bytes));
    }

    scans.remove(dir);
    let (mut entries, scanned_bytes) =
        read_local_storage_entries_with_budget(dir, origin, remaining_bytes)?;
    entries.retain(|entry| entry.key == ACCESS_TOKEN_KEY);
    // The reader skips files it cannot open. Such a partial scan must run again next time.
    if let Some(files) = files
        && scanned_bytes == expected_scan_bytes(&files)
    {
        scans.insert(
            dir.to_path_buf(),
            Scan {
                origin: origin.to_string(),
                files,
                entries: entries.clone(),
                scanned_bytes,
            },
        );
    }
    Ok((entries, scanned_bytes))
}

/// The LevelDB log and table files of `dir`, or `None` when any of them cannot be opened, the
/// file system keeps no creation times or the directory has more entries than the reader accepts.
fn database_files(dir: &Path) -> Option<Vec<DatabaseFile>> {
    let mut files = Vec::new();
    for (count, entry) in std::fs::read_dir(dir).ok()?.enumerate() {
        if count == MAX_DIRECTORY_ENTRIES {
            return None;
        }
        let path = entry.ok()?.path();
        let is_database_file = path.extension().is_some_and(|extension| {
            ["log", "ldb", "sst"]
                .iter()
                .any(|kind| extension.eq_ignore_ascii_case(kind))
        });
        if !is_database_file {
            continue;
        }
        // Opened, so an earlier scan is not reused for a file that can no longer be read. Windows
        // directory listings can also show an old size for a file the browser still has open.
        let metadata = std::fs::File::open(&path).ok()?.metadata().ok()?;
        files.push(DatabaseFile {
            name: path.file_name()?.to_os_string(),
            len: metadata.len(),
            modified: metadata.modified().ok()?,
            created: metadata.created().ok()?,
        });
    }
    files.sort();
    Some(files)
}

fn expected_scan_bytes(files: &[DatabaseFile]) -> u64 {
    files
        .iter()
        .map(|file| file.len)
        .filter(|&len| len <= MAX_FILE_BYTES)
        .sum()
}

fn access_tokens(entries: &[LocalStorageEntry], now_unix: f64) -> impl Iterator<Item = String> {
    entries
        .iter()
        .filter(|entry| entry.key == ACCESS_TOKEN_KEY)
        .filter(|entry| entry.value.len() <= MAX_STORED_TOKEN_BYTES)
        .map(|entry| normalized_value(&entry.value))
        .filter(move |token| is_current_jwt(token, now_unix))
}

/// Web storage may hold the token as a JSON string (`"eyJ..."`) or as bare text.
fn normalized_value(value: &str) -> String {
    serde_json::from_str::<String>(value).unwrap_or_else(|_| value.trim().to_string())
}

fn is_current_jwt(token: &str, now_unix: f64) -> bool {
    token.len() <= MAX_JWT_BYTES
        && token.split('.').count() == 3
        && token
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
        && jwt_payload(token)
            .and_then(|payload| payload.get("exp").and_then(serde_json::Value::as_f64))
            .is_some_and(|exp| exp.is_finite() && exp > now_unix)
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
        access_tokens(entries, now).collect()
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
