//! Recorded local token counts for OpenCode Go (upstream 0.67.0).
//!
//! OpenCode stores `tokens: {total, input, output, reasoning, cache: {read, write}}`
//! on assistant messages and `step-finish` parts. Costs stay the recorded `cost`
//! field; tokens are never used to derive a cost. A row whose tokens are absent,
//! malformed, negative, or overflowing has *unknown* tokens (never zero), and any
//! aggregate containing such a row has no complete token total.

use serde::Deserialize;

use crate::cost_scanner::ModelTokenCounts;

#[derive(Debug, Deserialize)]
struct RawTokens {
    total: Option<i64>,
    input: Option<i64>,
    output: Option<i64>,
    reasoning: Option<i64>,
    cache: Option<RawCache>,
}

#[derive(Debug, Deserialize)]
struct RawCache {
    read: Option<i64>,
    write: Option<i64>,
}

/// Usable token counts for one row. Classes the row did not record stay `None`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RowTokens {
    pub(super) total: u64,
    pub(super) input: Option<u64>,
    pub(super) output: Option<u64>,
    pub(super) reasoning: Option<u64>,
    pub(super) cache_read: Option<u64>,
    pub(super) cache_write: Option<u64>,
}

/// Outer `None` = invalid (negative); inner `None` = the class was not recorded.
fn non_negative(value: Option<i64>) -> Option<Option<u64>> {
    match value {
        None => Some(None),
        Some(count) => u64::try_from(count).ok().map(Some),
    }
}

impl RowTokens {
    /// Parse a `$.tokens` JSON object. `None` when malformed, when any present
    /// count (including `total`) is negative, or when no total can be resolved.
    pub(crate) fn parse(json: &str) -> Option<Self> {
        let raw: RawTokens = serde_json::from_str(json).ok()?;
        let cache = raw.cache.as_ref();
        let total = non_negative(raw.total)?;
        let input = non_negative(raw.input)?;
        let output = non_negative(raw.output)?;
        let reasoning = non_negative(raw.reasoning)?;
        let cache_read = non_negative(cache.and_then(|c| c.read))?;
        let cache_write = non_negative(cache.and_then(|c| c.write))?;
        // OpenCode separates output from reasoning and input from cache counts, so
        // the five components sum to the total when it was not recorded.
        let total = match total {
            Some(total) => total,
            None => [input, output, reasoning, cache_read, cache_write]
                .into_iter()
                .try_fold(0u64, |sum, value| sum.checked_add(value?))?,
        };
        Some(Self {
            total,
            input,
            output,
            reasoning,
            cache_read,
            cache_write,
        })
    }
}

/// Token sums over a bucket of rows (a day, a model, or a window).
///
/// Class sums add only what rows recorded. Completeness is tracked separately so
/// callers never present a partial sum as an exact total.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TokenSums {
    pub input: u64,
    pub output: u64,
    pub reasoning: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    pub total: u64,
    rows: u32,
    unusable_rows: u32,
    /// Usable rows that recorded both input and output.
    rows_with_io: u32,
    rows_with_reasoning: u32,
}

impl TokenSums {
    /// Add one row. `None` (or a row whose sums would overflow) makes the bucket incomplete.
    pub(crate) fn add(&mut self, tokens: Option<&RowTokens>) {
        self.rows = self.rows.saturating_add(1);
        let Some(tokens) = tokens else {
            self.unusable_rows = self.unusable_rows.saturating_add(1);
            return;
        };
        let sums = (
            self.input.checked_add(tokens.input.unwrap_or(0)),
            self.output.checked_add(tokens.output.unwrap_or(0)),
            self.reasoning.checked_add(tokens.reasoning.unwrap_or(0)),
            self.cache_read.checked_add(tokens.cache_read.unwrap_or(0)),
            self.cache_write
                .checked_add(tokens.cache_write.unwrap_or(0)),
            self.total.checked_add(tokens.total),
        );
        let (
            Some(input),
            Some(output),
            Some(reasoning),
            Some(cache_read),
            Some(cache_write),
            Some(total),
        ) = sums
        else {
            self.unusable_rows = self.unusable_rows.saturating_add(1);
            return;
        };
        self.input = input;
        self.output = output;
        self.reasoning = reasoning;
        self.cache_read = cache_read;
        self.cache_write = cache_write;
        self.total = total;
        if tokens.input.is_some() && tokens.output.is_some() {
            self.rows_with_io = self.rows_with_io.saturating_add(1);
        }
        if tokens.reasoning.is_some() {
            self.rows_with_reasoning = self.rows_with_reasoning.saturating_add(1);
        }
    }

    /// True when at least one row carried usable tokens.
    pub fn has_usable_rows(&self) -> bool {
        self.rows > self.unusable_rows
    }

    /// Rows that contribute to no exact token total: tokens missing, malformed,
    /// negative, or whose sums would overflow. Any such row makes every token
    /// total in the bucket unknown.
    pub fn unusable_rows(&self) -> u32 {
        self.unusable_rows
    }

    /// Rows whose input or output count is not exact: every unusable row, plus
    /// usable rows that omit input or output (a recorded total still counts for
    /// `complete_total`). The window and per-model unknown counts use this.
    pub fn unknown_token_rows(&self) -> u32 {
        self.rows.saturating_sub(self.rows_with_io)
    }

    /// Total tokens, only when every row in the bucket had usable tokens.
    pub fn complete_total(&self) -> Option<u64> {
        (self.rows > 0 && self.unusable_rows == 0).then_some(self.total)
    }

    /// Input + output tokens, only when every row recorded both classes.
    pub fn complete_input_output(&self) -> Option<u64> {
        if self.rows > 0 && self.rows_with_io == self.rows {
            self.input.checked_add(self.output)
        } else {
            None
        }
    }

    /// Reasoning tokens, only when every row in the bucket recorded them.
    pub fn complete_reasoning(&self) -> Option<u64> {
        (self.rows > 0 && self.rows_with_reasoning == self.rows).then_some(self.reasoning)
    }

    /// Shared cost-summary token counts. They can be partial: input and output
    /// add only what rows recorded, so callers must check `unknown_token_rows()`
    /// before showing them as exact. `cached_tokens` follows the local
    /// Claude/Pi convention (cache read + cache write) because the shared
    /// summary has no separate cache-write class. `None` when no row had usable
    /// tokens or the combined cache count cannot be represented.
    pub fn to_model_token_counts(&self) -> Option<ModelTokenCounts> {
        if !self.has_usable_rows() {
            return None;
        }
        let cached_tokens = self.cache_read.checked_add(self.cache_write)?;
        Some(ModelTokenCounts {
            input_tokens: self.input,
            output_tokens: self.output,
            cached_tokens,
            cache_read_tokens: self.cache_read,
            cache_creation_tokens: self.cache_write,
            reasoning_tokens: self.complete_reasoning(),
        })
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// Reference model of `TokenSums::add`: same counters, same checked u64
    /// sums, same early return when any class sum would overflow.
    #[derive(Debug, Default)]
    struct SumsModel {
        rows: u32,
        unusable: u32,
        io_rows: u32,
        reasoning_rows: u32,
        input: u64,
        output: u64,
        reasoning: u64,
        cache_read: u64,
        cache_write: u64,
        total: u64,
    }

    impl SumsModel {
        fn add(&mut self, tokens: Option<&RowTokens>) {
            self.rows = self.rows.saturating_add(1);
            let Some(tokens) = tokens else {
                self.unusable = self.unusable.saturating_add(1);
                return;
            };
            let sums = (
                self.input.checked_add(tokens.input.unwrap_or(0)),
                self.output.checked_add(tokens.output.unwrap_or(0)),
                self.reasoning.checked_add(tokens.reasoning.unwrap_or(0)),
                self.cache_read.checked_add(tokens.cache_read.unwrap_or(0)),
                self.cache_write
                    .checked_add(tokens.cache_write.unwrap_or(0)),
                self.total.checked_add(tokens.total),
            );
            let (
                Some(input),
                Some(output),
                Some(reasoning),
                Some(cache_read),
                Some(cache_write),
                Some(total),
            ) = sums
            else {
                self.unusable = self.unusable.saturating_add(1);
                return;
            };
            self.input = input;
            self.output = output;
            self.reasoning = reasoning;
            self.cache_read = cache_read;
            self.cache_write = cache_write;
            self.total = total;
            if tokens.input.is_some() && tokens.output.is_some() {
                self.io_rows = self.io_rows.saturating_add(1);
            }
            if tokens.reasoning.is_some() {
                self.reasoning_rows = self.reasoning_rows.saturating_add(1);
            }
        }

        fn complete_input_output(&self) -> Option<u64> {
            if self.rows > 0 && self.io_rows == self.rows {
                self.input.checked_add(self.output)
            } else {
                None
            }
        }

        fn complete_reasoning(&self) -> Option<u64> {
            (self.rows > 0 && self.reasoning_rows == self.rows).then_some(self.reasoning)
        }

        fn complete_total(&self) -> Option<u64> {
            (self.rows > 0 && self.unusable == 0).then_some(self.total)
        }

        /// Rows minus usable rows that recorded both input and output.
        fn unknown_token_rows(&self) -> u32 {
            self.rows.saturating_sub(self.io_rows)
        }
    }

    /// One optional token count: mostly small values, some negatives, rare
    /// i64 extremes so multi-row sums can overflow u64.
    fn count_strategy() -> impl Strategy<Value = i64> {
        prop_oneof![
            3 => 0i64..=1000,
            1 => -3i64..=3,
            1 => any::<i64>(),
        ]
    }

    fn opt_count() -> impl Strategy<Value = Option<i64>> {
        prop::option::of(count_strategy())
    }

    /// A `{"total":..,"input":..,"output":..,"reasoning":..,"cache":{..}}`
    /// object with a random subset of fields present.
    fn object_strategy() -> impl Strategy<Value = String> {
        (
            opt_count(),
            opt_count(),
            opt_count(),
            opt_count(),
            opt_count(),
            opt_count(),
        )
            .prop_map(
                |(total, input, output, reasoning, cache_read, cache_write)| {
                    let mut parts = Vec::new();
                    for (key, value) in [
                        ("total", total),
                        ("input", input),
                        ("output", output),
                        ("reasoning", reasoning),
                    ] {
                        if let Some(value) = value {
                            parts.push(format!("\"{key}\":{value}"));
                        }
                    }
                    if cache_read.is_some() || cache_write.is_some() {
                        let mut cache = Vec::new();
                        if let Some(value) = cache_read {
                            cache.push(format!("\"read\":{value}"));
                        }
                        if let Some(value) = cache_write {
                            cache.push(format!("\"write\":{value}"));
                        }
                        parts.push(format!("\"cache\":{{{}}}", cache.join(",")));
                    }
                    format!("{{{}}}", parts.join(","))
                },
            )
    }

    /// Well-formed payloads that are not token objects, plus type-mismatched
    /// fields: all parse to `None` (unusable) or a row without io.
    fn edge_payload_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "{}".to_string(),
            "{\"total\":7}".to_string(),
            "{\"input\":4}".to_string(),
            "{\"output\":2}".to_string(),
            "{\"total\":9,\"input\":4}".to_string(),
            "{\"total\":\"12\"}".to_string(),
            "{\"total\":1.5}".to_string(),
            "{\"total\":-3}".to_string(),
            "{\"cache\":{\"read\":2,\"write\":1}}".to_string(),
            "{\"total\":5,\"cache\":7}".to_string(),
            "5".to_string(),
            "\"text\"".to_string(),
            "null".to_string(),
            "[]".to_string(),
            "true".to_string(),
        ])
    }

    fn malformed_strategy() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "{".to_string(),
            "not json".to_string(),
            String::new(),
            "[1,".to_string(),
            "{\"total\":".to_string(),
            "tru".to_string(),
        ])
    }

    fn row_json_strategy() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => object_strategy(),
            2 => edge_payload_strategy(),
            1 => malformed_strategy(),
        ]
    }

    /// Token objects that always carry a recorded `total` and small
    /// non-negative counts, so `RowTokens::parse` succeeds; input and output
    /// presence varies per row to stress the io completeness boundary.
    fn parseable_object_strategy() -> impl Strategy<Value = String> {
        (
            0i64..=1000,
            prop::option::of(0i64..=1000),
            prop::option::of(0i64..=1000),
            prop::option::of(0i64..=1000),
            prop::option::of(0i64..=1000),
            prop::option::of(0i64..=1000),
        )
            .prop_map(
                |(total, input, output, reasoning, cache_read, cache_write)| {
                    let mut parts = vec![format!("\"total\":{total}")];
                    for (key, value) in [
                        ("input", input),
                        ("output", output),
                        ("reasoning", reasoning),
                    ] {
                        if let Some(value) = value {
                            parts.push(format!("\"{key}\":{value}"));
                        }
                    }
                    if cache_read.is_some() || cache_write.is_some() {
                        let mut cache = Vec::new();
                        if let Some(value) = cache_read {
                            cache.push(format!("\"read\":{value}"));
                        }
                        if let Some(value) = cache_write {
                            cache.push(format!("\"write\":{value}"));
                        }
                        parts.push(format!("\"cache\":{{{}}}", cache.join(",")));
                    }
                    format!("{{{}}}", parts.join(","))
                },
            )
    }

    /// Feed `jsons` through `RowTokens::parse` + `TokenSums::add` and check
    /// every completeness getter against the row-level model.
    fn assert_sums_match_model(
        jsons: &[String],
    ) -> Result<(), proptest::test_runner::TestCaseError> {
        let mut sums = TokenSums::default();
        let mut model = SumsModel::default();
        for json in jsons {
            let parsed = RowTokens::parse(json);
            sums.add(parsed.as_ref());
            model.add(parsed.as_ref());
        }
        prop_assert_eq!(sums.unusable_rows(), model.unusable, "unusable rows");
        prop_assert_eq!(
            sums.unknown_token_rows(),
            model.unknown_token_rows(),
            "unknown token rows"
        );
        prop_assert_eq!(
            sums.has_usable_rows(),
            model.rows > model.unusable,
            "has usable rows"
        );
        prop_assert_eq!(
            sums.complete_total(),
            model.complete_total(),
            "complete total"
        );
        prop_assert_eq!(
            sums.complete_input_output(),
            model.complete_input_output(),
            "complete input+output"
        );
        prop_assert_eq!(
            sums.complete_reasoning(),
            model.complete_reasoning(),
            "complete reasoning"
        );
        Ok(())
    }

    proptest! {
        /// B113 (0.85.0, fix commit 841278c60 "Report OpenCode Go unknown
        /// tokens and per-model counts in cost"): rows missing input or
        /// output — or unusable entirely — must leave `complete_input_output`
        /// at `None`, and `unknown_token_rows` must count every row that did
        /// not record both classes, never silently reporting partial sums.
        #[test]
        fn token_sums_match_the_row_level_model(
            jsons in prop::collection::vec(row_json_strategy(), 0..=10),
        ) {
            assert_sums_match_model(&jsons)?;
        }

        /// B113 (0.85.0, fix commit 841278c60): same completeness contract on
        /// parseable token objects whose input/output presence varies, so the
        /// Some branch of `complete_input_output` is exercised with its exact
        /// summed value.
        #[test]
        fn token_sums_io_boundary_on_parseable_rows(
            jsons in prop::collection::vec(parseable_object_strategy(), 1..=8),
        ) {
            assert_sums_match_model(&jsons)?;
        }
    }
}
