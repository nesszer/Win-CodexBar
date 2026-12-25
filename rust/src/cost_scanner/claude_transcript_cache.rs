//! In-memory cache of parsed Claude transcripts.
//!
//! One Usage & Spend build walks the same transcripts several times (7 days,
//! 30 days, the selected period, the year grid, the trend), and the build
//! repeats on every provider refresh. The cache keeps each file's usage rows,
//! so a walk reads only the bytes appended since the previous one.
//!
//! Rows are kept unpriced, unfiltered and in file order. The reporting window,
//! de-duplication and pricing are applied on every walk, so a walk over cached
//! rows returns what a full read would.
//!
//! Limitation: transcripts are treated as append-only. When a file has grown,
//! only the bytes just before the resume offset are compared, because checking
//! the whole prefix would mean reading the whole file again. An edit earlier in
//! such a file goes unnoticed until [`FULL_READ_INTERVAL`] has passed since its
//! last full read. A file that has not grown since its last full read is trusted
//! while its creation time, length and modification time match.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use super::claude_transcript_store::{StoreError, StoredTranscript, TranscriptStore, WRITE_CHUNK};
use super::claude_usage::{ClaudeUsageDedupKey, ClaudeUsageRow, event_dedup_key, event_model};
use super::{ClaudeEvent, is_cancelled, is_preliminary_claude_usage};

/// Transcripts no walk asked for in this long are dropped from memory.
const UNUSED_TRANSCRIPT_TTL: Duration = Duration::from_secs(60 * 60);

/// Longest a transcript is trusted before it is read in full again.
const FULL_READ_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// Bytes before the resume offset that must be unchanged to resume there.
const RESUME_FINGERPRINT_BYTES: u64 = 4096;

const READ_BUFFER_BYTES: usize = 256 * 1024;

/// One transcript line that matters to the cost scan.
#[derive(Debug, Clone)]
pub(super) enum ClaudeTranscriptRow {
    Usage(ClaudeUsageRow),
    /// A proxy's preliminary usage row; see `claude_incomplete`.
    Preliminary {
        dedup_key: Option<ClaudeUsageDedupKey>,
        model: Arc<str>,
        timestamp: Option<DateTime<Utc>>,
    },
}

/// Parsed lines in file order.
#[derive(Debug, Default)]
struct ParsedLines {
    rows: Vec<ClaudeTranscriptRow>,
    malformed_lines: u32,
}

impl ParsedLines {
    fn push_line(&mut self, line: &[u8]) {
        let Ok(line) = std::str::from_utf8(line) else {
            self.malformed_lines = self.malformed_lines.saturating_add(1);
            return;
        };
        if line.trim().is_empty() {
            return;
        }
        let Ok(event) = serde_json::from_str::<ClaudeEvent>(line) else {
            self.malformed_lines = self.malformed_lines.saturating_add(1);
            return;
        };
        if event.is_vertex_ai_usage_entry() {
            return;
        }
        if is_preliminary_claude_usage(&event) {
            self.rows.push(ClaudeTranscriptRow::Preliminary {
                dedup_key: event_dedup_key(&event),
                model: event_model(&event).into(),
                timestamp: event.parsed_timestamp(),
            });
        } else if let Some(mut row) = ClaudeUsageRow::from_event(&event) {
            self.share_strings(&mut row);
            self.rows.push(ClaudeTranscriptRow::Usage(row));
        }
    }

    /// Neighbouring rows nearly always repeat the model, session and working
    /// directory, so they share one allocation.
    fn share_strings(&self, row: &mut ClaudeUsageRow) {
        let Some(ClaudeTranscriptRow::Usage(previous)) = self.rows.last() else {
            return;
        };
        if previous.model == row.model {
            row.model = previous.model.clone();
        }
        if previous.session_id == row.session_id {
            row.session_id = previous.session_id.clone();
        }
        if previous.cwd == row.cwd {
            row.cwd = previous.cwd.clone();
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Files opened by this thread, so a test can tell whether a walk opened one.
    static OPENS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// The parsed state of one transcript file.
#[derive(Debug, Default)]
pub(super) struct CachedTranscript {
    /// When the file was last read from the start.
    full_read_at: Option<SystemTime>,
    /// Set when the file grew after `full_read_at`. Such a file is read in full
    /// again once [`FULL_READ_INTERVAL`] has passed.
    resumed: bool,
    created: Option<SystemTime>,
    /// File length and modification time as of the last read.
    len: u64,
    modified: Option<SystemTime>,
    /// End of the last newline-terminated line in `lines`.
    parsed_len: u64,
    /// [`resume_fingerprint`] at `parsed_len`.
    fingerprint: Option<u64>,
    lines: ParsedLines,
    /// A final line without a newline yet. It may still be growing, so every
    /// refresh reads it again.
    unterminated: ParsedLines,
    #[cfg(test)]
    bytes_read: u64,
}

impl CachedTranscript {
    /// Bring the rows up to date with the file. A file that cannot be opened or
    /// compared with the cached rows leaves none; a later read error leaves the
    /// rows read so far in place.
    pub(super) fn refresh(
        &mut self,
        path: &Path,
        now: SystemTime,
        cancel: Option<&AtomicBool>,
    ) -> io::Result<()> {
        self.unterminated = ParsedLines::default();
        if self.unchanged_since_full_read(path, now) {
            return Ok(());
        }
        let (mut file, before, can_resume) = match self.open(path, now) {
            Ok(opened) => opened,
            Err(error) => {
                *self = Self::default();
                return Err(error);
            }
        };
        if !can_resume {
            *self = Self {
                full_read_at: Some(now),
                created: before.created().ok(),
                ..Self::default()
            };
        }
        if can_resume && before.len() > self.len {
            self.resumed = true;
        }
        self.len = before.len();
        self.modified = before.modified().ok();
        if self.parsed_len == before.len() {
            return Ok(());
        }

        file.seek(SeekFrom::Start(self.parsed_len))?;
        let end = self.read_lines(
            &mut BufReader::with_capacity(READ_BUFFER_BYTES, &mut file),
            cancel,
        );
        self.fingerprint = resume_fingerprint(&mut file, self.parsed_len).ok();
        let end = end?;
        // The file may have grown during the read. Record the state that
        // matches the bytes consumed, or the next refresh would see a changed
        // time at an unchanged length and start over.
        if let Some(end) = end
            && let Ok(after) = file.metadata()
        {
            self.len = end;
            if after.len() == end {
                self.modified = after.modified().ok();
            }
        }
        Ok(())
    }

    /// Whether the file still looks exactly as it did at the last full read and
    /// every cached line is already parsed, so the rows stand without opening
    /// the file. A missing file or any other difference takes the full path.
    fn unchanged_since_full_read(&self, path: &Path, now: SystemTime) -> bool {
        let recently_read = self.full_read_at.is_some_and(|read_at| {
            now.duration_since(read_at)
                .is_ok_and(|age| age < FULL_READ_INTERVAL)
        });
        if self.full_read_at.is_none()
            || (self.resumed && !recently_read)
            || self.parsed_len != self.len
        {
            return false;
        }
        let Ok(metadata) = std::fs::metadata(path) else {
            return false;
        };
        let modified = metadata.modified().ok();
        metadata.len() == self.len
            && metadata.created().ok() == self.created
            && modified.is_some()
            && modified == self.modified
    }

    /// Open the file and tell whether the cached lines can be resumed.
    fn open(&self, path: &Path, now: SystemTime) -> io::Result<(File, Metadata, bool)> {
        #[cfg(test)]
        {
            OPENS.with(|opens| opens.set(opens.get() + 1));
        }
        let mut file = File::open(path)?;
        let metadata = file.metadata()?;
        let can_resume = self.can_resume(&mut file, &metadata, now)?;
        Ok((file, metadata, can_resume))
    }

    /// Whether the cached lines are still a prefix of the file, as far as the
    /// module's append-only assumption allows telling.
    fn can_resume(
        &self,
        file: &mut File,
        metadata: &Metadata,
        now: SystemTime,
    ) -> io::Result<bool> {
        let recently_read = self.full_read_at.is_some_and(|read_at| {
            now.duration_since(read_at)
                .is_ok_and(|age| age < FULL_READ_INTERVAL)
        });
        if self.created != metadata.created().ok() {
            return Ok(false);
        }
        if metadata.len() <= self.len {
            let modified = metadata.modified().ok();
            let unchanged =
                metadata.len() == self.len && modified.is_some() && modified == self.modified;
            return Ok(unchanged && (recently_read || !self.resumed));
        }
        Ok(recently_read
            && self.fingerprint.is_some()
            && self.fingerprint == Some(resume_fingerprint(file, self.parsed_len)?))
    }

    /// Parse to the end of `reader`, which starts at `parsed_len`. Returns the
    /// offset reached, or `None` when the scan was cancelled first.
    fn read_lines(
        &mut self,
        reader: &mut impl BufRead,
        cancel: Option<&AtomicBool>,
    ) -> io::Result<Option<u64>> {
        let mut line = Vec::new();
        loop {
            if is_cancelled(cancel) {
                return Ok(None);
            }
            line.clear();
            let read = reader.read_until(b'\n', &mut line)? as u64;
            if read == 0 {
                return Ok(Some(self.parsed_len));
            }
            #[cfg(test)]
            {
                self.bytes_read += read;
            }
            let terminated = line.last() == Some(&b'\n');
            let text = line.strip_suffix(b"\n").unwrap_or(&line);
            let text = text.strip_suffix(b"\r").unwrap_or(text);
            if !terminated {
                self.unterminated.push_line(text);
                return Ok(Some(self.parsed_len + read));
            }
            self.lines.push_line(text);
            self.parsed_len += read;
        }
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = &ClaudeTranscriptRow> {
        self.lines.rows.iter().chain(&self.unterminated.rows)
    }

    pub(super) fn malformed_lines(&self) -> u32 {
        self.lines
            .malformed_lines
            .saturating_add(self.unterminated.malformed_lines)
    }
}

/// Hash of the last [`RESUME_FINGERPRINT_BYTES`] before `end`.
fn resume_fingerprint(file: &mut File, end: u64) -> io::Result<u64> {
    let start = end.saturating_sub(RESUME_FINGERPRINT_BYTES);
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(end - start).read_to_end(&mut bytes)?;
    let digest = Sha256::digest(&bytes);
    Ok(digest
        .iter()
        .take(8)
        .fold(0u64, |hash, byte| (hash << 8) | u64::from(*byte)))
}

/// The file state that the store keeps beside a transcript's rows.
#[derive(Debug, Clone, PartialEq)]
struct TranscriptHeader {
    full_read_at: Option<SystemTime>,
    resumed: bool,
    created: Option<SystemTime>,
    len: u64,
    modified: Option<SystemTime>,
    parsed_len: u64,
    fingerprint: Option<u64>,
}

impl CachedTranscript {
    fn header(&self) -> TranscriptHeader {
        TranscriptHeader {
            full_read_at: self.full_read_at,
            resumed: self.resumed,
            created: self.created,
            len: self.len,
            modified: self.modified,
            parsed_len: self.parsed_len,
            fingerprint: self.fingerprint,
        }
    }

    fn from_stored(stored: StoredTranscript) -> Self {
        Self {
            full_read_at: stored.full_read_at,
            resumed: stored.resumed,
            created: stored.created,
            len: stored.len,
            modified: stored.modified,
            parsed_len: stored.parsed_len,
            fingerprint: stored.fingerprint,
            lines: ParsedLines {
                rows: stored.rows,
                malformed_lines: stored.malformed_lines,
            },
            ..Self::default()
        }
    }

    /// The stored form keeps only the newline-terminated lines.
    fn to_stored(&self, path: &Path) -> StoredTranscript {
        StoredTranscript {
            path: path.to_path_buf(),
            created: self.created,
            modified: self.modified,
            len: self.len,
            parsed_len: self.parsed_len,
            fingerprint: self.fingerprint,
            full_read_at: self.full_read_at,
            resumed: self.resumed,
            malformed_lines: self.lines.malformed_lines,
            rows: self.lines.rows.clone(),
        }
    }
}

struct CacheSlot {
    transcript: Arc<Mutex<CachedTranscript>>,
    last_used: Instant,
}

#[derive(Default)]
struct TranscriptCache {
    slots: HashMap<PathBuf, CacheSlot>,
    last_prune: Option<Instant>,
}

impl TranscriptCache {
    fn slot(&mut self, path: &Path, now: Instant) -> Arc<Mutex<CachedTranscript>> {
        let prune_due = self
            .last_prune
            .is_none_or(|last| now.saturating_duration_since(last) >= UNUSED_TRANSCRIPT_TTL);
        if prune_due {
            self.slots.retain(|_, slot| {
                now.saturating_duration_since(slot.last_used) < UNUSED_TRANSCRIPT_TTL
            });
            self.last_prune = Some(now);
        }
        if let Some(slot) = self.slots.get_mut(path) {
            slot.last_used = now;
            return slot.transcript.clone();
        }
        let transcript = Arc::<Mutex<CachedTranscript>>::default();
        self.slots.insert(
            path.to_path_buf(),
            CacheSlot {
                transcript: transcript.clone(),
                last_used: now,
            },
        );
        transcript
    }
}

static CACHE: LazyLock<Mutex<TranscriptCache>> = LazyLock::new(Mutex::default);

/// The cached transcript for `path`. Its own lock lets concurrent walks wait
/// for one read of the file instead of reading it twice.
pub(super) fn cached_transcript(path: &Path) -> Arc<Mutex<CachedTranscript>> {
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .slot(path, Instant::now())
}

/// Drop every in-memory transcript, as a new process starts with none.
#[cfg(test)]
pub(super) fn forget_cached_transcripts() {
    *CACHE.lock().unwrap_or_else(PoisonError::into_inner) = TranscriptCache::default();
}

/// Carries a walk's transcripts to the on-disk store. Without a store every
/// call does nothing and the scan runs in memory as before.
pub(super) struct TranscriptPersistence {
    store: Option<TranscriptStore>,
    dirty: Vec<StoredTranscript>,
}

/// One transcript taken for a walk, with its header from before the walk read it.
pub(super) struct PreparedTranscript {
    path: PathBuf,
    slot: Arc<Mutex<CachedTranscript>>,
    before: TranscriptHeader,
}

impl TranscriptPersistence {
    /// Open the store at `path`. A store that cannot be opened or pruned is
    /// logged and skipped for the walk.
    pub(super) fn open(path: Option<&Path>) -> Self {
        let mut persistence = Self {
            store: None,
            dirty: Vec::new(),
        };
        if let Some(path) = path {
            let opened = TranscriptStore::open(path).and_then(|mut store| {
                store.prune_missing_files(SystemTime::now())?;
                Ok(store)
            });
            match opened {
                Ok(store) => persistence.store = Some(store),
                Err(error) => tracing::warn!(error = %error, "Claude transcript store unavailable"),
            }
        }
        persistence
    }

    /// Take `path` for a walk. A transcript this process has not read yet is
    /// loaded from the store first, so the refresh that follows decides whether
    /// the stored rows still hold.
    pub(super) fn prepare(&mut self, path: &Path) -> PreparedTranscript {
        let slot = cached_transcript(path);
        let before = {
            let mut transcript = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if transcript.full_read_at.is_none() {
                let loaded = self.store.as_ref().map(|store| store.load(path));
                match loaded {
                    Some(Ok(Some(stored))) => *transcript = CachedTranscript::from_stored(stored),
                    Some(Err(error)) => self.disable(&error),
                    Some(Ok(None)) | None => {}
                }
            }
            transcript.header()
        };
        PreparedTranscript {
            path: path.to_path_buf(),
            slot,
            before,
        }
    }

    /// Queue `prepared` for the store when the walk changed its state. The
    /// queue is written every WRITE_CHUNK transcripts.
    pub(super) fn finish(&mut self, prepared: PreparedTranscript) {
        if self.store.is_none() {
            return;
        }
        let changed = {
            let transcript = prepared.slot.lock().unwrap_or_else(PoisonError::into_inner);
            (transcript.header() != prepared.before).then(|| transcript.to_stored(&prepared.path))
        };
        if let Some(stored) = changed {
            self.dirty.push(stored);
            if self.dirty.len() >= WRITE_CHUNK {
                self.flush();
            }
        }
    }

    /// Write the queued transcripts. Called at the end of a walk, including one
    /// that was cancelled.
    pub(super) fn flush(&mut self) {
        if let Some(store) = self.store.as_mut() {
            let result = store.save(&self.dirty);
            self.dirty.clear();
            if let Err(error) = result {
                self.disable(&error);
            }
        }
    }

    fn disable(&mut self, error: &StoreError) {
        tracing::warn!(error = %error, "Claude transcript store disabled for this scan");
        self.store = None;
        self.dirty.clear();
    }
}

#[cfg(test)]
#[path = "tests/claude_transcript_cache.rs"]
mod tests;
