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
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::thread::{self, Scope, ScopedJoinHandle};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use sha2::{Digest, Sha256};

use super::claude_transcript_store::{StoredTranscript, TranscriptStore, WRITE_CHUNK};
use super::claude_usage::{
    ClaudeKeyId, ClaudeUsageDedupKey, ClaudeUsageRow, event_dedup_key, event_model,
};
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
    /// One entry per row: `Some` only for a usage row that carries a dedup key.
    ids: Vec<Option<ClaudeKeyId>>,
    malformed_lines: u32,
}

impl ParsedLines {
    fn push_row(&mut self, row: ClaudeTranscriptRow, id: Option<ClaudeKeyId>) {
        self.rows.push(row);
        self.ids.push(id);
    }

    fn from_rows(rows: Vec<ClaudeTranscriptRow>, malformed_lines: u32) -> Self {
        let ids = rows.iter().map(Self::row_id).collect();
        Self {
            rows,
            ids,
            malformed_lines,
        }
    }

    fn row_id(row: &ClaudeTranscriptRow) -> Option<ClaudeKeyId> {
        match row {
            ClaudeTranscriptRow::Usage(row) => row.dedup_key.as_ref().map(ClaudeUsageDedupKey::id),
            ClaudeTranscriptRow::Preliminary { .. } => None,
        }
    }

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
            self.push_row(
                ClaudeTranscriptRow::Preliminary {
                    dedup_key: event_dedup_key(&event),
                    model: event_model(&event).into(),
                    timestamp: event.parsed_timestamp(),
                },
                None,
            );
        } else if let Some(mut row) = ClaudeUsageRow::from_event(&event) {
            self.share_strings(&mut row);
            let id = row.dedup_key.as_ref().map(ClaudeUsageDedupKey::id);
            self.push_row(ClaudeTranscriptRow::Usage(row), id);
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
    /// The id of the store that holds this file and the state it holds: set when
    /// the store loads it and when a save of this state is queued, and cleared
    /// when that save fails. Not stored.
    saved: Option<(i64, TranscriptHeader)>,
    /// Set once this process has tried to load the file from the store, so
    /// concurrent walks do not load it again. Not stored.
    load_tried: bool,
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
                let load_tried = self.load_tried;
                *self = Self {
                    load_tried,
                    ..Self::default()
                };
                return Err(error);
            }
        };
        if !can_resume {
            // The store was already consulted for this slot. A fresh read must
            // not make the next walk load the same file again.
            let load_tried = self.load_tried;
            *self = Self {
                full_read_at: Some(now),
                created: before.created().ok(),
                load_tried,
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

    pub(super) fn rows_with_ids(
        &self,
    ) -> impl Iterator<Item = (&ClaudeTranscriptRow, Option<ClaudeKeyId>)> {
        self.lines
            .rows
            .iter()
            .zip(self.lines.ids.iter().copied())
            .chain(
                self.unterminated
                    .rows
                    .iter()
                    .zip(self.unterminated.ids.iter().copied()),
            )
    }

    #[cfg(test)]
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

    fn from_stored(stored: StoredTranscript, store_id: i64) -> Self {
        let mut transcript = Self {
            full_read_at: stored.full_read_at,
            resumed: stored.resumed,
            created: stored.created,
            len: stored.len,
            modified: stored.modified,
            parsed_len: stored.parsed_len,
            fingerprint: stored.fingerprint,
            lines: ParsedLines::from_rows(stored.rows, stored.malformed_lines),
            ..Self::default()
        };
        transcript.saved = Some((store_id, transcript.header()));
        transcript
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

/// Drop the in-memory transcripts under `root`, as a new process starts with
/// none. Other tests share the cache, so theirs stay.
#[cfg(test)]
pub(super) fn forget_cached_transcripts(root: &Path) {
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.slots.retain(|path, _| !path.starts_with(root));
}

/// Chunks that may wait in the queue between a walk and its writer. A full
/// queue makes the walk wait for the writer.
const WRITE_QUEUE_CHUNKS: usize = 4;

#[cfg(test)]
thread_local! {
    /// Time this thread spent blocked on a full writer queue, for tests.
    static QUEUE_WAIT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// Carries a walk's transcripts to the on-disk store. Loads run on the walk's
/// thread before any save. Saves are encoded and written on one writer thread
/// per walk, started at the first save and joined before the walk returns.
/// Without a store every call does nothing.
pub(super) struct TranscriptPersistence<'scope, 'env: 'scope> {
    scope: &'scope Scope<'scope, 'env>,
    writer: Writer<'scope>,
    /// Id of the open store, kept here because the writer thread owns the store.
    store_id: i64,
    loads_enabled: bool,
    /// Changed transcripts not yet sent, with the slot to clear if the write fails.
    dirty: Vec<(StoredTranscript, Slot)>,
    /// Sent chunks whose written flags arrive when the writer stops, in send order.
    in_flight: Vec<Vec<Slot>>,
}

type Slot = Arc<Mutex<CachedTranscript>>;

enum Writer<'scope> {
    /// No save yet. The store stays here so loads can use it.
    Idle(TranscriptStore),
    Running {
        queue: SyncSender<Vec<StoredTranscript>>,
        handle: ScopedJoinHandle<'scope, Vec<Vec<bool>>>,
    },
    /// No more saves: there is no store, the writer could not start, or the walk closed.
    Done,
}

/// Delete the rows of deleted files from the store at `path`, for a walk that
/// finds no Claude folder and so never opens it. A missing store stays missing.
pub(super) fn prune_existing_store(path: &Path) {
    if path.exists()
        && let Err(error) = TranscriptStore::open_and_prune(path, SystemTime::now())
    {
        tracing::warn!(error = %error, "Claude transcript store could not be pruned");
    }
}

impl<'scope, 'env: 'scope> TranscriptPersistence<'scope, 'env> {
    /// Open the store at `path`. A store that cannot be opened or pruned is
    /// logged and skipped for the walk.
    pub(super) fn open(scope: &'scope Scope<'scope, 'env>, path: Option<&Path>) -> Self {
        let store = path.and_then(|path| {
            TranscriptStore::open_and_prune(path, SystemTime::now())
                .inspect_err(|error| {
                    tracing::warn!(error = %error, "Claude transcript store unavailable");
                })
                .ok()
        });
        let store_id = store.as_ref().map_or(0, TranscriptStore::id);
        let writer = store.map_or(Writer::Done, Writer::Idle);
        Self {
            scope,
            writer,
            store_id,
            loads_enabled: true,
            dirty: Vec::new(),
            in_flight: Vec::new(),
        }
    }

    /// Take `path` for a walk. A transcript this process has not read yet is
    /// loaded from the store first, so the refresh that follows decides whether
    /// the stored rows still hold. Every call runs before the first `finish`,
    /// so loads never race the writer.
    pub(super) fn prepare(&mut self, path: &Path) {
        let slot = cached_transcript(path);
        let mut transcript = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if !transcript.load_tried {
            if let Some(stored) = self.load(path) {
                *transcript = CachedTranscript::from_stored(stored, self.store_id);
            }
            transcript.load_tried = true;
        }
    }

    fn load(&mut self, path: &Path) -> Option<StoredTranscript> {
        let Writer::Idle(store) = &self.writer else {
            return None;
        };
        if !self.loads_enabled {
            return None;
        }
        count_io(path, true);
        match store.load(path) {
            Ok(stored) => stored,
            Err(error) => {
                tracing::warn!(error = %error, "Claude transcript load failed; no more loads this scan");
                self.loads_enabled = false;
                if error.is_damage() {
                    self.rebuild_store();
                }
                None
            }
        }
    }

    /// Swap a damaged store for an empty one, so this walk's saves fill it again.
    fn rebuild_store(&mut self) {
        let Writer::Idle(store) = std::mem::replace(&mut self.writer, Writer::Done) else {
            return;
        };
        match store.rebuild() {
            Ok(store) => {
                self.store_id = store.id();
                self.writer = Writer::Idle(store);
            }
            Err(error) => {
                tracing::warn!(error = %error, "Damaged Claude transcript store not rebuilt");
            }
        }
    }

    /// Queue the transcript of `path` for the store when this store does not
    /// hold its current state. The queue is sent every WRITE_CHUNK transcripts.
    pub(super) fn finish(&mut self, path: &Path) {
        if matches!(self.writer, Writer::Done) {
            return;
        }
        // Looked up again, so a slot that replaced the prepared one is saved.
        let slot = cached_transcript(path);
        let changed = {
            let mut transcript = slot.lock().unwrap_or_else(PoisonError::into_inner);
            let current = Some((self.store_id, transcript.header()));
            if transcript.saved == current {
                None
            } else {
                transcript.saved = current;
                Some(transcript.to_stored(path))
            }
        };
        if let Some(stored) = changed {
            self.dirty.push((stored, slot));
            if self.dirty.len() >= WRITE_CHUNK {
                self.send_chunk();
            }
        }
    }

    /// Send the queued transcripts to the writer, starting it on the first call.
    fn send_chunk(&mut self) {
        let pending = std::mem::replace(&mut self.dirty, Vec::with_capacity(WRITE_CHUNK));
        let (chunk, slots): (Vec<StoredTranscript>, Vec<Slot>) = pending.into_iter().unzip();
        if matches!(self.writer, Writer::Idle(_)) {
            self.start_writer();
        }
        let Writer::Running { queue, .. } = &self.writer else {
            forget_saves(&slots);
            return;
        };
        let waited = Instant::now();
        let sent = queue.send(chunk).is_ok();
        note_queue_wait(waited.elapsed());
        if sent {
            self.in_flight.push(slots);
        } else {
            forget_saves(&slots);
            self.stop_writer();
        }
    }

    fn start_writer(&mut self) {
        let Writer::Idle(store) = std::mem::replace(&mut self.writer, Writer::Done) else {
            return;
        };
        let (queue, chunks) = sync_channel(WRITE_QUEUE_CHUNKS);
        let spawned = thread::Builder::new()
            .name("claude-transcript-writer".to_owned())
            .spawn_scoped(self.scope, move || write_chunks(store, chunks));
        match spawned {
            Ok(handle) => self.writer = Writer::Running { queue, handle },
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Claude transcript store writer unavailable; this scan does not save"
                );
            }
        }
    }

    /// Stop the writer and wait for it. A transcript that was not written is
    /// marked unsaved, so the next walk saves it again. A writer that panicked
    /// is logged, and the scan keeps its result.
    fn stop_writer(&mut self) {
        let in_flight = std::mem::take(&mut self.in_flight);
        let Writer::Running { queue, handle } = std::mem::replace(&mut self.writer, Writer::Done)
        else {
            return;
        };
        drop(queue);
        match handle.join() {
            Ok(results) => {
                for (index, slots) in in_flight.iter().enumerate() {
                    let flags = results.get(index);
                    for (position, slot) in slots.iter().enumerate() {
                        let written = flags.and_then(|flags| flags.get(position)).copied();
                        if written != Some(true) {
                            forget_saves(std::slice::from_ref(slot));
                        }
                    }
                }
            }
            Err(_) => {
                tracing::warn!("Claude transcript store writer stopped unexpectedly");
                for slots in &in_flight {
                    forget_saves(slots);
                }
            }
        }
    }

    /// Send what is queued and wait for the writer. Called at the end of every
    /// walk, including one that was cancelled.
    pub(super) fn close(&mut self) {
        if !self.dirty.is_empty() {
            self.send_chunk();
        }
        self.stop_writer();
    }
}

/// Clear the saved marker of transcripts that were not written, so a later
/// walk saves them again. Clearing a marker only costs one extra save.
fn forget_saves(slots: &[Slot]) {
    for slot in slots {
        slot.lock().unwrap_or_else(PoisonError::into_inner).saved = None;
    }
}

/// Encode and write each chunk, and return one written flag per transcript.
/// After the first store error the chunks are received and reported as not
/// written, so the walk never waits on a dead writer.
fn write_chunks(store: TranscriptStore, chunks: Receiver<Vec<StoredTranscript>>) -> Vec<Vec<bool>> {
    let mut store = Some(store);
    let mut results = Vec::new();
    for chunk in chunks {
        let written = match store.as_mut() {
            None => vec![false; chunk.len()],
            Some(active) => {
                for stored in &chunk {
                    count_io(&stored.path, false);
                }
                match active.save(&chunk) {
                    Ok(written) => written,
                    Err(error) => {
                        tracing::warn!(error = %error, "Claude transcript store disabled for this scan");
                        let failed = store.take();
                        // An empty store has a new id, so the next walk saves
                        // every transcript to it.
                        if error.is_damage()
                            && let Some(Err(error)) = failed.map(TranscriptStore::rebuild)
                        {
                            tracing::warn!(error = %error, "Damaged Claude transcript store not rebuilt");
                        }
                        vec![false; chunk.len()]
                    }
                }
            }
        };
        results.push(written);
    }
    results
}

#[cfg(test)]
fn note_queue_wait(waited: Duration) {
    QUEUE_WAIT.with(|total| total.set(total.get().saturating_add(waited)));
}

#[cfg(not(test))]
fn note_queue_wait(_waited: Duration) {}

/// Return and reset the time this thread spent waiting on the writer queue.
#[cfg(test)]
pub(super) fn take_queue_wait() -> Duration {
    QUEUE_WAIT.with(|total| total.replace(Duration::ZERO))
}

/// Waits until a read-ahead worker has parsed `path` into the cache. The lock
/// is taken only after that worker's read ends, so the cache holds the file's
/// contents as read so far.
#[cfg(test)]
pub(super) fn wait_until_read(path: &Path) {
    let deadline = Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let transcript = cached_transcript(path);
        let read = transcript
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .bytes_read
            > 0;
        if read {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{} was not read ahead within 10 s",
            path.display()
        );
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
}

#[cfg(test)]
#[path = "tests/claude_transcript_cache.rs"]
mod tests;

/// Loads and saves per transcript file, for tests.
#[cfg(test)]
static IO_COUNTS: LazyLock<Mutex<HashMap<PathBuf, (u32, u32)>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[cfg(test)]
fn count_io(path: &Path, is_load: bool) {
    let mut counts = IO_COUNTS.lock().unwrap_or_else(PoisonError::into_inner);
    let entry = counts.entry(path.to_path_buf()).or_insert((0, 0));
    if is_load {
        entry.0 += 1;
    } else {
        entry.1 += 1;
    }
}

#[cfg(not(test))]
fn count_io(_path: &Path, _is_load: bool) {}

/// Take the load and save counts recorded so far, for each file.
#[cfg(test)]
pub(super) fn take_io_counts() -> Vec<(PathBuf, (u32, u32))> {
    let mut counts = IO_COUNTS.lock().unwrap_or_else(PoisonError::into_inner);
    counts.drain().collect()
}
