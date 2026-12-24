//! Archived Codex rollouts: the `X.jsonl.zst` twin of a missing `X.jsonl`.
//!
//! Codex compresses a finished rollout into `X.jsonl.zst` and deletes the
//! plain file. The scanner decodes the twin on demand so the usage survives a
//! cost-cache reset; decoded bytes are never written anywhere.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ruzstd::decoding::{FrameDecoder, StreamingDecoder};

/// Hard cap on decompressed bytes read from one archived rollout. Past it the
/// stream reports EOF and the parse is treated as truncated.
pub(crate) const CODEX_ZST_MAX_DECOMPRESSED_BYTES: u64 = 256 * 1024 * 1024;

/// The `.zst` twin of a rollout path: `X.jsonl` -> `X.jsonl.zst`.
pub(crate) fn codex_zst_twin_path(path: &Path) -> PathBuf {
    let mut twin = path.as_os_str().to_os_string();
    twin.push(".zst");
    PathBuf::from(twin)
}

/// Whether `path` is a `*.jsonl` rollout, the only shape with a `.zst` twin.
fn is_jsonl_rollout(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("jsonl"))
}

/// The rollout a directory entry stands for: `X.jsonl` itself, or — for an
/// `X.jsonl.zst` archive whose plain twin is confirmed missing — the plain
/// `X.jsonl` the archive replaces. The plain file wins when both exist, so a
/// rollout is never listed twice. `None` for other entries and for archives
/// whose plain file is present or cannot be confirmed absent.
pub(crate) fn codex_listing_rollout_path(path: &Path) -> Option<PathBuf> {
    if is_jsonl_rollout(path) {
        return Some(path.to_path_buf());
    }
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zst"))
    {
        return None;
    }
    let name = path.file_name()?.to_str()?;
    let plain_name = name.get(..name.len().checked_sub(4)?)?;
    let stem = plain_name.get(plain_name.len().checked_sub(6)?..)?;
    if !stem.eq_ignore_ascii_case(".jsonl") {
        return None;
    }
    let plain = path.with_file_name(plain_name);
    match fs::symlink_metadata(&plain) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Some(plain),
        _ => None,
    }
}

/// The readable source behind a rollout path and its metadata: the plain
/// `X.jsonl` when present, else its `X.jsonl.zst` twin when that is a regular
/// file. The returned path is the file the metadata describes — the twin for
/// an archived rollout — so callers keying freshness on file identity stay
/// consistent. `None` when neither source exists or the twin is not a file.
pub(crate) fn codex_rollout_source(path: &Path) -> Option<(PathBuf, fs::Metadata)> {
    match fs::metadata(path) {
        Ok(metadata) => return Some((path.to_path_buf(), metadata)),
        Err(error) if !(error.kind() == io::ErrorKind::NotFound && is_jsonl_rollout(path)) => {
            return None;
        }
        Err(_) => {}
    }
    let twin = codex_zst_twin_path(path);
    match fs::metadata(&twin) {
        Ok(metadata) if metadata.is_file() => Some((twin, metadata)),
        _ => None,
    }
}

/// `Read` adapter that yields at most `limit` bytes, then EOF. `truncated`
/// records that the inner stream had bytes left when the cap was reached, so
/// a stream ending exactly at the cap is not mistaken for a cut one.
struct CappedRead<R> {
    inner: R,
    remaining: u64,
    done: bool,
    truncated: bool,
}

impl<R: Read> Read for CappedRead<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.done {
            return Ok(0);
        }
        if self.remaining == 0 {
            self.done = true;
            let mut probe = [0_u8; 1];
            if self.inner.read(&mut probe)? > 0 {
                self.truncated = true;
            }
            return Ok(0);
        }
        let want = usize::try_from(self.remaining)
            .unwrap_or(usize::MAX)
            .min(buf.len());
        let read = self.inner.read(&mut buf[..want])?;
        self.remaining = self
            .remaining
            .saturating_sub(u64::try_from(read).unwrap_or(u64::MAX));
        Ok(read)
    }
}

/// Buffered reader over the decompressed bytes of an `X.jsonl.zst` archive,
/// capped at a fixed number of decompressed bytes.
pub(crate) struct CodexZstReader {
    reader: BufReader<CappedRead<StreamingDecoder<BufReader<File>, FrameDecoder>>>,
}

impl CodexZstReader {
    /// Open with the production decompressed-byte cap.
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        Self::open_with_limit(path, CODEX_ZST_MAX_DECOMPRESSED_BYTES)
    }

    /// Open with an explicit decompressed-byte cap (tests use small caps).
    pub(crate) fn open_with_limit(path: &Path, limit: u64) -> io::Result<Self> {
        let file = File::open(path)?;
        let decoder = StreamingDecoder::new(BufReader::new(file))
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        Ok(Self {
            reader: BufReader::new(CappedRead {
                inner: decoder,
                remaining: limit,
                done: false,
                truncated: false,
            }),
        })
    }

    /// Whether the decompressed-byte cap cut the stream short of its real end.
    pub(crate) fn truncated(&self) -> bool {
        self.reader.get_ref().truncated
    }
}

impl Read for CodexZstReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.reader.read(buf)
    }
}

/// Outcome of measuring the decompressed length of an `X.jsonl.zst` archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CodexZstLength {
    /// The archive decoded to exactly this many decompressed bytes.
    Bytes(u64),
    /// The stream still had bytes past `limit` (a truncated read is not a
    /// length).
    OverLimit,
    /// The archive could not be opened or decoded.
    Unreadable,
    /// The scan was cancelled before the length was known.
    Cancelled,
}

/// Decompressed length of an `X.jsonl.zst` archive, or why it has no length:
/// `Unreadable` when it cannot be opened or decoded, `OverLimit` when its
/// stream exceeds `limit` (a truncated read is not a length). The second value
/// is the decompressed bytes read to find out.
pub(crate) fn codex_zst_decompressed_len(
    path: &Path,
    limit: u64,
    cancel: Option<&AtomicBool>,
) -> (CodexZstLength, u64) {
    let Ok(mut reader) = CodexZstReader::open_with_limit(path, limit) else {
        return (CodexZstLength::Unreadable, 0);
    };
    let mut buf = [0_u8; 16 * 1024];
    let mut total = 0_u64;
    loop {
        if cancel.is_some_and(|flag| flag.load(Ordering::Relaxed)) {
            return (CodexZstLength::Cancelled, total);
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(read) => total = total.saturating_add(u64::try_from(read).unwrap_or(u64::MAX)),
            Err(_) => return (CodexZstLength::Unreadable, total),
        }
    }
    let length = if reader.truncated() {
        CodexZstLength::OverLimit
    } else {
        CodexZstLength::Bytes(total)
    };
    (length, total)
}

impl BufRead for CodexZstReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.reader.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.reader.consume(amount)
    }
}

/// Reader over a Codex rollout: the plain `X.jsonl` when present, else its
/// decompressed `X.jsonl.zst` twin.
pub(crate) enum CodexRolloutReader {
    Plain(BufReader<File>),
    Zst(Box<CodexZstReader>),
}

impl CodexRolloutReader {
    /// Whether the decompressed-byte cap cut the stream short of its real end.
    pub(crate) fn truncated(&self) -> bool {
        match self {
            Self::Plain(_) => false,
            Self::Zst(reader) => reader.truncated(),
        }
    }
}

impl Read for CodexRolloutReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(reader) => reader.read(buf),
            Self::Zst(reader) => reader.read(buf),
        }
    }
}

impl BufRead for CodexRolloutReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        match self {
            Self::Plain(reader) => reader.fill_buf(),
            Self::Zst(reader) => reader.fill_buf(),
        }
    }

    fn consume(&mut self, amount: usize) {
        match self {
            Self::Plain(reader) => reader.consume(amount),
            Self::Zst(reader) => reader.consume(amount),
        }
    }
}

/// Open a Codex rollout: the plain file when present, else — for a `.jsonl`
/// path whose plain file is NotFound — its `.jsonl.zst` twin with the default
/// decompressed-byte cap.
pub(crate) fn open_codex_rollout(path: &Path) -> io::Result<CodexRolloutReader> {
    match File::open(path) {
        Ok(file) => Ok(CodexRolloutReader::Plain(BufReader::new(file))),
        Err(error) if error.kind() == io::ErrorKind::NotFound && is_jsonl_rollout(path) => {
            let twin = codex_zst_twin_path(path);
            CodexZstReader::open(&twin).map(|reader| CodexRolloutReader::Zst(Box::new(reader)))
        }
        Err(error) => Err(error),
    }
}
