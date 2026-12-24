use chrono::{DateTime, NaiveDate, Utc};

use super::super::{codex_routed_pricing, models_dev_pricing};
use super::{CODEX_PRICING, CodexPricing, CostUsagePricing};

pub(super) const CODEX_LONG_CONTEXT_THRESHOLD: u64 = 272_000;

/// GPT-5.6 rates per token in upstream `gpt56Pricing` order:
/// (input, cache read, cache write, output).
pub(super) type Gpt56Rates = (f64, f64, f64, f64);

/// Upstream `gpt56Pricing`: standard rates plus the whole-request rates above
/// the 272K-token long-context threshold, each with its own cache-write rate.
pub(super) const fn gpt56_pricing(standard: Gpt56Rates, long_context: Gpt56Rates) -> CodexPricing {
    let (input, cache_read, cache_write, output) = standard;
    let (long_input, long_cache_read, long_cache_write, long_output) = long_context;
    CodexPricing::new(input, output, cache_read)
        .with_cache_write(cache_write)
        .with_long_context(
            long_input,
            long_output,
            long_cache_read,
            Some(long_cache_write),
        )
}

/// One pre-repricing entry: (model, first day of the new rates as (year, month,
/// day), standard rates, long-context rates).
pub(super) type CodexHistoricalRates = (&'static str, (i32, u32, u32), Gpt56Rates, Gpt56Rates);

/// Pre-repricing rates for each repriced model.
pub(super) const CODEX_HISTORICAL_RATES: &[CodexHistoricalRates] = &[
    (
        "gpt-5.6-sol",
        (2026, 8, 21),
        (5e-6, 5e-7, 6.25e-6, 3e-5),
        (1e-5, 1e-6, 1.25e-5, 4.5e-5),
    ),
    (
        "gpt-5.6-terra",
        (2026, 7, 30),
        (2.5e-6, 2.5e-7, 3.125e-6, 1.5e-5),
        (5e-6, 5e-7, 6.25e-6, 2.25e-5),
    ),
    (
        "gpt-5.6-luna",
        (2026, 7, 30),
        (1e-6, 1e-7, 1.25e-6, 6e-6),
        (2e-6, 2e-7, 2.5e-6, 9e-6),
    ),
];

/// Upstream `codexHistoricalPricing`: the rates a model billed at before its
/// repricing. GPT-5.6 Terra and Luna were cut on 2026-07-30 (Unix 1785369600)
/// and Sol on 2026-08-21 (Unix 1787270400). Windows keys usage by calendar
/// day, so the cutoff compares days rather than event instants.
pub(super) fn codex_historical_pricing(key: &str, pricing_date: NaiveDate) -> Option<CodexPricing> {
    let (_, (year, month, day), standard, long_context) = CODEX_HISTORICAL_RATES
        .iter()
        .find(|(model, ..)| *model == key)
        .copied()?;
    let cutoff = NaiveDate::from_ymd_opt(year, month, day)?;
    (pricing_date < cutoff).then(|| gpt56_pricing(standard, long_context))
}

/// Upstream `codexCostUSD(pricing:)` for one bundled entry. `input_tokens` is
/// the inclusive prompt size and selects the long-context tier. A long-context
/// cache write without its own rate falls back to the standard cache-write
/// rate, then to the tier's input rate.
pub(super) fn codex_cost_from_pricing(
    pricing: &CodexPricing,
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
) -> f64 {
    let long_context = pricing
        .long_context
        .filter(|_| input_tokens > CODEX_LONG_CONTEXT_THRESHOLD);
    let (input_rate, cache_read_rate, cache_write_rate, output_rate) = match long_context {
        Some(long) => (
            long.input_cost_per_token,
            long.cache_read_input_cost_per_token,
            long.cache_write_input_cost_per_token
                .or(pricing.cache_write_input_cost_per_token)
                .unwrap_or(long.input_cost_per_token),
            long.output_cost_per_token,
        ),
        None => (
            pricing.input_cost_per_token,
            pricing.cache_read_input_cost_per_token,
            pricing
                .cache_write_input_cost_per_token
                .unwrap_or(pricing.input_cost_per_token),
            pricing.output_cost_per_token,
        ),
    };
    codex_cost_from_rates_with_cache_write(
        input_tokens,
        cached_input_tokens,
        cache_write_input_tokens,
        output_tokens,
        input_rate,
        cache_read_rate,
        cache_write_rate,
        output_rate,
    )
}

pub(super) fn codex_cost_from_rates(
    input_tokens: u64,
    cached_input_tokens: u64,
    output_tokens: u64,
    input_rate: f64,
    cache_read_rate: f64,
    output_rate: f64,
) -> f64 {
    let cached = cached_input_tokens.min(input_tokens);
    let non_cached = input_tokens.saturating_sub(cached);
    (non_cached as f64) * input_rate
        + (cached as f64) * cache_read_rate
        + (output_tokens as f64) * output_rate
}

#[allow(
    clippy::too_many_arguments,
    reason = "Arguments mirror independent token classes and their corresponding pricing rates."
)]
pub(super) fn codex_cost_from_rates_with_cache_write(
    input_tokens: u64,
    cached_input_tokens: u64,
    cache_write_input_tokens: u64,
    output_tokens: u64,
    input_rate: f64,
    cache_read_rate: f64,
    cache_write_rate: f64,
    output_rate: f64,
) -> f64 {
    if cache_write_input_tokens == 0 {
        return codex_cost_from_rates(
            input_tokens,
            cached_input_tokens,
            output_tokens,
            input_rate,
            cache_read_rate,
            output_rate,
        );
    }

    let cached = cached_input_tokens.min(input_tokens);
    let remaining_input = input_tokens.saturating_sub(cached);
    let cache_write = cache_write_input_tokens.min(remaining_input);
    let non_cached = remaining_input.saturating_sub(cache_write);
    (non_cached as f64) * input_rate
        + (cached as f64) * cache_read_rate
        + (cache_write as f64) * cache_write_rate
        + (output_tokens as f64) * output_rate
}

pub(super) fn codex_fast_allows_long_context(model: &str) -> bool {
    matches!(
        CostUsagePricing::codex_fast_base_model(model).as_str(),
        "gpt-6-astra"
            | "gpt-6.1-sol"
            | "gpt-6.1-terra"
            | "gpt-6-luna"
            | "gpt-6.2-astra"
            | "gpt-6.2-sol"
            | "gpt-6.3-astra"
    )
}

impl CostUsagePricing {
    /// Whether one request of `input_tokens` can run in the Fast lane of
    /// `model`. Older models offer no Fast lane above the long-context
    /// threshold, so upstream charges such a Priority request the Standard
    /// cost; Astra, GPT-6.1 Sol and Terra, and GPT-6 Luna publish long-context Fast rates.
    pub fn codex_fast_lane_covers(model: &str, input_tokens: u64) -> bool {
        Self::codex_api_fast_multiplier(model).is_some()
            && (input_tokens <= CODEX_LONG_CONTEXT_THRESHOLD
                || codex_fast_allows_long_context(model))
    }

    /// Fast cost in USD of a day aggregate under a Fast key (`-priority` or
    /// `-fast`), or `None` when `model` names no Fast lane.
    ///
    /// Upstream prices every request on its own. A day aggregate sums
    /// requests that each ran in the Fast lane, so the summed input must
    /// neither refuse the surcharge nor switch to long-context rates: older
    /// models price at the base model's short-context rates times the
    /// multiplier. Astra's Fast lane has long-context rates, so its
    /// aggregate keeps the whole-aggregate rule that Standard aggregates use.
    pub fn codex_fast_aggregate_cost_usd(
        model: &str,
        input_tokens: u64,
        cached_input_tokens: u64,
        output_tokens: u64,
        pricing_date: Option<NaiveDate>,
    ) -> Option<f64> {
        let base = Self::codex_fast_base_model(model);
        if base == Self::normalize_codex_model(model) {
            return None;
        }
        if codex_fast_allows_long_context(model) {
            return pricing_date
                .and_then(|date| {
                    Self::codex_fast_cost_usd_at_date(
                        model,
                        input_tokens,
                        cached_input_tokens,
                        output_tokens,
                        date,
                    )
                })
                .or_else(|| {
                    Self::codex_fast_cost_usd(
                        model,
                        input_tokens,
                        cached_input_tokens,
                        output_tokens,
                    )
                });
        }
        let multiplier = Self::codex_api_fast_multiplier(model)?;
        let (input_rate, cache_read_rate, output_rate) =
            Self::codex_short_context_rates(&base, pricing_date)?;
        Some(
            codex_cost_from_rates(
                input_tokens,
                cached_input_tokens,
                output_tokens,
                input_rate,
                cache_read_rate,
                output_rate,
            ) * multiplier,
        )
    }

    /// Known cost in USD of one Codex day aggregate: a Fast key prices
    /// through its base model's Fast lane
    /// ([`Self::codex_fast_aggregate_cost_usd`]), any other model at the
    /// rates in effect on `pricing_date`. `None` means no rate is known.
    pub fn codex_day_aggregate_cost_usd(
        model: &str,
        input_tokens: u64,
        cached_input_tokens: u64,
        output_tokens: u64,
        pricing_date: Option<NaiveDate>,
    ) -> Option<f64> {
        if Self::codex_ultrafast_base_model(model).is_some() {
            return Self::codex_ultrafast_aggregate_cost_usd(
                model,
                input_tokens,
                cached_input_tokens,
                output_tokens,
                pricing_date,
            );
        }
        let (input, cached, output) = (input_tokens, cached_input_tokens, output_tokens);
        Self::codex_fast_aggregate_cost_usd(model, input, cached, output, pricing_date)
            .or_else(|| {
                pricing_date.and_then(|date| {
                    Self::codex_cost_usd_at_date(model, input, cached, output, date)
                })
            })
            .or_else(|| Self::codex_cost_usd(model, input, cached, output))
    }

    /// Short-context `(input, cache read, output)` rates of `model` on
    /// `pricing_date`. Short-context pricing is linear per token, so
    /// one-token probes read the exact dated rates back.
    fn codex_short_context_rates(
        model: &str,
        pricing_date: Option<NaiveDate>,
    ) -> Option<(f64, f64, f64)> {
        let cost = |input, cached, output| {
            pricing_date
                .and_then(|date| Self::codex_cost_usd_at_date(model, input, cached, output, date))
                .or_else(|| Self::codex_cost_usd(model, input, cached, output))
        };
        Some((cost(1, 0, 0)?, cost(1, 1, 0)?, cost(0, 0, 1)?))
    }

    /// Whether request-level splitting applies to `model`. Only models the bundled
    /// Codex table prices qualify: a catalog-priced model uses its own long-context
    /// threshold (200,000 when a long tier exists), so it keeps the aggregate rule.
    pub fn codex_request_split_applies(model: &str) -> bool {
        Self::codex_ultrafast_base_model(model).is_some()
            || Self::has_bundled_codex_pricing(&Self::codex_fast_base_model(model))
    }

    /// Whether one request's own input is above the whole-request long-context threshold.
    pub fn codex_request_is_long_context(input_tokens: u64) -> bool {
        input_tokens > CODEX_LONG_CONTEXT_THRESHOLD
    }

    /// Cost in USD of one day/model bucket priced per request. Requests at or
    /// below the threshold (`short`) use forced short-context rates, so their sum
    /// never switches to the long tier. Requests above it (`long`) use the
    /// whole-request long-context rates. A fork's long bucket holds net input,
    /// which can total the long-context threshold or less although each request
    /// was long, and pricing is linear above the threshold, so the bucket is
    /// anchored above the threshold and the anchor's own cost subtracted. Fast
    /// keys multiply the short part by the Fast multiplier and price the long
    /// part through the Fast lane. `None` when the model has no rate or no Fast
    /// lane.
    pub fn codex_split_cost_usd(
        model: &str,
        short: [u64; 3],
        long: [u64; 3],
        pricing_date: Option<NaiveDate>,
    ) -> Option<f64> {
        let mut total = 0.0;
        if short.iter().any(|value| *value > 0) {
            let (base, multiplier) = if Self::codex_ultrafast_base_model(model).is_some() {
                Self::codex_ultrafast_key_multiplier(model)?
            } else {
                let base = Self::codex_fast_base_model(model);
                let multiplier = if base == Self::normalize_codex_model(model) {
                    1.0
                } else {
                    Self::codex_api_fast_multiplier(model)?
                };
                (base, multiplier)
            };
            let (input_rate, cache_read_rate, output_rate) =
                Self::codex_short_context_rates(&base, pricing_date)?;
            total += codex_cost_from_rates(
                short[0],
                short[1],
                short[2],
                input_rate,
                cache_read_rate,
                output_rate,
            ) * multiplier;
        }
        if long.iter().any(|value| *value > 0) {
            // A fork's long bucket holds net input, which can total 272,000 or
            // less although each request was long. Pricing is linear above the
            // threshold, so anchor the bucket above it and subtract the
            // anchor's own cost to keep long-context rates for the whole net
            // bucket.
            let anchor = if long[0] > CODEX_LONG_CONTEXT_THRESHOLD {
                0
            } else {
                CODEX_LONG_CONTEXT_THRESHOLD + 1
            };
            let mut cost = Self::codex_day_aggregate_cost_usd(
                model,
                long[0].saturating_add(anchor),
                long[1].min(long[0]),
                long[2],
                pricing_date,
            )?;
            if anchor > 0 {
                cost -= Self::codex_day_aggregate_cost_usd(model, anchor, 0, 0, pricing_date)?;
            }
            total += cost;
        }
        Some(total)
    }

    /// Calculate Codex cost in USD when input includes cache-write tokens.
    pub fn codex_cost_usd_with_cache_write(
        model: &str,
        input_tokens: u64,
        cached_input_tokens: u64,
        cache_write_input_tokens: u64,
        output_tokens: u64,
    ) -> Option<f64> {
        Self::codex_cost_usd_with_cache_write_and_pricing_snapshot(
            model,
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
            None,
        )
    }

    pub(super) fn codex_cost_usd_with_cache_write_and_pricing_snapshot(
        model: &str,
        input_tokens: u64,
        cached_input_tokens: u64,
        cache_write_input_tokens: u64,
        output_tokens: u64,
        pricing_snapshot: Option<&models_dev_pricing::ModelsDevPricingSnapshot>,
    ) -> Option<f64> {
        let key = Self::normalize_codex_model(model);
        // Model-less / deliberately unattributed usage stays unpriced even if a
        // pricing catalog later contains a colliding generic entry.
        if key == Self::CODEX_UNATTRIBUTED_MODEL {
            return None;
        }
        // Included Auto-review requests are billed by the ChatGPT plan at $0.
        // An explicit custom rate is applied by the spend contract, not here.
        if crate::core::codex_included_pricing::is_included_model_key(&key) {
            return Some(0.0);
        }
        if let Some(pricing) = CODEX_PRICING.get(key.as_str()) {
            return Some(codex_cost_from_pricing(
                pricing,
                input_tokens,
                cached_input_tokens,
                cache_write_input_tokens,
                output_tokens,
            ));
        }

        // Upstream 0.50.1 #2946: provider-qualified routed models are priced
        // against the matching models.dev provider, not OpenAI. Unknown
        // `provider/` prefixes are left unpriced (not guessed as OpenAI).
        let (provider_id, lookup_model) = match codex_routed_pricing::codex_routed_provider(model) {
            Some(routed) => (routed, codex_routed_pricing::strip_route_prefix(model)),
            None if model.trim().contains('/') && !model.trim().starts_with("openai/") => {
                // Unknown route prefix — do not guess. Leave unpriced.
                return None;
            }
            None => ("openai", model),
        };
        let pricing = match pricing_snapshot {
            Some(snapshot) => snapshot.lookup(provider_id, lookup_model),
            None => models_dev_pricing::lookup(provider_id, lookup_model),
        }?;
        Some(Self::models_dev_cost_usd(
            &pricing,
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
        ))
    }

    /// Upstream `codexCostUSD(pricing:)` for one models.dev entry.
    /// `input_tokens` is the inclusive prompt size (cache reads and writes are
    /// subsets of it) and also selects the long-context tier. A cache lane
    /// without its own rate falls back to the tier's input rate.
    pub fn models_dev_cost_usd(
        pricing: &models_dev_pricing::DynamicModelPricing,
        input_tokens: u64,
        cached_input_tokens: u64,
        cache_write_input_tokens: u64,
        output_tokens: u64,
    ) -> f64 {
        let long = pricing
            .threshold_tokens
            .is_some_and(|threshold| input_tokens > threshold);
        let above = |rate: Option<f64>| rate.filter(|_| long);
        let input_rate = above(pricing.input_cost_per_token_above_threshold)
            .unwrap_or(pricing.input_cost_per_token);
        let output_rate = above(pricing.output_cost_per_token_above_threshold)
            .unwrap_or(pricing.output_cost_per_token);
        let cache_read_rate = above(pricing.cache_read_input_cost_per_token_above_threshold)
            .or(pricing.cache_read_input_cost_per_token)
            .unwrap_or(input_rate);
        let cache_write_rate = above(pricing.cache_write_input_cost_per_token_above_threshold)
            .or(pricing.cache_write_input_cost_per_token)
            .unwrap_or(input_rate);
        codex_cost_from_rates_with_cache_write(
            input_tokens,
            cached_input_tokens,
            cache_write_input_tokens,
            output_tokens,
            input_rate,
            cache_read_rate,
            cache_write_rate,
            output_rate,
        )
    }
}

/// 2027-03-01 00:00 US Pacific (PST) is 08:00 UTC. Upstream compares Unix
/// seconds against this instant (`codexAPIUltrafastMultiplier`, CostUsagePricing.swift:713).
pub(crate) const ULTRAFAST_CUTOFF_UNIX: i64 = 1_803_888_000;

/// Model-key suffix for an Ultrafast request priced at the 3x promotion (before the cutoff).
pub(crate) const ULTRAFAST_PROMO_SUFFIX: &str = "-ultrafast-promo";

/// Model-key suffix for an Ultrafast request priced at the published multiplier.
pub(crate) const ULTRAFAST_SUFFIX: &str = "-ultrafast";

pub(crate) fn ultrafast_instant(unix_seconds: i64) -> DateTime<Utc> {
    DateTime::from_timestamp(unix_seconds, 0).unwrap_or(DateTime::UNIX_EPOCH)
}

impl CostUsagePricing {
    /// Upstream `codexAPIUltrafastMultiplier` (CostUsagePricing.swift:709-716).
    /// gpt-6-astra and gpt-6.1-sol: 6 at any time. gpt-6.2-astra and gpt-6.2-sol:
    /// 3 before 2027-03-01 00:00 Pacific, 6 from it, and no multiplier without a
    /// time. Other models have none.
    pub fn codex_api_ultrafast_multiplier(model: &str, at: Option<DateTime<Utc>>) -> Option<f64> {
        match Self::normalize_codex_model(model).as_str() {
            "gpt-6-astra" | "gpt-6.1-sol" => Some(6.0),
            "gpt-6.2-astra" | "gpt-6.2-sol" => at.map(|at| {
                if at.timestamp() < ULTRAFAST_CUTOFF_UNIX {
                    3.0
                } else {
                    6.0
                }
            }),
            _ => None,
        }
    }

    /// The base model of an Ultrafast key (`<base>-ultrafast` or
    /// `<base>-ultrafast-promo`), or `None` when `model` is not one.
    pub fn codex_ultrafast_base_model(model: &str) -> Option<String> {
        let key = Self::normalize_codex_model(model);
        key.strip_suffix(ULTRAFAST_PROMO_SUFFIX)
            .or_else(|| key.strip_suffix(ULTRAFAST_SUFFIX))
            .filter(|base| !base.is_empty())
            .map(Self::normalize_codex_model)
    }

    /// The base model and multiplier an Ultrafast key prices at. The promo key
    /// uses the instant just before the cutoff and the plain key the cutoff instant.
    /// `None` for a model without a published Ultrafast multiplier.
    pub fn codex_ultrafast_key_multiplier(model: &str) -> Option<(String, f64)> {
        let key = Self::normalize_codex_model(model);
        let (base, at) = match key.strip_suffix(ULTRAFAST_PROMO_SUFFIX) {
            Some(base) => (base, ULTRAFAST_CUTOFF_UNIX - 1),
            None => (key.strip_suffix(ULTRAFAST_SUFFIX)?, ULTRAFAST_CUTOFF_UNIX),
        };
        let base = Self::normalize_codex_model(base);
        let multiplier = Self::codex_api_ultrafast_multiplier(&base, Some(ultrafast_instant(at)))?;
        Some((base, multiplier))
    }

    /// Whether a model has an Ultrafast multiplier at some time.
    pub fn codex_has_ultrafast_multiplier(model: &str) -> bool {
        Self::codex_api_ultrafast_multiplier(model, Some(ultrafast_instant(ULTRAFAST_CUTOFF_UNIX)))
            .is_some()
    }

    /// The model key an Ultrafast request prices under, from its base model and
    /// request time. A base whose multiplier depends on the date needs the
    /// request time, and without it the request has no key (`None`). A model
    /// with no Ultrafast multiplier has no key either, so its requests stay
    /// unpriced rather than falling back to a guessed rate.
    pub fn codex_ultrafast_row_model(base: &str, at: Option<DateTime<Utc>>) -> Option<String> {
        let base = Self::normalize_codex_model(base);
        if !Self::codex_has_ultrafast_multiplier(&base) {
            return None;
        }
        let dated = Self::codex_api_ultrafast_multiplier(&base, None).is_none();
        if !dated {
            return Some(format!("{base}{ULTRAFAST_SUFFIX}"));
        }
        let at = at?;
        if Self::codex_api_ultrafast_multiplier(&base, Some(at)) == Some(3.0) {
            Some(format!("{base}{ULTRAFAST_PROMO_SUFFIX}"))
        } else {
            Some(format!("{base}{ULTRAFAST_SUFFIX}"))
        }
    }

    /// Ultrafast USD of a day aggregate under an Ultrafast key: the base model's
    /// rates (on `pricing_date` when known) times the key's multiplier. Long-context
    /// rates apply to the whole total, as for other whole-aggregate costs.
    fn codex_ultrafast_aggregate_cost_usd(
        model: &str,
        input_tokens: u64,
        cached_input_tokens: u64,
        output_tokens: u64,
        pricing_date: Option<NaiveDate>,
    ) -> Option<f64> {
        let (base, multiplier) = Self::codex_ultrafast_key_multiplier(model)?;
        let base_cost = pricing_date
            .and_then(|date| {
                Self::codex_cost_usd_at_date(
                    &base,
                    input_tokens,
                    cached_input_tokens,
                    output_tokens,
                    date,
                )
            })
            .or_else(|| {
                Self::codex_cost_usd(&base, input_tokens, cached_input_tokens, output_tokens)
            })?;
        Some(base_cost * multiplier)
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;

    // B041 (0.85.0): Ultrafast turn pricing.

    /// Model spellings that hit every `codex_api_ultrafast_multiplier` arm:
    /// the two fixed-6x bases, the two dated gpt-6.2 bases, models with a
    /// Fast lane but no Ultrafast multiplier, unrated names, and the shapes
    /// `normalize_codex_model` rewrites (provider prefix, `-codex` suffix,
    /// an already-suffixed key, case).
    fn ultrafast_model() -> impl Strategy<Value = String> {
        prop_oneof![
            2 => Just("gpt-6.2-astra".to_string()),
            2 => Just("gpt-6.2-sol".to_string()),
            1 => Just("gpt-6-astra".to_string()),
            1 => Just("gpt-6.1-sol".to_string()),
            1 => Just("gpt-6.3-astra".to_string()),
            1 => Just("gpt-6-luna".to_string()),
            1 => Just("gpt-5.6-sol".to_string()),
            1 => Just("gpt-5.5".to_string()),
            1 => Just("openai/gpt-6.2-sol".to_string()),
            1 => Just("gpt-6.2-sol-codex".to_string()),
            1 => Just("gpt-6.2-sol-ultrafast".to_string()),
            1 => Just("GPT-6.2-SOL".to_string()),
            1 => Just("unknown".to_string()),
            1 => Just(String::new()),
        ]
    }

    /// Row times spread around the 2027-03-01 00:00 US Pacific cutoff
    /// (`ULTRAFAST_CUTOFF_UNIX`), including the exact boundary instants,
    /// far-past and far-future seconds, and `None`.
    fn ultrafast_row_time() -> impl Strategy<Value = Option<DateTime<Utc>>> {
        prop_oneof![
            1 => Just(None),
            5 => (ULTRAFAST_CUTOFF_UNIX - 500 * 86_400
                ..=ULTRAFAST_CUTOFF_UNIX + 500 * 86_400)
                .prop_map(|seconds| Some(ultrafast_instant(seconds))),
            2 => (-100 * 365 * 86_400i64..=100 * 365 * 86_400)
                .prop_map(|seconds| Some(ultrafast_instant(seconds))),
            1 => Just(Some(ultrafast_instant(ULTRAFAST_CUTOFF_UNIX - 1))),
            1 => Just(Some(ultrafast_instant(ULTRAFAST_CUTOFF_UNIX))),
            1 => Just(Some(ultrafast_instant(ULTRAFAST_CUTOFF_UNIX + 1))),
        ]
    }

    /// The 0.85.0 Ultrafast rule restated as the oracle: gpt-6-astra and
    /// gpt-6.1-sol are 6x at any time; gpt-6.2-astra and gpt-6.2-sol are 3x
    /// before `ULTRAFAST_CUTOFF_UNIX` and 6x from it, with no multiplier
    /// when the row carries no time; every other model has none.
    fn expected_ultrafast_multiplier(model: &str, at: Option<DateTime<Utc>>) -> Option<f64> {
        match CostUsagePricing::normalize_codex_model(model).as_str() {
            "gpt-6-astra" | "gpt-6.1-sol" => Some(6.0),
            "gpt-6.2-astra" | "gpt-6.2-sol" => at.map(|at| {
                if at.timestamp() < ULTRAFAST_CUTOFF_UNIX {
                    3.0
                } else {
                    6.0
                }
            }),
            _ => None,
        }
    }

    /// The 0.85.0 Ultrafast row-key rule restated as the oracle: a base
    /// with a fixed multiplier keys `<base>-ultrafast` at any time; a dated
    /// gpt-6.2 base keys `<base>-ultrafast-promo` before the cutoff and
    /// `<base>-ultrafast` from it, with no key when the row has no time; a
    /// base with no Ultrafast multiplier has no key.
    fn expected_ultrafast_row_model(base: &str, at: Option<DateTime<Utc>>) -> Option<String> {
        let base = CostUsagePricing::normalize_codex_model(base);
        match base.as_str() {
            "gpt-6-astra" | "gpt-6.1-sol" => Some(format!("{base}{ULTRAFAST_SUFFIX}")),
            "gpt-6.2-astra" | "gpt-6.2-sol" => {
                let suffix = if at?.timestamp() < ULTRAFAST_CUTOFF_UNIX {
                    ULTRAFAST_PROMO_SUFFIX
                } else {
                    ULTRAFAST_SUFFIX
                };
                Some(format!("{base}{suffix}"))
            }
            _ => None,
        }
    }

    // B045 (0.85.0): per-request long-context tiering.

    /// One Codex usage request's token triple: inclusive input size (cache
    /// reads are a subset of it), cached input and output.
    #[derive(Debug, Clone, Copy)]
    struct TokenRequest {
        input: u64,
        cached: u64,
        output: u64,
    }

    /// Bundled Codex models: the long-context tier makes per-request and
    /// per-day pricing diverge, while the no-tier entries act as controls.
    fn bundled_codex_model() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            1 => Just("gpt-5.4"),
            1 => Just("gpt-5.5"),
            1 => Just("gpt-5.6-sol"),
            1 => Just("gpt-5.6-terra"),
            1 => Just("gpt-5.6-luna"),
            1 => Just("gpt-5.6-cyber"),
            1 => Just("gpt-6-astra"),
            1 => Just("gpt-6.1-sol"),
            1 => Just("gpt-6.1-terra"),
            1 => Just("gpt-6.2-astra"),
            1 => Just("gpt-6.2-sol"),
            1 => Just("gpt-6.3-astra"),
            1 => Just("gpt-6-luna"),
            1 => Just("gpt-5.2"),
            1 => Just("gpt-5.4-mini"),
        ]
    }

    /// Bundled Codex models that publish a whole-request long-context tier,
    /// so short-context and long-context rates strictly differ.
    fn long_tier_codex_model() -> impl Strategy<Value = &'static str> {
        prop_oneof![
            1 => Just("gpt-5.4"),
            1 => Just("gpt-5.5"),
            1 => Just("gpt-5.6-sol"),
            1 => Just("gpt-5.6-terra"),
            1 => Just("gpt-5.6-luna"),
            1 => Just("gpt-6-astra"),
            1 => Just("gpt-6.1-sol"),
            1 => Just("gpt-6.1-terra"),
            1 => Just("gpt-6.2-astra"),
            1 => Just("gpt-6.2-sol"),
            1 => Just("gpt-6.3-astra"),
            1 => Just("gpt-6-luna"),
        ]
    }

    /// Request input sizes spread across the 272K whole-request threshold,
    /// including both exact boundary values.
    fn request_input() -> impl Strategy<Value = u64> {
        prop_oneof![
            2 => 0u64..=50_000,
            2 => 100_000u64..CODEX_LONG_CONTEXT_THRESHOLD,
            2 => CODEX_LONG_CONTEXT_THRESHOLD + 1..=400_000,
            2 => 400_000u64..=1_500_000,
            1 => Just(CODEX_LONG_CONTEXT_THRESHOLD),
            1 => Just(CODEX_LONG_CONTEXT_THRESHOLD + 1),
        ]
    }

    /// A request whose cached input never exceeds its inclusive input.
    fn token_request() -> impl Strategy<Value = TokenRequest> {
        request_input().prop_flat_map(|input| {
            (Just(input), 0u64..=input, 0u64..=100_000).prop_map(|(input, cached, output)| {
                TokenRequest {
                    input,
                    cached,
                    output,
                }
            })
        })
    }

    /// 0..=6 requests per generated day/model bucket.
    fn token_requests() -> impl Strategy<Value = Vec<TokenRequest>> {
        prop::collection::vec(token_request(), 0..=6)
    }

    /// Requests that each stay at or under the long-context threshold but
    /// whose day sum always passes it (2..=4 x >=140K input).
    fn short_request_list() -> impl Strategy<Value = Vec<TokenRequest>> {
        let request = (140_000u64..=CODEX_LONG_CONTEXT_THRESHOLD).prop_flat_map(|input| {
            (Just(input), 0u64..=input, 0u64..=50_000).prop_map(|(input, cached, output)| {
                TokenRequest {
                    input,
                    cached,
                    output,
                }
            })
        });
        prop::collection::vec(request, 2..=4)
    }

    /// A usage day as `Option<NaiveDate>`: `None` (current rates) or a day
    /// across the 2026 GPT-5.6 repricing cutoffs.
    fn pricing_day() -> impl Strategy<Value = Option<NaiveDate>> {
        prop_oneof![
            1 => Just(None),
            4 => (0i64..=1_100).prop_map(|days| {
                Some(
                    NaiveDate::from_ymd_opt(2025, 1, 1)
                        .expect("2025-01-01 is a valid date")
                        .checked_add_signed(chrono::Duration::days(days))
                        .expect("1_100 days after 2025-01-01 is a valid date"),
                )
            }),
        ]
    }

    /// Buckets `requests` into the `short`/`long` totals
    /// `codex_split_cost_usd` takes, and sums each request's own cost — the
    /// oracle for per-request tiering.
    fn split_oracle(
        model: &str,
        requests: &[TokenRequest],
        pricing_day: Option<NaiveDate>,
    ) -> ([u64; 3], [u64; 3], f64) {
        let mut short = [0u64; 3];
        let mut long = [0u64; 3];
        let mut expected = 0.0;
        for request in requests {
            expected += CostUsagePricing::codex_day_aggregate_cost_usd(
                model,
                request.input,
                request.cached,
                request.output,
                pricing_day,
            )
            .expect("a bundled Codex model is always priced");
            let target = if CostUsagePricing::codex_request_is_long_context(request.input) {
                &mut long
            } else {
                &mut short
            };
            target[0] = target[0].saturating_add(request.input);
            target[1] = target[1].saturating_add(request.cached);
            target[2] = target[2].saturating_add(request.output);
        }
        (short, long, expected)
    }

    /// A fork's long bucket holds net input, so it can total the long-context
    /// threshold or less even though every request was long. Pricing the
    /// bucket through a threshold anchor keeps the long-context rates for the
    /// whole net bucket; pricing is linear above the threshold, so subtracting
    /// the anchor's own cost leaves exactly the net bucket's long-context cost.
    #[test]
    fn a_long_bucket_below_the_threshold_keeps_long_rates() {
        let day = NaiveDate::from_ymd_opt(2026, 9, 8).expect("2026-09-08 is a valid date");
        for model in ["gpt-6-astra", "gpt-6-astra-priority"] {
            let agg = |input, cached, output| {
                CostUsagePricing::codex_day_aggregate_cost_usd(
                    model,
                    input,
                    cached,
                    output,
                    Some(day),
                )
                .expect("a bundled Codex model is priced")
            };
            let actual = CostUsagePricing::codex_split_cost_usd(
                model,
                [0, 0, 0],
                [100, 40, 1000],
                Some(day),
            )
            .expect("a bundled Codex model split is priced");
            let expected = agg(300_000, 40, 1000) - agg(299_900, 0, 0);
            assert!(
                (actual - expected).abs() < 1e-9,
                "{model} long [100,40,1000]: expected {expected}, got {actual}"
            );
            let actual =
                CostUsagePricing::codex_split_cost_usd(model, [0, 0, 0], [0, 0, 1000], Some(day))
                    .expect("a bundled Codex model split is priced");
            let expected = agg(300_000, 0, 1000) - agg(300_000, 0, 0);
            assert!(
                (actual - expected).abs() < 1e-9,
                "{model} long [0,0,1000]: expected {expected}, got {actual}"
            );
        }
    }

    proptest! {
        /// B041 (0.85.0): native Ultrafast turns are priced at the model's
        /// Ultrafast multiplier of its Standard rate — gpt-6-astra and
        /// gpt-6.1-sol are 6x at any time, gpt-6.2-astra and gpt-6.2-sol are
        /// 3x before 2027-03-01 00:00 US Pacific and 6x from it judged by
        /// each row's own time, and a gpt-6.2 row with no time or a model
        /// with no Ultrafast multiplier has none.
        #[test]
        fn ultrafast_multiplier_matches_the_dated_rule(
            (model, at) in (ultrafast_model(), ultrafast_row_time()),
        ) {
            let expected = expected_ultrafast_multiplier(&model, at);
            let actual = CostUsagePricing::codex_api_ultrafast_multiplier(&model, at);
            prop_assert!(
                actual == expected,
                "model {:?} at {:?}: multiplier {:?}, expected {:?}",
                model,
                at,
                actual,
                expected
            );
        }

        /// B041 (0.85.0): an Ultrafast usage row keys as
        /// `<model>-ultrafast`, or `<model>-ultrafast-promo` for a gpt-6.2
        /// row before the cutoff; a dated base with no row time and a base
        /// with no Ultrafast multiplier produce no key, so those rows stay
        /// grouped under `unknown` and unpriced.
        #[test]
        fn ultrafast_row_model_uses_the_dated_suffix(
            (base, at) in (ultrafast_model(), ultrafast_row_time()),
        ) {
            let expected = expected_ultrafast_row_model(&base, at);
            let actual = CostUsagePricing::codex_ultrafast_row_model(&base, at);
            prop_assert!(
                actual == expected,
                "base {:?} at {:?}: row model {:?}, expected {:?}",
                base,
                at,
                actual,
                expected
            );
        }

        /// B045 (0.85.0): Codex requests are priced at their own context
        /// tier — the split cost of a day/model bucket equals the sum of
        /// each request's cost, so short requests never pay the
        /// long-context rate just because the day's input sum passed 272K.
        #[test]
        fn split_cost_equals_the_sum_of_per_request_costs(
            (model, requests, pricing_day) in (
                bundled_codex_model(),
                token_requests(),
                pricing_day(),
            ),
        ) {
            let (short, long, expected) = split_oracle(model, &requests, pricing_day);
            let actual = CostUsagePricing::codex_split_cost_usd(model, short, long, pricing_day)
                .expect("a bundled Codex model split is priced");
            let tolerance = 1e-9 * expected.abs().max(1.0);
            prop_assert!(
                (actual - expected).abs() <= tolerance,
                "model {} day {:?} requests {:?}: \
                 split {} != per-request sum {}",
                model,
                pricing_day,
                requests,
                actual,
                expected
            );
        }

        /// B045 (0.85.0): the changelog case — requests that each stay at
        /// or under the 272K threshold keep short-context rates even when
        /// their day sum passes it, so two separate 200K-class requests
        /// cost less than the old whole-day long-context price.
        #[test]
        fn short_requests_keep_short_rates_past_the_day_threshold(
            (model, requests, pricing_day) in (
                long_tier_codex_model(),
                short_request_list(),
                pricing_day(),
            ),
        ) {
            let (short, long, expected) = split_oracle(model, &requests, pricing_day);
            prop_assert!(
                long == [0u64; 3],
                "every generated request is short, got long bucket {:?}",
                long
            );
            let actual = CostUsagePricing::codex_split_cost_usd(model, short, long, pricing_day)
                .expect("a bundled Codex model split is priced");
            let tolerance = 1e-9 * expected.abs().max(1.0);
            prop_assert!(
                (actual - expected).abs() <= tolerance,
                "model {} day {:?} requests {:?}: \
                 split {} != per-request sum {}",
                model,
                pricing_day,
                requests,
                actual,
                expected
            );
            let aggregate = CostUsagePricing::codex_day_aggregate_cost_usd(
                model,
                short[0],
                short[1],
                short[2],
                pricing_day,
            )
            .expect("a bundled Codex model day aggregate is priced");
            prop_assert!(
                actual < aggregate,
                "model {} day {:?}: short-only split {} \
                 should cost less than the long-context aggregate {}",
                model,
                pricing_day,
                actual,
                aggregate
            );
        }
    }
}
