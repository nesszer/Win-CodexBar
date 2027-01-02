//! Rewrites DeepSeek's usage wire shape into the shape the typed structs in
//! `mod.rs` read. The wire sends `{model, usage: [{type, amount}]}` entries,
//! a day's rows under `data`, and monthly cost as an array of currency blocks.
//! Rewrites work on `serde_json::Value` in place, so the typed structs never
//! see the raw shape.

use serde_json::{Map, Value};

/// Categories that count as spend in a monthly cost block. REQUEST rows are
/// call counts, not money, so they never make a block populated.
const SPEND_CATEGORIES: [&str; 3] = [
    "PROMPT_CACHE_HIT_TOKEN",
    "PROMPT_CACHE_MISS_TOKEN",
    "RESPONSE_TOKEN",
];

/// Rewrites `data.biz_data` of an amount envelope in place. An empty array
/// becomes an empty object; an object has its `total` and `days` flattened.
pub(super) fn rewrite_amount_envelope(envelope: &mut Value) {
    let Some(biz) = biz_data_mut(envelope) else {
        return;
    };
    if biz.as_array().is_some_and(Vec::is_empty) {
        *biz = Value::Object(Map::new());
        return;
    }
    rewrite_totals_and_days(biz, "amount");
}

/// Rewrites `data.biz_data` of a cost envelope in place. The wire sends an
/// array of currency blocks; one block is chosen and becomes the object the
/// typed struct reads. An empty array becomes an empty object. A non-array
/// value passes through unchanged. Returns the other blocks that have spend,
/// rewritten the same way.
pub(super) fn rewrite_cost_envelope(envelope: &mut Value) -> Vec<Value> {
    let Some(biz) = biz_data_mut(envelope) else {
        return Vec::new();
    };
    let Some(blocks) = biz.as_array() else {
        return Vec::new();
    };
    let chosen = select_cost_block(blocks);
    let mut others: Vec<Value> = blocks
        .iter()
        .filter(|block| chosen.is_some_and(|chosen| !std::ptr::eq(*block, chosen)))
        .filter(|block| block_has_spend(block))
        .cloned()
        .collect();
    for block in &mut others {
        rewrite_totals_and_days(block, "cost");
    }
    let mut block = chosen.cloned().unwrap_or_else(|| Value::Object(Map::new()));
    rewrite_totals_and_days(&mut block, "cost");
    *biz = block;
    others
}

fn biz_data_mut(envelope: &mut Value) -> Option<&mut Value> {
    envelope.get_mut("data")?.get_mut("biz_data")
}

/// Prefers a populated USD block, then any populated block, then a USD block,
/// then the first block. A single block is taken as it is.
fn select_cost_block(blocks: &[Value]) -> Option<&Value> {
    if blocks.len() <= 1 {
        return blocks.first();
    }
    let populated: Vec<&Value> = blocks
        .iter()
        .filter(|block| block_has_spend(block))
        .collect();
    populated
        .iter()
        .copied()
        .find(|block| currency_is_usd(block))
        .or_else(|| populated.first().copied())
        .or_else(|| blocks.iter().find(|block| currency_is_usd(block)))
        .or_else(|| blocks.first())
}

fn currency_is_usd(block: &Value) -> bool {
    block.get("currency").and_then(Value::as_str) == Some("USD")
}

fn block_has_spend(block: &Value) -> bool {
    let mut entries: Vec<&Value> = Vec::new();
    if let Some(total) = block.get("total").and_then(Value::as_array) {
        entries.extend(total.iter());
    }
    if let Some(days) = block.get("days").and_then(Value::as_array) {
        for day in days {
            if let Some(rows) = day
                .get("data")
                .or_else(|| day.get("models"))
                .and_then(Value::as_array)
            {
                entries.extend(rows.iter());
            }
        }
    }
    entries.into_iter().any(entry_has_spend)
}

/// True when one entry (nested `usage` form or flat form) has a spend
/// category with a finite, non-zero amount.
fn entry_has_spend(entry: &Value) -> bool {
    let usages: Vec<&Value> = match entry.get("usage").and_then(Value::as_array) {
        Some(usages) => usages.iter().collect(),
        None => vec![entry],
    };
    usages.into_iter().any(|usage| {
        let category = usage
            .get("type")
            .or_else(|| usage.get("category"))
            .and_then(Value::as_str);
        let amount = usage
            .get("amount")
            .or_else(|| usage.get("cost"))
            .and_then(number);
        category.is_some_and(|category| SPEND_CATEGORIES.contains(&category))
            && amount.is_some_and(|amount| amount.is_finite() && amount != 0.0)
    })
}

fn number(value: &Value) -> Option<f64> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.replace(',', "").parse::<f64>().ok(),
        _ => None,
    }
}

/// Flattens `total` and each day's rows. `target_key` is the field the
/// amount is written to: `amount` for the amount envelope, `cost` for cost.
fn rewrite_totals_and_days(block: &mut Value, target_key: &str) {
    let Some(object) = block.as_object_mut() else {
        return;
    };
    if let Some(total) = object.get_mut("total") {
        let rewritten = flatten_entries(total, target_key);
        *total = rewritten;
    }
    if let Some(days) = object.get_mut("days").and_then(Value::as_array_mut) {
        for day in days.iter_mut() {
            let Some(day) = day.as_object_mut() else {
                continue;
            };
            if let Some(data) = day.remove("data") {
                day.insert("models".to_string(), flatten_entries(&data, target_key));
            } else if let Some(models) = day.get_mut("models") {
                let rewritten = flatten_entries(models, target_key);
                *models = rewritten;
            }
        }
    }
}

/// Turns each `{model, usage: [{type, amount}]}` entry into one flat item per
/// usage row, `{model, category, <target_key>}`. Flat entries pass through.
fn flatten_entries(entries: &Value, target_key: &str) -> Value {
    let Some(entries) = entries.as_array() else {
        return entries.clone();
    };
    let mut out = Vec::new();
    for entry in entries {
        match entry.get("usage").and_then(Value::as_array) {
            Some(usages) => {
                let model = string_or_empty(entry.get("model"));
                for usage in usages {
                    let mut item = Map::new();
                    item.insert("model".to_string(), model.clone());
                    item.insert("category".to_string(), string_or_empty(usage.get("type")));
                    if let Some(amount) = usage.get("amount").filter(|value| !value.is_null()) {
                        item.insert(target_key.to_string(), amount.clone());
                    }
                    out.push(Value::Object(item));
                }
            }
            None => out.push(entry.clone()),
        }
    }
    Value::Array(out)
}

fn string_or_empty(value: Option<&Value>) -> Value {
    match value {
        Some(Value::String(text)) => Value::String(text.clone()),
        _ => Value::String(String::new()),
    }
}
