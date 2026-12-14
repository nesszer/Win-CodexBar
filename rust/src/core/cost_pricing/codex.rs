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
    /// whole-request long-context rates. Fast keys multiply the short part by the
    /// Fast multiplier and price the long part through the Fast lane. `None` when
    /// the model has no rate or no Fast lane.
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
            total +=
                Self::codex_day_aggregate_cost_usd(model, long[0], long[1], long[2], pricing_date)?;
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
    pub(crate) fn models_dev_cost_usd(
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
