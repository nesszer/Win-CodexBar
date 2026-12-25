//! In-memory record of which hosts each browser cookie database holds.
//!
//! A lookup for a domain that no recorded host matches can skip copying the
//! database. Only normalized host names are kept: never cookie names, values or
//! decrypted data, and nothing is written to disk.

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::{HashMap, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
use std::sync::PoisonError;
#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::Connection;

use super::cookies::{CookieError, CookieExtractor, domain_matches};

/// Longest time a recorded host list is trusted. Windows can delay a file's
/// modified time, and Firefox writes go to a WAL first, so a stamp can match
/// after a write it did not record. This cap bounds how stale a skip can get.
const MAX_AGE: Duration = Duration::from_secs(60);

/// Identifies one state of a database file. The header fields and the metadata
/// come from the same handle, so they describe the same file.
#[derive(PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    change_counter: [u8; 4],
    version_valid_for: [u8; 4],
}

struct Entry {
    stamp: Stamp,
    built_at: Instant,
    hosts: HashSet<String>,
}

impl Entry {
    fn is_usable(&self, stamp: &Stamp, now: Instant) -> bool {
        self.stamp == *stamp && now.saturating_duration_since(self.built_at) <= MAX_AGE
    }

    fn holds_domain(&self, domain: &str) -> bool {
        self.hosts.iter().any(|host| domain_matches(host, domain))
    }
}

type Slot = Arc<Mutex<Option<Entry>>>;

/// Database path to its slot. Held only for map access, never during file work.
static INDEX: OnceLock<Mutex<HashMap<PathBuf, Slot>>> = OnceLock::new();

/// Runs `rows` on a temp copy of `db`, unless the recorded hosts prove that no
/// host matches `domain`; then returns `Ok(None)` and copies nothing.
/// `hosts_sql` returns one host per row and runs on the copy when the record is
/// rebuilt. If it fails, nothing is recorded, but the lookup still succeeds.
pub(super) fn read_rows<T>(
    db: &Path,
    domain: &str,
    hosts_sql: &str,
    now: Instant,
    rows: impl FnOnce(&Path) -> Result<T, CookieError>,
) -> Result<Option<T>, CookieError> {
    let Some(stamp) = enabled().then(|| read_stamp(db)).flatten() else {
        return copy_and_read(db, rows).map(Some);
    };
    let slot = slot_for(db);
    let mut guard = lock_slot(&slot);
    let known = guard
        .as_ref()
        .filter(|entry| entry.is_usable(&stamp, now))
        .map(|entry| entry.holds_domain(domain));
    match known {
        Some(false) => return Ok(None),
        Some(true) => {
            drop(guard);
            return copy_and_read(db, rows).map(Some);
        }
        None => {}
    }
    // Rebuild under the slot lock, so concurrent lookups of this file wait for one copy.
    *guard = None;
    let temp = CookieExtractor::copy_to_temp(db)?;
    let value = rows(temp.as_ref())?;
    *guard = read_hosts(temp.as_ref(), hosts_sql).map(|hosts| Entry {
        stamp,
        built_at: now,
        hosts,
    });
    Ok(Some(value))
}

fn copy_and_read<T>(
    db: &Path,
    rows: impl FnOnce(&Path) -> Result<T, CookieError>,
) -> Result<T, CookieError> {
    let temp = CookieExtractor::copy_to_temp(db)?;
    rows(temp.as_ref())
}

/// Reads the stamp from one handle: metadata, then the change counter (offset 24)
/// and version-valid-for (offset 92) from the header. None if any part fails.
fn read_stamp(db: &Path) -> Option<Stamp> {
    let mut file = CookieExtractor::open_shared(db).ok()?;
    let meta = file.metadata().ok()?;
    let mut header = [0u8; 96];
    file.read_exact(&mut header).ok()?;
    Some(Stamp {
        len: meta.len(),
        modified: meta.modified().ok()?,
        change_counter: header[24..28].try_into().ok()?,
        version_valid_for: header[92..96].try_into().ok()?,
    })
}

fn read_hosts(db: &Path, hosts_sql: &str) -> Option<HashSet<String>> {
    let conn = Connection::open(db).ok()?;
    let mut stmt = conn.prepare(hosts_sql).ok()?;
    let hosts = stmt
        .query_map([], |row| Ok(normalize_host(&row.get::<_, String>(0)?)))
        .ok()?
        .collect::<Result<HashSet<_>, _>>()
        .ok()?;
    Some(hosts)
}

/// The same normalization `domain_matches` applies to a host.
fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn slot_for(db: &Path) -> Slot {
    let index = INDEX.get_or_init(|| Mutex::new(HashMap::new()));
    let mut slots = index.lock().unwrap_or_else(|poisoned| {
        let mut slots = poisoned.into_inner();
        slots.clear();
        slots
    });
    Arc::clone(slots.entry(db.to_path_buf()).or_default())
}

fn lock_slot(slot: &Slot) -> MutexGuard<'_, Option<Entry>> {
    slot.lock().unwrap_or_else(|poisoned| {
        let mut guard = poisoned.into_inner();
        *guard = None;
        guard
    })
}

#[cfg(test)]
static COPIES: Mutex<BTreeMap<PathBuf, usize>> = Mutex::new(BTreeMap::new());

#[cfg(test)]
static DISABLED: AtomicBool = AtomicBool::new(false);

#[cfg(test)]
fn enabled() -> bool {
    !DISABLED.load(Ordering::SeqCst)
}

#[cfg(not(test))]
fn enabled() -> bool {
    true
}

/// Counts copies per database path, so parallel tests can't see each other's copies.
#[cfg(test)]
pub(super) fn record_copy(path: &Path) {
    let mut copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
    *copies.entry(path.to_path_buf()).or_default() += 1;
}

#[cfg(test)]
fn copies_of(path: &Path) -> usize {
    let copies = COPIES.lock().unwrap_or_else(PoisonError::into_inner);
    copies.get(path).copied().unwrap_or(0)
}

#[cfg(all(test, windows))]
fn set_disabled(disabled: bool) {
    DISABLED.store(disabled, Ordering::SeqCst);
}

#[cfg(all(test, windows))]
fn forget_all() {
    if let Some(index) = INDEX.get() {
        index.lock().unwrap_or_else(PoisonError::into_inner).clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::cookies::Cookie;
    use crate::browser::detection::{BrowserProfile, BrowserType, DetectedBrowser};

    const FIREFOX_HOSTS: &str = "SELECT DISTINCT host FROM moz_cookies";
    const CHROMIUM_HOSTS: &str = "SELECT DISTINCT host_key FROM cookies";

    /// Temp folder removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            let dir =
                std::env::temp_dir().join(format!("cookie-host-index-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _cleanup = std::fs::remove_dir_all(&self.0);
        }
    }

    fn firefox_db(dir: &Path, cookies: &[(&str, &str)]) -> PathBuf {
        let path = dir.join("cookies.sqlite");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE moz_cookies (name TEXT, value TEXT, host TEXT, path TEXT,
             expiry INTEGER, isSecure INTEGER, isHttpOnly INTEGER);",
        )
        .unwrap();
        insert_firefox_cookies(&conn, cookies);
        path
    }

    fn insert_firefox_cookies(conn: &Connection, cookies: &[(&str, &str)]) {
        for (name, host) in cookies {
            conn.execute(
                "INSERT INTO moz_cookies VALUES (?1, 'value', ?2, '/', 0, 0, 0)",
                [*name, *host],
            )
            .unwrap();
        }
    }

    fn add_firefox_cookie(path: &Path, name: &str, host: &str) {
        insert_firefox_cookies(&Connection::open(path).unwrap(), &[(name, host)]);
    }

    fn write_chromium_db(path: &Path, hosts: impl Iterator<Item = String>) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut conn = Connection::open(path).unwrap();
        conn.execute_batch(
            "CREATE TABLE cookies (host_key TEXT, name TEXT, encrypted_value BLOB, path TEXT,
             expires_utc INTEGER, is_secure INTEGER, is_httponly INTEGER);",
        )
        .unwrap();
        let tx = conn.transaction().unwrap();
        {
            let mut stmt = tx
                .prepare("INSERT INTO cookies VALUES (?1, 'name', zeroblob(100), '/', 0, 0, 0)")
                .unwrap();
            for host in hosts {
                stmt.execute([host]).unwrap();
            }
        }
        tx.commit().unwrap();
    }

    fn count_rows(db: &Path, table: &str) -> Result<i64, CookieError> {
        let conn = Connection::open(db)?;
        Ok(
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get(0)
            })?,
        )
    }

    fn firefox_browser(dir: &Path) -> DetectedBrowser {
        DetectedBrowser {
            browser_type: BrowserType::Firefox,
            user_data_dir: dir.to_path_buf(),
            profiles: vec![BrowserProfile {
                name: "default".to_string(),
                path: dir.to_path_buf(),
                is_default: true,
            }],
        }
    }

    fn lookup(browser: &DetectedBrowser, domain: &str) -> Vec<Cookie> {
        CookieExtractor::extract_for_domain(browser, domain).unwrap()
    }

    fn names(cookies: &[Cookie]) -> Vec<&str> {
        let mut names: Vec<&str> = cookies.iter().map(|cookie| cookie.name.as_str()).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn absent_domain_is_not_copied_twice() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "other.test")]);
        let browser = firefox_browser(&dir.0);
        assert!(lookup(&browser, "absent.test").is_empty());
        assert!(lookup(&browser, "absent.test").is_empty());
        assert_eq!(copies_of(&db), 1);
    }

    #[test]
    fn cookie_added_after_a_miss_is_found_at_once() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "other.test")]);
        let browser = firefox_browser(&dir.0);
        assert!(lookup(&browser, "example.com").is_empty());
        add_firefox_cookie(&db, "fresh", "example.com");
        let found = lookup(&browser, "example.com");
        assert_eq!(names(&found), ["fresh"]);
        assert_eq!(copies_of(&db), 2);
    }

    #[test]
    fn present_domain_returns_its_cookies() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "example.com"), ("b", "other.test")]);
        let browser = firefox_browser(&dir.0);
        let found = lookup(&browser, "example.com");
        assert_eq!(names(&found), ["a"]);
        assert_eq!(copies_of(&db), 1);
    }

    #[test]
    fn subdomain_and_leading_dot_hosts_match() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", ".example.com"), ("b", "sub.example.com")]);
        let browser = firefox_browser(&dir.0);
        let found = lookup(&browser, "example.com");
        assert_eq!(names(&found), ["a", "b"]);
        assert_eq!(copies_of(&db), 1);
    }

    #[test]
    fn look_alike_host_does_not_match() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "notexample.com")]);
        let browser = firefox_browser(&dir.0);
        assert!(lookup(&browser, "example.com").is_empty());
        assert!(lookup(&browser, "example.com").is_empty());
        assert_eq!(copies_of(&db), 1);
    }

    #[test]
    fn entry_older_than_the_cap_is_rebuilt() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "other.test")]);
        let start = Instant::now();
        let read = |at: Instant| {
            read_rows(&db, "absent.test", FIREFOX_HOSTS, at, |path| {
                count_rows(path, "moz_cookies")
            })
            .unwrap()
        };
        assert_eq!(read(start), Some(1));
        assert_eq!(read(start + MAX_AGE), None);
        assert_eq!(copies_of(&db), 1);
        assert_eq!(read(start + MAX_AGE + Duration::from_secs(1)), Some(1));
        assert_eq!(copies_of(&db), 2);
    }

    #[test]
    fn replaced_file_of_the_same_size_is_noticed() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "other.test")]);
        let browser = firefox_browser(&dir.0);
        assert!(lookup(&browser, "example.com").is_empty());

        let other = Scratch::new();
        let replacement = firefox_db(&other.0, &[("b", "example.com")]);
        // Same-length UPDATE: the change counter moves, so the header differs.
        Connection::open(&replacement)
            .unwrap()
            .execute("UPDATE moz_cookies SET value = 'VALUE'", [])
            .unwrap();
        assert_eq!(
            std::fs::metadata(&db).unwrap().len(),
            std::fs::metadata(&replacement).unwrap().len()
        );
        std::fs::copy(&replacement, &db).unwrap();

        let found = lookup(&browser, "example.com");
        assert_eq!(names(&found), ["b"]);
    }

    #[test]
    fn deleted_database_gives_not_found() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "example.com")]);
        let browser = firefox_browser(&dir.0);
        assert!(lookup(&browser, "absent.test").is_empty());
        std::fs::remove_file(&db).unwrap();
        let err =
            CookieExtractor::extract_profile_cookies(&browser, &browser.profiles[0], "absent.test")
                .unwrap_err();
        assert!(matches!(err, CookieError::NotFound(_)));
    }

    #[test]
    fn corrupt_database_gives_same_error_and_remembers_nothing() {
        let dir = Scratch::new();
        let db = dir.0.join("cookies.sqlite");
        std::fs::write(&db, vec![b'x'; 4096]).unwrap();
        let browser = firefox_browser(&dir.0);
        for _ in 0..2 {
            let err = CookieExtractor::extract_profile_cookies(
                &browser,
                &browser.profiles[0],
                "absent.test",
            )
            .unwrap_err();
            assert!(matches!(err, CookieError::Database(_)));
        }
        assert_eq!(copies_of(&db), 2);
    }

    #[test]
    fn eight_threads_on_a_cold_file_copy_once() {
        let dir = Scratch::new();
        let db = firefox_db(&dir.0, &[("a", "other.test")]);
        let browser = Arc::new(firefox_browser(&dir.0));
        let threads: Vec<_> = (0..8)
            .map(|i| {
                let browser = Arc::clone(&browser);
                std::thread::spawn(move || lookup(&browser, &format!("absent{i}.test")).len())
            })
            .collect();
        for thread in threads {
            assert_eq!(thread.join().unwrap(), 0);
        }
        assert_eq!(copies_of(&db), 1);
    }

    #[test]
    fn chromium_schema_skips_absent_domain() {
        let dir = Scratch::new();
        let db = dir.0.join("Cookies");
        write_chromium_db(&db, std::iter::once("example.com".to_string()));
        let read = |at: Instant| {
            read_rows(&db, "absent.test", CHROMIUM_HOSTS, at, |path| {
                count_rows(path, "cookies")
            })
            .unwrap()
        };
        assert_eq!(read(Instant::now()), Some(1));
        assert_eq!(read(Instant::now()), None);
        assert_eq!(copies_of(&db), 1);
    }

    /// Prints ms for the same cold workload with the index off, then on.
    #[cfg(windows)]
    #[test]
    #[ignore = "timing run; prints milliseconds"]
    fn timing_index_off_then_on() {
        use base64::Engine;

        const SMALL_ROWS: u32 = 40_000; // about 6 MB
        const LARGE_ROWS: u32 = 400_000; // about 64 MB

        let root = Scratch::new();
        let mut encrypted_key = b"DPAPI".to_vec();
        encrypted_key.extend(CookieExtractor::dpapi_protect_for_tests(&[7u8; 32]));
        let local_state = serde_json::json!({
            "os_crypt": {
                "encrypted_key": base64::engine::general_purpose::STANDARD.encode(encrypted_key)
            }
        });

        let browsers: Vec<DetectedBrowser> = (0..3)
            .map(|b| {
                let user_data_dir = root.0.join(format!("browser{b}"));
                std::fs::create_dir_all(&user_data_dir).unwrap();
                std::fs::write(user_data_dir.join("Local State"), local_state.to_string()).unwrap();
                let profiles = (0..4)
                    .map(|p| {
                        let path = user_data_dir.join(format!("Profile {p}"));
                        let rows = if p % 2 == 0 { SMALL_ROWS } else { LARGE_ROWS };
                        write_chromium_db(
                            &path.join("Network").join("Cookies"),
                            (0..rows).map(|i| format!("site{i}.example.org")),
                        );
                        BrowserProfile {
                            name: format!("Profile {p}"),
                            path,
                            is_default: p == 0,
                        }
                    })
                    .collect();
                DetectedBrowser {
                    browser_type: BrowserType::Chrome,
                    user_data_dir,
                    profiles,
                }
            })
            .collect();

        let domains: Vec<String> = (0..10).map(|d| format!("absent-{d}.test")).collect();
        for (label, index_on) in [("index off", false), ("index on", true)] {
            set_disabled(!index_on);
            for round in 0..5 {
                forget_all();
                let start = Instant::now();
                for domain in &domains {
                    for browser in &browsers {
                        assert!(lookup(browser, domain).is_empty());
                    }
                }
                println!("{label} round {round}: {} ms", start.elapsed().as_millis());
            }
        }
        set_disabled(false);
    }
}
