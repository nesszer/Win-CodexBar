use super::*;
use crate::codex_costs::codex_period_start;
use crate::core::test_fixtures::test_file_usage;
use crate::core::{CodexSessionLineage, CostUsagePricing};
use crate::cost_reporting_period::cost_bucket_zone;
use chrono::{Duration, FixedOffset, Local, NaiveTime, TimeZone};
use claude_pricing::FALLBACK_CLAUDE_MODEL;
use claude_usage::{
    ClaudeUsageRow, claude_usage_dedup_key, session_key_from_path, should_count_claude_record,
};
use daily_history::mark_claude_daily_token_coverage;
use std::fs::File;
use std::io::Write;
use support::{
    app_scanner, cached_file, cached_input_total, cached_usage_with_packed,
    claude_usage_record_from_event, codex_scan_dirs, for_each_claude_usage_record, partition_dir,
    recent_codex_fixture_time, recent_fixture_time_at, write_codex_fork_session_fixture,
    write_codex_session_fixture, write_codex_session_fixture_with_inputs,
};

#[path = "tests/claude_swap.rs"]
mod claude_swap;

#[path = "tests/claude_symlink.rs"]
mod claude_symlink;

#[path = "tests/claude_account.rs"]
mod claude_account;
#[cfg(test)]
#[path = "tests/claude_today.rs"]
mod claude_today;
#[cfg(test)]
#[path = "tests/claude_transcript_persistence.rs"]
mod claude_transcript_persistence;

#[cfg(test)]
#[path = "tests/claude_cowork.rs"]
mod claude_cowork;
#[path = "tests/claude_hourly.rs"]
mod claude_hourly;
#[cfg(test)]
#[path = "tests/claude_parallel.rs"]
mod claude_parallel;
#[cfg(test)]
#[path = "tests/claude_walk.rs"]
mod claude_walk;
#[cfg(test)]
#[path = "tests/copied_prefix.rs"]
mod copied_prefix;
#[cfg(test)]
#[path = "tests/direct_fork.rs"]
mod direct_fork;
#[cfg(test)]
#[path = "tests/fork_resume.rs"]
mod fork_resume;
#[cfg(test)]
#[path = "tests/lineage_cache.rs"]
mod lineage_cache;
#[cfg(test)]
#[path = "tests/paginated.rs"]
mod paginated;
#[cfg(test)]
#[path = "tests/support.rs"]
mod support;

#[path = "tests/period.rs"]
mod period;

#[cfg(test)]
#[path = "tests/archived.rs"]
mod archived;

#[cfg(test)]
#[path = "tests/codex_symlink.rs"]
mod codex_symlink;

#[cfg(test)]
#[path = "tests/codex_archived_rollouts.rs"]
mod codex_archived_rollouts;
#[path = "tests/codex_session_copies.rs"]
mod codex_session_copies;
#[path = "tests/codex_session_copies_limits.rs"]
mod codex_session_copies_limits;

#[path = "tests/claude_rates.rs"]
mod claude_rates;
#[cfg(test)]
#[path = "tests/codex_auto_review.rs"]
mod codex_auto_review;

#[path = "tests/codex_usage.rs"]
mod codex_usage;

#[path = "tests/codex_request_split.rs"]
mod codex_request_split;

#[cfg(test)]
#[path = "tests/codex_request_ledger.rs"]
mod codex_request_ledger;

#[path = "tests/claude_records.rs"]
mod claude_records;

#[cfg(test)]
#[path = "tests/claude_session_project.rs"]
mod claude_session_project;

#[path = "tests/claude_daily.rs"]
mod claude_daily;

#[path = "tests/codex_fork.rs"]
mod codex_fork;

#[path = "tests/codex_cache.rs"]
mod codex_cache;

#[path = "tests/codex_source_row_reuse.rs"]
mod codex_source_row_reuse;

#[path = "tests/codex_bounded.rs"]
mod codex_bounded;

#[path = "tests/window_coverage.rs"]
mod window_coverage;

#[path = "tests/codex_pending.rs"]
mod codex_pending;

#[path = "tests/codex_limit_orders.rs"]
mod codex_limit_orders;

#[path = "tests/spend_windows_codex.rs"]
mod spend_windows_codex;

#[path = "tests/spend_windows_claude.rs"]
mod spend_windows_claude;

#[path = "tests/spend_windows_claude_random.rs"]
mod spend_windows_claude_random;
#[path = "tests/totals.rs"]
mod totals;
