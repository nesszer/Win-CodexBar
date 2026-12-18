//! Cursor list-price fallbacks for usage events that omit `totalCents` (upstream #5240).
//!
//! Grok models first try the models.dev `xai` catalog row (see `xai_catalog_pricing`). The
//! bundled rows below cover exact model IDs only, with no aliases. Rates are USD per million
//! tokens from xAI's and Cursor's public price lists. Neither list publishes a cache-write rate.

use crate::core::DynamicModelPricing;

const PER_MILLION: f64 = 1e-6;
/// xAI's long-context tier starts at exactly 200,000 prompt tokens, inclusive. The shared
/// calculator switches tiers only when the prompt is above the threshold, so the stored
/// threshold is one token lower.
const XAI_LONG_CONTEXT_START: u64 = 200_000;
const XAI_INCLUSIVE_THRESHOLD: u64 = XAI_LONG_CONTEXT_START - 1;

/// The models.dev `xai` row for a Grok model, with xAI's inclusive 200K boundary applied.
pub(super) fn xai_catalog_pricing(model: &str) -> Option<DynamicModelPricing> {
    let mut pricing = crate::core::lookup("xai", model)?;
    if pricing.threshold_tokens == Some(XAI_LONG_CONTEXT_START) {
        pricing.threshold_tokens = Some(XAI_INCLUSIVE_THRESHOLD);
    }
    Some(pricing)
}

/// Bundled list price for an exact Grok or Composer model ID.
pub(super) fn bundled_pricing(model: &str) -> Option<DynamicModelPricing> {
    Some(match model {
        "grok-4.5" => grok(2.0, 0.3, 6.0, (4.0, 0.6, 12.0)),
        "grok-4.6" | "grok-4.7" => grok(2.0, 0.5, 6.0, (4.0, 1.0, 12.0)),
        "composer-2.5" => flat(0.5, 0.2, 2.5),
        "composer-2.5-fast" => flat(3.0, 0.5, 15.0),
        _ => return None,
    })
}

/// Input, cache-read and output rates per million tokens, with no long-context tier.
fn flat(input: f64, cache_read: f64, output: f64) -> DynamicModelPricing {
    pricing(input, cache_read, output, None)
}

/// Grok rates with the xAI long-context tier as (input, cache-read, output) per million tokens.
fn grok(input: f64, cache_read: f64, output: f64, long: (f64, f64, f64)) -> DynamicModelPricing {
    pricing(input, cache_read, output, Some(long))
}

fn pricing(
    input: f64,
    cache_read: f64,
    output: f64,
    long: Option<(f64, f64, f64)>,
) -> DynamicModelPricing {
    DynamicModelPricing {
        input_cost_per_token: input * PER_MILLION,
        output_cost_per_token: output * PER_MILLION,
        cache_read_input_cost_per_token: Some(cache_read * PER_MILLION),
        cache_write_input_cost_per_token: None,
        threshold_tokens: long.map(|_| XAI_INCLUSIVE_THRESHOLD),
        input_cost_per_token_above_threshold: long.map(|(input, _, _)| input * PER_MILLION),
        output_cost_per_token_above_threshold: long.map(|(_, _, output)| output * PER_MILLION),
        cache_read_input_cost_per_token_above_threshold: long
            .map(|(_, cache_read, _)| cache_read * PER_MILLION),
        cache_write_input_cost_per_token_above_threshold: None,
    }
}
