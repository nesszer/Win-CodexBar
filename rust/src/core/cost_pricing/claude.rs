use super::super::{claude_routed_pricing, models_dev_pricing};
use super::{
    CLAUDE_HISTORICAL_LONG_CONTEXT, CLAUDE_PRICING, CODEX_PRICING, ClaudePricing, CostUsagePricing,
};
use chrono::{DateTime, Utc};

/// Unix seconds (2026-03-13T00:00:00Z) from which Opus 4.6 and Sonnet 4.6 bill the full
/// context at standard rates. Usage dated strictly before it keeps the 200k tier
/// (upstream `claudeFullContextStandardPricingCutoff`).
const CLAUDE_FULL_CONTEXT_STANDARD_PRICING_CUTOFF: i64 = 1_773_360_000;

const CODEX_LONG_CONTEXT_THRESHOLD_FOR_CLAUDE: u64 = 272_000;

pub(crate) fn bundled_codex_long_context_threshold(model: &str) -> Option<u64> {
    let key = CostUsagePricing::normalize_codex_model(model);
    CODEX_PRICING.get(key.as_str()).and_then(|pricing| {
        pricing
            .long_context
            .map(|_| CODEX_LONG_CONTEXT_THRESHOLD_FOR_CLAUDE)
    })
}

fn builtin_selected_rates(
    pricing: ClaudePricing,
    use_tier: bool,
) -> claude_routed_pricing::SelectedCostRates {
    let pick = |base: f64, above: Option<f64>| {
        if use_tier {
            above.unwrap_or(base)
        } else {
            base
        }
    };
    claude_routed_pricing::SelectedCostRates {
        input: pick(
            pricing.input_cost_per_token,
            pricing.input_cost_per_token_above_threshold,
        ),
        cache_read: pick(
            pricing.cache_read_input_cost_per_token,
            pricing.cache_read_input_cost_per_token_above_threshold,
        ),
        cache_write: pick(
            pricing.cache_creation_input_cost_per_token,
            pricing.cache_creation_input_cost_per_token_above_threshold,
        ),
        output: pick(
            pricing.output_cost_per_token,
            pricing.output_cost_per_token_above_threshold,
        ),
    }
}

/// Resolved Claude pricing source used by the local scanner's invocation memo.
#[derive(Debug, Clone, Copy)]
pub enum ClaudePricingResolution {
    BuiltIn {
        current: ClaudePricing,
        /// Rates for usage dated before the full-context cutoff, when they differ.
        historical: Option<ClaudePricing>,
    },
    ModelsDev {
        pricing: models_dev_pricing::DynamicModelPricing,
        threshold_tokens: Option<u64>,
    },
}

impl ClaudePricingResolution {
    fn builtin(normalized: &str) -> Option<Self> {
        CLAUDE_PRICING.get(normalized).map(|current| Self::BuiltIn {
            current: *current,
            historical: CLAUDE_HISTORICAL_LONG_CONTEXT.get(normalized).copied(),
        })
    }

    /// Built-in rates in effect at `pricing_date`. Undated usage and models.dev rows keep
    /// the current rates, as upstream does.
    fn rates_at(self, pricing_date: Option<DateTime<Utc>>) -> Self {
        match (self, pricing_date) {
            (
                Self::BuiltIn {
                    historical: Some(historical),
                    ..
                },
                Some(date),
            ) if date.timestamp() < CLAUDE_FULL_CONTEXT_STANDARD_PRICING_CUTOFF => Self::BuiltIn {
                current: historical,
                historical: None,
            },
            (resolution, _) => resolution,
        }
    }
}

impl CostUsagePricing {
    /// Strip a trailing `-vN:M` version suffix (ASCII digits only).
    fn strip_claude_version_suffix(model: &str) -> Option<&str> {
        let (head, minor) = model.rsplit_once(':')?;
        let major = head.trim_end_matches(|c: char| c.is_ascii_digit());
        let has_major_digits = major.len() < head.len();
        let minor_ok = !minor.is_empty() && minor.bytes().all(|b| b.is_ascii_digit());
        (has_major_digits && minor_ok)
            .then(|| major.strip_suffix("-v"))
            .flatten()
    }

    /// Strip a trailing `-YYYYMMDD` snapshot date (ASCII digits only).
    fn strip_claude_date_suffix(model: &str) -> Option<&str> {
        let bytes = model.as_bytes();
        let start = bytes.len().checked_sub(9)?;
        let tail = &bytes[start..];
        (tail[0] == b'-' && tail[1..].iter().all(u8::is_ascii_digit)).then(|| &model[..start])
    }

    /// Normalize a Claude model name for pricing lookup
    pub fn normalize_claude_model(raw: &str) -> String {
        let mut trimmed = raw.trim().to_string();

        // Remove "anthropic." prefix
        if let Some(rest) = trimmed.strip_prefix("anthropic.") {
            trimmed = rest.to_string();
        }

        // Handle nested model names like "anthropic.claude-sonnet-4.claude-sonnet-4-20250514"
        if trimmed.contains("claude-")
            && let Some(last_dot) = trimmed.rfind('.')
        {
            let tail = &trimmed[last_dot + 1..];
            if tail.starts_with("claude-") {
                trimmed = tail.to_string();
            }
        }

        // Remove version suffix like "-v1:0"
        if let Some(base) = Self::strip_claude_version_suffix(&trimmed) {
            trimmed = base.to_string();
        }

        // Try without date suffix if base exists in pricing
        if let Some(base) = Self::strip_claude_date_suffix(&trimmed)
            && CLAUDE_PRICING.contains_key(base)
        {
            return base.to_string();
        }

        trimmed
    }

    /// Resolve one Claude model without rereading the models.dev artifact.
    pub fn resolve_claude_pricing(
        model: &str,
        normalized: &str,
        pricing_snapshot: Option<&models_dev_pricing::ModelsDevPricingSnapshot>,
    ) -> Option<ClaudePricingResolution> {
        if let Some(builtin) = ClaudePricingResolution::builtin(normalized) {
            return Some(builtin);
        }
        pricing_snapshot
            .and_then(|snapshot| {
                claude_routed_pricing::resolve_with_snapshot(model, normalized, snapshot)
            })
            .map(
                |(pricing, threshold_tokens)| ClaudePricingResolution::ModelsDev {
                    pricing,
                    threshold_tokens,
                },
            )
    }

    /// Calculate undated cost from a previously resolved Claude pricing source.
    #[cfg(any(test, feature = "test-support"))]
    pub fn claude_cost_usd_from_resolution(
        resolution: ClaudePricingResolution,
        input_tokens: i32,
        cache_read_input_tokens: i32,
        cache_creation_input_tokens: i32,
        output_tokens: i32,
    ) -> f64 {
        Self::claude_cost_usd_u64_from_resolution(
            resolution,
            u64::try_from(input_tokens).unwrap_or(0),
            u64::try_from(cache_read_input_tokens).unwrap_or(0),
            u64::try_from(cache_creation_input_tokens).unwrap_or(0),
            u64::try_from(output_tokens).unwrap_or(0),
        )
    }

    /// Calculate cost from a resolved Claude pricing source without narrowing
    /// untrusted local-history counters to the API-oriented signed type.
    #[cfg(any(test, feature = "test-support"))]
    pub fn claude_cost_usd_u64_from_resolution(
        resolution: ClaudePricingResolution,
        input_tokens: u64,
        cache_read_input_tokens: u64,
        cache_creation_input_tokens: u64,
        output_tokens: u64,
    ) -> f64 {
        Self::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
            resolution,
            None,
            input_tokens,
            cache_read_input_tokens,
            cache_creation_input_tokens,
            0,
            output_tokens,
        )
    }

    /// Cost from a resolved Claude pricing source when the cache-write total includes a
    /// one-hour share. Built-in and models.dev rows both follow upstream
    /// `claudeCostUSD(pricing:tokens:)`: one long-context decision for the whole request,
    /// from input, cache read and total cache writes, then every bucket (output included)
    /// bills at that tier's rate, and the one-hour share at twice the selected input rate.
    /// `pricing_date` is the usage timestamp; built-in rows dated before the full-context
    /// cutoff use their historical long-context rates.
    pub(crate) fn claude_cost_usd_u64_from_resolution_with_one_hour_writes(
        resolution: ClaudePricingResolution,
        pricing_date: Option<DateTime<Utc>>,
        input_tokens: u64,
        cache_read_input_tokens: u64,
        cache_creation_input_tokens: u64,
        cache_creation_1h_input_tokens: u64,
        output_tokens: u64,
    ) -> f64 {
        match resolution.rates_at(pricing_date) {
            ClaudePricingResolution::ModelsDev {
                pricing,
                threshold_tokens,
            } => claude_routed_pricing::cost_usd_from_u64_counts_with_one_hour_writes(
                pricing,
                threshold_tokens,
                input_tokens,
                cache_read_input_tokens,
                cache_creation_input_tokens,
                cache_creation_1h_input_tokens,
                output_tokens,
            ),
            ClaudePricingResolution::BuiltIn {
                current: pricing, ..
            } => {
                let use_tier = claude_routed_pricing::exceeds_long_context_threshold(
                    pricing
                        .threshold_tokens
                        .and_then(|threshold| u64::try_from(threshold).ok()),
                    input_tokens,
                    cache_read_input_tokens,
                    cache_creation_input_tokens,
                );
                builtin_selected_rates(pricing, use_tier).cost_usd(
                    input_tokens,
                    cache_read_input_tokens,
                    cache_creation_input_tokens,
                    cache_creation_1h_input_tokens,
                    output_tokens,
                )
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn claude_models_dev_target(model: &str) -> Option<(&'static str, String)> {
        claude_routed_pricing::models_dev_target(model, Self::normalize_claude_model(model))
    }

    /// models.dev `(provider, model)` entries the routed Claude resolver tries
    /// for `model`, in order. A pricing refresh for unpriced history targets
    /// exactly the entries a rescan prices from.
    pub fn claude_models_dev_pricing_targets(model: &str) -> Vec<(&'static str, String)> {
        claude_routed_pricing::models_dev_targets(model, Self::normalize_claude_model(model))
    }

    /// Calculate cost for undated Claude usage in USD, at current rates.
    pub fn claude_cost_usd(
        model: &str,
        input_tokens: i32,
        cache_read_input_tokens: i32,
        cache_creation_input_tokens: i32,
        output_tokens: i32,
    ) -> Option<f64> {
        Self::claude_cost_usd_at_date(
            model,
            None,
            input_tokens,
            cache_read_input_tokens,
            cache_creation_input_tokens,
            output_tokens,
        )
    }

    /// Calculate cost for Claude usage in USD at the rates in effect at `pricing_date`.
    pub fn claude_cost_usd_at_date(
        model: &str,
        pricing_date: Option<DateTime<Utc>>,
        input_tokens: i32,
        cache_read_input_tokens: i32,
        cache_creation_input_tokens: i32,
        output_tokens: i32,
    ) -> Option<f64> {
        let key = Self::normalize_claude_model(model);
        if let Some(builtin) = ClaudePricingResolution::builtin(&key) {
            let count = |tokens: i32| u64::try_from(tokens).unwrap_or(0);
            return Some(
                Self::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
                    builtin,
                    pricing_date,
                    count(input_tokens),
                    count(cache_read_input_tokens),
                    count(cache_creation_input_tokens),
                    0,
                    count(output_tokens),
                ),
            );
        }

        claude_routed_pricing::cost_usd(
            model,
            Self::normalize_claude_model(model),
            input_tokens,
            cache_read_input_tokens,
            cache_creation_input_tokens,
            output_tokens,
        )
    }

    /// Cost of Claude-family usage priced from one exact models.dev entry, with
    /// the one-hour cache-write share billed at twice the input rate. Pi
    /// `amazon-bedrock` history uses this after an exact model-ID lookup, so it
    /// never falls back to another model's rates. The catalog threshold applies;
    /// the bundled OpenAI boundary does not.
    pub fn claude_models_dev_cost_usd_with_one_hour_writes(
        pricing: models_dev_pricing::DynamicModelPricing,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        cache_write_1h: u64,
        output: u64,
    ) -> f64 {
        claude_routed_pricing::cost_usd_from_u64_counts_with_one_hour_writes(
            pricing,
            pricing.threshold_tokens,
            input,
            cache_read,
            cache_write,
            cache_write_1h,
            output,
        )
    }

    /// Cost of one Claude row whose cache writes split into a five-minute
    /// remainder and a one-hour share, with the model resolved against
    /// `snapshot`. Pricing follows
    /// [`Self::claude_cost_usd_u64_from_resolution_with_one_hour_writes`].
    /// `None` when the model resolves to no pricing at all.
    #[allow(
        clippy::too_many_arguments,
        reason = "one row's five token counters plus its model, catalog and date"
    )]
    pub(crate) fn claude_cost_usd_with_cache_ttl(
        model: &str,
        snapshot: &models_dev_pricing::ModelsDevPricingSnapshot,
        pricing_date: Option<DateTime<Utc>>,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        cache_write_1h: u64,
        output: u64,
    ) -> Option<f64> {
        let normalized = Self::normalize_claude_model(model);
        let resolution = Self::resolve_claude_pricing(model, &normalized, Some(snapshot))?;
        Some(
            Self::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
                resolution,
                pricing_date,
                input,
                cache_read,
                cache_write,
                cache_write_1h,
                output,
            ),
        )
    }

    /// Base per-token input rate for a Claude model. Exposed for callers that
    /// need a rate the standard cost function doesn't model — e.g. the usage
    /// scanner's one-hour cache-write premium, billed at 2x the input rate.
    pub fn claude_input_cost_per_token(model: &str) -> Option<f64> {
        let key = Self::normalize_claude_model(model);
        if let Some(pricing) = CLAUDE_PRICING.get(key.as_str()) {
            return Some(pricing.input_cost_per_token);
        }
        claude_routed_pricing::input_cost_per_token(model, Self::normalize_claude_model(model))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLAUDE_SUFFIX_CASES: &[&str] = &[
        "claude-3-5-sonnet-v1:0",
        "claude-3-5-sonnet-v2:0",
        "claude-3-5-sonnet-v2:10",
        "claude-3-5-sonnet-v:0",
        "claude-3-5-sonnet-v1:",
        "claude-3-5-sonnet-v1:0:0",
        "claude-3-5-sonnet-v1:0\n",
        "claude-3-5-sonnet-v1:0 ",
        "claude-3-5-sonnet-V1:0",
        "claude-3-5-sonnet-v1:0-v2:3",
        "claude-v1:0-v1:0",
        "claude-é-v1:0",
        "é-claude-v1:0",
        "claude-3-5-sonnet-v١:0",
        "claude-3-5-sonnet-v1:٠",
        "claude-3-5-sonnet-v1:0é",
        "-v1:0",
        "",
        "-",
        "claude-3-5-sonnet-20241022",
        "claude-3-5-sonnet-2024102",
        "claude-3-5-sonnet-202410221",
        "claude-3-5-sonnet-2024-10-22",
        "claude-3-5-sonnet-2024102２",
        "claude-3-5-sonnet-20241022\n",
        "claude-3-5-sonnet-20241022 ",
        "claude-3-5-sonnet-20241022-v1:0",
        "claude-3-5-sonnet-20241022-20241022",
        "claude-é-20241022",
        "é-20241022",
        "claude-3-5-sonnet-x1:0",
        "claude-3-5-sonnet-v1:-0",
    ];

    #[test]
    fn claude_suffix_helpers_match_old_regexes() {
        let version = regex_lite::Regex::new(r"-v\d+:\d+$").unwrap();
        let date = regex_lite::Regex::new(r"-\d{8}$").unwrap();
        for &name in CLAUDE_SUFFIX_CASES {
            let expected_version = version.find(name).map(|mat| &name[..mat.start()]);
            assert_eq!(
                CostUsagePricing::strip_claude_version_suffix(name),
                expected_version,
                "{name:?}"
            );
            let expected_date = date.find(name).map(|mat| &name[..mat.start()]);
            assert_eq!(
                CostUsagePricing::strip_claude_date_suffix(name),
                expected_date,
                "{name:?}"
            );
        }
    }

    /// The pre-change normalize_claude_model, kept to pin the new helpers to it.
    fn old_normalize_claude_model(raw: &str) -> String {
        let mut trimmed = raw.trim().to_string();
        if let Some(rest) = trimmed.strip_prefix("anthropic.") {
            trimmed = rest.to_string();
        }
        if trimmed.contains("claude-")
            && let Some(last_dot) = trimmed.rfind('.')
        {
            let tail = &trimmed[last_dot + 1..];
            if tail.starts_with("claude-") {
                trimmed = tail.to_string();
            }
        }
        let version_pattern = regex_lite::Regex::new(r"-v\d+:\d+$").unwrap();
        trimmed = version_pattern.replace(&trimmed, "").to_string();
        let date_pattern = regex_lite::Regex::new(r"-\d{8}$").unwrap();
        if let Some(mat) = date_pattern.find(&trimmed) {
            let base = &trimmed[..mat.start()];
            if CLAUDE_PRICING.contains_key(base) {
                return base.to_string();
            }
        }
        trimmed
    }

    #[test]
    fn normalize_claude_model_matches_old_regex_path() {
        let extra = [
            "anthropic.claude-sonnet-4.claude-sonnet-4-20250514",
            "anthropic.claude-3-5-sonnet-20241022-v2:0",
            "claude-sonnet-4-20250514",
            "claude-sonnet-5-5",
            "claude-opus-4-1-20250805",
        ];
        for name in CLAUDE_SUFFIX_CASES.iter().copied().chain(extra) {
            assert_eq!(
                CostUsagePricing::normalize_claude_model(name),
                old_normalize_claude_model(name),
                "{name:?}"
            );
        }
    }

    fn routed_pricing() -> (models_dev_pricing::DynamicModelPricing, Option<u64>) {
        let snapshot = models_dev_pricing::ModelsDevPricingSnapshot::from_catalog_json_for_tests(
            r#"{
                "anthropic": {"models": {"threshold-fixture": {"id": "threshold-fixture", "cost": {
                    "input": 2, "output": 4, "cache_read": 0.25, "cache_write": 3,
                    "context_over_200k": {"input": 7, "output": 11, "cache_read": 0.5, "cache_write": 9}
                }}}}
            }"#,
        )
        .expect("pricing fixture");
        let resolution = CostUsagePricing::resolve_claude_pricing(
            "anthropic/threshold-fixture",
            "anthropic/threshold-fixture",
            Some(&snapshot),
        )
        .expect("Models.dev pricing");
        let ClaudePricingResolution::ModelsDev {
            pricing,
            threshold_tokens,
        } = resolution
        else {
            panic!("expected Models.dev pricing");
        };
        (pricing, threshold_tokens)
    }

    #[test]
    fn models_dev_u64_cost_uses_routed_rates_for_every_token_field() {
        let (pricing, threshold) = routed_pricing();
        assert_eq!(threshold, Some(200_000));

        for (input, cache_read, cache_write, output, expected_usd) in [
            (10_000, 2_000, 1_000, 500, 0.0255),
            (199_999, 1, 0, 25, 0.400_098_25),
            (200_000, 1, 0, 25, 1.400_275_5),
            (220_000, 10_000, 2_000, 50, 1.563_55),
        ] {
            let actual = CostUsagePricing::claude_cost_usd_u64_from_resolution(
                ClaudePricingResolution::ModelsDev {
                    pricing,
                    threshold_tokens: threshold,
                },
                input,
                cache_read,
                cache_write,
                output,
            );
            let routed = claude_routed_pricing::cost_usd_from_u64_counts_with_threshold(
                pricing,
                threshold,
                input,
                cache_read,
                cache_write,
                output,
            );
            assert!((actual - expected_usd).abs() < 1e-12);
            assert!((actual - routed).abs() < 1e-12);
        }
    }

    #[test]
    fn cache_ttl_cost_prices_builtin_rows_at_their_date() {
        let snapshot =
            models_dev_pricing::ModelsDevPricingSnapshot::from_catalog_json_for_tests("{}")
                .expect("empty catalog");
        let cutoff = DateTime::from_timestamp(CLAUDE_FULL_CONTEXT_STANDARD_PRICING_CUTOFF, 0)
            .expect("cutoff");
        let price = |date| {
            CostUsagePricing::claude_cost_usd_with_cache_ttl(
                "claude-sonnet-4-6",
                &snapshot,
                date,
                120_000,
                0,
                90_000,
                90_000,
                0,
            )
            .expect("built-in pricing")
        };
        // 210k with one-hour writes: 120k * $6 + 90k * $12 before the cutoff,
        // 120k * $3 + 90k * $6 from it and when undated.
        assert!((price(Some(cutoff - chrono::Duration::seconds(1))) - 1.80).abs() < 1e-9);
        assert!((price(Some(cutoff)) - 0.90).abs() < 1e-9);
        assert!((price(None) - 0.90).abs() < 1e-9);
    }

    #[test]
    fn models_dev_rows_ignore_the_full_context_cutoff() {
        let (pricing, threshold) = routed_pricing();
        let resolution = ClaudePricingResolution::ModelsDev {
            pricing,
            threshold_tokens: threshold,
        };
        let cutoff = DateTime::from_timestamp(CLAUDE_FULL_CONTEXT_STANDARD_PRICING_CUTOFF, 0);
        let before = cutoff.map(|at| at - chrono::Duration::seconds(1));
        let costs = [before, cutoff, None].map(|date| {
            CostUsagePricing::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
                resolution, date, 220_000, 10_000, 2_000, 0, 50,
            )
        });
        assert!(costs.iter().all(|cost| (cost - 1.563_55).abs() < 1e-12));
    }

    #[test]
    fn models_dev_u64_counter_overflow_selects_above_threshold_rates() {
        let (pricing, threshold) = routed_pricing();
        let actual = CostUsagePricing::claude_cost_usd_u64_from_resolution(
            ClaudePricingResolution::ModelsDev {
                pricing,
                threshold_tokens: threshold,
            },
            u64::MAX,
            1,
            0,
            0,
        );
        let expected = (u64::MAX as f64) * 7e-6 + 0.5e-6;
        assert!((actual - expected).abs() < 1e-6);
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    /// Built-in rows covering every pricing shape the resolver can return: a
    /// current 200k tier (Sonnet 4.5), date-switched historical tiers (Sonnet
    /// and Opus 4.6) and untiered rows.
    const BUILTIN_MODELS: [&str; 5] = [
        "claude-sonnet-4-5",
        "claude-sonnet-4-6",
        "claude-opus-4-6",
        "claude-opus-4-5",
        "claude-haiku-4-5",
    ];

    /// Counts that land below, on and above the 200k built-in boundary, plus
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

    /// Usage dates around the full-context cutoff, arbitrary dates, and none.
    fn pricing_date() -> impl Strategy<Value = Option<DateTime<Utc>>> {
        let near_cutoff = (CLAUDE_FULL_CONTEXT_STANDARD_PRICING_CUTOFF - 8
            ..=CLAUDE_FULL_CONTEXT_STANDARD_PRICING_CUTOFF + 8)
            .prop_map(|secs| DateTime::from_timestamp(secs, 0).expect("cutoff-adjacent timestamp"));
        let any_time = (-2_000_000_000i64..=2_000_000_000)
            .prop_map(|secs| DateTime::from_timestamp(secs, 0).expect("in-range timestamp"));
        prop_oneof![
            1 => Just(None),
            3 => near_cutoff.prop_map(Some),
            2 => any_time.prop_map(Some),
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

    /// Independent restatement of the built-in rule: one tier decision from
    /// input + cache read + total cache writes (output excluded, overflow
    /// counts as over), every bucket at that tier's rate, and the one-hour
    /// share clamped to the total at twice the selected input rate.
    fn oracle_builtin_cost(
        pricing: ClaudePricing,
        input: u64,
        cache_read: u64,
        cache_write: u64,
        cache_write_1h: u64,
        output: u64,
    ) -> f64 {
        let context_tokens = input
            .checked_add(cache_read)
            .and_then(|total| total.checked_add(cache_write));
        let use_tier = pricing
            .threshold_tokens
            .and_then(|threshold| u64::try_from(threshold).ok())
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
        let cache_read_rate = pick(
            pricing.cache_read_input_cost_per_token,
            pricing.cache_read_input_cost_per_token_above_threshold,
        );
        let cache_write_rate = pick(
            pricing.cache_creation_input_cost_per_token,
            pricing.cache_creation_input_cost_per_token_above_threshold,
        );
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

    /// Independent restatement of the models.dev rule: the same whole-request
    /// tier decision, the catalog's rate fallbacks (a missing cache rate falls
    /// back to the selected input rate), and the clamped one-hour premium.
    fn oracle_models_dev_cost(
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
        /// B104 (0.85.0): built-in Claude rows choose one long-context tier per
        /// request — input plus all cache tokens over the threshold bills
        /// every bucket at the above-threshold rate — and usage dated before
        /// the full-context cutoff uses the historical 4.6 rates.
        #[test]
        fn builtin_rows_bill_one_long_context_tier_per_request(
            model_index in 0usize..BUILTIN_MODELS.len(),
            input in token_count(),
            cache_read in token_count(),
            cache_write in token_count(),
            cache_write_1h in token_count(),
            output in token_count(),
            date in pricing_date(),
        ) {
            let resolution = ClaudePricingResolution::builtin(BUILTIN_MODELS[model_index])
                .expect("built-in row resolves");
            let ClaudePricingResolution::BuiltIn { current, .. } = resolution.rates_at(date)
            else {
                panic!("built-in row stays built-in");
            };
            let actual = CostUsagePricing::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
                resolution,
                date,
                input,
                cache_read,
                cache_write,
                cache_write_1h,
                output,
            );
            let expected = oracle_builtin_cost(
                current,
                input,
                cache_read,
                cache_write,
                cache_write_1h,
                output,
            );
            prop_assert!(
                (actual - expected).abs() <= 1e-9 * expected.abs().max(1.0),
                "cost {actual} != whole-request oracle {expected} for {} with \
                 ({input}, {cache_read}, {cache_write}, {cache_write_1h}, {output}) at {date:?}",
                BUILTIN_MODELS[model_index],
            );
        }

        /// B108 (0.85.0): models.dev rows pick the long-context tier from input,
        /// cache reads and all cache writes, so the one-hour share counts
        /// toward the boundary and bills at twice the selected input rate —
        /// moving writes between the 5m and 1h buckets never changes the tier.
        #[test]
        fn models_dev_rows_bill_one_hour_writes_at_twice_the_selected_input_rate(
            pricing in dynamic_pricing(),
            threshold_tokens in context_threshold(),
            input in token_count(),
            cache_read in token_count(),
            (cache_write, cache_write_1h) in cache_write_split(),
            output in token_count(),
        ) {
            let resolution = ClaudePricingResolution::ModelsDev {
                pricing,
                threshold_tokens,
            };
            let actual = CostUsagePricing::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
                resolution,
                None,
                input,
                cache_read,
                cache_write,
                cache_write_1h,
                output,
            );
            let expected = oracle_models_dev_cost(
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
                "cost {actual} != whole-request oracle {expected} for {resolution:?} \
                 counts ({input}, {cache_read}, {cache_write}, {cache_write_1h}, {output})",
            );
            // The one-hour share clamps to the total cache writes.
            let clamped = CostUsagePricing::claude_cost_usd_u64_from_resolution_with_one_hour_writes(
                resolution,
                None,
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
