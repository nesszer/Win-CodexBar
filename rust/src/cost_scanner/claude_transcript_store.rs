//! On-disk copy of the parsed Claude transcripts, so a new process does not
//! parse every transcript again.
//!
//! The store keeps only the row data the cost scan reads: models, session and
//! working-directory ids, token counts and times. It never keeps prompt text.
//! A stored transcript is only a starting point: the cache checks it against
//! the file with refresh before any of its rows are used. Bump STORE_VERSION
//! when the parser or the rows it produces change.

use std::collections::HashMap;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use super::claude_transcript_cache::ClaudeTranscriptRow;
use super::claude_usage::{ClaudeUsageDedupKey, ClaudeUsageRow};
use crate::core::DEFAULT_SQLITE_BUSY_TIMEOUT;

/// Schema version, kept in the database's user_version.
const STORE_VERSION: u32 = 1;
/// Transcripts written per transaction.
pub(super) const WRITE_CHUNK: usize = 256;
/// Least time between two prunes of rows for deleted files.
const PRUNE_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const BLOB_MAGIC: &[u8] = b"CTR1";
const NANOS_PER_SECOND: i64 = 1_000_000_000;
const NONE_INDEX: u32 = u32::MAX;
const ROW_USAGE: u8 = 0;
const ROW_PRELIMINARY: u8 = 1;
const DEDUP_NONE: u8 = 0;
const DEDUP_REQUEST: u8 = 1;
const DEDUP_SESSION: u8 = 2;

const CREATE_SCHEMA: &str = "
    DROP TABLE IF EXISTS transcripts;
    DROP TABLE IF EXISTS meta;
    CREATE TABLE transcripts (
        path TEXT PRIMARY KEY NOT NULL,
        created INTEGER,
        modified INTEGER,
        len INTEGER NOT NULL,
        parsed_len INTEGER NOT NULL,
        fingerprint INTEGER,
        full_read_at INTEGER,
        resumed INTEGER NOT NULL,
        malformed_lines INTEGER NOT NULL,
        rows BLOB NOT NULL,
        checksum BLOB NOT NULL
    );
    CREATE TABLE meta (
        key TEXT PRIMARY KEY NOT NULL,
        value INTEGER NOT NULL
    );
    INSERT INTO meta (key, value) VALUES ('store_id', random());";
const LOAD_ROW: &str = "SELECT created, modified, len, parsed_len, fingerprint, full_read_at, resumed, malformed_lines, rows, checksum FROM transcripts WHERE path = ?1";
const UPSERT: &str = "INSERT OR REPLACE INTO transcripts (path, created, modified, len, parsed_len, fingerprint, full_read_at, resumed, malformed_lines, rows, checksum) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)";

#[derive(Debug, thiserror::Error)]
pub(super) enum StoreError {
    #[error(transparent)]
    Io(#[from] io::Error),
    #[error(transparent)]
    Database(#[from] rusqlite::Error),
    #[error("store version {0} is newer than this app reads")]
    NewerVersion(u32),
}

impl StoreError {
    /// Whether SQLite found the file damaged. A locked, full or newer database
    /// is not damaged.
    pub(super) fn is_damage(&self) -> bool {
        matches!(
            self,
            Self::Database(rusqlite::Error::SqliteFailure(failure, _))
                if matches!(failure.code, ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt)
        )
    }
}

/// One transcript as stored: its file state as of the last read, and its rows.
#[derive(Debug)]
pub(super) struct StoredTranscript {
    pub(super) path: PathBuf,
    pub(super) created: Option<SystemTime>,
    pub(super) modified: Option<SystemTime>,
    pub(super) len: u64,
    pub(super) parsed_len: u64,
    pub(super) fingerprint: Option<u64>,
    pub(super) full_read_at: Option<SystemTime>,
    pub(super) resumed: bool,
    pub(super) malformed_lines: u32,
    pub(super) rows: Vec<ClaudeTranscriptRow>,
}

pub(super) struct TranscriptStore {
    conn: Connection,
    path: PathBuf,
    id: i64,
}

impl TranscriptStore {
    /// Open the store at `path`, creating it when missing. A file that is not a
    /// database is deleted and created again, because every row can be read
    /// from the transcripts again.
    pub(super) fn open(path: &Path) -> Result<Self, StoreError> {
        match Self::open_database(path) {
            Err(error) if error.is_damage() => {
                remove_database_files(path)?;
                Self::open_database(path)
            }
            result => result,
        }
    }

    /// Open the store and delete the rows of files that no longer exist.
    pub(super) fn open_and_prune(path: &Path, now: SystemTime) -> Result<Self, StoreError> {
        let mut store = Self::open(path)?;
        match store.prune_missing_files(now) {
            Ok(()) => Ok(store),
            Err(error) if error.is_damage() => store.rebuild(),
            Err(error) => Err(error),
        }
    }

    /// Replace a store that turned out to be damaged after it was opened with
    /// an empty one, which has a new id.
    pub(super) fn rebuild(self) -> Result<Self, StoreError> {
        let Self { conn, path, .. } = self;
        drop(conn);
        remove_database_files(&path)?;
        Self::open_database(&path)
    }

    /// Random id given to the database when its tables are created. It tells a
    /// rebuilt or different store from the one a transcript was saved to.
    pub(super) fn id(&self) -> i64 {
        self.id
    }

    fn open_database(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        create_private_file(path)?;
        let mut conn = Connection::open(path)?;
        conn.busy_timeout(DEFAULT_SQLITE_BUSY_TIMEOUT)?;
        let version: u32 = conn.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if version > STORE_VERSION {
            return Err(StoreError::NewerVersion(version));
        }
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        prepare_schema(&mut conn)?;
        let id = conn.query_row("SELECT value FROM meta WHERE key = 'store_id'", [], |row| {
            row.get(0)
        })?;
        Ok(Self {
            conn,
            path: path.to_path_buf(),
            id,
        })
    }

    /// The stored transcript for `path`. A row that fails its checksum or
    /// cannot be decoded counts as missing.
    pub(super) fn load(&self, path: &Path) -> Result<Option<StoredTranscript>, StoreError> {
        let Some(key) = path.to_str() else {
            return Ok(None);
        };
        let stored = self
            .conn
            .prepare_cached(LOAD_ROW)?
            .query_row(params![key], |row| stored_from_row(path, key, row))
            .optional()?;
        Ok(stored.flatten())
    }

    /// Write the transcripts in transactions of WRITE_CHUNK. Returns, for each
    /// transcript, whether its row is in the store. A transcript whose values
    /// cannot be stored is skipped and counted in a warning.
    pub(super) fn save(
        &mut self,
        transcripts: &[StoredTranscript],
    ) -> Result<Vec<bool>, StoreError> {
        let mut written = Vec::with_capacity(transcripts.len());
        for chunk in transcripts.chunks(WRITE_CHUNK) {
            let encoded: Vec<Option<EncodedTranscript>> = chunk.iter().map(encode).collect();
            let skipped = encoded.iter().filter(|row| row.is_none()).count();
            if skipped > 0 {
                tracing::warn!(
                    skipped,
                    "Claude transcript values could not be stored; skipped"
                );
            }
            let tx = self
                .conn
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut upsert = tx.prepare_cached(UPSERT)?;
                for row in encoded.iter().flatten() {
                    upsert.execute(params![
                        row.path,
                        row.created,
                        row.modified,
                        row.len,
                        row.parsed_len,
                        row.fingerprint,
                        row.full_read_at,
                        row.resumed,
                        row.malformed_lines,
                        row.rows,
                        row.checksum(),
                    ])?;
                }
            }
            tx.commit()?;
            written.extend(encoded.iter().map(Option::is_some));
        }
        Ok(written)
    }

    /// Delete the rows of files that no longer exist, at most once a day.
    pub(super) fn prune_missing_files(&mut self, now: SystemTime) -> Result<(), StoreError> {
        let Some(stamp) = nanos_from_time(now) else {
            return Ok(());
        };
        if !self.prune_due(now)? {
            return Ok(());
        }
        let paths: Vec<String> = self
            .conn
            .prepare("SELECT path FROM transcripts")?
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let missing: Vec<String> = paths
            .into_iter()
            .filter(|path| is_missing(Path::new(path)))
            .collect();
        let tx = self
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        {
            let mut delete = tx.prepare_cached("DELETE FROM transcripts WHERE path = ?1")?;
            for path in &missing {
                delete.execute(params![path])?;
            }
        }
        tx.execute(
            "INSERT OR REPLACE INTO meta (key, value) VALUES ('last_prune', ?1)",
            params![stamp],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// A missing or future last-prune time counts as due.
    fn prune_due(&self, now: SystemTime) -> Result<bool, StoreError> {
        let last: Option<i64> = self
            .conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'last_prune'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        let last = last.and_then(time_from_nanos);
        Ok(match last.map(|last| now.duration_since(last)) {
            Some(Ok(age)) => age >= PRUNE_INTERVAL,
            _ => true,
        })
    }
}

/// Create the database file readable by its owner only, or limit an existing
/// one to its owner. An existing file is never opened here: on Unix, closing it
/// would drop the locks that this process's other connections hold on it.
fn create_private_file(path: &Path) -> io::Result<()> {
    let mut options = OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => restrict_to_owner(path),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn restrict_to_owner(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    if fs::metadata(path)?.permissions().mode() & 0o777 == 0o600 {
        return Ok(());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn restrict_to_owner(_path: &Path) -> io::Result<()> {
    Ok(())
}

fn remove_database_files(path: &Path) -> io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut file = path.as_os_str().to_owned();
        file.push(suffix);
        match fs::remove_file(PathBuf::from(file)) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Create the schema unless another connection already did. The version is
/// read inside the write transaction, so a connection that opened before
/// another one committed cannot drop the rows that connection wrote.
fn prepare_schema(conn: &mut Connection) -> Result<(), StoreError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let version: u32 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > STORE_VERSION {
        return Err(StoreError::NewerVersion(version));
    }
    if version != STORE_VERSION {
        tx.execute_batch(CREATE_SCHEMA)?;
        tx.pragma_update(None, "user_version", STORE_VERSION)?;
    }
    tx.commit()?;
    Ok(())
}

fn is_missing(path: &Path) -> bool {
    fs::metadata(path).is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
}

fn stored_from_row(
    path: &Path,
    key: &str,
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<Option<StoredTranscript>> {
    let encoded = EncodedTranscript {
        path: key.to_owned(),
        created: row.get(0)?,
        modified: row.get(1)?,
        len: row.get(2)?,
        parsed_len: row.get(3)?,
        fingerprint: row.get(4)?,
        full_read_at: row.get(5)?,
        resumed: row.get(6)?,
        malformed_lines: row.get(7)?,
        rows: row.get(8)?,
    };
    let checksum: Vec<u8> = row.get(9)?;
    if checksum != encoded.checksum() {
        return Ok(None);
    }
    Ok(decode(path, &encoded))
}

fn decode(path: &Path, encoded: &EncodedTranscript) -> Option<StoredTranscript> {
    Some(StoredTranscript {
        path: path.to_path_buf(),
        created: optional_time(encoded.created)?,
        modified: optional_time(encoded.modified)?,
        len: u64::try_from(encoded.len).ok()?,
        parsed_len: u64::try_from(encoded.parsed_len).ok()?,
        fingerprint: encoded.fingerprint.map(i64::cast_unsigned),
        full_read_at: optional_time(encoded.full_read_at)?,
        resumed: encoded.resumed,
        malformed_lines: u32::try_from(encoded.malformed_lines).ok()?,
        rows: decode_rows(&encoded.rows)?,
    })
}

struct EncodedTranscript {
    path: String,
    created: Option<i64>,
    modified: Option<i64>,
    len: i64,
    parsed_len: i64,
    fingerprint: Option<i64>,
    full_read_at: Option<i64>,
    resumed: bool,
    malformed_lines: i64,
    rows: Vec<u8>,
}

impl EncodedTranscript {
    /// SHA-256 over every column, so a damaged row reads as missing instead of
    /// giving wrong models or counts. SQLite itself does not checksum pages.
    fn checksum(&self) -> Vec<u8> {
        let mut hasher = Sha256::new();
        for value in [
            self.created,
            self.modified,
            Some(self.len),
            Some(self.parsed_len),
            self.fingerprint,
            self.full_read_at,
            Some(i64::from(self.resumed)),
            Some(self.malformed_lines),
        ] {
            hasher.update([u8::from(value.is_some())]);
            hasher.update(value.unwrap_or_default().to_le_bytes());
        }
        hasher.update(self.path.len().to_le_bytes());
        hasher.update(&self.path);
        hasher.update(&self.rows);
        hasher.finalize().to_vec()
    }
}

fn encode(transcript: &StoredTranscript) -> Option<EncodedTranscript> {
    Some(EncodedTranscript {
        path: transcript.path.to_str()?.to_owned(),
        created: optional_nanos(transcript.created)?,
        modified: optional_nanos(transcript.modified)?,
        len: i64::try_from(transcript.len).ok()?,
        parsed_len: i64::try_from(transcript.parsed_len).ok()?,
        fingerprint: transcript.fingerprint.map(u64::cast_signed),
        full_read_at: optional_nanos(transcript.full_read_at)?,
        resumed: transcript.resumed,
        malformed_lines: i64::from(transcript.malformed_lines),
        rows: encode_rows(&transcript.rows)?,
    })
}

fn nanos_from_time(time: SystemTime) -> Option<i64> {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).ok(),
        Err(before) => i64::try_from(before.duration().as_nanos())
            .ok()
            .and_then(i64::checked_neg),
    }
}

fn time_from_nanos(nanos: i64) -> Option<SystemTime> {
    let distance = Duration::from_nanos(nanos.unsigned_abs());
    if nanos < 0 {
        UNIX_EPOCH.checked_sub(distance)
    } else {
        UNIX_EPOCH.checked_add(distance)
    }
}

fn optional_nanos(time: Option<SystemTime>) -> Option<Option<i64>> {
    match time {
        Some(time) => Some(Some(nanos_from_time(time)?)),
        None => Some(None),
    }
}

fn optional_time(nanos: Option<i64>) -> Option<Option<SystemTime>> {
    match nanos {
        Some(nanos) => Some(Some(time_from_nanos(nanos)?)),
        None => Some(None),
    }
}

/// Blob layout: magic, string table (count, then length and bytes of each
/// string), then the body (row count and rows). Strings are referred to by
/// index, so a model or session id repeated across rows is stored once.
fn encode_rows(rows: &[ClaudeTranscriptRow]) -> Option<Vec<u8>> {
    let mut encoder = Encoder::default();
    encoder.put_u32(u32::try_from(rows.len()).ok()?);
    for row in rows {
        encoder.row(row)?;
    }
    let mut blob = BLOB_MAGIC.to_vec();
    blob.extend_from_slice(&u32::try_from(encoder.strings.len()).ok()?.to_le_bytes());
    for string in &encoder.strings {
        blob.extend_from_slice(&u32::try_from(string.len()).ok()?.to_le_bytes());
        blob.extend_from_slice(string.as_bytes());
    }
    blob.extend_from_slice(&encoder.body);
    Some(blob)
}

#[derive(Default)]
struct Encoder<'a> {
    strings: Vec<&'a str>,
    indexes: HashMap<&'a str, u32>,
    body: Vec<u8>,
}

impl<'a> Encoder<'a> {
    fn put_u32(&mut self, value: u32) {
        self.body.extend_from_slice(&value.to_le_bytes());
    }

    fn put_u64(&mut self, value: u64) {
        self.body.extend_from_slice(&value.to_le_bytes());
    }

    fn put_i64(&mut self, value: i64) {
        self.body.extend_from_slice(&value.to_le_bytes());
    }

    fn string(&mut self, value: &'a str) -> Option<u32> {
        if let Some(&index) = self.indexes.get(value) {
            return Some(index);
        }
        let index = u32::try_from(self.strings.len())
            .ok()
            .filter(|index| *index != NONE_INDEX)?;
        self.strings.push(value);
        self.indexes.insert(value, index);
        Some(index)
    }

    fn optional_string(&mut self, value: Option<&'a str>) -> Option<u32> {
        match value {
            Some(value) => self.string(value),
            None => Some(NONE_INDEX),
        }
    }

    fn timestamp(&mut self, value: Option<DateTime<Utc>>) -> Option<()> {
        match value {
            Some(value) => {
                self.body.push(1);
                self.put_i64(value.timestamp_nanos_opt()?);
            }
            None => self.body.push(0),
        }
        Some(())
    }

    fn dedup_key(&mut self, key: Option<&'a ClaudeUsageDedupKey>) -> Option<()> {
        match key {
            None => self.body.push(DEDUP_NONE),
            Some(ClaudeUsageDedupKey::Request {
                message_id,
                request_id,
            }) => {
                self.body.push(DEDUP_REQUEST);
                let message_id = self.optional_string(message_id.as_deref())?;
                self.put_u32(message_id);
                let request_id = self.string(request_id)?;
                self.put_u32(request_id);
            }
            Some(ClaudeUsageDedupKey::Session {
                session_id,
                message_id,
            }) => {
                self.body.push(DEDUP_SESSION);
                let session_id = self.string(session_id)?;
                self.put_u32(session_id);
                let message_id = self.string(message_id)?;
                self.put_u32(message_id);
            }
        }
        Some(())
    }

    fn row(&mut self, row: &'a ClaudeTranscriptRow) -> Option<()> {
        match row {
            ClaudeTranscriptRow::Usage(row) => {
                self.body.push(ROW_USAGE);
                let model = self.string(&row.model)?;
                self.put_u32(model);
                self.timestamp(row.timestamp)?;
                self.dedup_key(row.dedup_key.as_ref())?;
                for tokens in [
                    row.input,
                    row.output,
                    row.cache_create,
                    row.cache_create_1h,
                    row.cache_read,
                ] {
                    self.put_u64(tokens);
                }
                let session_id = self.optional_string(row.session_id.as_deref())?;
                self.put_u32(session_id);
                let cwd = self.optional_string(row.cwd.as_deref())?;
                self.put_u32(cwd);
            }
            ClaudeTranscriptRow::Preliminary {
                dedup_key,
                model,
                timestamp,
            } => {
                self.body.push(ROW_PRELIMINARY);
                self.dedup_key(dedup_key.as_ref())?;
                let model = self.string(model)?;
                self.put_u32(model);
                self.timestamp(*timestamp)?;
            }
        }
        Some(())
    }
}

fn decode_rows(blob: &[u8]) -> Option<Vec<ClaudeTranscriptRow>> {
    let mut reader = Reader {
        bytes: blob.strip_prefix(BLOB_MAGIC)?,
    };
    let string_count = usize::try_from(reader.u32()?).ok()?;
    if string_count > reader.bytes.len() / 4 {
        return None;
    }
    let mut strings: Vec<Arc<str>> = Vec::with_capacity(string_count);
    for _ in 0..string_count {
        let len = usize::try_from(reader.u32()?).ok()?;
        strings.push(Arc::from(std::str::from_utf8(reader.take(len)?).ok()?));
    }
    let row_count = usize::try_from(reader.u32()?).ok()?;
    if row_count > reader.bytes.len() {
        return None;
    }
    let mut rows = Vec::with_capacity(row_count);
    for _ in 0..row_count {
        rows.push(reader.row(&strings)?);
    }
    reader.bytes.is_empty().then_some(rows)
}

fn string(strings: &[Arc<str>], index: u32) -> Option<Arc<str>> {
    strings.get(usize::try_from(index).ok()?).cloned()
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl Reader<'_> {
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, tail) = self.bytes.split_first_chunk::<N>()?;
        self.bytes = tail;
        Some(*head)
    }

    fn take(&mut self, len: usize) -> Option<&[u8]> {
        let (head, tail) = self.bytes.split_at_checked(len)?;
        self.bytes = tail;
        Some(head)
    }

    fn u8(&mut self) -> Option<u8> {
        let [byte] = self.array::<1>()?;
        Some(byte)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.array()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.array()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_le_bytes(self.array()?))
    }

    fn optional_string(&mut self, strings: &[Arc<str>]) -> Option<Option<Arc<str>>> {
        match self.u32()? {
            NONE_INDEX => Some(None),
            index => Some(Some(string(strings, index)?)),
        }
    }

    fn timestamp(&mut self) -> Option<Option<DateTime<Utc>>> {
        match self.u8()? {
            0 => Some(None),
            1 => {
                let nanos = self.i64()?;
                let seconds = nanos.div_euclid(NANOS_PER_SECOND);
                let subsecond = u32::try_from(nanos.rem_euclid(NANOS_PER_SECOND)).ok()?;
                Some(Some(DateTime::<Utc>::from_timestamp(seconds, subsecond)?))
            }
            _ => None,
        }
    }

    fn dedup_key(&mut self, strings: &[Arc<str>]) -> Option<Option<ClaudeUsageDedupKey>> {
        match self.u8()? {
            DEDUP_NONE => Some(None),
            DEDUP_REQUEST => {
                let message_id = self.optional_string(strings)?.map(|id| id.to_string());
                let request_id = string(strings, self.u32()?)?.to_string();
                Some(Some(ClaudeUsageDedupKey::Request {
                    message_id,
                    request_id,
                }))
            }
            DEDUP_SESSION => {
                let session_id = string(strings, self.u32()?)?.to_string();
                let message_id = string(strings, self.u32()?)?.to_string();
                Some(Some(ClaudeUsageDedupKey::Session {
                    session_id,
                    message_id,
                }))
            }
            _ => None,
        }
    }

    fn row(&mut self, strings: &[Arc<str>]) -> Option<ClaudeTranscriptRow> {
        match self.u8()? {
            ROW_USAGE => {
                let model = string(strings, self.u32()?)?;
                let timestamp = self.timestamp()?;
                let dedup_key = self.dedup_key(strings)?;
                let input = self.u64()?;
                let output = self.u64()?;
                let cache_create = self.u64()?;
                let cache_create_1h = self.u64()?;
                let cache_read = self.u64()?;
                let session_id = self.optional_string(strings)?;
                let cwd = self.optional_string(strings)?;
                Some(ClaudeTranscriptRow::Usage(ClaudeUsageRow {
                    model,
                    timestamp,
                    dedup_key,
                    input,
                    output,
                    cache_create,
                    cache_create_1h,
                    cache_read,
                    session_id,
                    cwd,
                }))
            }
            ROW_PRELIMINARY => {
                let dedup_key = self.dedup_key(strings)?;
                let model = string(strings, self.u32()?)?;
                let timestamp = self.timestamp()?;
                Some(ClaudeTranscriptRow::Preliminary {
                    dedup_key,
                    model,
                    timestamp,
                })
            }
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "tests/claude_transcript_store.rs"]
mod tests;
