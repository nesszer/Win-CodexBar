//! API list-price estimates for Muse local token history.
//!
//! Values are USD per million tokens. Muse API input already includes cache
//! reads; standard rates include cache writes in input, while an explicit
//! custom `cacheWrite` rate prices recorded writes separately.

use super::Event;
use crate::spend_contract::CustomPricing;

struct Rates {
    input: Option<f64>,
    output: Option<f64>,
    cache_read: Option<f64>,
    cache_write: Option<f64>,
}

pub(super) fn estimate(event: &Event, custom_pricing: &CustomPricing) -> Option<f64> {
    let model = event.model.trim().to_ascii_lowercase();
    let rates = custom_pricing
        .rates("muse", &model)
        .map(|rates| Rates {
            input: rates.input,
            output: rates.output,
            cache_read: rates.cache_read,
            cache_write: rates.cache_write,
        })
        .or_else(|| published_rates(&model, event.input_tokens))?;
    // Standard rates include writes in input; an explicit override may price them separately.
    let writes = if rates.cache_write.is_some() {
        event.cache_write_tokens
    } else {
        0
    };
    let after_writes = event.input_tokens.checked_sub(writes)?;
    if event.cache_read_tokens > after_writes {
        return None;
    }
    cost_usd(
        &rates,
        after_writes - event.cache_read_tokens,
        event.output_tokens,
        event.cache_read_tokens,
        writes,
    )
    .filter(|cost| cost.is_finite())
}

fn cost_usd(
    rates: &Rates,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
) -> Option<f64> {
    let mut total = 0.0;
    if input > 0 {
        total += input as f64 * rates.input? / 1_000_000.0;
    }
    if output > 0 {
        total += output as f64 * rates.output? / 1_000_000.0;
    }
    if cache_read > 0 {
        total += cache_read as f64 * rates.cache_read? / 1_000_000.0;
    }
    if cache_write > 0 {
        total += cache_write as f64 * rates.cache_write? / 1_000_000.0;
    }
    total.is_finite().then_some(total)
}

/// Standard list prices from Meta's published API rates, excluding temporary
/// promotions. Models without a published rate require a user-supplied override.
fn published_rates(model: &str, input_tokens: u64) -> Option<Rates> {
    let (input, output, cache_read) = match model {
        "muse-wonder-1.0" => (4.0, 20.0, 0.20),
        "muse-spark-1.1" | "muse-spark-1.2" | "muse-spark-1.3" => (1.25, 4.25, 0.15),
        "muse-spark-1.2-contributor" | "muse-spark-1.3-contributor" => (0.10, 0.20, 0.002),
        "muse-ember-1.1" => (0.07, 0.35, 0.002),
        "muse-ember-1.0" if input_tokens > 200_000 => (0.30, 1.50, 0.012),
        "muse-ember-1.0" => (0.10, 0.50, 0.004),
        _ => return None,
    };
    Some(Rates {
        input: Some(input),
        output: Some(output),
        cache_read: Some(cache_read),
        cache_write: None,
    })
}
