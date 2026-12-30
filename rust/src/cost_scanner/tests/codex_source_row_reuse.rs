//! Cached Codex source rows match a fresh read of each rollout, whether a scan reused its
//! narrow parse or fell back to re-reading the file.

use super::*;
use crate::core::{CostUsageDayRange, read_source_rows};

/// A fixed-seed generator, so the fixture set is the same on every run.
struct Lcg(u64);

impl Lcg {
    fn next_below(&mut self, bound: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % bound
    }
}

#[test]
fn cached_source_rows_match_a_fresh_read_for_every_rollout() {
    let (_root, sessions, cache_root) = codex_scan_dirs();
    let today = Local::now().date_naive();
    let mut rng = Lcg(42);
    for index in 0..200 {
        // Offsets from 12 days back to 2 days ahead: some events fall outside the scan
        // window (margin events), so both the reuse and the fallback paths are exercised.
        let event_count = 1 + rng.next_below(3);
        let mut body = String::new();
        let mut first_day = None;
        let mut total_input = 0;
        for _ in 0..event_count {
            let offset = i64::try_from(rng.next_below(15)).unwrap() - 12;
            let day = today + Duration::days(offset);
            first_day.get_or_insert(day);
            total_input += 1 + rng.next_below(500);
            body.push_str(&format!(
                r#"{{"timestamp":"{day}T12:00:00Z","type":"event_msg","payload":{{"type":"token_count","info":{{"model":"gpt-5","total_token_usage":{{"input_tokens":{total_input},"cached_input_tokens":0,"output_tokens":5}}}}}}}}
"#
            ));
        }
        let day_dir = partition_dir(&sessions, first_day.unwrap());
        std::fs::create_dir_all(&day_dir).unwrap();
        std::fs::write(day_dir.join(format!("rollout-{index}.jsonl")), body).unwrap();
    }

    let scanner = app_scanner(7, &cache_root, &sessions);
    let (_, _, cache) = scanner.scan_codex_detailed_with_cache(None);

    assert!(!cache.codex_source_rows.is_empty());
    for (path, cached) in &cache.codex_source_rows {
        let since = cached.scan_since_key.clone().expect("scan range recorded");
        let until = cached.scan_until_key.clone().expect("scan range recorded");
        let range = CostUsageDayRange {
            since_key: since.clone(),
            until_key: until.clone(),
            scan_since_key: since,
            scan_until_key: until,
        };
        let fresh = read_source_rows(Path::new(path), &range).unwrap();
        assert_eq!(cached.rows, fresh, "{path}");
    }
}
