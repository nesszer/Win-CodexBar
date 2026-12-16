//! Per-UTC-day bucketing of the OpenAI Admin API costs and completions listings.
//!
//! Mirrors upstream v0.66.0 `Resources/Plugins/openai.js` (`daily` map, `bucket()`) and the
//! card bounds in `OpenAIAPIProviderDescriptor.mapPluginCard`. Buckets are keyed by
//! `start_time`; the first bucket seen for a day fixes its `end_time`.

use chrono::{DateTime, Utc};
use std::collections::{BTreeMap, HashMap};

use super::{CompletionsUsageBucket, CostBucket, cost_amount};
use crate::core::{
    OpenAiApiDailyUsage, OpenAiApiLineItemCost, OpenAiApiModelUsage, OpenAiApiUsageHistory,
    ProviderError,
};

/// Upstream card bound: line items plus models across every day.
const MAX_CARD_ENTRIES: usize = 10_000;
/// Largest integer a JavaScript number holds exactly; upstream rejects anything above it.
const MAX_SAFE_COUNT: u64 = 9_007_199_254_740_991;
const SECONDS_PER_DAY: i64 = 86_400;
const DEFAULT_LINE_ITEM: &str = "API";
const DEFAULT_MODEL: &str = "Responses and Chat Completions";

/// Running per-model totals for one day. `input` and `output` include audio tokens and
/// `cached` is a subset of `input`.
#[derive(Default)]
struct ModelTotals {
    requests: u64,
    input: u64,
    cached: u64,
    output: u64,
}

struct DayAccumulator {
    start: i64,
    end: i64,
    cost: f64,
    lines: HashMap<String, f64>,
    models: HashMap<String, ModelTotals>,
}

impl DayAccumulator {
    fn new(start: i64, end: i64) -> Self {
        Self {
            start,
            end,
            cost: 0.0,
            lines: HashMap::new(),
            models: HashMap::new(),
        }
    }

    fn finish(self) -> Result<OpenAiApiDailyUsage, ProviderError> {
        let mut line_items: Vec<_> = self
            .lines
            .into_iter()
            .map(|(name, cost_usd)| OpenAiApiLineItemCost { name, cost_usd })
            .collect();
        line_items.sort_by(|a, b| {
            b.cost_usd
                .total_cmp(&a.cost_usd)
                .then_with(|| a.name.cmp(&b.name))
        });
        let mut models: Vec<_> = self
            .models
            .into_iter()
            .map(|(name, totals)| {
                Ok(OpenAiApiModelUsage {
                    name,
                    requests: totals.requests,
                    input_tokens: totals.input,
                    cached_input_tokens: totals.cached,
                    output_tokens: totals.output,
                    total_tokens: checked_count_sum(
                        totals.input,
                        totals.output,
                        "model total_tokens",
                    )?,
                })
            })
            .collect::<Result<Vec<_>, ProviderError>>()?;
        models.sort_by(|a, b| {
            b.total_tokens
                .cmp(&a.total_tokens)
                .then_with(|| a.name.cmp(&b.name))
        });
        let sum = |field: fn(&OpenAiApiModelUsage) -> u64, name: &str| {
            models.iter().try_fold(0_u64, |sum, model| {
                checked_count_sum(sum, field(model), name)
            })
        };
        Ok(OpenAiApiDailyUsage {
            start_time: self.start,
            end_time: self.end,
            cost_usd: self.cost,
            requests: sum(|model| model.requests, "daily requests")?,
            input_tokens: sum(|model| model.input_tokens, "daily input_tokens")?,
            cached_input_tokens: sum(
                |model| model.cached_input_tokens,
                "daily cached_input_tokens",
            )?,
            output_tokens: sum(|model| model.output_tokens, "daily output_tokens")?,
            total_tokens: sum(|model| model.total_tokens, "daily total_tokens")?,
            line_items,
            models,
        })
    }
}

/// Group both listings by UTC day. Days that start after `now` are dropped and only the
/// newest `history_days` remain, ascending by start time.
pub(super) fn daily_usage(
    costs: &[CostBucket],
    completions: &[CompletionsUsageBucket],
    now: DateTime<Utc>,
    history_days: u32,
) -> Result<Vec<OpenAiApiDailyUsage>, ProviderError> {
    let mut days: BTreeMap<i64, DayAccumulator> = BTreeMap::new();

    for bucket in costs {
        let day = days
            .entry(bucket.start_time)
            .or_insert_with(|| DayAccumulator::new(bucket.start_time, bucket.end_time));
        for result in &bucket.results {
            let amount = cost_amount(result)?;
            day.cost += amount;
            *day.lines
                .entry(display_name(result.line_item.as_deref(), DEFAULT_LINE_ITEM))
                .or_default() += amount;
        }
    }

    for bucket in completions {
        let day = days
            .entry(bucket.start_time)
            .or_insert_with(|| DayAccumulator::new(bucket.start_time, bucket.end_time));
        for result in &bucket.results {
            let input = count(result.input_tokens, "input_tokens")?;
            let cached = count(result.input_cached_tokens, "input_cached_tokens")?;
            // Audio breakdowns are already inside `input_tokens`/`output_tokens`; they are
            // validated but never added again (upstream 5a40ac439).
            count(result.input_audio_tokens, "input_audio_tokens")?;
            let output = count(result.output_tokens, "output_tokens")?;
            count(result.output_audio_tokens, "output_audio_tokens")?;
            let requests = count(result.num_model_requests, "num_model_requests")?;
            let model = day
                .models
                .entry(display_name(result.model.as_deref(), DEFAULT_MODEL))
                .or_default();
            model.requests = checked_count_sum(model.requests, requests, "model requests")?;
            model.input = checked_count_sum(model.input, input, "model input_tokens")?;
            model.cached = checked_count_sum(model.cached, cached, "model cached_input_tokens")?;
            model.output = checked_count_sum(model.output, output, "model output_tokens")?;
        }
    }

    let now = now.timestamp();
    let mut daily: Vec<_> = days
        .into_values()
        .filter(|day| day.start <= now)
        .map(DayAccumulator::finish)
        .collect::<Result<_, ProviderError>>()?;
    let excess = daily.len().saturating_sub(history_days as usize);
    daily.drain(..excess);
    Ok(daily)
}

/// Add a zero bucket for every day in `day_starts` that has no bucket yet, then keep
/// the list ascending. Days match by UTC day, so a bucket that starts mid-day still
/// counts as its day. An empty `daily` stays empty: the chart keeps its empty state
/// when the API reported nothing at all, and only a fetch with data proves the
/// missing days are zero.
pub(crate) fn fill_missing_days(
    daily: &mut Vec<OpenAiApiDailyUsage>,
    day_starts: impl IntoIterator<Item = i64>,
) {
    if daily.is_empty() {
        return;
    }
    for start in day_starts {
        let day = start.div_euclid(SECONDS_PER_DAY);
        if daily
            .iter()
            .any(|existing| existing.start_time.div_euclid(SECONDS_PER_DAY) == day)
        {
            continue;
        }
        let start_time = day * SECONDS_PER_DAY;
        daily.push(OpenAiApiDailyUsage {
            start_time,
            end_time: start_time + SECONDS_PER_DAY,
            cost_usd: 0.0,
            requests: 0,
            input_tokens: 0,
            cached_input_tokens: 0,
            output_tokens: 0,
            total_tokens: 0,
            line_items: Vec::new(),
            models: Vec::new(),
        });
    }
    daily.sort_by_key(|day| day.start_time);
}

/// The card payload for `daily`, or `None` when it breaks an upstream card bound (a day
/// that does not end after it starts, or more than [`MAX_CARD_ENTRIES`] breakdown rows).
/// The chart is auxiliary, so an out-of-bounds history is dropped and the spend summary
/// still shows, where upstream would fail the whole fetch.
pub(super) fn usage_history(
    daily: Vec<OpenAiApiDailyUsage>,
    history_days: u32,
    project_id: Option<&str>,
) -> Option<OpenAiApiUsageHistory> {
    if daily.iter().any(|day| day.end_time <= day.start_time) {
        tracing::warn!("Dropping OpenAI API daily history: a bucket does not end after it starts");
        return None;
    }
    if daily.iter().any(|day| !counts_fit_js_number(day)) {
        tracing::warn!(
            "Dropping OpenAI API daily history: an aggregate count exceeds the JavaScript safe-integer range"
        );
        return None;
    }
    let entries: usize = daily
        .iter()
        .map(|day| day.line_items.len() + day.models.len())
        .sum();
    if entries > MAX_CARD_ENTRIES {
        tracing::warn!(entries, "Dropping OpenAI API daily history: too many rows");
        return None;
    }
    Some(OpenAiApiUsageHistory {
        history_days,
        project_id: project_id.map(ToOwned::to_owned),
        daily,
    })
}

fn counts_fit_js_number(day: &OpenAiApiDailyUsage) -> bool {
    let safe = |count| count <= MAX_SAFE_COUNT;
    [
        day.requests,
        day.input_tokens,
        day.cached_input_tokens,
        day.output_tokens,
        day.total_tokens,
    ]
    .into_iter()
    .all(safe)
        && day.models.iter().all(|model| {
            [
                model.requests,
                model.input_tokens,
                model.cached_input_tokens,
                model.output_tokens,
                model.total_tokens,
            ]
            .into_iter()
            .all(safe)
        })
}

fn checked_count_sum(left: u64, right: u64, field: &str) -> Result<u64, ProviderError> {
    left.checked_add(right).ok_or_else(|| {
        ProviderError::Parse(format!(
            "OpenAI API completions {field} total exceeds the supported integer range"
        ))
    })
}

/// Upstream `name()`: a trimmed non-empty string, else the fallback.
fn display_name(raw: Option<&str>, fallback: &str) -> String {
    raw.map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or(fallback)
        .to_string()
}

/// Upstream `integer(value, field, optional)`: absent is zero; negative or beyond the
/// JavaScript safe-integer range is a parse failure.
fn count(value: Option<i64>, field: &str) -> Result<u64, ProviderError> {
    let Some(value) = value else { return Ok(0) };
    u64::try_from(value)
        .ok()
        .filter(|value| *value <= MAX_SAFE_COUNT)
        .ok_or_else(|| {
            ProviderError::Parse(format!(
                "OpenAI API completions {field} must be a non-negative integer"
            ))
        })
}

#[cfg(test)]
mod properties {
    use super::super::{CompletionsUsageResult, HISTORY_DAYS};
    use super::*;
    use chrono::TimeZone;
    use proptest::prelude::*;
    use std::collections::BTreeSet;

    /// Fixed clock for `daily_usage`; generated bucket starts stay within a
    /// few days of it.
    const NOW: i64 = 1_700_179_200;
    const DAY: i64 = SECONDS_PER_DAY;
    /// `MAX_SAFE_COUNT` (2^53 - 1) fits in `i64`; `cast_signed` keeps
    /// clippy's `cast_possible_wrap` quiet.
    const MAX_SAFE_COUNT_I64: i64 = MAX_SAFE_COUNT.cast_signed();

    fn now() -> DateTime<Utc> {
        Utc.timestamp_opt(NOW, 0).single().unwrap()
    }

    /// One `Option<i64>` count field: absent, valid (0..=MAX_SAFE_COUNT), or
    /// invalid (negative or above the bound `count()` enforces).
    fn count_value() -> impl Strategy<Value = Option<i64>> {
        prop_oneof![
            3 => Just(None),
            5 => (0i64..1_001).prop_map(Some),
            2 => (1_001i64..(MAX_SAFE_COUNT_I64 + 1)).prop_map(Some),
            1 => Just(Some(MAX_SAFE_COUNT_I64)),
            1 => Just(Some(MAX_SAFE_COUNT_I64 + 1)),
            1 => ((i64::MAX - 1_000)..i64::MAX).prop_map(Some),
            1 => (-1_000i64..0).prop_map(Some),
        ]
    }

    /// Maps any generated count into the valid range `count()` accepts.
    fn valid_count(value: Option<i64>) -> Option<i64> {
        value.map(|value| value.rem_euclid(MAX_SAFE_COUNT_I64 + 1))
    }

    /// Mirrors `count()`: a present count outside 0..=MAX_SAFE_COUNT is a
    /// parse failure.
    fn has_invalid_count(buckets: &[CompletionsUsageBucket]) -> bool {
        buckets.iter().any(|bucket| {
            bucket.results.iter().any(|usage| {
                [
                    usage.input_tokens,
                    usage.input_cached_tokens,
                    usage.output_tokens,
                    usage.input_audio_tokens,
                    usage.output_audio_tokens,
                    usage.num_model_requests,
                ]
                .into_iter()
                .flatten()
                .any(|value| !(0..=MAX_SAFE_COUNT_I64).contains(&value))
            })
        })
    }

    /// Model names exercise the default fallback, trimming and merging.
    fn model_name() -> impl Strategy<Value = Option<String>> {
        prop_oneof![
            1 => Just(None),
            1 => Just(Some(String::new())),
            1 => Just(Some("   ".to_string())),
            2 => Just(Some("gpt-a".to_string())),
            2 => Just(Some("gpt-b".to_string())),
            1 => Just(Some(" gpt-a ".to_string())),
        ]
    }

    /// Generated completions buckets. `all_valid` sanitizes every count into
    /// the accepted range; otherwise counts may be invalid.
    fn completions_spec() -> impl Strategy<Value = Vec<CompletionsUsageBucket>> {
        (
            any::<bool>(),
            prop::collection::vec(
                (
                    NOW - 30 * DAY..NOW + DAY,
                    prop::collection::vec(
                        (
                            model_name(),
                            (
                                count_value(),
                                count_value(),
                                count_value(),
                                count_value(),
                                count_value(),
                                count_value(),
                            ),
                        ),
                        1..5,
                    ),
                ),
                1..5,
            ),
        )
            .prop_map(|(all_valid, buckets)| {
                let fix = |value: Option<i64>| {
                    if all_valid { valid_count(value) } else { value }
                };
                buckets
                    .into_iter()
                    .map(|(start_time, results)| CompletionsUsageBucket {
                        start_time,
                        end_time: start_time + DAY,
                        results: results
                            .into_iter()
                            .map(|(model, counts)| CompletionsUsageResult {
                                model,
                                input_tokens: fix(counts.0),
                                input_cached_tokens: fix(counts.1),
                                output_tokens: fix(counts.2),
                                input_audio_tokens: fix(counts.3),
                                output_audio_tokens: fix(counts.4),
                                num_model_requests: fix(counts.5),
                            })
                            .collect(),
                    })
                    .collect()
            })
    }

    /// One existing daily bucket; duplicate UTC days are deduplicated later.
    fn existing_day() -> impl Strategy<Value = OpenAiApiDailyUsage> {
        (
            -40i64..41,
            0u8..3,
            (0u8..10).prop_map(|cents| f64::from(cents) * 0.25),
            0u64..1_000,
            0u64..1_000,
            0u64..1_000,
            0u64..1_000,
        )
            .prop_map(|(day, offset, cost, requests, input, cached, output)| {
                let start_time = day * DAY + [0i64, 1, 86_399][offset as usize];
                OpenAiApiDailyUsage {
                    start_time,
                    end_time: start_time + 3_600,
                    cost_usd: cost,
                    requests,
                    input_tokens: input,
                    cached_input_tokens: cached,
                    output_tokens: output,
                    total_tokens: input + output,
                    line_items: Vec::new(),
                    models: Vec::new(),
                }
            })
    }

    /// A requested window start: a day index plus a mid-day offset, so the
    /// same UTC day can arrive twice or under different timestamps.
    fn requested_start() -> impl Strategy<Value = i64> {
        (-45i64..46, 0u8..3)
            .prop_map(|(day, offset)| day * DAY + [0i64, 1, 86_399][offset as usize])
    }

    fn fill_spec() -> impl Strategy<Value = (Vec<OpenAiApiDailyUsage>, Vec<i64>)> {
        (
            prop::collection::vec(existing_day(), 0..7),
            prop::collection::vec(requested_start(), 0..13),
        )
            .prop_map(|(days, starts)| {
                // Keep one entry per UTC day, like `daily_usage` output.
                let mut by_day: BTreeMap<i64, OpenAiApiDailyUsage> = BTreeMap::new();
                for day in days {
                    by_day.entry(day.start_time.div_euclid(DAY)).or_insert(day);
                }
                let mut days: Vec<_> = by_day.into_values().collect();
                days.sort_by_key(|day| day.start_time);
                (days, starts)
            })
    }

    proptest! {
        /// B139 (0.85.0): the Admin API input and output totals already
        /// include audio tokens, so per-model and per-day totals must equal
        /// the text-token sums only; audio fields are validated but never
        /// added, and an out-of-range count still fails the fetch.
        #[test]
        fn audio_tokens_are_never_added_to_totals(completions in completions_spec()) {
            let invalid = has_invalid_count(&completions);
            let result = daily_usage(&[], &completions, now(), HISTORY_DAYS);
            if invalid {
                prop_assert!(result.is_err(), "an invalid count must fail the fetch");
                return Ok(());
            }
            prop_assert!(result.is_ok(), "all counts valid but the fetch failed");
            let Ok(daily) = result else { return Ok(()) };

            // Expected totals per bucket start, then per model display name:
            // requests, input, cached, output (audio deliberately absent).
            let mut expected: BTreeMap<i64, BTreeMap<String, [u64; 4]>> = BTreeMap::new();
            for bucket in &completions {
                if bucket.start_time > NOW {
                    continue;
                }
                for usage in &bucket.results {
                    let name = display_name(usage.model.as_deref(), DEFAULT_MODEL);
                    let totals = expected
                        .entry(bucket.start_time)
                        .or_default()
                        .entry(name)
                        .or_insert([0u64; 4]);
                    for (slot, value) in [
                        (0usize, usage.input_tokens),
                        (1, usage.input_cached_tokens),
                        (2, usage.output_tokens),
                        (3, usage.num_model_requests),
                    ] {
                        if let Some(value) = value {
                            totals[slot] += value as u64;
                        }
                    }
                }
            }

            let actual_starts: Vec<i64> = daily.iter().map(|day| day.start_time).collect();
            let expected_starts: Vec<i64> = expected.keys().copied().collect();
            prop_assert_eq!(actual_starts, expected_starts, "day coverage changed");

            for day in &daily {
                let models = &expected[&day.start_time];
                let sum = |slot: usize| {
                    models.values().map(|totals| totals[slot]).sum::<u64>()
                };
                prop_assert_eq!(day.requests, sum(3), "daily requests");
                prop_assert_eq!(day.input_tokens, sum(0), "daily input_tokens");
                prop_assert_eq!(
                    day.cached_input_tokens,
                    sum(1),
                    "daily cached_input_tokens"
                );
                prop_assert_eq!(day.output_tokens, sum(2), "daily output_tokens");
                prop_assert_eq!(
                    day.total_tokens,
                    sum(0) + sum(2),
                    "total must be input + output"
                );
                prop_assert_eq!(day.cost_usd.to_bits(), 0, "no costs were generated");
                prop_assert!(day.line_items.is_empty());
                prop_assert_eq!(day.models.len(), models.len());
                for model in &day.models {
                    prop_assert!(
                        models.contains_key(&model.name),
                        "unexpected model {}",
                        model.name
                    );
                    let totals = models[&model.name];
                    prop_assert_eq!(model.requests, totals[3], "model requests");
                    prop_assert_eq!(model.input_tokens, totals[0], "model input_tokens");
                    prop_assert_eq!(
                        model.cached_input_tokens,
                        totals[1],
                        "model cached_input_tokens"
                    );
                    prop_assert_eq!(model.output_tokens, totals[2], "model output_tokens");
                    prop_assert_eq!(
                        model.total_tokens,
                        totals[0] + totals[2],
                        "model total_tokens"
                    );
                }
            }
        }

        /// B102 (0.85.0): the daily chart keeps every day of the window, so
        /// `fill_missing_days` adds a zero bucket for each requested UTC day
        /// that has none, keeps the list ascending, preserves existing
        /// buckets, and leaves an empty history empty.
        #[test]
        fn fill_missing_days_covers_every_requested_day(
            (daily, day_starts) in fill_spec(),
        ) {
            let mut filled = daily.clone();
            let original = daily;
            let requested: BTreeSet<i64> = day_starts
                .iter()
                .map(|start| start.div_euclid(DAY))
                .collect();
            let existing: BTreeSet<i64> = original
                .iter()
                .map(|day| day.start_time.div_euclid(DAY))
                .collect();

            fill_missing_days(&mut filled, day_starts);

            if original.is_empty() {
                prop_assert!(filled.is_empty(), "an empty history must stay empty");
                return Ok(());
            }

            prop_assert!(
                filled
                    .windows(2)
                    .all(|pair| pair[0].start_time <= pair[1].start_time),
                "filled days must stay sorted by start_time"
            );

            let mut counts: BTreeMap<i64, usize> = BTreeMap::new();
            for day in &filled {
                *counts.entry(day.start_time.div_euclid(DAY)).or_default() += 1;
            }
            let expected_days: BTreeSet<i64> = requested.union(&existing).copied().collect();
            for day in &expected_days {
                prop_assert_eq!(
                    counts.get(day).copied().unwrap_or(0),
                    1,
                    "UTC day {} must appear exactly once",
                    day
                );
            }
            prop_assert_eq!(
                counts.keys().copied().collect::<BTreeSet<_>>(),
                expected_days,
                "filled days must be exactly the requested plus existing UTC days"
            );

            for &day in requested.difference(&existing) {
                let entry = filled
                    .iter()
                    .find(|entry| entry.start_time.div_euclid(DAY) == day);
                prop_assert!(entry.is_some(), "requested UTC day {} is missing", day);
                let Some(entry) = entry else { continue };
                prop_assert_eq!(entry.start_time, day * DAY, "added bucket day start");
                prop_assert_eq!(entry.end_time, day * DAY + DAY, "added bucket day end");
                prop_assert_eq!(entry.cost_usd.to_bits(), 0);
                prop_assert_eq!(entry.requests, 0);
                prop_assert_eq!(entry.input_tokens, 0);
                prop_assert_eq!(entry.cached_input_tokens, 0);
                prop_assert_eq!(entry.output_tokens, 0);
                prop_assert_eq!(entry.total_tokens, 0);
                prop_assert!(entry.line_items.is_empty());
                prop_assert!(entry.models.is_empty());
            }

            for day in &original {
                prop_assert!(filled.contains(day), "an existing bucket changed");
            }
        }
    }
}
