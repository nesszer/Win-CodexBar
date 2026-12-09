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
    /// True when any contributing provider's model history is incomplete.
    pub partial: bool,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub model_count: u32,
    /// Rows visible before "Show all"; equals `model_count` when no control is needed.
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub collapsed_row_count: u32,
    pub rows: Vec<SpendModelRankingRow>,
}

/// One provider's model rows for the period, with the display data the group
/// needs. Built in the shell from rows that already exist; nothing is scanned.
#[derive(Debug, Clone)]
pub struct SpendModelSource {
    pub provider_id: String,
    pub provider_name: String,
    pub currency: String,
    pub history_partial: bool,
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
                .filter(|source| source.currency == currency)
                .collect();
            let partial = members.iter().any(|source| source.history_partial);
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

    fn source(
        provider_id: &str,
        currency: &str,
        partial: bool,
        models: Vec<SpendModelRow>,
    ) -> SpendModelSource {
        SpendModelSource {
            provider_id: provider_id.to_string(),
            provider_name: provider_id.to_string(),
            currency: currency.to_string(),
            history_partial: partial,
            models,
        }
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
}
