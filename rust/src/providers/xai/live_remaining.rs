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
