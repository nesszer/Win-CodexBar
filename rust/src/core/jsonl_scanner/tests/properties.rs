//! Property tests for `scan_codex_token_rows_with`, the bounded Codex
//! token-row scanner. Regression net for 0.85.0 issue #1185 (fix fc1cb6551):
//! a rollout whose last line had no trailing newline and ended exactly at
//! the read allowance was treated as cut off, so its usage row went
//! uncounted.

use super::*;
use proptest::prelude::*;

/// The generated JSONL line kinds: a token row or a junk line.
#[derive(Debug, Clone, Copy)]
enum LineKind {
    Token,
    JunkEmpty,
    JunkOther,
    JunkText,
}

/// A generated file: 1..=12 lines joined by '\n' plus an optional trailing
/// '\n'.
#[derive(Debug, Clone)]
struct FileSpec {
    lines: Vec<LineKind>,
    trailing_newline: bool,
}

/// A built file: its bytes, every token row's (timestamp, end offset) in
/// file order, and whether it ends in an unterminated token row.
#[derive(Debug)]
struct BuiltFile {
    bytes: Vec<u8>,
    rows: Vec<(String, usize)>,
    len: usize,
    unterminated_token_tail: bool,
}

/// Same row shape as `token_row_json` in tests/line_parsing.rs.
fn token_row_json(timestamp: &str) -> String {
    format!(
        r#"{{"timestamp":"{timestamp}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{{"input_tokens":1,"cached_input_tokens":0,"output_tokens":1}}}}}}}}"#
    )
}

fn line_kind() -> impl Strategy<Value = LineKind> {
    prop_oneof![
        3 => Just(LineKind::Token),
        1 => Just(LineKind::JunkEmpty),
        1 => Just(LineKind::JunkOther),
        1 => Just(LineKind::JunkText),
    ]
}

fn file_spec() -> impl Strategy<Value = FileSpec> {
    (prop::collection::vec(line_kind(), 1..=12), any::<bool>()).prop_map(
        |(lines, trailing_newline)| FileSpec {
            lines,
            trailing_newline,
        },
    )
}

fn build_file(spec: &FileSpec) -> BuiltFile {
    let mut bytes = Vec::new();
    let mut rows = Vec::new();
    let mut token_index = 0usize;
    let last_index = spec.lines.len() - 1;
    for (index, kind) in spec.lines.iter().enumerate() {
        let start = bytes.len();
        let (line, timestamp) = match kind {
            LineKind::Token => {
                token_index += 1;
                let timestamp = format!(
                    "2026-05-31T10:{:02}:{:02}.000Z",
                    token_index / 60,
                    token_index % 60
                );
                (token_row_json(&timestamp), Some(timestamp))
            }
            LineKind::JunkEmpty => (String::new(), None),
            LineKind::JunkOther => ("{\"type\":\"other\"}".to_string(), None),
            LineKind::JunkText => ("not json".to_string(), None),
        };
        bytes.extend_from_slice(line.as_bytes());
        if let Some(timestamp) = timestamp {
            rows.push((timestamp, start + line.len()));
        }
        if index != last_index {
            bytes.push(b'\n');
        }
    }
    if spec.trailing_newline {
        bytes.push(b'\n');
    }
    BuiltFile {
        len: bytes.len(),
        unterminated_token_tail: matches!(spec.lines.last(), Some(LineKind::Token))
            && !spec.trailing_newline,
        bytes,
        rows,
    }
}

/// Runs the scanner over `bytes` through a `BufReader` of `capacity` bytes
/// and returns the visited timestamps in order plus the consumed count.
fn scan_timestamps(
    bytes: &[u8],
    capacity: usize,
    max_bytes: Option<i64>,
    eof_is_final: bool,
) -> (Vec<String>, i64) {
    let mut seen = Vec::new();
    let (result, consumed) = scan_codex_token_rows_with(
        &mut BufReader::with_capacity(capacity, std::io::Cursor::new(bytes)),
        max_bytes,
        eof_is_final,
        None,
        |obj: &Value, _payload: &Value| {
            seen.push(
                obj.get("timestamp")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
            );
            ControlFlow::Continue(())
        },
    );
    assert!(result.is_none(), "the visit closure never breaks");
    (seen, consumed)
}

fn timestamps_of(rows: &[(String, usize)]) -> Vec<String> {
    rows.iter()
        .map(|(timestamp, _)| timestamp.clone())
        .collect()
}

proptest! {
    /// 0.85.0 issue #1185 (fix fc1cb6551): the allowance fix must not change
    /// the unbounded read — every token row is seen in order and the whole
    /// file is consumed.
    #[test]
    fn unbounded_scan_sees_every_token_row_in_order(
        spec in file_spec(),
        capacity in 1usize..=64,
    ) {
        let file = build_file(&spec);
        let (seen, consumed) = scan_timestamps(&file.bytes, capacity, None, true);
        prop_assert_eq!(seen, timestamps_of(&file.rows));
        prop_assert_eq!(consumed, i64::try_from(file.len).expect("len fits i64"));
    }

    /// 0.85.0 issue #1185 (fix fc1cb6551): a rollout ending exactly at the
    /// read allowance with an unterminated last line was treated as cut
    /// off, so its token row went uncounted; when EOF is final the tail
    /// row must still be seen.
    #[test]
    fn allowance_of_file_len_still_sees_unterminated_tail(
        spec in file_spec(),
        capacity in 1usize..=64,
    ) {
        let file = build_file(&spec);
        let (seen, consumed) = scan_timestamps(
            &file.bytes,
            capacity,
            Some(i64::try_from(file.len).expect("len fits i64")),
            true,
        );
        prop_assert_eq!(seen, timestamps_of(&file.rows));
        prop_assert_eq!(consumed, i64::try_from(file.len).expect("len fits i64"));
    }

    /// 0.85.0 issue #1185 (fix fc1cb6551): a byte allowance keeps exactly
    /// the token rows whose end offset is below it — plus a complete
    /// unterminated tail row when the allowance reaches the file end — and
    /// consumes min(limit, len).
    #[test]
    fn byte_allowance_keeps_only_rows_ending_before_it(
        (spec, capacity, limit) in (file_spec(), 1usize..=64).prop_flat_map(
            |(spec, capacity)| {
                let len = build_file(&spec).len;
                (
                    Just(spec),
                    Just(capacity),
                    prop_oneof![
                        1 => Just(0usize),
                        1 => Just(len),
                        8 => 0usize..=len,
                    ],
                )
            },
        ),
    ) {
        let file = build_file(&spec);
        let mut expected: Vec<String> = file
            .rows
            .iter()
            .filter(|(_, end)| *end < limit)
            .map(|(timestamp, _)| timestamp.clone())
            .collect();
        if file.unterminated_token_tail && limit >= file.len {
            let (timestamp, _) = file
                .rows
                .last()
                .expect("an unterminated token tail implies a token row");
            expected.push(timestamp.clone());
        }
        let (seen, consumed) = scan_timestamps(
            &file.bytes,
            capacity,
            Some(i64::try_from(limit).expect("limit fits i64")),
            true,
        );
        prop_assert_eq!(seen, expected);
        prop_assert_eq!(
            consumed,
            i64::try_from(limit.min(file.len)).expect("consumed fits i64")
        );
    }

    /// 0.85.0 issue #1185 (fix fc1cb6551): for a capped archive whose EOF
    /// may be its own cap (eof_is_final = false), a final unterminated row
    /// at the allowance is still treated as cut, so only token rows ending
    /// before the file length are seen.
    #[test]
    fn allowance_at_file_len_without_final_eof_drops_unterminated_tail(
        spec in file_spec(),
        capacity in 1usize..=64,
    ) {
        let file = build_file(&spec);
        let expected: Vec<String> = file
            .rows
            .iter()
            .filter(|(_, end)| *end < file.len)
            .map(|(timestamp, _)| timestamp.clone())
            .collect();
        let (seen, _consumed) = scan_timestamps(
            &file.bytes,
            capacity,
            Some(i64::try_from(file.len).expect("len fits i64")),
            false,
        );
        prop_assert_eq!(seen, expected);
    }
}
