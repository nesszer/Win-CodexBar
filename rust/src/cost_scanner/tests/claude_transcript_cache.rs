//! The transcript cache must read only appended bytes and still report what a
//! full read of the current file would.

use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::AtomicBool;

use chrono::{DateTime, Duration as ChronoDuration, TimeZone, Utc};

use super::super::claude_incomplete::ClaudeIncompleteTracker;
use super::super::claude_pricing::ClaudeScanPricingResolver;
use super::super::claude_scan::scan_claude_file_with_pricing;
use super::*;

fn at(minute: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, 20, 12, 0, 0).unwrap() + ChronoDuration::minutes(minute)
}

fn usage_line(id: &str, minute: i64, output: u64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{}","sessionId":"s1","cwd":"C:\\work","requestId":"req_{id}","message":{{"id":"msg_{id}","model":"claude-sonnet-4-6","usage":{{"input_tokens":10,"output_tokens":{output},"cache_read_input_tokens":3}}}}}}"#,
        at(minute).to_rfc3339()
    )
}

fn preliminary_line(id: &str, minute: i64) -> String {
    format!(
        r#"{{"type":"assistant","timestamp":"{}","requestId":"req_{id}","message":{{"id":"msg_{id}","model":"claude-sonnet-4-6","stop_reason":null,"usage":{{"input_tokens":1000}}}}}}"#,
        at(minute).to_rfc3339()
    )
}

fn append(path: &Path, text: &str) {
    OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(text.as_bytes())
        .unwrap();
}

fn set_modified(path: &Path, minute: i64) {
    File::options()
        .write(true)
        .open(path)
        .unwrap()
        .set_modified(at(minute).into())
        .unwrap();
}

fn outputs(transcript: &CachedTranscript) -> Vec<u64> {
    transcript
        .rows()
        .filter_map(|row| match row {
            ClaudeTranscriptRow::Usage(row) => Some(row.output),
            ClaudeTranscriptRow::Preliminary { .. } => None,
        })
        .collect()
}

/// Everything one walk over `path` reports.
fn scan(path: &Path, cutoff: DateTime<Utc>) -> String {
    let mut seen = HashSet::new();
    let mut incomplete = ClaudeIncompleteTracker::default();
    let mut records = Vec::new();
    let result = scan_claude_file_with_pricing(
        path,
        &cutoff,
        &mut seen,
        None,
        &mut ClaudeScanPricingResolver::default(),
        &mut incomplete,
        |record| records.push(format!("{record:?}")),
    );
    format!("{result:?} {:?} {records:#?}", incomplete.resolve(&seen))
}

#[test]
fn refresh_reads_only_appended_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    let first = format!("{}\n{}\n", usage_line("1", 0, 1), usage_line("2", 1, 2));
    std::fs::write(&path, &first).unwrap();

    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(transcript.bytes_read, first.len() as u64);

    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(transcript.bytes_read, first.len() as u64);
    assert_eq!(outputs(&transcript), [1, 2]);

    let appended = format!("not json\n{}\r\n", usage_line("3", 2, 3));
    append(&path, &appended);
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(transcript.bytes_read, (first.len() + appended.len()) as u64);
    assert_eq!(outputs(&transcript), [1, 2, 3]);
    assert_eq!(transcript.malformed_lines(), 1);
}

#[test]
fn unterminated_last_line_counts_once_while_it_grows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    let last = usage_line("2", 1, 2);
    let (head, tail) = last.split_at(40);
    std::fs::write(&path, format!("{}\n{head}", usage_line("1", 0, 1))).unwrap();

    let mut transcript = CachedTranscript::default();
    for _ in 0..2 {
        transcript.refresh(&path, SystemTime::now(), None).unwrap();
        assert_eq!(outputs(&transcript), [1]);
        assert_eq!(transcript.malformed_lines(), 1);
    }

    append(&path, tail);
    for _ in 0..2 {
        transcript.refresh(&path, SystemTime::now(), None).unwrap();
        assert_eq!(outputs(&transcript), [1, 2]);
        assert_eq!(transcript.malformed_lines(), 0);
    }

    append(&path, "\n");
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [1, 2]);
}

#[test]
fn rewritten_file_is_read_from_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    let lines = |outputs: &[u64]| -> String {
        outputs
            .iter()
            .map(|output| format!("{}\n", usage_line("1", 0, *output)))
            .collect()
    };
    let mut transcript = CachedTranscript::default();
    // Same length, longer, shorter, then empty.
    let contents = [&[1_u64, 2][..], &[3, 4], &[5, 6, 7], &[8], &[]];
    for (minute, content) in (0_i64..).zip(contents) {
        std::fs::write(&path, lines(content)).unwrap();
        set_modified(&path, minute);
        transcript.refresh(&path, SystemTime::now(), None).unwrap();
        assert_eq!(outputs(&transcript), content);
    }

    std::fs::remove_file(&path).unwrap();
    assert!(transcript.refresh(&path, SystemTime::now(), None).is_err());
    assert_eq!(transcript.rows().count(), 0);
}

/// Windows locks are mandatory, so the file opens but its bytes cannot be read.
#[cfg(windows)]
#[test]
fn rows_that_cannot_be_checked_against_the_file_are_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("1", 0, 1))).unwrap();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();

    append(&path, &format!("{}\n", usage_line("2", 1, 2)));
    let locked = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .unwrap();
    locked.lock().unwrap();
    assert!(transcript.refresh(&path, SystemTime::now(), None).is_err());
    assert_eq!(transcript.rows().count(), 0);

    drop(locked);
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [1, 2]);
}

#[test]
fn edit_in_the_middle_with_an_append_is_seen_at_the_next_full_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    let padding = format!(r#"{{"type":"user","text":"{}"}}"#, "x".repeat(5000));
    let original = format!("{}\n{padding}\n", usage_line("1", 0, 1));
    std::fs::write(&path, &original).unwrap();
    let start = SystemTime::now();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, start, None).unwrap();

    let edited = original.replace(r#""output_tokens":1"#, r#""output_tokens":9"#);
    assert_eq!(edited.len(), original.len());
    std::fs::write(&path, format!("{edited}{}\n", usage_line("2", 1, 2))).unwrap();

    // The documented limitation: the edit is before the fingerprinted bytes.
    transcript.refresh(&path, start, None).unwrap();
    assert_eq!(outputs(&transcript), [1, 2]);

    transcript
        .refresh(&path, start + FULL_READ_INTERVAL, None)
        .unwrap();
    assert_eq!(outputs(&transcript), [9, 2]);
}

#[test]
fn edit_next_to_the_resume_offset_with_an_append_is_seen_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("1", 0, 1))).unwrap();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();

    let edited = format!("{}\n{}\n", usage_line("1", 0, 9), usage_line("2", 1, 2));
    std::fs::write(&path, edited).unwrap();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [9, 2]);
}

#[test]
fn file_with_a_new_creation_time_is_read_from_the_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("1", 0, 1))).unwrap();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    let first_read = transcript.full_read_at;

    transcript.created = Some(SystemTime::UNIX_EPOCH);
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_ne!(transcript.full_read_at, first_read);
    assert_eq!(outputs(&transcript), [1]);
}

#[test]
fn cancelled_refresh_resumes_where_it_stopped() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    let content = format!("{}\n{}\n", usage_line("1", 0, 1), usage_line("2", 1, 2));
    std::fs::write(&path, &content).unwrap();

    let mut transcript = CachedTranscript::default();
    transcript
        .refresh(&path, SystemTime::now(), Some(&AtomicBool::new(true)))
        .unwrap();
    assert_eq!(transcript.rows().count(), 0);

    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [1, 2]);
    assert_eq!(transcript.bytes_read, content.len() as u64);
}

#[test]
fn cached_walk_matches_a_full_read_for_every_window() {
    let dir = tempfile::tempdir().unwrap();
    let warm_dir = dir.path().join("warm");
    std::fs::create_dir(&warm_dir).unwrap();
    let warm = warm_dir.join("session.jsonl");
    std::fs::write(&warm, "").unwrap();

    // A repeated request straddles some cutoffs, so the counted copy depends
    // on the window; the preliminary row for 4 is completed later.
    let steps = [
        format!("{}\n{}\n", usage_line("1", 0, 1), usage_line("1", 10, 1)),
        format!("{}\nbroken\n", preliminary_line("4", 12)),
        format!(
            "{}\n{}\n",
            usage_line("2", 20, 2),
            preliminary_line("5", 21)
        ),
        format!("{}\n{}", usage_line("4", 30, 4), usage_line("6", 40, 6)),
    ];
    for (index, step) in steps.iter().enumerate() {
        append(&warm, step);
        let cold_dir = dir.path().join(format!("cold-{index}"));
        std::fs::create_dir(&cold_dir).unwrap();
        for minute in [-5, 5, 15, 25, 60] {
            // A path the cache has never seen is read in full.
            let cold = cold_dir.join(format!("{minute}"));
            std::fs::create_dir(&cold).unwrap();
            let cold = cold.join("session.jsonl");
            std::fs::copy(&warm, &cold).unwrap();
            assert_eq!(
                scan(&warm, at(minute)),
                scan(&cold, at(minute)),
                "step {index}, cutoff {minute}"
            );
        }
    }
}

#[test]
fn unchanged_file_is_not_read_again_after_a_full_read_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("a", 0, 1))).unwrap();
    let start = SystemTime::now();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, start, None).unwrap();

    transcript
        .refresh(
            &path,
            start + FULL_READ_INTERVAL + Duration::from_secs(1),
            None,
        )
        .unwrap();
    assert_eq!(transcript.full_read_at, Some(start));
    assert_eq!(outputs(&transcript), [1]);
}

#[test]
fn appended_file_is_read_in_full_after_a_full_read_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("a", 0, 1))).unwrap();
    let start = SystemTime::now();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, start, None).unwrap();

    append(&path, &format!("{}\n", usage_line("b", 1, 2)));
    transcript
        .refresh(&path, start + Duration::from_secs(60), None)
        .unwrap();
    assert!(transcript.resumed);
    assert_eq!(outputs(&transcript), [1, 2]);

    transcript
        .refresh(
            &path,
            start + FULL_READ_INTERVAL + Duration::from_secs(1),
            None,
        )
        .unwrap();
    assert!(!transcript.resumed);
    assert_eq!(outputs(&transcript), [1, 2]);
}

#[test]
fn unused_transcripts_are_dropped() {
    let start = Instant::now();
    let mut cache = TranscriptCache::default();
    let kept = cache.slot(Path::new("kept"), start);
    cache.slot(Path::new("unused"), start);

    let half = start + UNUSED_TRANSCRIPT_TTL / 2;
    assert!(Arc::ptr_eq(&kept, &cache.slot(Path::new("kept"), half)));
    cache.slot(Path::new("new"), start + UNUSED_TRANSCRIPT_TTL);
    assert!(cache.slots.contains_key(Path::new("kept")));
    assert!(!cache.slots.contains_key(Path::new("unused")));
}

#[test]
fn unchanged_file_is_not_opened_again() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("1", 0, 1))).unwrap();

    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    let opens = OPENS.with(|opens| opens.get());
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(OPENS.with(|opens| opens.get()), opens);
    assert_eq!(outputs(&transcript), [1]);
}

#[test]
fn unchanged_file_is_not_opened_after_a_full_read_interval() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("1", 0, 1))).unwrap();
    let start = SystemTime::now();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, start, None).unwrap();

    let later = start + FULL_READ_INTERVAL + Duration::from_secs(1);
    let opens = OPENS.with(|opens| opens.get());
    transcript.refresh(&path, later, None).unwrap();
    assert_eq!(OPENS.with(|opens| opens.get()), opens);
    assert_eq!(outputs(&transcript), [1]);

    append(&path, &format!("{}\n", usage_line("2", 1, 2)));
    transcript.refresh(&path, later, None).unwrap();
    assert_eq!(outputs(&transcript), [1, 2]);
    assert!(!transcript.resumed);
}

#[test]
fn changed_files_are_read_again_at_the_next_walk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.jsonl");
    std::fs::write(&path, format!("{}\n", usage_line("1", 0, 1))).unwrap();
    let mut transcript = CachedTranscript::default();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();

    append(&path, &format!("{}\n", usage_line("2", 1, 2)));
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [1, 2]);

    append(&path, &usage_line("3", 2, 3)[..40]);
    let opens = OPENS.with(|opens| opens.get());
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert!(OPENS.with(|opens| opens.get()) > opens);
    assert_eq!(outputs(&transcript), [1, 2]);

    std::fs::write(&path, format!("{}\n", usage_line("9", 3, 9))).unwrap();
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [9]);

    std::fs::write(&path, format!("{}\n", usage_line("8", 4, 8))).unwrap();
    set_modified(&path, 5);
    transcript.refresh(&path, SystemTime::now(), None).unwrap();
    assert_eq!(outputs(&transcript), [8]);

    std::fs::remove_file(&path).unwrap();
    assert!(transcript.refresh(&path, SystemTime::now(), None).is_err());
    assert!(outputs(&transcript).is_empty());
}
