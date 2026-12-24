//! Archived Codex rollouts: the `X.jsonl.zst` twin of a missing `X.jsonl`.
//!
//! Codex compresses a finished rollout into `X.jsonl.zst` and deletes the
//! plain file. The scanner decodes the twin on demand so the usage survives a
//! cost-cache reset; decoded bytes are never written anywhere.

use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};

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

/// Decompressed size recorded in the header of an `X.jsonl.zst` archive. Codex
/// writes it for every rollout it compresses. Only the header is read, so this
/// never decodes or allocates a window. `None` when the file cannot be read, is
/// not a zstd frame, or its header leaves the size out.
pub(crate) fn codex_zst_content_size(path: &Path) -> Option<u64> {
    /// Magic (4), descriptor (1), window (1), dictionary id (4), size (8).
    const MAX_HEADER_BYTES: u64 = 18;
    let mut header = Vec::new();
    File::open(path)
        .ok()?
        .take(MAX_HEADER_BYTES)
        .read_to_end(&mut header)
        .ok()?;
    zstd_frame_content_size(&header)
}

/// `Frame_Content_Size` of a zstd frame header (RFC 8878, section 3.1.1.1).
fn zstd_frame_content_size(header: &[u8]) -> Option<u64> {
    let descriptor = *header.strip_prefix(&[0x28, 0xB5, 0x2F, 0xFD])?.first()?;
    let single_segment = descriptor & 0x20 != 0;
    let size_len = match descriptor >> 6 {
        0 if single_segment => 1,
        0 => return None,
        1 => 2,
        2 => 4,
        _ => 8,
    };
    let dictionary_len = [0, 1, 2, 4][usize::from(descriptor & 0x03)];
    let start = 5 + usize::from(!single_segment) + dictionary_len;
    let mut size = [0_u8; 8];
    size[..size_len].copy_from_slice(header.get(start..start + size_len)?);
    let size = u64::from_le_bytes(size);
    // A two-byte field stores the size minus 256.
    Some(if size_len == 2 { size + 256 } else { size })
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

impl BufRead for CodexZstReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        self.reader.fill_buf()
    }

    fn consume(&mut self, amount: usize) {
        self.reader.consume(amount)
    }
}

#[cfg(test)]
mod tests {
    use super::zstd_frame_content_size;

    #[test]
    fn frame_content_size_is_read_at_every_field_width() {
        let header = |rest: &[u8]| [&[0x28, 0xB5, 0x2F, 0xFD], rest].concat();
        // Single segment: no window byte, one-byte size.
        assert_eq!(zstd_frame_content_size(&header(&[0x20, 7])), Some(7));
        // Two bytes, stored minus 256, after a window byte.
        assert_eq!(
            zstd_frame_content_size(&header(&[0x40, 0x58, 1, 0])),
            Some(257)
        );
        // Four bytes after a window byte and a one-byte dictionary id.
        assert_eq!(
            zstd_frame_content_size(&header(&[0x81, 0x58, 9, 0, 0, 1, 0])),
            Some(65_536)
        );
        // Eight bytes.
        assert_eq!(
            zstd_frame_content_size(&header(&[0xE0, 0, 0, 0, 0, 1, 0, 0, 0])),
            Some(1 << 32)
        );
        // No size field, a cut header, and another file type.
        assert_eq!(zstd_frame_content_size(&header(&[0x00, 0x58, 1])), None);
        assert_eq!(zstd_frame_content_size(&header(&[0xA0, 1, 2])), None);
        assert_eq!(zstd_frame_content_size(b"synthetic zstd frame"), None);
    }
}
