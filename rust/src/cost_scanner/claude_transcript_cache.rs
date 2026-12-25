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
//! Limitation: transcripts are treated as append-only. Only the bytes just
//! before the resume offset are compared, because checking the whole prefix
//! would mean reading the whole file again. An edit earlier in a file that also
//! grew therefore goes unnoticed until [`FULL_READ_INTERVAL`] has passed.

use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};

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
    full_read_at: Option<Instant>,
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
        now: Instant,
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
    fn unchanged_since_full_read(&self, path: &Path, now: Instant) -> bool {
        let recently_read = self
            .full_read_at
            .is_some_and(|read_at| now.saturating_duration_since(read_at) < FULL_READ_INTERVAL);
        if !recently_read || self.parsed_len != self.len {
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
    fn open(&self, path: &Path, now: Instant) -> io::Result<(File, Metadata, bool)> {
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
    fn can_resume(&self, file: &mut File, metadata: &Metadata, now: Instant) -> io::Result<bool> {
        let recently_read = self
            .full_read_at
            .is_some_and(|read_at| now.saturating_duration_since(read_at) < FULL_READ_INTERVAL);
        if !recently_read || self.created != metadata.created().ok() {
            return Ok(false);
        }
        if metadata.len() <= self.len {
            let modified = metadata.modified().ok();
            return Ok(metadata.len() == self.len
                && modified.is_some()
                && modified == self.modified);
        }
        Ok(self.fingerprint.is_some()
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
    let mut hasher = DefaultHasher::new();
    hasher.write(&bytes);
    Ok(hasher.finish())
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

/// The cached transcript for `path`. Its own lock lets concurrent walks wait
/// for one read of the file instead of reading it twice.
pub(super) fn cached_transcript(path: &Path) -> Arc<Mutex<CachedTranscript>> {
    static CACHE: LazyLock<Mutex<TranscriptCache>> = LazyLock::new(Mutex::default);
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .slot(path, Instant::now())
}

#[cfg(test)]
#[path = "tests/claude_transcript_cache.rs"]
mod tests;
