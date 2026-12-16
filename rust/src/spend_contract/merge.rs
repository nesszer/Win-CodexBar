//! Activity histograms and the helpers that merge native and imported spend.

use std::collections::BTreeMap;

use chrono::{DateTime, Datelike, Local, Timelike, Utc};

use super::{CostCoverageCounts, SpendActivityCell, SpendDailyPoint, SpendModelRow, SpendTokenMix};
use crate::codex_workspaces::SessionUsage;

/// Conversation counts per local (weekday, hour) cell.
#[derive(Default)]
pub(super) struct ActivityHistogram(pub(super) BTreeMap<(u8, u8), u32>);

impl ActivityHistogram {
    pub(super) fn add_local(&mut self, timestamp: DateTime<Utc>) {
        let local = timestamp.with_timezone(&Local);
        #[allow(
            clippy::cast_possible_truncation,
            reason = "weekday (0-6) and hour (0-23) fit u8"
        )]
        let key = (
            local.weekday().num_days_from_monday() as u8,
            local.hour() as u8,
        );
        self.add(key, 1);
    }

    pub(super) fn add(&mut self, key: (u8, u8), conversations: u32) {
        let count = self.0.entry(key).or_insert(0);
        *count = count.saturating_add(conversations);
    }

    pub(super) fn into_cells(self) -> Vec<SpendActivityCell> {
        self.0
            .into_iter()
            .map(|((weekday, hour), conversations)| SpendActivityCell {
                weekday,
                hour,
                conversations,
            })
            .collect()
    }
}

pub(super) fn activity_from_sessions(sessions: &[SessionUsage]) -> Vec<SpendActivityCell> {
    let mut activity = ActivityHistogram::default();
    for session in sessions {
        if let Some(timestamp) = session.latest_activity.or(session.started_at) {
            activity.add_local(timestamp);
        }
    }
    activity.into_cells()
}
pub(super) fn sum_optional_cost(left: Option<f64>, right: Option<f64>) -> Option<f64> {
    let valid = |value: f64| value.is_finite() && value >= 0.0;
    match (left, right) {
        (Some(left), Some(right)) if valid(left) && valid(right) => {
            let total = left + right;
            valid(total).then_some(total)
        }
        (Some(value), None) | (None, Some(value)) if valid(value) => Some(value),
        (None, None) => None,
        _ => None,
    }
}

pub(super) fn merge_coverage(
    left: CostCoverageCounts,
    right: &CostCoverageCounts,
) -> (CostCoverageCounts, bool) {
    let priced = left.priced.checked_add(right.priced);
    let unpriced = left.unpriced.checked_add(right.unpriced);
    let unmetered = left.unmetered.checked_add(right.unmetered);
    let estimated = left.estimated.checked_add(right.estimated);
    let exact =
        priced.is_some() && unpriced.is_some() && unmetered.is_some() && estimated.is_some();
    let merged = CostCoverageCounts {
        priced: priced.unwrap_or(u32::MAX),
        unpriced: unpriced.unwrap_or(u32::MAX),
        unmetered: unmetered.unwrap_or(u32::MAX),
        estimated: estimated.unwrap_or(u32::MAX),
    };
    let exact = exact && merged.checked_total().is_some();
    (merged, exact)
}

pub(super) fn merge_token_mix(mut left: SpendTokenMix, right: &SpendTokenMix) -> SpendTokenMix {
    let mut overflowed_classes = left.overflowed_classes | right.overflowed_classes;
    for (bit, merged, incoming) in [
        (0, &mut left.input_tokens, right.input_tokens),
        (1, &mut left.output_tokens, right.output_tokens),
        (2, &mut left.cache_read_tokens, right.cache_read_tokens),
        (
            3,
            &mut left.cache_creation_tokens,
            right.cache_creation_tokens,
        ),
        (4, &mut left.reasoning_tokens, right.reasoning_tokens),
    ] {
        *merged = merge_token_class(*merged, incoming, &mut overflowed_classes, 1 << bit);
    }
    left.overflowed_classes = overflowed_classes;
    left
}

pub(super) fn merge_token_class(
    left: Option<u64>,
    right: Option<u64>,
    overflowed_classes: &mut u8,
    bit: u8,
) -> Option<u64> {
    if *overflowed_classes & bit != 0 {
        return None;
    }
    match (left, right) {
        (Some(left), Some(right)) => match left.checked_add(right) {
            Some(total) => Some(total),
            None => {
                *overflowed_classes |= bit;
                None
            }
        },
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

pub(super) fn add_optional(left: Option<u64>, right: Option<u64>) -> Option<u64> {
    match (left, right) {
        (Some(left), Some(right)) => left.checked_add(right),
        (Some(left), None) => Some(left),
        (None, Some(right)) => Some(right),
        (None, None) => None,
    }
}

/// Adds one per-model token class. Unknown is sticky: once either side is
/// unknown the sum stays unknown, and an overflow is unknown too, so a
/// per-model total never pretends to be exact.
pub(super) fn add_known_tokens(total: &mut Option<u64>, incoming: Option<u64>) {
    *total = match (*total, incoming) {
        (Some(total), Some(incoming)) => total.checked_add(incoming),
        _ => None,
    };
}

pub(super) fn merge_models(
    mut left: Vec<SpendModelRow>,
    right: &[SpendModelRow],
) -> Vec<SpendModelRow> {
    for incoming in right {
        if let Some(existing) = left.iter_mut().find(|row| row.model == incoming.model) {
            existing.cost_usd = sum_optional_cost(existing.cost_usd, incoming.cost_usd);
            add_known_tokens(&mut existing.input_tokens, incoming.input_tokens);
            add_known_tokens(&mut existing.output_tokens, incoming.output_tokens);
            add_known_tokens(&mut existing.cache_read_tokens, incoming.cache_read_tokens);
            add_known_tokens(&mut existing.total_tokens, incoming.total_tokens);
            existing.custom_pricing |= incoming.custom_pricing;
        } else {
            left.push(incoming.clone());
        }
    }
    left.sort_by(|a, b| {
        b.cost_usd
            .partial_cmp(&a.cost_usd)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.model.cmp(&b.model))
    });
    left
}

pub(super) fn merge_daily(
    left: Vec<SpendDailyPoint>,
    right: &[SpendDailyPoint],
) -> Vec<SpendDailyPoint> {
    let mut days: BTreeMap<String, SpendDailyPoint> = left
        .into_iter()
        .map(|point| (point.day.clone(), point))
        .collect();
    for incoming in right {
        let entry = days
            .entry(incoming.day.clone())
            .or_insert_with(|| SpendDailyPoint {
                day: incoming.day.clone(),
                cost_usd: None,
                total_tokens: None,
            });
        entry.cost_usd = sum_optional_cost(entry.cost_usd, incoming.cost_usd);
        entry.total_tokens = add_optional(entry.total_tokens, incoming.total_tokens);
    }
    days.into_values().collect()
}

pub(super) fn merge_activity(
    left: Vec<SpendActivityCell>,
    right: &[SpendActivityCell],
) -> Vec<SpendActivityCell> {
    // Collected, not added: a duplicate cell on the left keeps the last count.
    let mut activity = ActivityHistogram(
        left.into_iter()
            .map(|cell| ((cell.weekday, cell.hour), cell.conversations))
            .collect(),
    );
    for cell in right {
        activity.add((cell.weekday, cell.hour), cell.conversations);
    }
    activity.into_cells()
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use std::collections::HashSet;

    /// One token-class draw: unknown, known zero, ordinary, or near the u64
    /// ceiling so `checked_add` overflows.
    fn token_class() -> impl Strategy<Value = Option<u64>> {
        prop_oneof![
            3 => Just(None),
            2 => Just(Some(0)),
            5 => (0u64..=1_000_000_000).prop_map(Some),
            3 => (u64::MAX - 1_000..=u64::MAX).prop_map(Some),
        ]
    }

    /// A small model-name pool so left and right rows collide and merge.
    fn model_name() -> impl Strategy<Value = String> {
        prop_oneof![
            Just("model-a".to_string()),
            Just("model-b".to_string()),
            Just("model-c".to_string()),
            Just("model-d".to_string()),
            Just("model-e".to_string()),
            Just("model-f".to_string()),
            Just("model-g".to_string()),
            Just("model-h".to_string()),
        ]
    }

    type RowFields = (
        Option<f64>,
        Option<u64>,
        Option<u64>,
        Option<u64>,
        Option<u64>,
        bool,
    );

    fn row_fields() -> impl Strategy<Value = RowFields> {
        (
            prop_oneof![
                2 => Just(None),
                8 => (0.0f64..1_000_000.0).prop_map(Some),
            ],
            token_class(),
            token_class(),
            token_class(),
            token_class(),
            any::<bool>(),
        )
    }

    /// One side of the merge: rows with unique model names (first row wins
    /// on a clash), so every model merges at most once per side.
    fn side_rows() -> impl Strategy<Value = Vec<SpendModelRow>> {
        prop::collection::vec((model_name(), row_fields()), 0..=8).prop_map(|pairs| {
            let mut seen = HashSet::new();
            pairs
                .into_iter()
                .filter(|(model, _)| seen.insert(model.clone()))
                .map(
                    |(model, (cost_usd, input, output, cache_read, total, custom))| SpendModelRow {
                        model,
                        cost_usd,
                        input_tokens: input,
                        output_tokens: output,
                        cache_read_tokens: cache_read,
                        total_tokens: total,
                        custom_pricing: custom,
                    },
                )
                .collect()
        })
    }

    /// The contract rule for one token class: known + known sums (overflow
    /// is unknown); any unknown side makes the class unknown. A model present
    /// on only one side keeps that side's value untouched.
    fn expected_tokens(left: Option<Option<u64>>, right: Option<Option<u64>>) -> Option<u64> {
        match (left, right) {
            (Some(Some(left)), Some(Some(right))) => left.checked_add(right),
            (Some(_), Some(_)) => None,
            (Some(value), None) | (None, Some(value)) => value,
            (None, None) => None,
        }
    }

    proptest! {
        /// B110 (0.85.0): per-model token fields are Option<u64>; a merged
        /// class is Some only when both sides are Some and the sum does not
        /// overflow — unknown is sticky and never summed as zero.
        #[test]
        fn merge_models_keeps_unknown_and_overflowed_tokens_unknown(
            (left, right) in (side_rows(), side_rows()),
        ) {
            let merged = merge_models(left.clone(), &right);
            let mut expected_models: HashSet<&str> = HashSet::new();
            for row in left.iter().chain(right.iter()) {
                expected_models.insert(row.model.as_str());
            }
            assert_eq!(
                merged.len(),
                expected_models.len(),
                "one row per model in the union"
            );
            for model in expected_models {
                let l = left.iter().find(|row| row.model == model);
                let r = right.iter().find(|row| row.model == model);
                let row = merged
                    .iter()
                    .find(|row| row.model == model)
                    .expect("every union model has a row");
                for (name, expected, actual) in [
                    (
                        "input_tokens",
                        expected_tokens(l.map(|row| row.input_tokens), r.map(|row| row.input_tokens)),
                        row.input_tokens,
                    ),
                    (
                        "output_tokens",
                        expected_tokens(
                            l.map(|row| row.output_tokens),
                            r.map(|row| row.output_tokens),
                        ),
                        row.output_tokens,
                    ),
                    (
                        "cache_read_tokens",
                        expected_tokens(
                            l.map(|row| row.cache_read_tokens),
                            r.map(|row| row.cache_read_tokens),
                        ),
                        row.cache_read_tokens,
                    ),
                    (
                        "total_tokens",
                        expected_tokens(l.map(|row| row.total_tokens), r.map(|row| row.total_tokens)),
                        row.total_tokens,
                    ),
                ] {
                    assert_eq!(actual, expected, "{model} {name}");
                }
            }
        }

        /// B110 (0.85.0): the token merge is commutative — merging A into B
        /// gives the same per-model token fields as merging B into A.
        #[test]
        fn merge_models_is_commutative_on_token_fields(
            (left, right) in (side_rows(), side_rows()),
        ) {
            let ab = merge_models(left.clone(), &right);
            let ba = merge_models(right.clone(), &left);
            assert_eq!(ab.len(), ba.len());
            for row_a in &ab {
                let row_b = ba
                    .iter()
                    .find(|row| row.model == row_a.model)
                    .expect("same model set");
                assert_eq!(row_a.input_tokens, row_b.input_tokens);
                assert_eq!(row_a.output_tokens, row_b.output_tokens);
                assert_eq!(row_a.cache_read_tokens, row_b.cache_read_tokens);
                assert_eq!(row_a.total_tokens, row_b.total_tokens);
            }
        }
    }
}
