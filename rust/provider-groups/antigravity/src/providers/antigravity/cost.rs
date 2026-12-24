use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet};
use std::future::Future;

use chrono::{DateTime, Utc};

use crate::core::CostUsagePricing;
use crate::spend_contract::{CustomPricing, LocalCostEstimate};

/// Antigravity records routing variants of a vendor model that bill at the base model's public
/// price. The alias stays provider-local so shared Claude pricing keeps unknown variants unpriced.
const ROUTING_VARIANT_SUFFIXES: [&str; 3] = ["-tiered", "-low", "-thinking"];

/// Effort levels Antigravity appends to Claude model names.
const CLAUDE_EFFORT_SUFFIXES: [&str; 3] = ["-low", "-medium", "-high"];

/// Gemini 3.1 Pro is catalogued only as `gemini-3.1-pro-preview`. Antigravity records it under
/// product aliases and effort tiers that name no catalogued model (upstream 0.70.0 #4094;
/// ccusage's Antigravity adapter maps the same IDs). Safety-routed Gemini 3.7 Flash turns record
/// the same model enum ID as ordinary `gemini-3.7-flash` turns (upstream 0.71.0 #4124). Keys
/// match case-insensitively.
const PRICING_MODEL_ALIASES: [(&str, &str); 6] = [
    ("gemini-pro-default", "gemini-3.1-pro-preview"),
    ("gemini-pro-agent", "gemini-3.1-pro-preview"),
    ("gemini-3.1-pro", "gemini-3.1-pro-preview"),
    ("gemini-3.1-pro-high", "gemini-3.1-pro-preview"),
    ("gemini-3.1-pro-low", "gemini-3.1-pro-preview"),
    ("gemini-3.7-flash-safety-le", "gemini-3.7-flash"),
];

/// `gemini-4-helium` is the ID Antigravity records for standard Gemini Helium turns, while
/// Google's Models API and models.dev catalog list it as `gemini-helium`
/// (see `anomalyco/models.dev#17160`). Only the exact recorded name is mapped so suffixed
/// variants remain unpriced.
///
/// `gpt-oss-120b` is an open-weight model, so no first-party vendor lists a price for it.
/// Google serves it inside Antigravity, so the Google Vertex list price applies. Antigravity
/// records it as `gpt-oss-120b-medium`, which the shared Claude pricing never routes to Vertex.
/// Only the exact recorded name is mapped, so other effort tiers stay unpriced.
const EXPLICIT_CATALOG_ENTRIES: [(&str, &str, &str); 2] = [
    ("gemini-4-helium", "google", "gemini-helium"),
    (
        "gpt-oss-120b-medium",
        "google-vertex",
        "openai/gpt-oss-120b-maas",
    ),
];

fn explicit_catalog_entry(model: &str) -> Option<(&'static str, &'static str)> {
    let model = model.trim();
    EXPLICIT_CATALOG_ENTRIES
        .iter()
        .copied()
        .find(|(name, _, _)| name.eq_ignore_ascii_case(model))
        .map(|(_, provider_id, model_id)| (provider_id, model_id))
}

/// models.dev entries worth refreshing for unpriced history, grouped by
/// models.dev provider: each unpriced model and, for a routing variant or a
/// product alias, its pricing base model, routed the way a rescan prices them
/// (Gemini models through `google`, Claude models through `anthropic`, GPT
/// models through `openai`).
fn refresh_targets(estimate: &LocalCostEstimate) -> BTreeMap<&'static str, HashSet<String>> {
    let mut targets = BTreeMap::<&'static str, HashSet<String>>::new();
    for model in &estimate.unpriced_models {
        for name in [
            Some(Cow::Borrowed(model.as_str())),
            pricing_base_model(model),
        ]
        .into_iter()
        .flatten()
        {
            for (provider, model_id) in CostUsagePricing::claude_models_dev_pricing_targets(&name) {
                targets.entry(provider).or_default().insert(model_id);
            }
        }
        if let Some((provider, model_id)) = explicit_catalog_entry(model) {
            targets
                .entry(provider)
                .or_default()
                .insert(model_id.to_string());
        }
    }
    targets
}

/// One bounded models.dev refresh for the unpriced models of a scan, or None
/// when nothing recorded lacks a price: empty or fully priced history never
/// downloads. The refresh resolves to true when a rescan can now price at
/// least one of those models.
pub(super) fn unpriced_model_pricing_refresh(
    estimate: &LocalCostEstimate,
) -> Option<impl Future<Output = bool> + Send + use<>> {
    let targets = refresh_targets(estimate);
    (!targets.is_empty()).then(|| refresh_pricing_targets(targets))
}

async fn refresh_pricing_targets(targets: BTreeMap<&'static str, HashSet<String>>) -> bool {
    for (provider, model_ids) in &targets {
        if crate::core::refresh_unknown_models_if_needed(provider, model_ids).await {
            return true;
        }
    }
    // An earlier provider group may refresh the shared catalog without
    // resolving its own models while a later group's models became priced.
    let snapshot = crate::core::pricing_snapshot();
    targets.iter().any(|(provider, model_ids)| {
        model_ids
            .iter()
            .any(|model_id| snapshot.lookup(provider, model_id).is_some())
    })
}

/// Exact \`custom-pricing.json\` overrides for Antigravity local history (upstream #5277). A bare or
/// \`antigravity/<model>\` key that matches the recorded model prices every consumed token lane from
/// the override and never falls through to the catalog or built-in prices, so a matching override
/// with a missing rate stays unpriced.
pub(super) fn estimate_cost_usd_with_overlay(
    custom: &CustomPricing,
    pricing_date: DateTime<Utc>,
    model: Option<&str>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
) -> Option<f64> {
    // Upstream normalizes an empty model to "unknown" before pricing, so a bare
    // "unknown" override prices those rows too. Only the overlay lookup uses it.
    let overlay_model = model
        .map(str::trim)
        .filter(|model| !model.is_empty())
        .unwrap_or("unknown");
    match custom.overlay_rates("antigravity", overlay_model) {
        Some(rates) => rates.lane_cost(input, output, cache_read, cache_write),
        None => estimate_cost_usd(pricing_date, model, input, cache_read, cache_write, output),
    }
}

pub(super) fn estimate_cost_usd(
    pricing_date: DateTime<Utc>,
    model: Option<&str>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
) -> Option<f64> {
    estimate_cost_usd_with(
        model,
        input,
        cache_read,
        cache_write,
        output,
        |model, provider_id, input, cache_read, cache_write, output| match provider_id {
            Some(provider_id) => explicit_catalog_cost_usd(
                provider_id,
                model,
                input,
                cache_read,
                cache_write,
                output,
            ),
            None => CostUsagePricing::claude_cost_usd_at_date(
                model,
                Some(pricing_date),
                input,
                cache_read,
                cache_write,
                output,
            ),
        },
    )
}

fn explicit_catalog_cost_usd(
    provider_id: &str,
    model_id: &str,
    input: i32,
    cache_read: i32,
    cache_write: i32,
    output: i32,
) -> Option<f64> {
    let pricing = crate::core::lookup(provider_id, model_id)?;
    let count = |tokens: i32| u64::try_from(tokens).unwrap_or(0);
    Some(
        CostUsagePricing::claude_models_dev_cost_usd_with_one_hour_writes(
            pricing,
            count(input),
            count(cache_read),
            count(cache_write),
            0,
            count(output),
        ),
    )
}

/// Prices the exact recorded model first, so an explicitly catalogued variant keeps its own
/// price, then the pricing base model of a known routing variant or product alias, then an
/// explicit catalog entry for a model no first-party vendor prices. The recorded model name
/// itself is never rewritten; only the price lookup resolves.
fn estimate_cost_usd_with(
    model: Option<&str>,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    price: impl Fn(&str, Option<&str>, i32, i32, i32, i32) -> Option<f64>,
) -> Option<f64> {
    let model = model.map(str::trim).filter(|value| !value.is_empty())?;
    let input = i32::try_from(input).ok()?;
    let cache_read = i32::try_from(cache_read).ok()?;
    let cache_write = i32::try_from(cache_write).ok()?;
    let output = i32::try_from(output).ok()?;
    let resolve = |candidate: &str, provider_id: Option<&str>| {
        price(
            candidate,
            provider_id,
            input,
            cache_read,
            cache_write,
            output,
        )
        .filter(|cost| cost.is_finite() && *cost >= 0.0)
    };
    resolve(model, None)
        .or_else(|| pricing_base_model(model).and_then(|base| resolve(&base, None)))
        .or_else(|| {
            explicit_catalog_entry(model)
                .and_then(|(provider_id, model_id)| resolve(model_id, Some(provider_id)))
        })
}

/// Pricing base for a recorded model: a product alias's catalogued model, or the base of a
/// routing variant (itself resolved through the alias table, so `gemini-3.1-pro-thinking`
/// prices as `gemini-3.1-pro-preview`). Matches case-insensitively. A Claude base is lowercase,
/// like its catalog key; any other non-alias base keeps the recorded spelling.
fn pricing_base_model(model: &str) -> Option<Cow<'_, str>> {
    if let Some(alias) = pricing_model_alias(model) {
        return Some(Cow::Borrowed(alias));
    }
    let base = strip_suffix_ignore_case(model, &ROUTING_VARIANT_SUFFIXES);
    if model.to_ascii_lowercase().starts_with("claude-") {
        // Claude effort levels change how many tokens a request uses, not what each one costs.
        // They can sit in front of a routing suffix (`claude-sonnet-5-5-medium-thinking`).
        let base = base.unwrap_or(model);
        let base = strip_suffix_ignore_case(base, &CLAUDE_EFFORT_SUFFIXES).unwrap_or(base);
        let base = base.to_ascii_lowercase();
        return (base != model).then_some(Cow::Owned(base));
    }
    let base = base?;
    Some(Cow::Borrowed(pricing_model_alias(base).unwrap_or(base)))
}

/// `model` without the first of `suffixes` it ends with, or `None` when none matches or nothing
/// would be left.
fn strip_suffix_ignore_case<'a>(model: &'a str, suffixes: &[&str]) -> Option<&'a str> {
    let lowered = model.to_ascii_lowercase();
    let suffix = suffixes.iter().find(|suffix| lowered.ends_with(*suffix))?;
    model
        .get(..model.len() - suffix.len())
        .filter(|base| !base.is_empty())
}

fn pricing_model_alias(model: &str) -> Option<&'static str> {
    PRICING_MODEL_ALIASES
        .iter()
        .find(|(alias, _)| alias.eq_ignore_ascii_case(model))
        .map(|(_, catalogued)| *catalogued)
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::{
        estimate_cost_usd, estimate_cost_usd_with_overlay, pricing_base_model, refresh_targets,
        unpriced_model_pricing_refresh,
    };
    use crate::spend_contract::{CustomPricing, LocalCostEstimate};
    use chrono::{DateTime, TimeZone, Utc};

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap()
    }

    #[test]
    fn exact_custom_override_prices_before_catalog_and_stays_unpriced_when_partial() {
        let overlay = CustomPricing::parse(
            br#"{"antigravity/fixture-custom":{"input":2,"output":3,"cacheRead":5,"cacheWrite":7},"antigravity/claude-sonnet-4-6":{"input":1}}"#,
        );
        let priced =
            estimate_cost_usd_with_overlay(&overlay, at(), Some("fixture-custom"), 100, 50, 10, 30)
                .expect("the overlay prices the recorded model");
        assert!((priced - 0.00061).abs() < 1e-12);
        assert_eq!(
            estimate_cost_usd_with_overlay(
                &CustomPricing::default(),
                at(),
                Some("fixture-custom"),
                100,
                50,
                10,
                30,
            ),
            None
        );
        // A matching partial override does not borrow the catalog rate for cache reads.
        assert_eq!(
            estimate_cost_usd_with_overlay(
                &overlay,
                at(),
                Some("claude-sonnet-4-6"),
                100,
                50,
                0,
                37
            ),
            None
        );
        assert!(estimate_cost_usd(at(), Some("claude-sonnet-4-6"), 100, 50, 0, 37).is_some());
    }

    #[test]
    fn overlay_lookup_prefers_bare_key_and_ignores_other_providers_and_variants() {
        let overlay = CustomPricing::parse(
            br#"{"fixture-shared":{"input":2,"output":3},"antigravity/fixture-shared":{"input":9,"output":9},"google/fixture-other":{"input":4,"output":4},"claude-sonnet-4-6":{"input":1}}"#,
        );
        // Bare key wins over antigravity/<model>: 100 * 2 + 10 * 3 = 230 per million.
        let bare =
            estimate_cost_usd_with_overlay(&overlay, at(), Some("fixture-shared"), 100, 0, 0, 10)
                .expect("the bare override prices the model");
        assert!((bare - 0.00023).abs() < 1e-12);
        // A google/<model> key is not an Antigravity override and the model has no catalog price.
        assert_eq!(
            estimate_cost_usd_with_overlay(&overlay, at(), Some("fixture-other"), 100, 0, 0, 10),
            None
        );
        // A base-model override does not price a routing variant, which keeps its catalog price.
        let variant = estimate_cost_usd_with_overlay(
            &overlay,
            at(),
            Some("claude-sonnet-4-6-thinking"),
            100,
            50,
            0,
            37,
        );
        assert!(variant.is_some());
        assert_eq!(
            variant,
            estimate_cost_usd(at(), Some("claude-sonnet-4-6-thinking"), 100, 50, 0, 37)
        );
    }

    #[test]
    fn bare_unknown_override_prices_missing_or_blank_models_like_upstream() {
        let overlay = CustomPricing::parse(br#"{"unknown":{"input":2,"output":3}}"#);
        for model in [None, Some(""), Some("  ")] {
            let priced = estimate_cost_usd_with_overlay(&overlay, at(), model, 100, 0, 0, 10)
                .expect("the normalized unknown model takes the bare override");
            assert!((priced - 0.00023).abs() < 1e-12);
        }
        assert_eq!(
            estimate_cost_usd_with_overlay(&CustomPricing::default(), at(), None, 100, 0, 0, 10),
            None
        );
    }

    fn ids(values: &[&str]) -> HashSet<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn refresh_targets_route_unpriced_models_and_their_routing_base_by_vendor() {
        let mut estimate = LocalCostEstimate::default();
        estimate.record_list_price(Some("claude-future-9-thinking"), None);
        estimate.record_list_price(Some("claude-future-9-thinking"), None);
        estimate.record_list_price(Some("gemini-future-pro-low"), None);
        estimate.record_list_price(Some("gpt-future"), None);
        estimate.record_list_price(None, None);
        let targets = refresh_targets(&estimate);
        assert_eq!(
            targets.keys().copied().collect::<Vec<_>>(),
            ["anthropic", "google", "openai"]
        );
        assert_eq!(
            targets["anthropic"],
            ids(&["claude-future-9-thinking", "claude-future-9"])
        );
        assert_eq!(
            targets["google"],
            ids(&["gemini-future-pro-low", "gemini-future-pro"])
        );
        assert_eq!(targets["openai"], ids(&["gpt-future"]));
        assert!(refresh_targets(&LocalCostEstimate::default()).is_empty());
    }

    #[test]
    fn pricing_refresh_is_offered_only_for_named_unpriced_models() {
        assert!(unpriced_model_pricing_refresh(&LocalCostEstimate::default()).is_none());

        let mut priced = LocalCostEstimate::default();
        priced.record_list_price(Some("claude-sonnet-4-6"), Some(0.25));
        assert!(unpriced_model_pricing_refresh(&priced).is_none());

        let mut unnamed = priced.clone();
        unnamed.record_list_price(None, None);
        assert_eq!(unnamed.coverage.unpriced, 1);
        assert!(unpriced_model_pricing_refresh(&unnamed).is_none());

        let mut unpriced = priced;
        unpriced.record_list_price(Some("gemini-future-pro"), None);
        assert!(unpriced_model_pricing_refresh(&unpriced).is_some());
    }

    #[test]
    fn routing_suffixes_match_case_insensitively() {
        let direct = estimate_cost_usd(at(), Some("claude-sonnet-4-6"), 1_000, 200, 100, 500)
            .expect("known public price");
        for model in [
            "claude-sonnet-4-6-Thinking",
            "claude-sonnet-4-6-LOW",
            "claude-sonnet-4-6-Tiered",
        ] {
            assert_eq!(
                estimate_cost_usd(at(), Some(model), 1_000, 200, 100, 500),
                Some(direct),
                "{model}"
            );
        }
        assert_eq!(
            pricing_base_model("Claude-Sonnet-4-6-THINKING").as_deref(),
            Some("claude-sonnet-4-6")
        );
        assert_eq!(pricing_base_model("-thinking").as_deref(), None);
        assert_eq!(pricing_base_model("claude-sonnet-4-6").as_deref(), None);
    }

    #[test]
    fn unknown_or_oversized_pricing_inputs_fail_closed() {
        assert_eq!(estimate_cost_usd(at(), Some("unknown"), 1, 2, 3, 4), None);
        assert_eq!(
            estimate_cost_usd(at(), Some("unknown-thinking"), 1, 2, 3, 4),
            None
        );
        assert_eq!(estimate_cost_usd(at(), Some("  "), 1, 2, 3, 4), None);
        assert_eq!(estimate_cost_usd(at(), None, 1, 2, 3, 4), None);
        assert_eq!(
            estimate_cost_usd(
                at(),
                Some("claude-sonnet-4-6"),
                i32::MAX as u64 + 1,
                0,
                0,
                0
            ),
            None
        );
    }
    #[test]
    fn sonnet_4_6_long_context_is_priced_at_the_row_date() {
        // Upstream full-context standard pricing cutoff (2026-03-13T00:00:00Z).
        let before_cutoff = Utc.with_ymd_and_hms(2026, 3, 12, 23, 59, 59).unwrap();
        // 240k input + 1k output: $6/$22.5 per million before the cutoff, $3/$15 after.
        let tiered = estimate_cost_usd(
            before_cutoff,
            Some("claude-sonnet-4-6"),
            240_000,
            0,
            0,
            1_000,
        )
        .expect("dated Sonnet 4.6 price");
        let standard = estimate_cost_usd(at(), Some("claude-sonnet-4-6"), 240_000, 0, 0, 1_000)
            .expect("current Sonnet 4.6 price");
        assert!((tiered - 1.4625).abs() < 1e-9, "{tiered}");
        assert!((standard - 0.735).abs() < 1e-9, "{standard}");
    }
}

#[cfg(test)]
mod pricing_alias_tests {
    use std::collections::HashSet;

    use super::{estimate_cost_usd_with, pricing_base_model, refresh_targets};
    use crate::core::{CostUsagePricing, ModelsDevPricingSnapshot};
    use crate::spend_contract::LocalCostEstimate;

    /// Upstream AntigravityLocalReaderTests catalog: only the preview row is catalogued.
    const PREVIEW_CATALOG: &str = r#"{
        "google": {
            "id": "google",
            "name": "Google",
            "models": {
                "gemini-3.1-pro-preview": {
                    "id": "gemini-3.1-pro-preview",
                    "cost": {"input": 1, "output": 2, "cache_read": 0.2}
                }
            }
        }
    }"#;

    /// Prices through the same built-in-then-models.dev resolution as production, against an
    /// injected catalog instead of the per-user models.dev cache.
    fn snapshot_price(
        snapshot: &ModelsDevPricingSnapshot,
    ) -> impl Fn(&str, Option<&str>, i32, i32, i32, i32) -> Option<f64> + '_ {
        move |model, provider_id, input, cache_read, cache_write, output| {
            if let Some(provider_id) = provider_id {
                let pricing = snapshot.lookup(provider_id, model)?;
                let count = |tokens: i32| u64::try_from(tokens).unwrap_or(0);
                return Some(
                    CostUsagePricing::claude_models_dev_cost_usd_with_one_hour_writes(
                        pricing,
                        count(input),
                        count(cache_read),
                        count(cache_write),
                        0,
                        count(output),
                    ),
                );
            }
            let normalized = CostUsagePricing::normalize_claude_model(model);
            CostUsagePricing::resolve_claude_pricing(model, &normalized, Some(snapshot)).map(
                |resolution| {
                    CostUsagePricing::claude_cost_usd_from_resolution(
                        resolution,
                        input,
                        cache_read,
                        cache_write,
                        output,
                    )
                },
            )
        }
    }

    fn assert_close(actual: Option<f64>, expected: f64, model: &str) {
        let actual = actual.unwrap_or_else(|| panic!("{model} should be priced"));
        assert!(
            (actual - expected).abs() <= expected * 1e-12,
            "{model}: {actual} != {expected}"
        );
    }

    #[test]
    fn pricing_base_model_maps_gemini_pro_aliases_and_keeps_routing_bases() {
        // Upstream v0.70.0 AntigravityLocalReaderTests expectations.
        assert_eq!(
            pricing_base_model("gemini-3.8-flash-tiered").as_deref(),
            Some("gemini-3.8-flash")
        );
        assert_eq!(
            pricing_base_model("gemini-3.1-pro-low").as_deref(),
            Some("gemini-3.1-pro-preview")
        );
        assert_eq!(
            pricing_base_model("claude-opus-4-6-thinking").as_deref(),
            Some("claude-opus-4-6")
        );
        assert_eq!(pricing_base_model("gemini-3.8-flash").as_deref(), None);
        assert_eq!(pricing_base_model("-low").as_deref(), None);
        for alias in [
            "gemini-pro-default",
            "gemini-pro-agent",
            "gemini-3.1-pro",
            "gemini-3.1-pro-high",
            "gemini-3.1-pro-thinking",
        ] {
            assert_eq!(
                pricing_base_model(alias).as_deref(),
                Some("gemini-3.1-pro-preview"),
                "{alias}"
            );
        }
        assert_eq!(
            pricing_base_model("Gemini-Pro-Default").as_deref(),
            Some("gemini-3.1-pro-preview")
        );

        // An alias reached through a routing suffix resolves the same way, in any case.
        for variant in [
            "gemini-pro-agent-tiered",
            "GEMINI-3.1-PRO-HIGH-Thinking",
            "gemini-3.1-pro-low-low",
        ] {
            assert_eq!(
                pricing_base_model(variant).as_deref(),
                Some("gemini-3.1-pro-preview"),
                "{variant}"
            );
        }
        // Near misses stay unaliased: the catalogued row needs no base, other Pro names are
        // not inferred.
        assert_eq!(
            pricing_base_model("gemini-3.1-pro-preview").as_deref(),
            None
        );
        assert_eq!(pricing_base_model("gemini-pro").as_deref(), None);
        assert_eq!(pricing_base_model("gemini-3.1-pro-max").as_deref(), None);
        assert_eq!(
            pricing_base_model("gemini-3-pro-thinking").as_deref(),
            Some("gemini-3-pro")
        );
    }

    #[test]
    fn claude_effort_levels_resolve_to_their_base_model() {
        for base in [
            "claude-sonnet-5-5",
            "claude-opus-5-5",
            "claude-sonnet-5-6",
            "claude-opus-5-6",
        ] {
            for suffix in [
                "-low",
                "-medium",
                "-high",
                "-thinking",
                "-low-thinking",
                "-medium-thinking",
                "-high-thinking",
                "-high-tiered",
            ] {
                let model = format!("{base}{suffix}");
                let resolved = pricing_base_model(&model)
                    .unwrap_or_else(|| panic!("{model} should have a base model"));
                assert_eq!(resolved, base, "{model}");
            }
        }
        assert_eq!(
            pricing_base_model("Claude-Opus-5-6-Low").as_deref(),
            Some("claude-opus-5-6")
        );
        for model in [
            "gemini-fixture-a-tiered-high",
            "gemini-fixture-a-high",
            "gpt-oss-120b-high",
            "-medium",
        ] {
            assert_eq!(pricing_base_model(model).as_deref(), None, "{model}");
        }
    }

    #[test]
    fn gemini_pro_product_aliases_price_from_the_catalogued_preview_model() {
        let snapshot =
            ModelsDevPricingSnapshot::from_catalog_json_for_tests(PREVIEW_CATALOG).unwrap();
        let price = snapshot_price(&snapshot);
        // Input 111, cache read 50, output plus reasoning 37, priced at input 1, cache read 0.2
        // and output 2 USD per million tokens.
        let expected = 111e-6 + 50.0 * 0.2e-6 + 37.0 * 2e-6;

        for model in [
            "gemini-3.1-pro-preview",
            "gemini-pro-default",
            "Gemini-Pro-Default",
            "gemini-pro-agent",
            "gemini-3.1-pro",
            "gemini-3.1-pro-high",
            "gemini-3.1-pro-low",
            "gemini-3.1-pro-thinking",
            "gemini-pro-agent-tiered",
        ] {
            assert_close(
                estimate_cost_usd_with(Some(model), 111, 50, 0, 37, &price),
                expected,
                model,
            );
        }

        // Unknown models stay unpriced instead of borrowing the preview rate.
        for model in [
            "gemini-pro",
            "gemini-3.1-flash",
            "claude-fixture-9-thinking",
        ] {
            assert_eq!(
                estimate_cost_usd_with(Some(model), 111, 50, 0, 37, &price),
                None,
                "{model}"
            );
        }
    }

    #[test]
    fn safety_routed_gemini_flash_prices_from_gemini_3_7_flash() {
        // Upstream 0.71.0 #4124: safety-routed turns record the same model enum ID as ordinary
        // gemini-3.7-flash turns. Only pricing uses the alias; the recorded name stays.
        assert_eq!(
            pricing_base_model("gemini-3.7-flash-safety-le").as_deref(),
            Some("gemini-3.7-flash")
        );
        let snapshot = ModelsDevPricingSnapshot::from_catalog_json_for_tests(
            r#"{
                "google": {
                    "id": "google",
                    "models": {
                        "gemini-3.7-flash": {
                            "id": "gemini-3.7-flash",
                            "cost": {"input": 0.5, "output": 3, "cache_read": 0.05}
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let price = snapshot_price(&snapshot);
        assert_close(
            estimate_cost_usd_with(Some("gemini-3.7-flash-safety-le"), 100, 50, 0, 37, &price),
            100.0 * 0.5e-6 + 50.0 * 0.05e-6 + 37.0 * 3e-6,
            "gemini-3.7-flash-safety-le",
        );

        let mut estimate = LocalCostEstimate::default();
        estimate.record_list_price(Some("gemini-3.7-flash-safety-le"), None);
        assert_eq!(
            refresh_targets(&estimate)["google"],
            HashSet::from([
                "gemini-3.7-flash-safety-le".to_string(),
                "gemini-3.7-flash".to_string(),
            ])
        );
    }

    #[test]
    fn an_explicitly_catalogued_alias_keeps_its_own_price() {
        let snapshot = ModelsDevPricingSnapshot::from_catalog_json_for_tests(
            r#"{
                "google": {
                    "id": "google",
                    "models": {
                        "gemini-3.1-pro-preview": {
                            "id": "gemini-3.1-pro-preview",
                            "cost": {"input": 1, "output": 2, "cache_read": 0.2}
                        },
                        "gemini-3.1-pro": {
                            "id": "gemini-3.1-pro",
                            "cost": {"input": 3, "output": 6, "cache_read": 0.6}
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let price = snapshot_price(&snapshot);

        assert_close(
            estimate_cost_usd_with(Some("gemini-3.1-pro"), 111, 50, 0, 37, &price),
            111.0 * 3e-6 + 50.0 * 0.6e-6 + 37.0 * 6e-6,
            "gemini-3.1-pro",
        );
        assert_close(
            estimate_cost_usd_with(Some("gemini-pro-default"), 111, 50, 0, 37, &price),
            111e-6 + 50.0 * 0.2e-6 + 37.0 * 2e-6,
            "gemini-pro-default",
        );
    }

    #[test]
    fn claude_5_5_effort_aliases_price_through_their_base_model() {
        let snapshot = ModelsDevPricingSnapshot::from_catalog_json_for_tests(
            r#"{
                "anthropic": {
                    "id": "anthropic",
                    "models": {
                        "claude-sonnet-5-5": {
                            "id": "claude-sonnet-5-5",
                            "cost": {"input": 2, "output": 10, "cache_read": 0.1}
                        },
                        "claude-opus-5-5": {
                            "id": "claude-opus-5-5",
                            "cost": {"input": 4, "output": 20, "cache_read": 0.2}
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let price = snapshot_price(&snapshot);
        let sonnet = 100.0 * 2e-6 + 50.0 * 0.1e-6 + 37.0 * 10e-6;

        for model in [
            "claude-sonnet-5-5-low",
            "claude-sonnet-5-5-medium",
            "claude-sonnet-5-5-high",
            "claude-sonnet-5-5-medium-thinking",
            "Claude-Sonnet-5-5-medium",
            "Claude-Sonnet-5-5-High-Thinking",
            "Claude-Sonnet-5-5-thinking",
            "Claude-Sonnet-5-5",
        ] {
            assert_close(
                estimate_cost_usd_with(Some(model), 100, 50, 0, 37, &price),
                sonnet,
                model,
            );
        }
        for model in [
            "claude-opus-5-5-low",
            "claude-opus-5-5-high",
            "CLAUDE-OPUS-5-5-HIGH",
        ] {
            assert_close(
                estimate_cost_usd_with(Some(model), 100, 50, 0, 37, &price),
                2.0 * sonnet,
                model,
            );
        }
        assert_eq!(
            estimate_cost_usd_with(Some("claude-opus-5-5-unknown"), 100, 50, 0, 37, &price),
            None,
            "an unlisted effort suffix stays unpriced"
        );
    }

    #[test]
    fn an_exact_claude_5_5_effort_price_beats_the_base_price() {
        let snapshot = ModelsDevPricingSnapshot::from_catalog_json_for_tests(
            r#"{
                "anthropic": {
                    "id": "anthropic",
                    "models": {
                        "claude-opus-5-5": {
                            "id": "claude-opus-5-5",
                            "cost": {"input": 4, "output": 20, "cache_read": 0.2}
                        },
                        "claude-opus-5-5-high": {
                            "id": "claude-opus-5-5-high",
                            "cost": {"input": 1, "output": 2, "cache_read": 0.1}
                        }
                    }
                }
            }"#,
        )
        .unwrap();
        let price = snapshot_price(&snapshot);

        assert_close(
            estimate_cost_usd_with(Some("claude-opus-5-5-high"), 100, 0, 0, 37, &price),
            100e-6 + 37.0 * 2e-6,
            "claude-opus-5-5-high",
        );
    }

    #[test]
    fn unpriced_aliases_refresh_the_catalogued_preview_row() {
        let mut estimate = LocalCostEstimate::default();
        estimate.record_list_price(Some("gemini-pro-default"), None);
        estimate.record_list_price(Some("gemini-3.1-pro-high-thinking"), None);

        let targets = refresh_targets(&estimate);

        assert_eq!(targets.keys().copied().collect::<Vec<_>>(), ["google"]);
        assert_eq!(
            targets["google"],
            [
                "gemini-pro-default",
                "gemini-3.1-pro-high-thinking",
                "gemini-3.1-pro-preview",
            ]
            .into_iter()
            .map(str::to_string)
            .collect::<HashSet<_>>()
        );
    }

    #[test]
    fn shared_claude_pricing_targets_stay_free_of_provider_local_bases() {
        // Upstream: the shared resolver keeps reporting an unknown variant as unpriced rather
        // than silently billing it at the base model's rate.
        let claude_targets =
            CostUsagePricing::claude_models_dev_pricing_targets("claude-fixture-9-thinking");
        assert!(!claude_targets.is_empty());
        assert!(
            !claude_targets
                .iter()
                .any(|(_, model_id)| model_id == "claude-fixture-9")
        );
        // The Gemini Pro alias table is Antigravity's; shared pricing never borrows it.
        assert_eq!(
            CostUsagePricing::claude_models_dev_pricing_targets("gemini-pro-default"),
            [("google", "gemini-pro-default".to_string())]
        );
    }
}

#[cfg(test)]
mod explicit_catalog_tests {
    use std::collections::HashSet;

    use super::{estimate_cost_usd, refresh_targets};
    use crate::spend_contract::LocalCostEstimate;
    use chrono::{DateTime, TimeZone, Utc};

    const VERTEX_CATALOG: &str = r#"{
        "google-vertex": {
            "id": "google-vertex",
            "name": "Vertex",
            "models": {
                "openai/gpt-oss-120b-maas": {
                    "id": "openai/gpt-oss-120b-maas",
                    "cost": {"input": 0.09, "output": 0.36}
                }
            }
        }
    }"#;

    const RESELLER_CATALOG: &str = r#"{
        "fixture-reseller": {
            "id": "fixture-reseller",
            "name": "Fixture Reseller",
            "models": {
                "gpt-oss-120b": {
                    "id": "gpt-oss-120b",
                    "cost": {"input": 5, "output": 6}
                }
            }
        }
    }"#;

    const HELIUM_CATALOG: &str = r#"{
        "google": {
            "id": "google",
            "name": "Google",
            "models": {
                "gemini-helium": {
                    "id": "gemini-helium",
                    "cost": {"input": 1.5, "output": 7.5, "cache_read": 0.075}
                }
            }
        }
    }"#;

    const HELIUM_RESELLER_CATALOG: &str = r#"{
        "fixture-reseller": {
            "id": "fixture-reseller",
            "name": "Fixture Reseller",
            "models": {
                "google/gemini-4-helium": {
                    "id": "google/gemini-4-helium",
                    "cost": {"input": 5, "output": 6}
                }
            }
        }
    }"#;

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap()
    }

    fn cost_with_catalog(catalog: &str, model: &str) -> Option<f64> {
        crate::core::with_catalog_json_for_tests(catalog, || {
            estimate_cost_usd(at(), Some(model), 100, 50, 0, 37)
        })
    }

    #[test]
    fn gpt_oss_medium_prices_at_the_google_vertex_list_price() {
        let cost = cost_with_catalog(VERTEX_CATALOG, "gpt-oss-120b-medium")
            .expect("the Vertex entry should price the recorded model");
        let expected = 100.0 * 0.09e-6 + 50.0 * 0.09e-6 + 37.0 * 0.36e-6;
        assert!((cost - expected).abs() < 1e-12, "{cost} != {expected}");
        assert!(cost_with_catalog(VERTEX_CATALOG, "GPT-OSS-120B-MEDIUM").is_some());
    }

    #[test]
    fn gpt_oss_medium_stays_unpriced_without_the_google_vertex_entry() {
        assert_eq!(
            cost_with_catalog(RESELLER_CATALOG, "gpt-oss-120b-medium"),
            None
        );
    }

    #[test]
    fn other_gpt_oss_effort_tiers_stay_unpriced() {
        for model in [
            "gpt-oss-120b",
            "gpt-oss-120b-high",
            "gpt-oss-120b-medium-thinking",
        ] {
            assert_eq!(cost_with_catalog(VERTEX_CATALOG, model), None, "{model}");
        }
    }

    #[test]
    fn gpt_oss_medium_refresh_targets_include_the_google_vertex_entry() {
        let mut estimate = LocalCostEstimate::default();
        estimate.record_list_price(Some("gpt-oss-120b-medium"), None);
        let targets = refresh_targets(&estimate);
        assert_eq!(
            targets["openai"],
            HashSet::from(["gpt-oss-120b-medium".to_string()])
        );
        assert_eq!(
            targets["google-vertex"],
            HashSet::from(["openai/gpt-oss-120b-maas".to_string()])
        );

        let mut estimate = LocalCostEstimate::default();
        estimate.record_list_price(Some("gpt-oss-120b-high"), None);
        let targets = refresh_targets(&estimate);
        assert_eq!(targets.keys().copied().collect::<Vec<_>>(), ["openai"]);
        assert_eq!(
            targets["openai"],
            HashSet::from(["gpt-oss-120b-high".to_string()])
        );
    }

    #[test]
    fn gemini_4_helium_prices_at_the_google_gemini_helium_catalog_entry() {
        let cost = cost_with_catalog(HELIUM_CATALOG, "gemini-4-helium")
            .expect("the Google gemini-helium entry should price the recorded model");
        let expected = 100.0 * 1.5e-6 + 50.0 * 0.075e-6 + 37.0 * 7.5e-6;
        assert!((cost - expected).abs() < 1e-12, "{cost} != {expected}");
    }

    #[test]
    fn gemini_4_helium_stays_unpriced_with_only_a_reseller_entry() {
        assert_eq!(
            cost_with_catalog(HELIUM_RESELLER_CATALOG, "gemini-4-helium"),
            None
        );
    }

    #[test]
    fn other_gemini_4_helium_names_do_not_get_the_google_gemini_helium_price() {
        for model in [
            "gemini-4-helium-tiered",
            "gemini-4-helium-low",
            "gemini-helium-tiered-xhigh",
        ] {
            assert_eq!(cost_with_catalog(HELIUM_CATALOG, model), None, "{model}");
        }
    }

    #[test]
    fn explicit_refresh_prices_gemini_4_helium_from_a_cold_catalog_through_its_google_entry() {
        let mut estimate = LocalCostEstimate::default();
        estimate.record_list_price(Some("gemini-4-helium"), None);
        let targets = refresh_targets(&estimate);
        assert!(targets["google"].contains("gemini-helium"), "{targets:?}");
    }
}

#[cfg(test)]
mod properties {
    use super::*;
    use chrono::TimeZone;
    use proptest::prelude::*;
    use serde_json::{Map, Value, json};

    fn at() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 6, 1, 0, 0, 0).unwrap()
    }

    /// Recorded model names: builtin-priced Claude rows, an unpriced Gemini
    /// alias, unknown fixtures, blanks and padded/case variants.
    fn model_strategy() -> impl Strategy<Value = Option<String>> {
        prop_oneof![
            2 => Just(Some("claude-sonnet-4-6".to_string())),
            1 => Just(Some("claude-opus-4-6-thinking".to_string())),
            1 => Just(Some("gemini-3.1-pro".to_string())),
            1 => Just(Some("unknown".to_string())),
            2 => (0u32..1_000).prop_map(|n| Some(format!("fixture-model-{n}"))),
            1 => Just(Some(String::new())),
            1 => Just(Some("  \t ".to_string())),
            1 => Just(None),
            1 => (0u32..1_000).prop_map(|n| Some(format!("  Fixture-{n}  "))),
        ]
    }

    /// One custom-pricing entry's four lanes; `None` is an absent rate and a
    /// negative value is emitted but dropped by `CustomPricing::parse`.
    #[derive(Debug, Clone)]
    struct RateSpec {
        input: Option<f64>,
        output: Option<f64>,
        cache_read: Option<f64>,
        cache_write: Option<f64>,
    }

    fn opt_rate() -> impl Strategy<Value = Option<f64>> {
        prop_oneof![
            1 => Just(None),
            5 => (0i32..=100_000).prop_map(|v| Some(v as f64 / 100.0)),
            1 => (-1_000i32..0).prop_map(|v| Some(v as f64 / 100.0)),
        ]
    }

    fn rate_spec() -> impl Strategy<Value = RateSpec> {
        (opt_rate(), opt_rate(), opt_rate(), opt_rate()).prop_map(
            |(input, output, cache_read, cache_write)| RateSpec {
                input,
                output,
                cache_read,
                cache_write,
            },
        )
    }

    /// How a generated entry key relates to the recorded model.
    #[derive(Debug, Clone)]
    enum OverlayKey {
        /// Bare `<model>` key.
        Bare,
        /// `antigravity/<model>` key.
        Provider,
        /// Bare `unknown` key.
        Unknown,
        /// A different provider's `<provider>/<model>` key.
        OtherProvider,
        /// An unrelated literal key.
        Literal(String),
    }

    fn overlay_key() -> impl Strategy<Value = OverlayKey> {
        prop_oneof![
            3 => Just(OverlayKey::Bare),
            3 => Just(OverlayKey::Provider),
            2 => Just(OverlayKey::Unknown),
            2 => Just(OverlayKey::OtherProvider),
            1 => (0u32..100).prop_map(|n| OverlayKey::Literal(format!("fixture-key-{n}"))),
        ]
    }

    /// (input, cache_read, cache_write, output) token counts.
    fn tokens() -> impl Strategy<Value = (u64, u64, u64, u64)> {
        (
            0u64..=u32::MAX as u64,
            0u64..=u32::MAX as u64,
            0u64..=u32::MAX as u64,
            0u64..=u32::MAX as u64,
        )
    }

    /// The overlay model name the fix normalizes to: trimmed, or `unknown`
    /// when missing or blank.
    fn overlay_model(model: Option<&str>) -> &str {
        model
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .unwrap_or("unknown")
    }

    fn custom_pricing_json(normalized: &str, entries: &[(OverlayKey, RateSpec)]) -> Vec<u8> {
        let mut root = Map::new();
        for (key, rates) in entries {
            let concrete = match key {
                OverlayKey::Bare => normalized.to_string(),
                OverlayKey::Provider => format!("antigravity/{normalized}"),
                OverlayKey::Unknown => "unknown".to_string(),
                OverlayKey::OtherProvider => format!("google/{normalized}"),
                OverlayKey::Literal(name) => name.clone(),
            };
            let mut value = Map::new();
            for (field, rate) in [
                ("input", rates.input),
                ("output", rates.output),
                ("cacheRead", rates.cache_read),
                ("cacheWrite", rates.cache_write),
            ] {
                if let Some(rate) = rate {
                    value.insert(field.to_string(), json!(rate));
                }
            }
            root.insert(concrete, Value::Object(value));
        }
        serde_json::to_vec(&Value::Object(root)).expect("generated pricing JSON encodes")
    }

    /// Runs one generated case and returns (actual, expected, normalized
    /// model). The expected side applies the documented contract: a bare or
    /// `antigravity/<model>` key matching the normalized model prices every
    /// consumed lane from the override and never falls through; anything else
    /// takes the plain catalog estimate.
    fn overlay_case<'a>(
        model: &'a Option<String>,
        entries: &[(OverlayKey, RateSpec)],
        (input, cache_read, cache_write, output): (u64, u64, u64, u64),
    ) -> (Option<f64>, Option<f64>, &'a str) {
        let normalized = overlay_model(model.as_deref());
        let bytes = custom_pricing_json(normalized, entries);
        let custom = CustomPricing::parse(&bytes);
        let bare_key = normalized.trim().to_ascii_lowercase();
        let provider_key = format!("antigravity/{}", normalized.trim()).to_ascii_lowercase();
        let rates = custom
            .entries
            .get(&bare_key)
            .or_else(|| custom.entries.get(&provider_key));
        let expected = match rates {
            Some(rates) => rates.lane_cost(input, output, cache_read, cache_write),
            None => estimate_cost_usd(
                at(),
                model.as_deref(),
                input,
                cache_read,
                cache_write,
                output,
            ),
        };
        let actual = estimate_cost_usd_with_overlay(
            &custom,
            at(),
            model.as_deref(),
            input,
            cache_read,
            cache_write,
            output,
        );
        (actual, expected, normalized)
    }

    proptest! {
        /// B002 (0.87.0, upstream #5277/#1270): an exact custom-pricing
        /// override for the recorded model prices every consumed token lane
        /// and never falls through to the catalog, so a matching override
        /// with a missing rate on a used lane stays unpriced.
        #[test]
        fn matching_overlay_prices_lanes_and_partial_overlay_stays_unpriced(
            model in model_strategy(),
            entries in prop::collection::vec((overlay_key(), rate_spec()), 1..=3),
            tokens in tokens(),
        ) {
            let (actual, expected, normalized) = overlay_case(&model, &entries, tokens);
            let (input, cache_read, cache_write, output) = tokens;
            prop_assert_eq!(
                actual, expected,
                "model={:?} normalized={:?} tokens=({},{},{},{})",
                model, normalized, input, cache_read, cache_write, output
            );
        }

        /// B002 (0.87.0, upstream #5277/#1270): a blank or missing recorded
        /// model normalizes to `unknown`, so only a bare or `antigravity/`
        /// `unknown` override can price those rows.
        #[test]
        fn blank_or_missing_model_uses_the_unknown_overlay(
            blank in prop_oneof![
                Just(None),
                Just(Some(String::new())),
                Just(Some("   ".to_string())),
                Just(Some(" \t\n ".to_string())),
            ],
            entries in prop::collection::vec((overlay_key(), rate_spec()), 1..=3),
            tokens in tokens(),
        ) {
            let (actual, expected, normalized) = overlay_case(&blank, &entries, tokens);
            let (input, cache_read, cache_write, output) = tokens;
            prop_assert_eq!(
                actual, expected,
                "blank={:?} normalized={:?} tokens=({},{},{},{})",
                blank, normalized, input, cache_read, cache_write, output
            );
        }
    }
}
