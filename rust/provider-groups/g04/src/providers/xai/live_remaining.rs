//! Live remaining credit estimate for the xAI prepaid balance.
//!
//! The posted prepaid balance runs ahead of the console's "Credits remaining"
//! until xAI posts the current cycle's spend. The postpaid invoice preview
//! reports that not-yet-posted charge as `coreInvoice.amountAfterVat`, a
//! signed USD cents value encoded as a string. On prepaid-covered teams the
//! consumed credit arrives in `coreInvoice.prepaidCreditsUsed.val` (inverted
//! ledger cents) while `amountAfterVat` stays "0". The estimate subtracts the
//! difference of the two from the posted balance.
//!
//! Ported from steipete/CodexBar 24d5d7059 (#4419). The posted balance stays
//! the primary value; a missing, failed, or malformed preview yields no
//! estimate rather than a zero.

use crate::core::ProviderDisplayDetail;

pub(super) const LIVE_REMAINING_ID: &str = "xai-live-remaining";
pub(super) const LIVE_REMAINING_TITLE: &str = "Live remaining (est.)";

/// Largest magnitude a JavaScript number holds exactly (`Number.isSafeInteger`).
const MAX_SAFE_CENTS: u64 = 9_007_199_254_740_991;

/// Derive the live remaining estimate from one invoice-preview response.
///
/// Returns `None` unless the response is 2xx, the body is JSON, and
/// `coreInvoice.amountAfterVat` is a string holding a safe signed integer of
/// cents. An absent or null `coreInvoice.prepaidCreditsUsed` counts as zero;
/// a present one must carry a `val` string holding a safe signed integer of
/// cents, otherwise there is no estimate. The estimate is
/// `amountAfterVat - prepaidCreditsUsed.val` (in cents). An explicit zero or
/// a negative remaining result is kept.
pub(super) fn live_remaining_usd_from_preview(
    balance_usd: f64,
    status: u16,
    body: &str,
) -> Option<f64> {
    if !(200..300).contains(&status) {
        return None;
    }
    let value: serde_json::Value = serde_json::from_str(body).ok()?;
    let invoice = value.get("coreInvoice")?;
    let due_cents = parse_safe_cents(invoice.get("amountAfterVat")?.as_str()?)?;
    let prepaid_used_cents = match invoice.get("prepaidCreditsUsed") {
        None | Some(serde_json::Value::Null) => 0,
        Some(used) => parse_safe_cents(used.get("val")?.as_str()?)?,
    };
    let unposted_cents = safe_cents(due_cents.checked_sub(prepaid_used_cents)?)?;
    Some(balance_usd - (unposted_cents as f64) / 100.0)
}

/// Accept only an optional leading `-` followed by ASCII digits, and only
/// values whose magnitude is a safe integer in JavaScript terms.
fn parse_safe_cents(raw: &str) -> Option<i64> {
    let digits = raw.strip_prefix('-').unwrap_or(raw);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let cents: i64 = raw.parse().ok()?;
    safe_cents(cents)
}

fn safe_cents(cents: i64) -> Option<i64> {
    (cents.unsigned_abs() <= MAX_SAFE_CENTS).then_some(cents)
}

/// Build the "Live remaining (est.)" display row, or `None` without an estimate.
pub(super) fn live_remaining_detail(
    live_remaining_usd: Option<f64>,
) -> Option<ProviderDisplayDetail> {
    let value = live_remaining_usd.filter(|value| value.is_finite())?;
    ProviderDisplayDetail::new(
        LIVE_REMAINING_ID,
        LIVE_REMAINING_TITLE,
        format!("${value:.2}"),
    )
}

#[cfg(test)]
mod properties {
    use super::*;
    use proptest::prelude::*;
    use proptest::sample::select;

    /// i64 values whose magnitude stays within the JavaScript-safe bound.
    fn safe_cents_value() -> impl Strategy<Value = i64> {
        let max = i64::try_from(MAX_SAFE_CENTS).expect("MAX_SAFE_CENTS fits i64");
        -max..=max
    }

    /// Strings that may or may not spell a safe signed cents literal: valid
    /// safe-range integers, cent-looking noise, oversized digit runs and
    /// arbitrary text.
    fn cent_string() -> impl Strategy<Value = String> {
        prop_oneof![
            5 => safe_cents_value().prop_map(|value| value.to_string()),
            3 => proptest::collection::vec(
                select(vec![
                    '0', '1', '9', '-', '+', '.', ',', ' ', 'a', 'x', 'é', '９', '٥', '_',
                ]),
                0..=14usize,
            )
            .prop_map(|chars| chars.into_iter().collect()),
            1 => proptest::collection::vec(Just('9'), 19..=45usize)
                .prop_map(|chars| chars.into_iter().collect()),
            1 => any::<String>(),
        ]
    }

    /// `coreInvoice.amountAfterVat`: absent, explicit null, a non-string JSON
    /// value, or a string (usually a plausible cents literal).
    fn amount_after_vat() -> impl Strategy<Value = Option<serde_json::Value>> {
        prop_oneof![
            1 => Just(None),
            1 => Just(Some(serde_json::Value::Null)),
            1 => Just(Some(serde_json::json!(true))),
            1 => (-1_000_000i64..=1_000_000i64)
                .prop_map(|value| Some(serde_json::json!(value))),
            7 => cent_string().prop_map(|text| Some(serde_json::Value::String(text))),
        ]
    }

    /// `coreInvoice.prepaidCreditsUsed`: absent, null, an object whose `val`
    /// is a string (valid or not), an object with a missing or non-string
    /// `val`, or a non-object JSON value.
    fn prepaid_credits_used() -> impl Strategy<Value = Option<serde_json::Value>> {
        prop_oneof![
            2 => Just(None),
            1 => Just(Some(serde_json::Value::Null)),
            3 => safe_cents_value()
                .prop_map(|value| Some(serde_json::json!({ "val": value.to_string() }))),
            1 => cent_string()
                .prop_map(|text| Some(serde_json::json!({ "val": text }))),
            1 => safe_cents_value().prop_map(|value| {
                Some(serde_json::json!({ "val": value.to_string(), "extra": "ignored" }))
            }),
            1 => Just(Some(serde_json::json!({}))),
            1 => Just(Some(serde_json::json!({ "val": serde_json::Value::Null }))),
            1 => Just(Some(serde_json::json!({ "val": 5 }))),
            1 => Just(Some(serde_json::json!({ "val": true }))),
            1 => prop_oneof![
                Just(serde_json::json!("x")),
                Just(serde_json::json!(5)),
                Just(serde_json::json!([])),
                Just(serde_json::json!(true)),
            ]
            .prop_map(Some),
        ]
    }

    /// The `coreInvoice` value: usually a well-formed object, sometimes a
    /// non-object or an object without `amountAfterVat`.
    fn core_invoice() -> impl Strategy<Value = serde_json::Value> {
        prop_oneof![
            6 => (amount_after_vat(), prepaid_credits_used()).prop_map(|(due, prepaid)| {
                let mut invoice = serde_json::Map::new();
                if let Some(value) = due {
                    invoice.insert("amountAfterVat".to_string(), value);
                }
                if let Some(value) = prepaid {
                    invoice.insert("prepaidCreditsUsed".to_string(), value);
                }
                serde_json::Value::Object(invoice)
            }),
            1 => prepaid_credits_used().prop_map(|prepaid| {
                let mut invoice = serde_json::Map::new();
                if let Some(value) = prepaid {
                    invoice.insert("prepaidCreditsUsed".to_string(), value);
                }
                serde_json::Value::Object(invoice)
            }),
            1 => prop_oneof![
                Just(serde_json::json!("350")),
                Just(serde_json::json!(null)),
                Just(serde_json::json!(5)),
                Just(serde_json::json!([])),
                Just(serde_json::json!(true)),
            ],
        ]
    }

    /// The whole preview response body as a JSON value.
    fn preview_body() -> impl Strategy<Value = serde_json::Value> {
        prop_oneof![
            8 => core_invoice().prop_map(|invoice| serde_json::json!({ "coreInvoice": invoice })),
            1 => prop_oneof![
                Just(serde_json::json!({})),
                Just(serde_json::json!([])),
                Just(serde_json::json!("text")),
                Just(serde_json::json!(null)),
                Just(serde_json::json!(5)),
                Just(serde_json::json!({ "other": { "amountAfterVat": "1" } })),
            ],
        ]
    }

    /// Posted balance in USD: ordinary amounts plus NaN, infinities and raw
    /// bit patterns.
    fn balance_usd() -> impl Strategy<Value = f64> {
        prop_oneof![
            5 => (-1_000_000_000i64..=1_000_000_000i64).prop_map(|cents| cents as f64 / 100.0),
            1 => any::<i64>().prop_map(|value| value as f64),
            1 => any::<u64>().prop_map(f64::from_bits),
            2 => select(vec![
                f64::NAN,
                f64::INFINITY,
                f64::NEG_INFINITY,
                0.0,
                -0.0,
                f64::MAX,
                f64::MIN,
            ]),
        ]
    }

    /// HTTP status: mostly 2xx so the parse path runs, with the full u16
    /// range and boundary probes mixed in.
    fn http_status() -> impl Strategy<Value = u16> {
        prop_oneof![
            7 => 200u16..300,
            1 => any::<u16>(),
            1 => select(vec![0u16, 199, 300, 301, 404, 500, 502, 503, u16::MAX]),
        ]
    }

    /// Independent restatement of the safe-cents literal rule: an optional
    /// leading `-`, ASCII digits only, magnitude within `MAX_SAFE_CENTS`.
    fn spec_parse_cents(raw: &str) -> Option<i64> {
        let digits = raw.strip_prefix('-').unwrap_or(raw);
        if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let cents: i64 = raw.parse().ok()?;
        (cents.unsigned_abs() <= MAX_SAFE_CENTS).then_some(cents)
    }

    /// `amountAfterVat - prepaidCreditsUsed.val` in cents; `None` when the
    /// invoice cannot produce an estimate.
    fn spec_unposted_cents(invoice: &serde_json::Value) -> Option<i64> {
        let due = spec_parse_cents(invoice.get("amountAfterVat")?.as_str()?)?;
        let prepaid = match invoice.get("prepaidCreditsUsed") {
            None | Some(serde_json::Value::Null) => 0,
            Some(used) => spec_parse_cents(used.get("val")?.as_str()?)?,
        };
        let unposted = due.checked_sub(prepaid)?;
        (unposted.unsigned_abs() <= MAX_SAFE_CENTS).then_some(unposted)
    }

    /// The documented estimate contract applied to a parsed body value.
    fn spec_remaining(balance: f64, status: u16, body: &serde_json::Value) -> Option<f64> {
        if !(200..300).contains(&status) {
            return None;
        }
        spec_unposted_cents(body.get("coreInvoice")?).map(|cents| balance - (cents as f64) / 100.0)
    }

    /// `Option<f64>` equality that also accepts matching NaN payloads.
    fn same_f64_option(actual: Option<f64>, expected: Option<f64>) -> bool {
        match (actual, expected) {
            (None, None) => true,
            (Some(a), Some(e)) => a == e || (a.is_nan() && e.is_nan()),
            _ => false,
        }
    }

    /// Bodies that can never yield an estimate: a leading `x` dooms JSON
    /// parsing, and the punctuation alphabet cannot spell the `coreInvoice`
    /// key, the `amountAfterVat`/`val` field names, or a digit string value.
    fn invalid_json_body() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => proptest::collection::vec(
                select(vec![
                    '{', '}', '[', ']', '"', ':', ',', 'x', ' ', '\\', 'n', 'u', 'l', 't', 'r',
                    'e', '0', '9', '-',
                ]),
                0..=40usize,
            )
            .prop_map(|chars| chars.into_iter().collect()),
            2 => any::<String>().prop_map(|text| format!("x{text}")),
            1 => select(vec![
                String::new(),
                "{".to_string(),
                "[1,".to_string(),
                "{\"coreInvoice\":".to_string(),
                "not json".to_string(),
                "{]".to_string(),
                "\\uD800".to_string(),
            ]),
        ]
    }

    proptest! {
        /// B009 (0.87.0): prepaid credits used are subtracted before the
        /// remaining balance is computed; absent or null `prepaidCreditsUsed`
        /// counts as zero, and malformed invoice fields yield no estimate.
        #[test]
        fn live_remaining_subtracts_prepaid_credits_used(
            balance in balance_usd(),
            status in http_status(),
            body in preview_body(),
        ) {
            let text = serde_json::to_string(&body).expect("generated body serializes");
            let expected = spec_remaining(balance, status, &body);
            let actual = live_remaining_usd_from_preview(balance, status, &text);
            prop_assert!(
                same_f64_option(actual, expected),
                "balance {} status {} body {}: expected {:?}, got {:?}",
                balance,
                status,
                text,
                expected,
                actual
            );
        }

        /// B009 (0.87.0): a non-2xx status or an unparseable body must produce
        /// no live-remaining estimate for any posted balance.
        #[test]
        fn live_remaining_rejects_unparseable_bodies(
            balance in balance_usd(),
            status in http_status(),
            body in invalid_json_body(),
        ) {
            prop_assert_eq!(
                live_remaining_usd_from_preview(balance, status, &body),
                None,
                "body {:?} status {}",
                body,
                status
            );
        }
    }
}
