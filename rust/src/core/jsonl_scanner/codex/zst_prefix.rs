//! Metadata-only reads of an archived `X.jsonl.zst` rollout. The first blocks
//! of the frame are copied into a frame that ends after them, so the decoder
//! releases what it has already produced instead of holding a window open.
//! A read that cannot match the streaming reader returns `None` and the
//! caller falls back to that reader.

use super::*;

use std::fs::File;
use std::io::{BufReader, Cursor, Read, Seek, SeekFrom};

use ruzstd::decoding::StreamingDecoder;

const ZSTD_MAGIC: [u8; 4] = [0x28, 0xB5, 0x2F, 0xFD];
const DESCRIPTOR_DICTIONARY_MASK: u8 = 0x03;
const DESCRIPTOR_CONTENT_CHECKSUM: u8 = 0x04;
const DESCRIPTOR_RESERVED: u8 = 0x08;
const DESCRIPTOR_SINGLE_SEGMENT: u8 = 0x20;
const BLOCK_LAST: u8 = 0x01;
const BLOCK_TYPE_RLE: u32 = 1;
const BLOCK_TYPE_RESERVED: u32 = 3;
const MAX_BLOCK_BYTES: u64 = 128 * 1024;
const MAX_PREFIX_BLOCKS: usize = 64;
/// Block headers read before the streaming reader takes over. At the usual
/// 128 KiB a block this covers 8 GiB, so only a file of tiny blocks reaches it.
const MAX_WALKED_BLOCKS: usize = 65_536;

#[derive(Clone, Copy)]
struct BlockSpan {
    header_at: u64,
    end: u64,
}

/// Spans of the first `MAX_PREFIX_BLOCKS` blocks, or `None` unless the file is
/// exactly one well-formed frame with no dictionary, no reserved bits and at
/// most `MAX_WALKED_BLOCKS` blocks. Damage inside a later block isn't seen
/// here; reading the usage rows reports it.
fn frame_blocks(file: &mut File, file_len: u64) -> Option<Vec<BlockSpan>> {
    if file_len < 5 {
        return None;
    }
    let mut head = [0_u8; 5];
    file.read_exact(&mut head).ok()?;
    if head[..4] != ZSTD_MAGIC {
        return None;
    }
    let descriptor = head[4];
    if descriptor & (DESCRIPTOR_DICTIONARY_MASK | DESCRIPTOR_RESERVED) != 0 {
        return None;
    }
    let single_segment = descriptor & DESCRIPTOR_SINGLE_SEGMENT != 0;
    let fcs_len: u64 = match (descriptor >> 6, single_segment) {
        (0, true) => 1,
        (0, false) => 0,
        (1, _) => 2,
        (2, _) => 4,
        _ => 8,
    };
    let window_len = u64::from(!single_segment);
    let mut at = 5 + window_len + fcs_len;
    let mut blocks = Vec::new();
    for _ in 0..MAX_WALKED_BLOCKS {
        if at.checked_add(3)? > file_len {
            return None;
        }
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut header = [0_u8; 3];
        file.read_exact(&mut header).ok()?;
        let value = u32::from_le_bytes([header[0], header[1], header[2], 0]);
        let block_type = (value >> 1) & 0x3;
        let size = u64::from(value >> 3);
        if block_type == BLOCK_TYPE_RESERVED || size > MAX_BLOCK_BYTES {
            return None;
        }
        let payload = if block_type == BLOCK_TYPE_RLE {
            1
        } else {
            size
        };
        let end = at.checked_add(3)?.checked_add(payload)?;
        if end > file_len {
            return None;
        }
        if blocks.len() < MAX_PREFIX_BLOCKS {
            blocks.push(BlockSpan { header_at: at, end });
        }
        if value & u32::from(BLOCK_LAST) != 0 {
            let frame_end = if descriptor & DESCRIPTOR_CONTENT_CHECKSUM != 0 {
                end.checked_add(4)?
            } else {
                end
            };
            return (frame_end == file_len).then_some(blocks);
        }
        at = end;
    }
    None
}

/// Records whether the reader asked for bytes after the prefix ran out.
struct EofTracking<R> {
    inner: R,
    saw_eof: bool,
}

impl<R: Read> Read for EofTracking<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let read = self.inner.read(buf)?;
        if read == 0 && !buf.is_empty() {
            self.saw_eof = true;
        }
        Ok(read)
    }
}

/// Metadata and the number of blocks read. Doubles the block count until the
/// reader decides before the prefix ends.
fn read_prefix(path: &Path, lineage_path: Option<&Path>) -> Option<(CodexSessionMetadata, usize)> {
    let mut file = File::open(path).ok()?;
    let file_len = file.metadata().ok()?.len();
    let blocks = frame_blocks(&mut file, file_len)?;
    let mut block_count = 1;
    loop {
        let cut = blocks.get(block_count - 1)?;
        let mut prefix = vec![0_u8; usize::try_from(cut.end).ok()?];
        file.seek(SeekFrom::Start(0)).ok()?;
        file.read_exact(&mut prefix).ok()?;
        *prefix.get_mut(4)? &= !DESCRIPTOR_CONTENT_CHECKSUM;
        *prefix.get_mut(usize::try_from(cut.header_at).ok()?)? |= BLOCK_LAST;
        let decoder = StreamingDecoder::new(Cursor::new(prefix)).ok()?;
        let mut reader = BufReader::new(EofTracking {
            inner: decoder,
            saw_eof: false,
        });
        let metadata =
            JsonlScanner::read_codex_session_metadata_prefix(&mut reader, lineage_path).ok()?;
        if !reader.get_ref().saw_eof {
            return Some((metadata, block_count));
        }
        if block_count >= blocks.len() {
            return None;
        }
        block_count = (block_count * 2).min(blocks.len());
    }
}

/// The `session_meta` read for an archived rollout, or `None` when the
/// streaming reader must decide.
pub(super) fn read_session_metadata(
    path: &Path,
    lineage_path: Option<&Path>,
) -> Option<CodexSessionMetadata> {
    read_prefix(path, lineage_path).map(|(metadata, _)| metadata)
}

#[cfg(test)]
mod tests;
