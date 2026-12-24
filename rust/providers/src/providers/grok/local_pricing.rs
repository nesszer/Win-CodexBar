//! Public xAI list prices and custom-pricing overrides for Grok local history.
//!
//! Rates are USD per million tokens; the calculator works in per-token units.

use serde_json::{Map, Value};

use crate::spend_contract::CustomPricing;

use super::local_sessions::{counter, model_tokens, model_usage_rows};

const PER_MILLION: f64 = 1_000_000.0;
/// The shared calculator's threshold is exclusive; xAI's 200K tier is inclusive.
const LONG_CONTEXT_THRESHOLD: u64 = 199_999;

struct ListRates {
    input: f64,
    output: f64,
    cache_read: f64,
    input_above: f64,
    output_above: f64,
    cache_read_above: f64,
}

fn list_rates(model: &str) -> Option<ListRates> {
    let cached = match model {
        "grok-4.5" => 0.30,
        "grok-4.6" | "grok-4.7" => 0.50,
        _ => return None,
    };
    Some(ListRates {
        input: 2.0 / PER_MILLION,
        output: 6.0 / PER_MILLION,
        cache_read: cached / PER_MILLION,
        input_above: 4.0 / PER_MILLION,
        output_above: 12.0 / PER_MILLION,
        cache_read_above: cached * 2.0 / PER_MILLION,
    })
}

pub(super) fn estimate(
    record: &Value,
    models: &[String],
    total_tokens: u64,
    pricing: &CustomPricing,
) -> Option<f64> {
    let turn = record.as_object()?;
    if let Some(rows) = turn.get("modelUsage") {
        let usage = rows.as_object()?;
        if !usage.is_empty() && usage.len() != models.len() {
            return None;
        }
    }
    if models.len() == 1
        && let Some(cost) = estimate_model(&models[0], turn, total_tokens, pricing)
    {
        return Some(cost);
    }
    let usage = model_usage_rows(record)?;
    if usage.is_empty() {
        return None;
    }
    let mut remaining = total_tokens;
    let mut cost = 0.0;
    for (model, counters) in usage {
        let mut row = counters.as_object()?.clone();
        if usage.len() == 1
            && !row.contains_key("modelCalls")
            && let Some(calls) = turn.get("modelCalls")
        {
            row.insert("modelCalls".to_string(), calls.clone());
        }
        let tokens = model_tokens(&row)?;
        if tokens > remaining {
            return None;
        }
        let amount = estimate_model(model, &row, tokens, pricing)?;
        remaining -= tokens;
        cost += amount;
    }
    (remaining == 0 && cost.is_finite()).then_some(cost)
}

fn estimate_model(
    model: &str,
    usage: &Map<String, Value>,
    tokens: u64,
    pricing: &CustomPricing,
) -> Option<f64> {
    let input = counter(usage.get("inputTokens")?)?;
    if input > tokens {
        return None;
    }
    let output = counter(usage.get("outputTokens")?)?;
    if output != tokens - input {
        return None;
    }
    let cached = counter(usage.get("cachedReadTokens")?)?;
    if cached > input {
        return None;
    }
    let written = match usage.get("cacheCreationTokens") {
        None => 0,
        Some(value) => counter(value)?,
    };
    if written > input - cached {
        return None;
    }
    let name = model.strip_suffix("-build").unwrap_or(model);
    // Cached reads and writes are part of input. Reasoning is already in output.
    // Provider-specific by design: Grok CLI build aliases share xAI API prices.
    let custom = pricing
        .rates("grok", model)
        .or_else(|| pricing.rates("xai", name));
    if let Some(rates) = custom {
        return rates
            .lane_cost(input - cached - written, output, cached, written)
            .filter(|cost| cost.is_finite());
    }
    // A large aggregate cannot establish the context tier of its individual calls.
    if written != 0 {
        return None;
    }
    let rates = list_rates(name)?;
    if input > LONG_CONTEXT_THRESHOLD && usage.get("modelCalls").and_then(counter) != Some(1) {
        return None;
    }
    Some(codex_cost(&rates, input, cached, output))
}

/// `CostUsagePricing.codexCostUSD` for a prompt total whose cached reads are a subset.
fn codex_cost(rates: &ListRates, input: u64, cached_input: u64, output: u64) -> f64 {
    let cached = cached_input.min(input);
    let non_cached = input - cached;
    let long_context = input > LONG_CONTEXT_THRESHOLD;
    let input_rate = if long_context {
        rates.input_above
    } else {
        rates.input
    };
    let cached_rate = if long_context {
        rates.cache_read_above
    } else {
        rates.cache_read
    };
    let output_rate = if long_context {
        rates.output_above
    } else {
        rates.output
    };
    non_cached as f64 * input_rate + cached as f64 * cached_rate + output as f64 * output_rate
}
