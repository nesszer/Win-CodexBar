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

use rusqlite::Connection;

use super::cookies::{CookieError, CookieExtractor};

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
    /// Each normalized host and every parent suffix of it, so a lookup is one set probe.
    names: HashSet<String>,
}

impl Entry {
    fn is_usable(&self, stamp: &Stamp, now: Instant) -> bool {
        self.stamp == *stamp && now.saturating_duration_since(self.built_at) <= MAX_AGE
    }

    fn holds_domain(&self, domain: &str) -> bool {
        self.names.contains(&normalize_domain(domain))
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
    clock: impl FnOnce() -> Instant,
    rows: impl FnOnce(&Path) -> Result<T, CookieError>,
) -> Result<Option<T>, CookieError> {
    let slot = slot_for(db);
    let mut guard = lock_slot(&slot);
    // Read the clock and the stamp after waiting for the slot, so a skip is based on
    // the entry's age and the file as they are now, not before another lookup's copy.
    let now = clock();
    let Some(stamp) = read_stamp(db) else {
        drop(guard);
        return copy_and_read(db, rows).map(Some);
    };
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
    *guard = read_names(temp.as_ref(), hosts_sql).map(|names| Entry {
        stamp,
        built_at: now,
        names,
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

/// A database with more distinct hosts than this is not recorded.
const MAX_HOSTS: usize = 20_000;

/// Reads the distinct hosts on the copy and returns their names, or `None` when
/// the query fails or the database has more than `MAX_HOSTS` hosts.
fn read_names(db: &Path, hosts_sql: &str) -> Option<HashSet<String>> {
    let conn = Connection::open(db).ok()?;
    let mut stmt = conn.prepare(hosts_sql).ok()?;
    let mut rows = stmt.query([]).ok()?;
    let mut hosts = HashSet::new();
    while let Some(row) = rows.next().ok()? {
        hosts.insert(normalize_host(&row.get::<_, String>(0).ok()?));
        if hosts.len() > MAX_HOSTS {
            return None;
        }
    }
    let mut names = HashSet::with_capacity(hosts.len() * 2);
    for host in &hosts {
        add_with_parents(&mut names, host);
    }
    Some(names)
}

/// Adds `host` and each parent suffix: `a.b.c` adds `a.b.c`, `b.c` and `c`.
fn add_with_parents(names: &mut HashSet<String>, host: &str) {
    names.insert(host.to_string());
    for (index, _) in host.match_indices('.') {
        names.insert(host[index + 1..].to_string());
    }
}

/// The same normalization `domain_matches` applies to a host.
fn normalize_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// The same normalization `domain_matches` applies to the domain.
fn normalize_domain(domain: &str) -> String {
    domain
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase()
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::browser::cookies::{Cookie, domain_matches};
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
        write_chromium_rows(path, hosts.map(|host| (host, "name".to_string(), 100)));
    }

    /// One row per (host, name, blob length), with Chromium's unique index.
    fn write_chromium_rows(path: &Path, rows: impl Iterator<Item = (String, String, usize)>) {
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
                .prepare("INSERT INTO cookies VALUES (?1, ?2, zeroblob(?3), '/', 0, 0, 0)")
                .unwrap();
            for (host, name, blob_bytes) in rows {
                stmt.execute(rusqlite::params![
                    host,
                    name,
                    i64::try_from(blob_bytes).expect("blob size fits i64")
                ])
                .unwrap();
            }
        }
        tx.execute_batch("CREATE UNIQUE INDEX cookies_unique ON cookies (host_key, name, path);")
            .unwrap();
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
            read_rows(
                &db,
                "absent.test",
                FIREFOX_HOSTS,
                move || at,
                |path| count_rows(path, "moz_cookies"),
            )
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
            read_rows(
                &db,
                "absent.test",
                CHROMIUM_HOSTS,
                move || at,
                |path| count_rows(path, "cookies"),
            )
            .unwrap()
        };
        assert_eq!(read(Instant::now()), Some(1));
        assert_eq!(read(Instant::now()), None);
        assert_eq!(copies_of(&db), 1);
    }

    #[test]
    fn holds_domain_agrees_with_domain_matches() {
        let hosts = [
            "example.com",
            ".example.com",
            "..example.com",
            "sub.a.example.com",
            "a.example.com",
            "EXAMPLE.com",
            " example.com ",
            "example.com.",
            "notexample.com",
            "badexample.com",
            "example.co",
            "com",
            "localhost",
            "a..b",
            ".b",
            "x.a..b",
            "",
            ".",
            "sub.example.org",
        ];
        let extra = [
            "",
            ".",
            "..",
            "org",
            "example.org",
            "ample.com",
            "example",
            "b",
        ];
        let domains: Vec<&str> = hosts.iter().copied().chain(extra).collect();
        for host in hosts {
            let mut names = HashSet::new();
            add_with_parents(&mut names, &normalize_host(host));
            let entry = Entry {
                stamp: Stamp {
                    len: 0,
                    modified: SystemTime::UNIX_EPOCH,
                    change_counter: [0; 4],
                    version_valid_for: [0; 4],
                },
                built_at: Instant::now(),
                names,
            };
            for domain in &domains {
                assert_eq!(
                    entry.holds_domain(domain),
                    domain_matches(host, domain),
                    "host {host:?}, domain {domain:?}"
                );
            }
        }
    }

    #[test]
    fn database_over_host_cap_is_not_recorded() {
        let dir = Scratch::new();
        let db = dir.0.join("Cookies");
        write_chromium_db(&db, (0..=MAX_HOSTS).map(|i| format!("h{i}.example.org")));
        assert!(read_names(&db, CHROMIUM_HOSTS).is_none());
        let read = |at: Instant| {
            read_rows(
                &db,
                "absent.test",
                CHROMIUM_HOSTS,
                move || at,
                |path| count_rows(path, "cookies"),
            )
            .unwrap()
        };
        let rows = i64::try_from(MAX_HOSTS + 1).expect("row count fits i64");
        assert_eq!(read(Instant::now()), Some(rows));
        assert_eq!(read(Instant::now()), Some(rows));
        assert_eq!(copies_of(&db), 2);
    }

    #[test]
    fn database_at_host_cap_is_recorded() {
        let dir = Scratch::new();
        let db = dir.0.join("Cookies");
        write_chromium_db(&db, (0..MAX_HOSTS).map(|i| format!("h{i}.example.org")));
        let read = |at: Instant| {
            read_rows(
                &db,
                "absent.test",
                CHROMIUM_HOSTS,
                move || at,
                |path| count_rows(path, "cookies"),
            )
            .unwrap()
        };
        assert_eq!(
            read(Instant::now()),
            Some(i64::try_from(MAX_HOSTS).expect("host cap fits i64"))
        );
        assert_eq!(read(Instant::now()), None);
        assert_eq!(copies_of(&db), 1);
    }
}
