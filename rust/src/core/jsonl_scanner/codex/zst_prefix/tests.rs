use super::*;

use ruzstd::encoding::{CompressionLevel, compress_to_vec};
use std::fs;

fn meta_line(id: &str, pad: usize) -> Vec<u8> {
    let row = serde_json::json!({
        "type": "session_meta",
        "timestamp": "2026-12-25T10:00:00Z",
        "payload": {"id": id, "cwd": "/work/project-a", "pad": "x".repeat(pad)}
    });
    format!("{row}\n").into_bytes()
}

fn token_line(index: usize) -> Vec<u8> {
    format!(
        "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"index\":{index}}}}}\n"
    )
    .into_bytes()
}

fn sample_rollout(target_len: usize) -> Vec<u8> {
    let mut plain = meta_line("thread-a", 0);
    let mut index = 0;
    while plain.len() < target_len {
        plain.extend(token_line(index));
        index += 1;
    }
    plain
}

fn compress(plain: &[u8]) -> Vec<u8> {
    compress_to_vec(plain, CompressionLevel::Fastest)
}

/// Header length of a zstd frame, from its own descriptor.
fn source_header_len(source: &[u8]) -> usize {
    let descriptor = source[4];
    let single_segment = descriptor & DESCRIPTOR_SINGLE_SEGMENT != 0;
    let fcs_len = match descriptor >> 6 {
        0 => usize::from(single_segment),
        1 => 2,
        2 => 4,
        _ => 8,
    };
    5 + usize::from(!single_segment) + fcs_len
}

/// Rewrites a zstd frame with the given window, optional content size and
/// optional checksum. The blocks and checksum come from `source`; the content
/// size is `plain_len`, written as a 4-byte field.
fn reframe(
    source: &[u8],
    plain_len: usize,
    window_log: Option<u32>,
    keep_size: bool,
    keep_checksum: bool,
) -> Vec<u8> {
    let checksum = if keep_checksum {
        DESCRIPTOR_CONTENT_CHECKSUM
    } else {
        0
    };
    let source_has_checksum = source[4] & DESCRIPTOR_CONTENT_CHECKSUM != 0;
    assert!(source_has_checksum, "source frame needs a checksum trailer");
    let blocks = &source[source_header_len(source)..source.len() - 4];
    let size = u32::try_from(plain_len).unwrap().to_le_bytes();
    let mut out = ZSTD_MAGIC.to_vec();
    match window_log {
        None => {
            out.push(DESCRIPTOR_SINGLE_SEGMENT | 0x80 | checksum);
            out.extend_from_slice(&size);
        }
        Some(log) => {
            let size_flag = if keep_size { 0x80 } else { 0 };
            out.push(size_flag | checksum);
            out.push(u8::try_from(log - 10).unwrap() << 3);
            if keep_size {
                out.extend_from_slice(&size);
            }
        }
    }
    out.extend_from_slice(blocks);
    if keep_checksum {
        out.extend_from_slice(&source[source.len() - 4..]);
    }
    out
}

fn block_header(last: bool, block_type: u32, size: usize) -> [u8; 3] {
    let value = (u32::try_from(size).unwrap() << 3) | (block_type << 1) | u32::from(last);
    let bytes = value.to_le_bytes();
    [bytes[0], bytes[1], bytes[2]]
}

fn raw_block(last: bool, data: &[u8]) -> Vec<u8> {
    [block_header(last, 0, data.len()).as_slice(), data].concat()
}

fn rle_block(last: bool, byte: u8, size: usize) -> Vec<u8> {
    [block_header(last, 1, size).as_slice(), &[byte]].concat()
}

/// A frame with no content size and no checksum, window 2^21.
fn manual_frame(blocks: &[Vec<u8>]) -> Vec<u8> {
    [
        ZSTD_MAGIC.as_slice(),
        &[0x00, 0x58],
        blocks.concat().as_slice(),
    ]
    .concat()
}

/// Checks the fast read against the streaming reader and returns the number of
/// blocks the fast read used, or `None` when it fell back.
fn assert_matches_streaming(zst: &[u8]) -> Option<usize> {
    let root = tempfile::tempdir().unwrap();
    let plain = root.path().join("rollout-2026-12-25.jsonl");
    let twin = codex_zst_twin_path(&plain);
    fs::write(&twin, zst).unwrap();
    let baseline = CodexZstReader::open(&twin)
        .and_then(|mut reader| {
            JsonlScanner::read_codex_session_metadata_prefix(&mut reader, Some(&plain))
        })
        .map_err(|error| error.kind());
    let integrated =
        JsonlScanner::read_codex_session_metadata(&plain).map_err(|error| error.kind());
    if baseline.is_ok() {
        assert_eq!(integrated, baseline);
    } else {
        assert!(integrated.is_err());
    }
    let fast = read_prefix(&twin, Some(&plain));
    if let Some((metadata, _)) = &fast {
        assert_eq!(baseline, Ok(metadata.clone()));
    }
    fast.map(|(_, blocks)| blocks)
}

#[test]
fn matches_streaming_reader_for_window_logs() {
    let plain = sample_rollout(600 * 1024);
    let archive = compress(&plain);
    for window_log in 10..=23 {
        assert_matches_streaming(&reframe(
            &archive,
            plain.len(),
            Some(window_log),
            true,
            true,
        ));
    }
    assert!(
        assert_matches_streaming(&reframe(&archive, plain.len(), Some(21), true, true)).is_some()
    );
}

#[test]
fn matches_streaming_reader_for_frame_layouts() {
    let plain = sample_rollout(300 * 1024);
    let archive = compress(&plain);
    assert!(assert_matches_streaming(&archive).is_some());
    assert!(assert_matches_streaming(&reframe(&archive, plain.len(), None, true, false)).is_some());
    assert!(assert_matches_streaming(&reframe(&archive, plain.len(), None, true, true)).is_some());
    assert!(
        assert_matches_streaming(&reframe(&archive, plain.len(), Some(21), false, false)).is_some()
    );
    assert!(
        assert_matches_streaming(&reframe(&archive, plain.len(), Some(21), true, false)).is_some()
    );
    assert!(
        assert_matches_streaming(&reframe(&archive, plain.len(), Some(21), false, true)).is_some()
    );
}

#[test]
fn matches_streaming_reader_for_raw_and_rle_blocks() {
    let meta = meta_line("thread-raw", 0);
    let tokens: Vec<u8> = (0..50).flat_map(token_line).collect();
    let frame = manual_frame(&[
        raw_block(false, &meta),
        rle_block(false, b'\n', 4096),
        raw_block(true, &tokens),
    ]);
    assert_eq!(assert_matches_streaming(&frame), Some(1));
    let rle_first = manual_frame(&[
        rle_block(false, b'\n', 3),
        raw_block(false, &meta),
        raw_block(true, &tokens),
    ]);
    assert!(assert_matches_streaming(&rle_first).is_some());
}

#[test]
fn matches_streaming_reader_for_long_lines() {
    let big_meta = [meta_line("thread-big", 200_000), token_line(0)].concat();
    assert!(assert_matches_streaming(&compress(&big_meta)).is_some());
    let big_other = [
        vec![b'y'; 1 << 20],
        b"\n".to_vec(),
        meta_line("thread-late", 0),
    ]
    .concat();
    let blocks = assert_matches_streaming(&compress(&big_other));
    assert!(blocks.is_some_and(|count| count <= 16));
}

#[test]
fn matches_streaming_reader_for_lines_before_session_meta() {
    let mut plain: Vec<u8> = (0..5).flat_map(token_line).collect();
    plain.extend(meta_line("thread-after-tokens", 0));
    plain.extend(sample_rollout(200 * 1024));
    assert!(assert_matches_streaming(&compress(&plain)).is_some());
}

#[test]
fn matches_streaming_reader_without_session_meta() {
    let plain: Vec<u8> = (0..2000).flat_map(token_line).collect();
    assert_matches_streaming(&compress(&plain));
}

#[test]
fn empty_and_missing_frames_fall_back() {
    assert!(assert_matches_streaming(&[]).is_none());
    assert_matches_streaming(&compress(b""));
}

#[test]
fn normal_archives_decode_few_blocks() {
    let archive = compress(&sample_rollout(1 << 20));
    assert_eq!(assert_matches_streaming(&archive), Some(1));
}

/// A small archive that holds a compressed block, for the per-byte checks.
fn small_archive() -> Vec<u8> {
    let archive = compress(&sample_rollout(1200));
    assert_eq!(
        (archive[source_header_len(&archive)] >> 1) & 3,
        2,
        "the sample must hold a compressed block"
    );
    assert!(assert_matches_streaming(&archive).is_some());
    archive
}

#[test]
fn truncated_frames_fall_back_at_every_byte() {
    let archive = small_archive();
    for cut in 0..archive.len() {
        assert_eq!(
            assert_matches_streaming(&archive[..cut]),
            None,
            "cut at {cut}"
        );
    }
}

/// XORs every byte of the small archive in turn with `mask`, so header bytes,
/// block headers and the last bytes are all hit.
fn corrupt_every_byte(mask: u8) {
    let archive = small_archive();
    for index in 0..archive.len() {
        let mut zst = archive.clone();
        zst[index] ^= mask;
        assert_matches_streaming(&zst);
    }
}

#[test]
fn corrupt_bytes_match_streaming_reader() {
    corrupt_every_byte(0xff);
}

#[test]
fn corrupt_low_bits_match_streaming_reader() {
    corrupt_every_byte(0x01);
}

#[test]
fn corrupt_high_bits_match_streaming_reader() {
    corrupt_every_byte(0x80);
}

/// Runs the 300 random mutations in order; only the rounds in `checked` are compared.
fn random_mutations_match(checked: std::ops::Range<usize>) {
    let archive = compress(&sample_rollout(20 * 1024));
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        state >> 33
    };
    for round in 0..300 {
        let mut zst = archive.clone();
        for _ in 0..=(next() % 3) {
            let at = usize::try_from(next()).unwrap() % zst.len();
            zst[at] = next().to_le_bytes()[0];
        }
        if checked.contains(&round) {
            assert_matches_streaming(&zst);
        }
    }
}

#[test]
fn random_mutations_match_streaming_reader() {
    random_mutations_match(0..100);
}

#[test]
fn random_mutations_100_to_199_match_streaming_reader() {
    random_mutations_match(100..200);
}

#[test]
fn random_mutations_200_to_299_match_streaming_reader() {
    random_mutations_match(200..300);
}

#[test]
fn two_frames_and_skippable_frames_fall_back() {
    let archive = compress(&sample_rollout(4000));
    let two = [archive.clone(), archive.clone()].concat();
    assert!(assert_matches_streaming(&two).is_none());
    let skippable = [
        vec![0x50, 0x2A, 0x4D, 0x18, 4, 0, 0, 0, 1, 2, 3, 4],
        archive.clone(),
    ]
    .concat();
    assert!(assert_matches_streaming(&skippable).is_none());
}

#[test]
fn dictionary_and_reserved_bits_fall_back() {
    let archive = compress(&sample_rollout(4000));
    let mut dictionary = archive.clone();
    dictionary[4] |= 0x01;
    assert!(assert_matches_streaming(&dictionary).is_none());
    let meta = meta_line("thread-reserved", 0);
    let reserved = manual_frame(&[raw_block(false, &meta), block_header(true, 3, 0).to_vec()]);
    assert!(assert_matches_streaming(&reserved).is_none());
}

#[test]
fn frames_with_too_many_blocks_fall_back() {
    let frame = |count: usize| {
        let mut blocks = vec![raw_block(false, &meta_line("thread-a", 0))];
        blocks.extend((2..count).map(|_| raw_block(false, b"\n")));
        blocks.push(raw_block(true, b"\n"));
        manual_frame(&blocks)
    };
    assert!(assert_matches_streaming(&frame(MAX_WALKED_BLOCKS)).is_some());
    assert!(assert_matches_streaming(&frame(MAX_WALKED_BLOCKS + 1)).is_none());
}
