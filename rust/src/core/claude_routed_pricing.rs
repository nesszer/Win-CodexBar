//! Claude routed-model pricing via models.dev (upstream 0.53).

use super::models_dev_pricing;

pub fn models_dev_target(model: &str, normalized: String) -> Option<(&'static str, String)> {
    let trimmed = model.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some((route, raw_model)) = trimmed.split_once('/') {
        if raw_model.trim().is_empty() {
            return None;
        }
        let provider = match route.to_ascii_lowercase().as_str() {
            "anthropic" => "anthropic",
            "openai" => "openai",
            "google" => "google",
            "moonshot" => "moonshot",
            "kimi-for-coding" => "kimi-for-coding",
            "minimax" => "minimax",
            "deepseek" => "deepseek",
            _ => return None,
        };
        return Some((provider, raw_model.trim().to_string()));
    }

    let lower = normalized.to_ascii_lowercase();
    let provider = if lower.starts_with("claude-") {
        "anthropic"
    } else if lower.starts_with("gpt-")
        || lower.starts_with("chatgpt-")
        || lower.starts_with("text-embedding-")
        || ["o1", "o3", "o4"]
            .iter()
            .any(|prefix| lower == *prefix || lower.starts_with(&format!("{prefix}-")))
    {
        "openai"
    } else if ["gemini-", "gemma-", "deep-research-", "veo-", "lyria-"]
        .iter()
        .any(|prefix| lower.starts_with(prefix))
    {
        "google"
    } else if lower == "kimi-for-coding"
        || lower == "k3"
        || lower == "k3[1m]"
        || lower.starts_with("k3-")
    {
        "kimi-for-coding"
    } else if lower.starts_with("kimi-") || lower.starts_with("moonshot-") {
        "moonshot"
    } else if lower.starts_with("minimax-") {
        "minimax"
    } else if lower.starts_with("deepseek-") {
        "deepseek"
    } else {
        "anthropic"
    };

    Some((provider, normalized))
}

pub(crate) fn models_dev_targets(model: &str, normalized: String) -> Vec<(&'static str, String)> {
    let Some(primary) = models_dev_target(model, normalized) else {
        return Vec::new();
    };
    let mut targets = vec![primary.clone()];
    if primary.0 == "kimi-for-coding" && primary.1.eq_ignore_ascii_case("k3[1m]") {
        targets.push(("kimi-for-coding", "k3".to_string()));
    }
    targets
}

/// Resolve a routed Claude model against one invocation-owned models.dev snapshot.
///
/// Keeping this separate from the arithmetic lets a local scan memoize both positive and
/// negative model resolution without changing the provider-routing rules.
pub fn resolve_with_snapshot(
    model: &str,
    normalized: &str,
    snapshot: &models_dev_pricing::ModelsDevPricingSnapshot,
) -> Option<(models_dev_pricing::DynamicModelPricing, Option<u64>)> {
    models_dev_targets(model, normalized.to_string())
        .into_iter()
        .find_map(|(provider, lookup_model)| {
            let pricing = snapshot.lookup(provider, &lookup_model)?;
            let threshold = effective_threshold(provider, &lookup_model, pricing.threshold_tokens);
            Some((pricing, threshold))
        })
}

pub fn cost_usd(
    model: &str,
    normalized: String,
    input: i32,
    cache_read: i32,
    cache_write: i32,
    output: i32,
) -> Option<f64> {
    let (provider, lookup_model, pricing) = models_dev_targets(model, normalized)
        .into_iter()
        .find_map(|(provider, lookup_model)| {
            let pricing = models_dev_pricing::lookup(provider, &lookup_model)?;
            Some((provider, lookup_model, pricing))
        })?;
    let threshold = effective_threshold(provider, &lookup_model, pricing.threshold_tokens);
    Some(if threshold == pricing.threshold_tokens {
        cost_usd_from_pricing(pricing, input, cache_read, cache_write, output)
    } else {
        cost_usd_from_pricing_with_threshold(
            pricing,
            threshold,
            input,
            cache_read,
            cache_write,
            output,
        )
    })
}

/// Calculate routed cost after the models.dev resolution has already been memoized.
pub fn cost_usd_from_pricing(
    pricing: models_dev_pricing::DynamicModelPricing,
    input: i32,
    cache_read: i32,
    cache_write: i32,
    output: i32,
) -> f64 {
    cost_usd_from_pricing_with_threshold(
        pricing,
        pricing.threshold_tokens,
        input,
        cache_read,
        cache_write,
        output,
    )
}

/// Calculate routed cost while optionally replacing the catalog's context
/// boundary. OpenAI GPT rows recorded by Claude Code use the bundled Codex
/// boundary, but retain the catalog's per-token rates.
pub fn cost_usd_from_pricing_with_threshold(
    pricing: models_dev_pricing::DynamicModelPricing,
    threshold_tokens: Option<u64>,
    input: i32,
    cache_read: i32,
    cache_write: i32,
    output: i32,
) -> f64 {
    cost_usd_from_u64_counts_with_threshold(
        pricing,
        threshold_tokens,
        input.max(0) as u64,
        cache_read.max(0) as u64,
        cache_write.max(0) as u64,
        output.max(0) as u64,
    )
}

/// Calculate routed cost for local history counters without narrowing them to
/// the signed API token-count type.
pub(crate) fn cost_usd_from_u64_counts_with_threshold(
    pricing: models_dev_pricing::DynamicModelPricing,
    threshold_tokens: Option<u64>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
) -> f64 {
    cost_usd_from_u64_counts_with_one_hour_writes(
        pricing,
        threshold_tokens,
        input,
        cache_read,
        cache_write,
        0,
        output,
    )
}

/// Like [`cost_usd_from_u64_counts_with_threshold`], with a one-hour cache-write
/// share. `cache_write` is the total; the one-hour part is clamped to it and
/// billed at twice the selected input rate, and the rest at the 5-minute rate
/// (upstream `claudeCostUSD(pricing:tokens:)`). The tier is chosen from the
/// total cache writes, so the split never changes which rates apply.
pub(crate) fn cost_usd_from_u64_counts_with_one_hour_writes(
    pricing: models_dev_pricing::DynamicModelPricing,
    threshold_tokens: Option<u64>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    cache_write_1h: u64,
    output: u64,
) -> f64 {
    let use_tier = exceeds_long_context_threshold(threshold_tokens, input, cache_read, cache_write);
    selected_cost_rates(pricing, use_tier).cost_usd(
        input,
        cache_read,
        cache_write,
        cache_write_1h,
        output,
    )
}

/// Whole-request long-context decision shared by built-in and models.dev Claude
/// rows (upstream `claudeCostUSD(pricing:tokens:)`): input, cache reads and all
/// cache writes count toward the boundary, and output does not.
pub(crate) fn exceeds_long_context_threshold(
    threshold_tokens: Option<u64>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
) -> bool {
    threshold_tokens.is_some_and(|threshold| {
        // Nonnegative counters that overflow exceed every representable threshold.
        input
            .checked_add(cache_read)
            .and_then(|total| total.checked_add(cache_write))
            .is_none_or(|total| total > threshold)
    })
}

/// Per-token rates for one request after the long-context tier is chosen.
#[derive(Debug, Clone, Copy)]
pub(crate) struct SelectedCostRates {
    pub(crate) input: f64,
    pub(crate) cache_read: f64,
    pub(crate) cache_write: f64,
    pub(crate) output: f64,
}

impl SelectedCostRates {
    /// `cache_write` is the total; the one-hour share is clamped to it and bills
    /// at twice the selected input rate, the rest at the 5-minute rate.
    pub(crate) fn cost_usd(
        self,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        cache_write_1h: u64,
        output: u64,
    ) -> f64 {
        let cache_write_1h = cache_write_1h.min(cache_write);
        let cache_write_5m = cache_write - cache_write_1h;

        (input as f64) * self.input
            + (cache_read as f64) * self.cache_read
            + (cache_write_5m as f64) * self.cache_write
            + (cache_write_1h as f64) * self.input * 2.0
            + (output as f64) * self.output
    }
}

fn selected_cost_rates(
    pricing: models_dev_pricing::DynamicModelPricing,
    use_tier: bool,
) -> SelectedCostRates {
    let pick = |base: f64, above: Option<f64>| {
        if use_tier {
            above.unwrap_or(base)
        } else {
            base
        }
    };
    let input = pick(
        pricing.input_cost_per_token,
        pricing.input_cost_per_token_above_threshold,
    );

    SelectedCostRates {
        input,
        cache_read: if use_tier {
            pricing
                .cache_read_input_cost_per_token_above_threshold
                .or(pricing.cache_read_input_cost_per_token)
                .unwrap_or(input)
        } else {
            pricing.cache_read_input_cost_per_token.unwrap_or(input)
        },
        cache_write: if use_tier {
            pricing
                .cache_write_input_cost_per_token_above_threshold
                .or(pricing.cache_write_input_cost_per_token)
                .unwrap_or(input)
        } else {
            pricing.cache_write_input_cost_per_token.unwrap_or(input)
        },
        output: pick(
            pricing.output_cost_per_token,
            pricing.output_cost_per_token_above_threshold,
        ),
    }
}

fn effective_threshold(provider: &str, model: &str, catalog_threshold: Option<u64>) -> Option<u64> {
    (provider == "openai")
        .then(|| super::cost_pricing::bundled_codex_long_context_threshold(model))
        .flatten()
        .or(catalog_threshold)
}

pub fn input_cost_per_token(model: &str, normalized: String) -> Option<f64> {
    models_dev_targets(model, normalized)
        .into_iter()
        .find_map(|(provider, lookup_model)| models_dev_pricing::lookup(provider, &lookup_model))
        .map(|pricing| pricing.input_cost_per_token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kimi_context_alias_falls_back_only_inside_kimi_vendor() {
        assert_eq!(
            models_dev_targets("k3[1m]", "k3[1m]".to_string()),
            vec![
                ("kimi-for-coding", "k3[1m]".to_string()),
                ("kimi-for-coding", "k3".to_string()),
            ]
        );
        assert_eq!(
            models_dev_targets(
                "kimi-for-coding/k3[1m]",
                "kimi-for-coding/k3[1m]".to_string()
            ),
            vec![
                ("kimi-for-coding", "k3[1m]".to_string()),
                ("kimi-for-coding", "k3".to_string()),
            ]
        );
        assert_eq!(
            models_dev_targets("moonshot/k3[1m]", "moonshot/k3[1m]".to_string()),
            vec![("moonshot", "k3[1m]".to_string())]
        );
    }

    #[test]
    fn gpt_proxy_uses_bundled_boundary_but_keeps_catalog_rates() {
        let snapshot = models_dev_pricing::ModelsDevPricingSnapshot::from_catalog_json_for_tests(
            r#"{
                "openai": {"models": {"gpt-5.6-sol": {"id": "gpt-5.6-sol", "cost": {
                    "input": 2, "output": 4, "cache_read": 0.25, "cache_write": 3,
                    "context_over_200k": {"input": 7, "output": 11, "cache_read": 0.5, "cache_write": 9}
                }}}},
                "anthropic": {"models": {"threshold-fixture": {"id": "threshold-fixture", "cost": {
                    "input": 2, "output": 4, "cache_read": 0.25, "cache_write": 3,
                    "context_over_200k": {"input": 7, "output": 11, "cache_read": 0.5, "cache_write": 9}
                }}}}
            }"#,
        )
        .expect("pricing fixture");

        let (pricing, threshold) = resolve_with_snapshot("gpt-5.6-sol", "gpt-5.6-sol", &snapshot)
            .expect("OpenAI proxy pricing");
        assert_eq!(threshold, Some(272_000));
        assert_eq!(pricing.input_cost_per_token, 2e-6);

        let short =
            cost_usd_from_pricing_with_threshold(pricing, threshold, 262_000, 10_000, 0, 13);
        let long = cost_usd_from_pricing_with_threshold(pricing, threshold, 262_001, 10_000, 0, 13);
        assert!((short - 0.526552).abs() < 1e-12);
        assert!((long - 1.83915).abs() < 1e-12);

        let (_, anthropic_threshold) = resolve_with_snapshot(
            "anthropic/threshold-fixture",
            "anthropic/threshold-fixture",
            &snapshot,
        )
        .expect("Anthropic pricing");
        assert_eq!(anthropic_threshold, Some(200_000));
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// Counts that land below, on and above the usual 200k boundary, plus
    /// zeros and magnitudes large enough to overflow the tier sum.
    fn token_count() -> impl Strategy<Value = u64> {
        prop_oneof![
            2 => Just(0u64),
            3 => 1u64..1_000,
            4 => 1_000u64..150_000,
            6 => 150_000u64..260_000,
            3 => 260_000u64..5_000_000,
            1 => 5_000_000u64..u64::MAX,
        ]
    }

    /// Non-negative per-token rates in $0..$0.001 with 1e-9 granularity, so
    /// base and above-threshold rates almost always differ.
    fn rate() -> impl Strategy<Value = f64> {
        (0u64..=1_000_000u64).prop_map(|value| value as f64 * 1e-9)
    }

    fn optional_rate() -> impl Strategy<Value = Option<f64>> {
        prop::option::of(rate())
    }

    /// Context boundaries: none, the common 200k, nearby values and extremes.
    fn context_threshold() -> impl Strategy<Value = Option<u64>> {
        prop_oneof![
            2 => Just(None),
            3 => Just(Some(200_000u64)),
            4 => (0u64..=400_000u64).prop_map(Some),
            1 => (400_001u64..=1_000_000_000u64).prop_map(Some),
        ]
    }

    /// A models.dev pricing row: required base rates, optional tier rates.
    fn dynamic_pricing() -> impl Strategy<Value = models_dev_pricing::DynamicModelPricing> {
        (
            rate(),
            rate(),
            optional_rate(),
            optional_rate(),
            context_threshold(),
            optional_rate(),
            optional_rate(),
            optional_rate(),
            optional_rate(),
        )
            .prop_map(
                |(
                    input_cost_per_token,
                    output_cost_per_token,
                    cache_read_input_cost_per_token,
                    cache_write_input_cost_per_token,
                    threshold_tokens,
                    input_cost_per_token_above_threshold,
                    output_cost_per_token_above_threshold,
                    cache_read_input_cost_per_token_above_threshold,
                    cache_write_input_cost_per_token_above_threshold,
                )| {
                    models_dev_pricing::DynamicModelPricing {
                        input_cost_per_token,
                        output_cost_per_token,
                        cache_read_input_cost_per_token,
                        cache_write_input_cost_per_token,
                        threshold_tokens,
                        input_cost_per_token_above_threshold,
                        output_cost_per_token_above_threshold,
                        cache_read_input_cost_per_token_above_threshold,
                        cache_write_input_cost_per_token_above_threshold,
                    }
                },
            )
    }

    /// `(total cache writes, one-hour share)`; the share reaches up to twice
    /// the total so the clamp and the over-total case are both exercised.
    fn cache_write_split() -> impl Strategy<Value = (u64, u64)> {
        token_count().prop_flat_map(|total| (Just(total), 0u64..=total.saturating_mul(2)))
    }

    /// Independent restatement of the routed rule: one tier decision from
    /// input + cache read + total cache writes (output excluded, overflow
    /// counts as over), the catalog's rate fallbacks (a missing cache rate
    /// falls back to the selected input rate), and the one-hour share clamped
    /// to the total at twice the selected input rate.
    fn oracle_cost(
        pricing: models_dev_pricing::DynamicModelPricing,
        threshold_tokens: Option<u64>,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        cache_write_1h: u64,
        output: u64,
    ) -> f64 {
        let context_tokens = input
            .checked_add(cache_read)
            .and_then(|total| total.checked_add(cache_write));
        let use_tier = threshold_tokens
            .is_some_and(|threshold| context_tokens.is_none_or(|total| total > threshold));
        let pick = |base: f64, above: Option<f64>| {
            if use_tier {
                above.unwrap_or(base)
            } else {
                base
            }
        };
        let input_rate = pick(
            pricing.input_cost_per_token,
            pricing.input_cost_per_token_above_threshold,
        );
        let cache_read_rate = if use_tier {
            pricing
                .cache_read_input_cost_per_token_above_threshold
                .or(pricing.cache_read_input_cost_per_token)
                .unwrap_or(input_rate)
        } else {
            pricing
                .cache_read_input_cost_per_token
                .unwrap_or(input_rate)
        };
        let cache_write_rate = if use_tier {
            pricing
                .cache_write_input_cost_per_token_above_threshold
                .or(pricing.cache_write_input_cost_per_token)
                .unwrap_or(input_rate)
        } else {
            pricing
                .cache_write_input_cost_per_token
                .unwrap_or(input_rate)
        };
        let output_rate = pick(
            pricing.output_cost_per_token,
            pricing.output_cost_per_token_above_threshold,
        );
        let one_hour = cache_write_1h.min(cache_write);
        (input as f64) * input_rate
            + (cache_read as f64) * cache_read_rate
            + ((cache_write - one_hour) as f64) * cache_write_rate
            + (one_hour as f64) * input_rate * 2.0
            + (output as f64) * output_rate
    }

    proptest! {
        /// B112 (0.85.0): one-hour cache writes clamp to the total and bill at
        /// twice the selected input rate while the rest bill at the 5-minute
        /// rate, so the cost matches the clamped formula for any split and is
        /// never negative.
        #[test]
        fn one_hour_cache_writes_clamp_and_bill_at_twice_the_selected_input_rate(
            pricing in dynamic_pricing(),
            threshold_tokens in context_threshold(),
            input in token_count(),
            cache_read in token_count(),
            (cache_write, cache_write_1h) in cache_write_split(),
            output in token_count(),
        ) {
            let actual = cost_usd_from_u64_counts_with_one_hour_writes(
                pricing,
                threshold_tokens,
                input,
                cache_read,
                cache_write,
                cache_write_1h,
                output,
            );
            let expected = oracle_cost(
                pricing,
                threshold_tokens,
                input,
                cache_read,
                cache_write,
                cache_write_1h,
                output,
            );
            prop_assert!(
                (actual - expected).abs() <= 1e-9 * expected.abs().max(1.0),
                "cost {actual} != clamped oracle {expected} for {pricing:?} \
                 threshold {threshold_tokens:?} counts \
                 ({input}, {cache_read}, {cache_write}, {cache_write_1h}, {output})",
            );
            prop_assert!(actual >= 0.0, "negative cost {actual}");
            // The one-hour share clamps to the total cache writes.
            let clamped = cost_usd_from_u64_counts_with_one_hour_writes(
                pricing,
                threshold_tokens,
                input,
                cache_read,
                cache_write,
                cache_write_1h.min(cache_write),
                output,
            );
            prop_assert!(
                (actual - clamped).abs() <= 1e-9 * clamped.abs().max(1.0),
                "one-hour share above the total changed the cost: {actual} vs {clamped}",
            );
        }
    }
}
