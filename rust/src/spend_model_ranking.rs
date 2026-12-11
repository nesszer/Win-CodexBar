//! Cross-provider model ranking for the Usage & Spend Models view.
//!
//! Built only from model rows the spend scans already produced. Rows are grouped
//! by currency; each group ranks its models by spend when every model is priced,
//! otherwise by tracked tokens when all of them come from one provider (tokenizers
//! differ across providers), otherwise listed without shares. Shares always divide
//! by every model in the group, so collapsing the list cannot inflate a percentage.
//! A partial group keeps its order and values but carries no shares.

use std::cmp::Ordering;

use serde::Serialize;

use crate::spend_contract::SpendModelRow;

/// Rows shown before "Show all" (the view hides the control for short lists).
pub const COLLAPSED_MODEL_ROW_COUNT: usize = 5;

/// Number of rows visible: short lists show every row, longer ones show the
/// collapsed count unless the user expanded the list.
pub fn visible_row_count(total: usize, shows_all: bool) -> usize {
    if shows_all || total <= COLLAPSED_MODEL_ROW_COUNT + 1 {
        total
    } else {
        COLLAPSED_MODEL_ROW_COUNT
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export_to = "../../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub enum SpendModelShareBasis {
    Cost,
    Tokens,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export_to = "../../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct SpendModelRankingRow {
    pub provider_id: String,
    pub provider_name: String,
    pub model: String,
    /// None = unpriced or unknown.
    pub cost_usd: Option<f64>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub total_tokens: Option<u64>,
    /// Fraction of the group total on the group's basis. None without a basis
    /// and for every row of a partial group.
    pub share: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export_to = "../../src/types/generated/"))]
#[serde(rename_all = "camelCase")]
pub struct SpendModelCurrencyGroup {
    pub currency: String,
    /// None when no metric covers every model; rows then carry no shares.
    pub basis: Option<SpendModelShareBasis>,
    /// True when the chosen basis cannot cover every row's usage: a source with
    /// usage has no model rows, its models do not add up to its period totals,
    /// or its native history is incomplete. Rows then carry no shares.
    pub partial: bool,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub model_count: u32,
    /// Rows visible before "Show all"; equals `model_count` when no control is needed.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub collapsed_row_count: u32,
    pub rows: Vec<SpendModelRankingRow>,
}

/// One summary row for the period: its model rows (empty when the provider
/// produces none) and the period totals the models must add up to. Built in the
/// shell from data that already exists; nothing is scanned.
#[derive(Debug, Clone)]
pub struct SpendModelSource {
    pub provider_id: String,
    pub provider_name: String,
    pub currency: String,
    /// The native history scan is incomplete for the period.
    pub history_partial: bool,
    /// The provider's contract reports requests with no price for the period.
    pub unpriced_requests: bool,
    /// The row's period cost in `currency`; None when unknown.
    pub period_cost: Option<f64>,
    /// The row's period token total; None when unknown.
    pub period_tokens: Option<u64>,
    pub models: Vec<SpendModelRow>,
}

#[derive(Debug, Clone, PartialEq)]
struct FlatModel {
    provider_id: String,
    provider_name: String,
    model: String,
    cost_usd: Option<f64>,
    total_tokens: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RankBasis {
    Cost,
    Tokens,
}

#[derive(Debug, Clone, PartialEq)]
struct RankedModel {
    /// Index into the ranked input slice.
    index: usize,
    share: Option<f64>,
}

#[derive(Debug, Clone, PartialEq)]
struct ModelRanking {
    basis: Option<RankBasis>,
    rows: Vec<RankedModel>,
}

/// Upstream ranking rules: spend when every model is priced; tokens when they
/// all come from one provider; otherwise no basis and no shares.
fn rank_models(models: &[FlatModel]) -> Option<ModelRanking> {
    if models.is_empty() {
        return None;
    }
    if let Some(ranking) = rank_by(models, RankBasis::Cost, |model| model.cost_usd) {
        return Some(ranking);
    }
    let single_provider = models
        .iter()
        .all(|model| model.provider_id == models[0].provider_id);
    let token_ranking = if single_provider {
        rank_by(models, RankBasis::Tokens, |model| {
            model.total_tokens.map(|tokens| tokens as f64)
        })
    } else {
        None
    };
    if let Some(ranking) = token_ranking {
        return Some(ranking);
    }
    Some(ModelRanking {
        basis: None,
        rows: (0..models.len())
            .map(|index| RankedModel { index, share: None })
            .collect(),
    })
}

fn rank_by(
    models: &[FlatModel],
    basis: RankBasis,
    value: impl Fn(&FlatModel) -> Option<f64>,
) -> Option<ModelRanking> {
    let values: Vec<f64> = models
        .iter()
        .map(|model| value(model).filter(|v| v.is_finite() && *v >= 0.0))
        .collect::<Option<Vec<f64>>>()?;
    let total: f64 = values.iter().sum();
    if !total.is_finite() || total <= 0.0 {
        return None;
    }
    let mut rows: Vec<(usize, f64)> = values.into_iter().enumerate().collect();
    // Stable sort: equal values keep the input order.
    rows.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(Ordering::Equal));
    Some(ModelRanking {
        basis: Some(basis),
        rows: rows
            .into_iter()
            .map(|(index, value)| RankedModel {
                index,
                share: Some(value / total),
            })
            .collect(),
    })
}

/// Input order for ranking: priced models by cost, unpriced after them, then
/// provider and model name, matching the order the spend scans already produce.
fn base_order(left: &FlatModel, right: &FlatModel) -> Ordering {
    match (left.cost_usd, right.cost_usd) {
        (Some(a), Some(b)) if a != b => b.partial_cmp(&a).unwrap_or(Ordering::Equal),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        _ => left
            .provider_name
            .cmp(&right.provider_name)
            .then_with(|| left.model.cmp(&right.model)),
    }
}

fn to_u32(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

fn basis_for_view(basis: RankBasis) -> SpendModelShareBasis {
    match basis {
        RankBasis::Cost => SpendModelShareBasis::Cost,
        RankBasis::Tokens => SpendModelShareBasis::Tokens,
    }
}

/// Relative tolerance when a model subtotal is compared with a period subtotal.
const COST_TOLERANCE: f64 = 1e-6;

/// A source counts toward its group when it has model rows or any period usage.
/// Sources with no models and no usage contribute nothing and cannot partial a group.
fn has_usage(source: &SpendModelSource) -> bool {
    !source.models.is_empty()
        || source.period_cost.is_some_and(|cost| cost > 0.0)
        || source.period_tokens.is_some_and(|tokens| tokens > 0)
}

/// Every model is priced and the models add up to the source's period cost.
/// A source with usage but no model rows never passes.
fn cost_attributed(source: &SpendModelSource) -> bool {
    if source.history_partial || source.unpriced_requests {
        return false;
    }
    let Some(period) = source.period_cost.filter(|v| v.is_finite() && *v >= 0.0) else {
        return false;
    };
    let mut attributed = 0.0;
    for model in &source.models {
        let Some(cost) = model.cost_usd.filter(|v| v.is_finite() && *v >= 0.0) else {
            return false;
        };
        attributed += cost;
    }
    attributed.is_finite() && (attributed - period).abs() <= COST_TOLERANCE * period.max(1.0)
}

/// Every model has a token total and they add up to the source's period tokens.
/// Token completeness is separate from cost: unpriced models do not affect it.
/// A source with usage but no model rows never passes.
fn tokens_attributed(source: &SpendModelSource) -> bool {
    if source.history_partial || (source.models.is_empty() && has_usage(source)) {
        return false;
    }
    let Some(period) = source.period_tokens else {
        return false;
    };
    let mut attributed: u64 = 0;
    for model in &source.models {
        let Some(tokens) = model.total_tokens else {
            return false;
        };
        let Some(sum) = attributed.checked_add(tokens) else {
            return false;
        };
        attributed = sum;
    }
    attributed == period
}

pub fn build_model_currency_groups(sources: &[SpendModelSource]) -> Vec<SpendModelCurrencyGroup> {
    let mut currencies: Vec<&str> = Vec::new();
    for source in sources {
        if !currencies.contains(&source.currency.as_str()) {
            currencies.push(source.currency.as_str());
        }
    }
    // USD first, then by code, matching the spend totals' order.
    currencies.sort_by(|a, b| (*a != "USD").cmp(&(*b != "USD")).then_with(|| a.cmp(b)));
    currencies
        .into_iter()
        .filter_map(|currency| {
            let members: Vec<&SpendModelSource> = sources
                .iter()
                .filter(|source| source.currency == currency && has_usage(source))
                .collect();
            let mut flat: Vec<FlatModel> = members
                .iter()
                .flat_map(|source| {
                    source.models.iter().map(move |model| FlatModel {
                        provider_id: source.provider_id.clone(),
                        provider_name: source.provider_name.clone(),
                        model: model.model.clone(),
                        cost_usd: model.cost_usd.filter(|v| v.is_finite() && *v >= 0.0),
                        total_tokens: model.total_tokens,
                    })
                })
                .collect();
            if flat.is_empty() {
                return None;
            }
            flat.sort_by(base_order);
            let ranking = rank_models(&flat)?;
            let partial = match ranking.basis {
                Some(RankBasis::Cost) => !members.iter().all(|source| cost_attributed(source)),
                Some(RankBasis::Tokens) => !members.iter().all(|source| tokens_attributed(source)),
                None => {
                    !members.iter().all(|source| cost_attributed(source))
                        && !members.iter().all(|source| tokens_attributed(source))
                }
            };
            let model_count = flat.len();
            let rows = ranking
                .rows
                .iter()
                .map(|ranked| {
                    let model = &flat[ranked.index];
                    SpendModelRankingRow {
                        provider_id: model.provider_id.clone(),
                        provider_name: model.provider_name.clone(),
                        model: model.model.clone(),
                        cost_usd: model.cost_usd,
                        total_tokens: model.total_tokens,
                        share: if partial { None } else { ranked.share },
                    }
                })
                .collect();
            Some(SpendModelCurrencyGroup {
                currency: currency.to_string(),
                basis: ranking.basis.map(basis_for_view),
                partial,
                model_count: to_u32(model_count),
                collapsed_row_count: to_u32(visible_row_count(model_count, false)),
                rows,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(provider_id: &str, model: &str, cost: Option<f64>, tokens: Option<u64>) -> FlatModel {
        FlatModel {
            provider_id: provider_id.to_string(),
            provider_name: provider_id.to_string(),
            model: model.to_string(),
            cost_usd: cost,
            total_tokens: tokens,
        }
    }

    fn names(models: &[FlatModel], ranking: &ModelRanking) -> Vec<String> {
        ranking
            .rows
            .iter()
            .map(|row| models[row.index].model.clone())
            .collect()
    }

    fn shares(ranking: &ModelRanking) -> Vec<Option<f64>> {
        ranking.rows.iter().map(|row| row.share).collect()
    }

    #[test]
    fn fully_priced_models_rank_across_providers_by_spend_share() {
        let models = vec![
            flat("claude", "claude-sonnet", Some(30.0), Some(900)),
            flat("codex", "gpt-codex", Some(60.0), Some(100)),
            flat("claude", "claude-haiku", Some(10.0), Some(5000)),
        ];
        let ranking = rank_models(&models).expect("ranking");
        assert_eq!(ranking.basis, Some(RankBasis::Cost));
        assert_eq!(
            names(&models, &ranking),
            ["gpt-codex", "claude-sonnet", "claude-haiku"]
        );
        assert_eq!(shares(&ranking), [Some(0.6), Some(0.3), Some(0.1)]);
    }

    #[test]
    fn one_unpriced_model_switches_the_whole_ranking_to_tokens() {
        let models = vec![
            flat("claude", "priced", Some(50.0), Some(100)),
            flat("claude", "unpriced", None, Some(300)),
        ];
        let ranking = rank_models(&models).expect("ranking");
        assert_eq!(ranking.basis, Some(RankBasis::Tokens));
        assert_eq!(names(&models, &ranking), ["unpriced", "priced"]);
        assert_eq!(shares(&ranking), [Some(0.75), Some(0.25)]);
    }

    #[test]
    fn token_shares_never_compare_different_providers_tokenizers() {
        let models = vec![
            flat("claude", "claude-unpriced", None, Some(100)),
            flat("codex", "gpt-codex", Some(50.0), Some(900)),
        ];
        let ranking = rank_models(&models).expect("ranking");
        assert_eq!(ranking.basis, None);
        assert_eq!(names(&models, &ranking), ["claude-unpriced", "gpt-codex"]);
        assert!(shares(&ranking).iter().all(Option::is_none));
    }

    #[test]
    fn rows_without_a_comparable_value_stay_listed_without_shares() {
        assert_eq!(rank_models(&[]), None);

        let mixed = vec![
            flat("claude", "priced", Some(5.0), None),
            flat("claude", "unknown", None, None),
        ];
        let ranking = rank_models(&mixed).expect("ranking");
        assert_eq!(ranking.basis, None);
        assert_eq!(names(&mixed, &ranking), ["priced", "unknown"]);
        assert!(shares(&ranking).iter().all(Option::is_none));

        let idle = vec![flat("claude", "idle", Some(0.0), Some(0))];
        let ranking = rank_models(&idle).expect("ranking");
        assert_eq!(ranking.basis, None);
        assert_eq!(ranking.rows.len(), 1);
    }

    #[test]
    fn shares_divide_by_every_model_even_when_the_list_is_collapsed() {
        let models: Vec<FlatModel> = (1..=8)
            .map(|n| flat("claude", &format!("model-{n}"), Some(10.0), Some(10)))
            .collect();
        let ranking = rank_models(&models).expect("ranking");
        assert_eq!(visible_row_count(ranking.rows.len(), false), 5);
        assert!(
            ranking
                .rows
                .iter()
                .take(5)
                .all(|row| row.share == Some(0.125))
        );
    }

    #[test]
    fn oversized_token_counts_rank_without_overflowing() {
        let models = vec![
            flat("claude", "huge", None, Some(i64::MAX as u64)),
            flat("claude", "small", None, Some(1)),
        ];
        let ranking = rank_models(&models).expect("ranking");
        assert_eq!(ranking.basis, Some(RankBasis::Tokens));
        assert_eq!(names(&models, &ranking)[0], "huge");
        assert!(ranking.rows.iter().all(|row| {
            row.share
                .is_some_and(|share| share.is_finite() && (0.0..=1.0).contains(&share))
        }));
    }

    #[test]
    fn short_lists_show_every_row_without_an_expand_control() {
        assert_eq!(visible_row_count(6, false), 6);
        assert_eq!(visible_row_count(7, false), 5);
        assert_eq!(visible_row_count(7, true), 7);
    }

    fn model_row(name: &str, cost: Option<f64>, tokens: Option<u64>) -> SpendModelRow {
        SpendModelRow {
            model: name.to_string(),
            cost_usd: cost,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            total_tokens: tokens,
            custom_pricing: false,
        }
    }

    /// A source whose period totals are exactly its model totals (complete).
    fn source(
        provider_id: &str,
        currency: &str,
        partial: bool,
        models: Vec<SpendModelRow>,
    ) -> SpendModelSource {
        let period_cost = models
            .iter()
            .try_fold(0.0, |sum, model| model.cost_usd.map(|cost| sum + cost));
        let period_tokens = models.iter().try_fold(0_u64, |sum, model| {
            model
                .total_tokens
                .and_then(|tokens| sum.checked_add(tokens))
        });
        SpendModelSource {
            provider_id: provider_id.to_string(),
            provider_name: provider_id.to_string(),
            currency: currency.to_string(),
            history_partial: partial,
            unpriced_requests: false,
            period_cost,
            period_tokens,
            models,
        }
    }

    /// A source whose period totals are given explicitly (for gaps).
    fn with_period(
        mut source: SpendModelSource,
        period_cost: Option<f64>,
        period_tokens: Option<u64>,
    ) -> SpendModelSource {
        source.period_cost = period_cost;
        source.period_tokens = period_tokens;
        source
    }

    /// A row with usage and no model rows (for example a cursor or cached-cost provider).
    fn modelless(provider_id: &str, currency: &str, cost: f64, tokens: u64) -> SpendModelSource {
        SpendModelSource {
            provider_id: provider_id.to_string(),
            provider_name: provider_id.to_string(),
            currency: currency.to_string(),
            history_partial: false,
            unpriced_requests: false,
            period_cost: Some(cost),
            period_tokens: Some(tokens),
            models: Vec::new(),
        }
    }

    #[test]
    fn groups_split_by_currency_and_keep_provider_names_for_each_row() {
        let groups = build_model_currency_groups(&[
            source(
                "claude",
                "USD",
                false,
                vec![model_row("sonnet", Some(3.0), Some(30))],
            ),
            source(
                "codex",
                "EUR",
                false,
                vec![model_row("gpt", Some(1.0), Some(10))],
            ),
        ]);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].currency, "USD");
        assert_eq!(groups[0].rows[0].provider_name, "claude");
        assert_eq!(groups[0].rows[0].share, Some(1.0));
        assert_eq!(groups[1].currency, "EUR");
        assert_eq!(groups[1].basis, Some(SpendModelShareBasis::Cost));
    }

    #[test]
    fn a_partial_provider_makes_its_currency_group_partial_without_shares() {
        let groups = build_model_currency_groups(&[
            source(
                "claude",
                "USD",
                true,
                vec![model_row("sonnet", Some(3.0), Some(30))],
            ),
            source(
                "codex",
                "USD",
                false,
                vec![model_row("gpt", Some(1.0), Some(10))],
            ),
        ]);
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert!(group.partial);
        assert_eq!(group.basis, Some(SpendModelShareBasis::Cost));
        assert_eq!(group.rows[0].model, "sonnet");
        assert!(group.rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn groups_sort_usd_first_then_by_currency_code() {
        let groups = build_model_currency_groups(&[
            source(
                "eur",
                "EUR",
                false,
                vec![model_row("a", Some(1.0), Some(1))],
            ),
            source(
                "cny",
                "CNY",
                false,
                vec![model_row("b", Some(1.0), Some(1))],
            ),
            source(
                "usd",
                "USD",
                false,
                vec![model_row("c", Some(1.0), Some(1))],
            ),
        ]);
        let order: Vec<&str> = groups.iter().map(|group| group.currency.as_str()).collect();
        assert_eq!(order, ["USD", "CNY", "EUR"]);
    }

    #[test]
    fn empty_sources_produce_no_groups_and_collapse_only_long_lists() {
        assert!(build_model_currency_groups(&[source("claude", "USD", false, vec![])]).is_empty());
        let many: Vec<SpendModelRow> = (1..=7)
            .map(|n| model_row(&format!("m{n}"), Some(1.0), Some(1)))
            .collect();
        let groups = build_model_currency_groups(&[source("claude", "USD", false, many)]);
        assert_eq!(groups[0].model_count, 7);
        assert_eq!(groups[0].collapsed_row_count, 5);
        assert_eq!(groups[0].rows.len(), 7);
    }

    #[test]
    fn unattributed_share_of_a_single_provider_withholds_shares() {
        // $3 of the $5 period cost has no model row, so the one named model must not claim 100%.
        let codex = with_period(
            source(
                "codex",
                "USD",
                false,
                vec![model_row("gpt-5.2-codex", Some(2.0), Some(20))],
            ),
            Some(5.0),
            Some(20),
        );
        let groups = build_model_currency_groups(&[codex]);
        let group = &groups[0];
        assert!(group.partial);
        assert_eq!(group.basis, Some(SpendModelShareBasis::Cost));
        assert_eq!(group.rows.len(), 1);
        assert_eq!(group.rows[0].cost_usd, Some(2.0));
        assert!(group.rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn unattributed_token_group_withholds_token_shares() {
        // 100 tokens in the period, 40 attributed to a named model; 60 have no model.
        let codex = with_period(
            source(
                "codex",
                "USD",
                false,
                vec![model_row("example-unpriced-model", None, Some(40))],
            ),
            None,
            Some(100),
        );
        let groups = build_model_currency_groups(&[codex]);
        let group = &groups[0];
        assert_eq!(group.basis, Some(SpendModelShareBasis::Tokens));
        assert!(group.partial);
        assert_eq!(group.rows.len(), 1);
        assert!(group.rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn unpriced_claude_group_ranks_by_tokens_and_is_not_partial() {
        // Cost is unknown for every model, but every token is attributed, so the
        // token basis is complete even though the cost basis is not.
        let claude = with_period(
            source(
                "claude",
                "USD",
                false,
                vec![
                    model_row("claude-sonnet-4-5", None, Some(2_800_000)),
                    model_row("claude-opus-4-5", None, Some(920_000)),
                ],
            ),
            Some(0.0),
            Some(3_720_000),
        );
        let groups = build_model_currency_groups(&[claude]);
        let group = &groups[0];
        assert_eq!(group.basis, Some(SpendModelShareBasis::Tokens));
        assert!(!group.partial);
        let models: Vec<&str> = group.rows.iter().map(|row| row.model.as_str()).collect();
        assert_eq!(models, ["claude-sonnet-4-5", "claude-opus-4-5"]);
        assert_eq!(group.rows[0].share, Some(2_800_000.0 / 3_720_000.0));
        assert_eq!(group.rows[1].share, Some(920_000.0 / 3_720_000.0));
    }

    #[test]
    fn a_row_with_usage_but_no_models_makes_its_currency_group_partial() {
        // A cursor-like row has spend but no model rows: the priced models cannot claim 100%.
        let groups = build_model_currency_groups(&[
            source(
                "codex",
                "USD",
                false,
                vec![model_row("gpt", Some(2.0), Some(20))],
            ),
            modelless("cursor", "USD", 3.0, 30),
        ]);
        let group = &groups[0];
        assert!(group.partial);
        assert_eq!(group.basis, Some(SpendModelShareBasis::Cost));
        assert!(group.rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn a_modelless_source_with_usage_fails_token_attribution() {
        // $5 of period cost, no model rows and a known-zero token period: the
        // empty model sum must not pass token attribution vacuously, or the
        // other provider's unpriced model would claim every token share.
        let groups = build_model_currency_groups(&[
            modelless("cursor", "USD", 5.0, 0),
            source(
                "claude",
                "USD",
                false,
                vec![model_row("unpriced", None, Some(100))],
            ),
        ]);
        let group = &groups[0];
        assert_eq!(group.basis, Some(SpendModelShareBasis::Tokens));
        assert!(group.partial);
        assert!(group.rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn a_source_without_models_or_usage_does_not_partial_its_group() {
        let mut idle = modelless("opencodego", "USD", 0.0, 0);
        idle.history_partial = true;
        let groups = build_model_currency_groups(&[
            source(
                "claude",
                "USD",
                false,
                vec![model_row("sonnet", Some(3.0), Some(30))],
            ),
            idle,
        ]);
        let group = &groups[0];
        assert!(!group.partial);
        assert_eq!(group.rows[0].share, Some(1.0));
    }

    #[test]
    fn models_that_fall_short_of_the_period_cost_withhold_cost_shares() {
        let claude = with_period(
            source(
                "claude",
                "USD",
                false,
                vec![model_row("sonnet", Some(3.0), Some(30))],
            ),
            Some(4.0),
            Some(30),
        );
        let groups = build_model_currency_groups(&[claude]);
        assert!(groups[0].partial);
        assert!(groups[0].rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn unpriced_requests_withhold_cost_shares_even_when_models_add_up() {
        let mut codex = source(
            "codex",
            "USD",
            false,
            vec![model_row("gpt", Some(2.0), Some(20))],
        );
        codex.unpriced_requests = true;
        let groups = build_model_currency_groups(&[codex]);
        assert!(groups[0].partial);
        assert!(groups[0].rows.iter().all(|row| row.share.is_none()));
    }

    #[test]
    fn native_history_gaps_partial_the_group_on_either_basis() {
        let groups = build_model_currency_groups(&[source(
            "claude",
            "USD",
            true,
            vec![model_row("sonnet", None, Some(30))],
        )]);
        assert_eq!(groups[0].basis, Some(SpendModelShareBasis::Tokens));
        assert!(groups[0].partial);
    }

    #[test]
    fn the_same_model_under_two_providers_gives_two_attributed_rows() {
        let groups = build_model_currency_groups(&[
            source(
                "claude",
                "USD",
                false,
                vec![model_row("shared-model", Some(30.0), Some(300))],
            ),
            source(
                "codex",
                "USD",
                false,
                vec![model_row("shared-model", Some(10.0), Some(100))],
            ),
        ]);
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert!(!group.partial);
        assert_eq!(group.model_count, 2);
        assert_eq!(group.rows.len(), 2);
        assert_eq!(group.rows[0].provider_id, "claude");
        assert_eq!(group.rows[1].provider_id, "codex");
        assert!(group.rows.iter().all(|row| row.model == "shared-model"));
        assert_eq!(group.rows[0].share, Some(0.75));
        assert_eq!(group.rows[1].share, Some(0.25));
    }

    #[test]
    fn a_zero_total_group_has_no_basis_and_no_shares() {
        // Every model is priced at zero and carries no tokens, so neither basis has a total.
        let idle = with_period(
            source(
                "claude",
                "USD",
                false,
                vec![model_row("idle", Some(0.0), Some(0))],
            ),
            Some(0.0),
            Some(7),
        );
        let groups = build_model_currency_groups(&[idle]);
        assert_eq!(groups.len(), 1);
        let group = &groups[0];
        assert_eq!(group.basis, None);
        assert!(!group.partial);
        assert_eq!(group.model_count, 1);
        assert!(group.rows.iter().all(|row| row.share.is_none()));
    }
}
