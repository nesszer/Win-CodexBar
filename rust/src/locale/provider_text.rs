//! Provider usage text in the UI language, ported from the Tauri app's
//! lib/providerText.ts and hooks/useFormattedResetTime.ts.
//!
//! Provider detail lines arrive in English (cached snapshots stay
//! language-neutral). These tables translate the generic shapes at draw time;
//! numbers, currency and provider names are kept verbatim, and text that
//! matches nothing passes through unchanged.

use super::dates::{clock_time, short_date, with_time};
use super::window_labels::{localize_provider_label, strip_suffix_ci};
use super::{LocaleKey as K, format_locale, get_text};
use crate::settings::Language;
use regex_lite::{Captures, Regex};
use std::sync::LazyLock;

/// Whole lines, lowercase.
static SENTENCES: &[(&str, K)] = &[
    ("no quota reported", K::ProviderTextNoQuotaReported),
    ("1 request", K::ProviderTextOneRequest),
    ("no quota data", K::ProviderTextNoQuotaData),
    ("usage unavailable", K::ProviderTextUsageUnavailable),
    (
        "no balance information returned",
        K::ProviderTextNoBalanceInfo,
    ),
    ("unlimited", K::ProviderTextUnlimited),
    ("unavailable", K::ProviderTextUnavailable),
    ("weekly limit reached", K::ProviderTextWeeklyLimitReached),
    ("expired", K::ProviderTextExpired),
    ("overdue invoices", K::ProviderTextOverdueInvoices),
    ("subscription active", K::ProviderTextSubscriptionActive),
    ("virtual key is inactive", K::ProviderTextVirtualKeyInactive),
    (
        "credit usage unavailable",
        K::ProviderTextCreditUsageUnavailable,
    ),
    ("no token quota", K::ProviderTextNoTokenQuota),
    (
        "token quota unavailable",
        K::ProviderTextTokenQuotaUnavailable,
    ),
    ("no active model quota", K::ProviderTextNoActiveModelQuota),
    (
        "billing usage unavailable",
        K::ProviderTextBillingUsageUnavailable,
    ),
    (
        "no applicable budgets reported",
        K::ProviderTextNoApplicableBudgets,
    ),
    (
        "no active subscription kwh",
        K::ProviderTextNoActiveSubscriptionKwh,
    ),
    ("no token-plan usage", K::ProviderTextNoTokenPlanUsage),
    (
        "no edit predictions included",
        K::ProviderTextNoEditPredictions,
    ),
    ("daily usage", K::ProviderTextDailyUsage),
    ("resets daily", K::ProviderTextResetsDaily),
    ("no active 5h session", K::ProviderTextNoActiveSession),
    ("limits not available", K::ProviderTextLimitsNotAvailable),
    ("key quota", K::ProviderTextKeyQuota),
    ("account balance", K::ProviderTextAccountBalance),
    ("monthly budget", K::ProviderTextMonthlyBudget),
    ("api spend", K::ProviderTextApiSpend),
    ("offline", K::ProviderTextOffline),
    ("not reported", K::ProviderTextNotReported),
    ("no limit configured", K::ProviderTextNoLimitConfigured),
    ("unavailable right now", K::ProviderTextUnavailableRightNow),
    (
        "management api key not configured",
        K::ProviderTextManagementKeyNotConfigured,
    ),
    (
        "management api key required",
        K::ProviderTextManagementKeyRequired,
    ),
    ("response was invalid", K::ProviderTextResponseInvalid),
    ("request timed out", K::ProviderTextRequestTimedOut),
    ("request failed", K::ProviderTextRequestFailed),
    (
        "last 30 completed utc days",
        K::ProviderTextLast30CompletedUtcDays,
    ),
    (
        "not included in this login response",
        K::ProviderTextNotIncludedInLogin,
    ),
    ("no cap reported", K::ProviderTextNoCapReported),
    ("no daily cap reported", K::ProviderTextNoDailyCapReported),
    (
        "daily free-token usage unavailable",
        K::ProviderTextDailyFreeTokenUnavailable,
    ),
    ("no priced requests", K::ProviderTextNoPricedRequests),
    (
        "budget balance unavailable",
        K::ProviderTextBudgetBalanceUnavailable,
    ),
    (
        "balance unavailable for api calls",
        K::ProviderTextBalanceUnavailableForApi,
    ),
    (
        "account balance unavailable",
        K::ProviderTextAccountBalanceUnavailable,
    ),
    ("no recurring credits", K::ProviderTextNoRecurringCredits),
    (
        "no credit balance reported",
        K::ProviderTextNoCreditBalanceReported,
    ),
    (
        "no weekly quota reported",
        K::ProviderTextNoWeeklyQuotaReported,
    ),
    ("no budget set", K::ProviderTextNoBudgetSet),
    ("no allowance", K::ProviderTextNoAllowance),
    (
        "memory limit not reported",
        K::ProviderTextMemoryLimitNotReported,
    ),
    (
        "subscription active; quota was not included in this login response",
        K::ProviderTextSubscriptionQuotaNotIncluded,
    ),
    (
        "no plan credit allowance reported",
        K::ProviderTextNoPlanCreditAllowance,
    ),
    (
        "active - check dashboard for details",
        K::ProviderTextActiveCheckDashboard,
    ),
    (
        "spending cap, not balance",
        K::ProviderTextSpendingCapNotBalance,
    ),
    ("total key usage", K::ProviderTextTotalKeyUsage),
    ("total account usage", K::ProviderTextTotalAccountUsage),
    ("team credits", K::ProviderTextTeamCredits),
    ("no usage this month", K::ProviderTextNoUsageThisMonth),
    ("cycle ended", K::ProviderTextCycleEnded),
    ("resets now", K::ProviderTextResetsNow),
    ("last 30 days", K::ProviderTextLast30Days),
    ("current month", K::ProviderTextCurrentMonth),
    ("billing cycle", K::ProviderTextBillingCycle),
    (
        "current billing period",
        K::ProviderTextCurrentBillingPeriod,
    ),
    ("this month (api key)", K::ProviderTextThisMonthApiKey),
    ("last 30 days (utc)", K::ProviderTextLast30DaysUtc),
    (
        "last 7 days · attributed",
        K::ProviderTextLast7DaysAttributed,
    ),
    ("last 7 days · this key", K::ProviderTextLast7DaysThisKey),
    ("prepaid credits", K::ProviderTextPrepaidCredits),
    ("api credits", K::ProviderTextApiCredits),
    ("approx. spend", K::ProviderTextApproxSpend),
    (
        "on-demand (billing cycle)",
        K::ProviderTextOnDemandBillingCycle,
    ),
    ("suspended", K::ProviderTextSuspended),
];

/// Case-sensitive sentences: "today" trails a value, "Today" is a label.
static EXACT: &[(&str, K)] = &[
    ("today", K::ProviderTextTodayLower),
    ("this week", K::ProviderTextThisWeek),
    ("this month", K::ProviderTextThisMonthLower),
    ("This month", K::ProviderTextThisMonth),
];

/// "<value> <unit phrase>" lines, by the lowercase unit phrase.
static UNITS: &[(&str, K)] = &[
    ("requests", K::ProviderTextRequests),
    ("tokens", K::ProviderTextTokens),
    ("in", K::ProviderTextTokensIn),
    ("cached", K::ProviderTextTokensCached),
    ("out", K::ProviderTextTokensOut),
    ("credits", K::ProviderTextCredits),
    ("weekly credits", K::ProviderTextWeeklyCredits),
    ("add-on credits", K::ProviderTextAddOnCredits),
    ("event credits", K::ProviderTextEventCredits),
    ("refresh credits", K::ProviderTextRefreshCredits),
    ("credits available", K::ProviderTextCreditsAvailable),
    ("units", K::ProviderTextUnits),
    ("predictions", K::ProviderTextPredictions),
    ("flows", K::ProviderTextFlows),
    ("conversations", K::ProviderTextConversations),
    ("available", K::ProviderTextAvailable),
    ("remaining", K::ProviderTextRemaining),
    ("used", K::ProviderTextUsed),
    ("tokens today", K::ProviderTextTokensToday),
    ("tokens remaining", K::ProviderTextTokensRemaining),
    ("spent this month", K::ProviderTextSpentThisMonth),
    ("monthly grant", K::ProviderTextMonthlyGrant),
    ("total usable", K::ProviderTextTotalUsable),
    ("model(s)", K::ProviderTextModels),
    ("api-rate", K::ProviderTextApiRate),
    ("credits left", K::ProviderTextCreditsLeft),
    ("credits total", K::ProviderTextCreditsTotal),
    ("credits remaining", K::ProviderTextCreditsRemaining),
    ("credits used", K::ProviderTextCreditsUsed),
    (
        "monthly credits remaining",
        K::ProviderTextMonthlyCreditsRemaining,
    ),
    ("ai credits used", K::ProviderTextAiCreditsUsed),
    ("minutes used", K::ProviderTextMinutesUsed),
    ("minutes remaining", K::ProviderTextMinutesRemaining),
    (
        "cloud models available",
        K::ProviderTextCloudModelsAvailable,
    ),
    ("successes", K::ProviderTextSuccesses),
    ("prompt", K::ProviderTextPrompt),
    ("completion", K::ProviderTextCompletion),
    ("owed", K::ProviderTextOwed),
    ("usd remaining", K::ProviderTextUsdRemaining),
    ("spent", K::ProviderTextSpent),
    ("days active", K::ProviderTextDaysActive),
    ("days total", K::ProviderTextDaysTotal),
    (
        "reset credits available",
        K::ProviderTextResetCreditsAvailable,
    ),
    (
        "reset credit available",
        K::ProviderTextResetCreditsAvailable,
    ),
    ("left", K::ProviderTextLeft),
    ("this month", K::ProviderTextThisMonthValue),
    ("credit-funded", K::ProviderTextCreditFunded),
];

/// "<prefix> <value>" lines, by the lowercase prefix.
static PREFIXES: &[(&str, K)] = &[
    ("spent this month: ", K::ProviderTextSpentThisMonthPrefix),
    ("model: ", K::ProviderTextModelPrefix),
    ("cost: ", K::ProviderTextCostPrefix),
    ("method: ", K::ProviderTextMethodPrefix),
    ("category: ", K::ProviderTextCategoryPrefix),
    ("spend: ", K::ProviderTextSpendPrefix),
    ("key valid: ", K::ProviderTextKeyValidPrefix),
    ("monthly refill: ", K::ProviderTextMonthlyRefillPrefix),
    ("suspended: ", K::ProviderTextSuspendedPrefix),
    ("deficit: ", K::ProviderTextDeficitPrefix),
    ("balance: ", K::ProviderTextBalanceColonPrefix),
    ("voucher ", K::ProviderTextVoucherPrefix),
    ("input ", K::ProviderTextInputPrefix),
    ("output ", K::ProviderTextOutputPrefix),
    ("exp. ", K::ProviderTextExpPrefix),
    ("expires ", K::ProviderTextExpiresPrefix),
    ("resets ", K::ResetsAtLabel),
    ("monthly spend ", K::ProviderTextMonthlySpendPrefix),
    ("deployment: ", K::ProviderTextDeploymentPrefix),
    ("balance ", K::ProviderTextBalancePrefix),
    ("cash ", K::ProviderTextCashPrefix),
    ("ends ", K::ProviderTextEnds),
];

static COUNTDOWNS: &[(&str, K)] = &[
    ("renews in ", K::ProviderTextRenewsIn),
    ("expires in ", K::ProviderTextExpiresIn),
    ("cycle ends in ", K::ProviderTextCycleEndsIn),
];

/// A number with an optional sign, currency symbol, K/M/B suffix and percent sign.
const V: &str = r"[-+]?[$¥€£]?\d[\d,]*(?:\.\d+)?\s?[KMBkmb]?%?";

/// Line shapes; "{V}" stands for a value.
static PATTERNS: &[(&str, K)] = &[
    (r"^({V}) of ({V}) credits$", K::ProviderTextOfCredits),
    (r"^({V}) of ({V}) remaining$", K::ProviderTextOfRemaining),
    (
        r"^({V}) tokens over last (\d+) days$",
        K::ProviderTextTokensOverLastDays,
    ),
    (r"^({V}) over last (\d+) days$", K::ProviderTextOverLastDays),
    (
        r"^({V}) used, ({V}) remaining$",
        K::ProviderTextUsedRemaining,
    ),
    (
        r"^({V}) total credits \(({V}) free\)$",
        K::ProviderTextTotalCreditsFree,
    ),
    (r"^({V}) used / (\w+)$", K::ProviderTextUsedPerPeriod),
    (
        r"^({V}) of ({V}) left$",
        K::ProviderTextMinutesUsedRemaining,
    ),
    (
        r"^({V}\s*/\s*{V}) credits \(({V}) remaining\)$",
        K::ProviderTextCreditsWithRemaining,
    ),
    (
        r"^({V}) input / ({V}) output / ({V}) cached tokens$",
        K::ProviderTextInputOutputCached,
    ),
    (
        r"^({V}) audio hours / ({V}) billable hours$",
        K::ProviderTextAudioBillableHours,
    ),
    (
        r"^({V}) credits expire on (.+)$",
        K::ProviderTextCreditsExpireOn,
    ),
    (
        r"^(.+? \d+d): ({V}) input, ({V}) output tokens, ({V}) requests$",
        K::ProviderTextActivityTokens,
    ),
    (r"^({V}) of ({V})$", K::ProviderTextOf),
    (r"^last (\d+) days$", K::ProviderTextLastDays),
    (
        r"^no (.+) api balance available$",
        K::ProviderTextNoBrandApiBalance,
    ),
    (
        r"^no (.+) budget quota reported$",
        K::ProviderTextNoBrandBudgetQuotaReported,
    ),
    (
        r"^no cached (.+) quota details$",
        K::ProviderTextNoCachedBrandQuota,
    ),
    (
        r"^no active (.+) tier allowance$",
        K::ProviderTextNoActiveBrandTier,
    ),
    (
        r"^no (.+) quota reported$",
        K::ProviderTextNoBrandQuotaReported,
    ),
];

fn regex(pattern: &str) -> Regex {
    Regex::new(&pattern.replace("{V}", V)).expect("static pattern compiles")
}

fn find(table: &[(&str, K)], text: &str) -> Option<K> {
    table.iter().find(|(k, _)| *k == text).map(|(_, key)| *key)
}

/// `text` without a leading lowercase `prefix`, matched ASCII case-insensitively.
fn strip_prefix_ci<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    let head = text.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &text[prefix.len()..])
}

/// A count and its unit: "2h", "3 days", "40 seconds".
fn count(text: &str) -> Option<(&str, char)> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    let (n, unit) = text.split_at(digits);
    let unit = match unit {
        _ if n.is_empty() => return None,
        "d" | " day" | " days" => 'd',
        "h" | " hour" | " hours" => 'h',
        "m" | " minute" | " minutes" => 'm',
        " month" | " months" => 'M',
        " second" | " seconds" => 's',
        _ => return None,
    };
    Some((n, unit))
}

/// A two-part duration: "3d 4h" or "2h 5m".
fn count_pair(text: &str) -> Option<(&str, &str, char)> {
    let (a, b) = text.split_once(' ')?;
    match (count(a)?, count(b)?) {
        ((a, 'd'), (b, 'h')) => Some((a, b, 'd')),
        ((a, 'h'), (b, 'm')) => Some((a, b, 'h')),
        _ => None,
    }
}

/// An English duration such as "2h 5m", "4 days" or "2 months"; None otherwise.
fn localize_duration(body: &str, lang: Language) -> Option<String> {
    let lower = body.trim().to_lowercase();
    if let Some((a, b, unit)) = count_pair(&lower) {
        let key = if unit == 'd' {
            K::DurationDaysHours
        } else {
            K::DurationHoursMinutes
        };
        return Some(format_locale(lang, key, &[a, b]));
    }
    let (n, unit) = count(&lower)?;
    let key = match unit {
        'd' => K::DurationDays,
        'h' => K::DurationHours,
        'm' => K::DurationMinutes,
        'M' => K::DurationMonths,
        _ => return None,
    };
    Some(format_locale(lang, key, &[n]))
}

/// The countdown after "Resets in" ("2h 5m", "11m", "3 days").
fn localize_reset_countdown(body: &str, lang: Language) -> String {
    let lower = body.to_lowercase();
    if let Some((a, b, unit)) = count_pair(&lower) {
        let key = if unit == 'd' {
            K::ResetsInDaysHours
        } else {
            K::ResetsInHoursMinutes
        };
        return format_locale(lang, key, &[a, b]);
    }
    let minutes;
    let single = match count(&lower) {
        Some((n, 'm')) => Some((K::ResetsInMinutes, n)),
        Some((n, 'h')) => Some((K::ResetsInHoursOnly, n)),
        Some((n, 'd')) => Some((K::ResetsInDaysOnly, n)),
        Some((n, 's')) => {
            minutes = n
                .parse::<u64>()
                .unwrap_or(0)
                .div_ceil(60)
                .max(1)
                .to_string();
            Some((K::ResetsInMinutes, minutes.as_str()))
        }
        _ => None,
    };
    if let Some((key, n)) = single {
        return format_locale(lang, key, &[n]);
    }
    let body = localize_duration(body, lang).unwrap_or_else(|| body.to_string());
    format_locale(lang, K::TrayResetsInLabel, &[&body])
}

/// English "Jan 5", "Jan 5, 2026" and "Jan 5 at 3:00 PM" in the UI language's
/// order. The wall-clock value the provider wrote is kept, and so is any
/// trailing zone text ("UTC").
fn localize_dates(text: &str, lang: Language) -> String {
    const DAY: &str =
        r"\b(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[a-z]* (\d{1,2})(?:, (\d{4}))?";
    const TIME: &str = r"(?: at (\d{1,2}):(\d{2}) ?([AP]M))?";
    static DATE: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"{DAY}{TIME}($|[^\w:])")));
    if lang == Language::English {
        return text.to_string();
    }
    let replace = |c: &Captures| {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        let number = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<u32>().ok());
        let month = (1..)
            .zip(MONTHS)
            .find(|(_, m)| *m == &c[1])
            .map_or(0, |(n, _)| n);
        let day = number(2).unwrap_or(0);
        let year = number(3).map(u32::cast_signed);
        // 2024 is a leap year, so a yearless "Feb 29" still formats.
        if chrono::NaiveDate::from_ymd_opt(year.unwrap_or(2024), month, day).is_none() {
            return c[0].to_string();
        }
        let mut date = short_date(lang, month, day, year);
        if let (Some(hour), Some(minute)) = (number(4), number(5)) {
            let afternoon = if &c[6] == "PM" { 12 } else { 0 };
            date = with_time(
                lang,
                &date,
                &clock_time(lang, hour % 12 + afternoon, minute),
            );
        }
        date + &c[7]
    };
    DATE.replace_all(text, replace).into_owned()
}

fn translate_segment(trimmed: &str, lang: Language) -> Option<String> {
    static VALUE: LazyLock<Regex> = LazyLock::new(|| regex(r"^({V}(?:\s*/\s*{V})?)\s+(.+)$"));
    static SHAPES: LazyLock<Vec<(Regex, K)>> = LazyLock::new(|| {
        PATTERNS
            .iter()
            .map(|(pattern, key)| (regex(&format!("(?i){pattern}")), *key))
            .collect()
    });
    let lower = trimmed.to_lowercase();
    if let Some(key) = find(EXACT, trimmed).or_else(|| find(SENTENCES, &lower)) {
        return Some(get_text(lang, key));
    }
    if let Some(body) =
        strip_prefix_ci(trimmed, "resets in ").or_else(|| strip_prefix_ci(trimmed, "reset in "))
    {
        return Some(localize_reset_countdown(body.trim(), lang));
    }
    for (prefix, key) in COUNTDOWNS {
        if let Some(body) = strip_prefix_ci(trimmed, prefix)
            && let Some(duration) = localize_duration(body, lang)
        {
            return Some(format_locale(lang, *key, &[&duration]));
        }
    }
    for (shape, key) in SHAPES.iter() {
        if let Some(c) = shape.captures(trimmed) {
            let parts: Vec<&str> = c.iter().skip(1).flatten().map(|m| m.as_str()).collect();
            return Some(format_locale(lang, *key, &parts));
        }
    }
    if let Some(inner) = strip_suffix_ci(trimmed, " (partial)").filter(|s| !s.is_empty()) {
        let inner = translate_segment(inner, lang).unwrap_or_else(|| inner.to_string());
        return Some(format_locale(lang, K::ProviderTextPartial, &[&inner]));
    }
    if let Some(c) = VALUE.captures(trimmed) {
        let unit = c[2].to_lowercase();
        let key = match unit.as_str() {
            "conversation" => Some(K::ProviderTextConversations),
            unit => find(UNITS, unit),
        };
        if let Some(key) = key {
            return Some(format_locale(lang, key, &[&c[1]]));
        }
    }
    let label = localize_provider_label(trimmed, lang);
    if label != trimmed {
        return Some(label);
    }
    PREFIXES.iter().find_map(|(prefix, key)| {
        let value = strip_prefix_ci(trimmed, prefix)?;
        Some(format_locale(lang, *key, &[value.trim()]))
    })
}

fn localize_segment(segment: &str, lang: Language) -> String {
    let trimmed = segment.trim();
    let is_letter = |b: &u8| b.is_ascii_alphabetic();
    if !trimmed
        .as_bytes()
        .windows(2)
        .any(|w| w.iter().all(is_letter))
    {
        return segment.to_string();
    }
    // Same words in the UI language (English): keep the provider's casing.
    let text = translate_segment(trimmed, lang)
        .filter(|t| t.to_lowercase() != trimmed.to_lowercase())
        .unwrap_or_else(|| segment.to_string());
    localize_dates(&text, lang)
}

/// A provider detail line in the UI language; " · "-joined parts are
/// translated one by one.
pub fn localize_provider_text(text: &str, lang: Language) -> String {
    if let Some(key) = find(SENTENCES, &text.trim().to_lowercase()) {
        return get_text(lang, key);
    }
    let parts: Vec<String> = text
        .split(" · ")
        .map(|segment| localize_segment(segment, lang))
        .collect();
    parts.join(" · ")
}

/// A provider's English reset description in the UI language. Only text that
/// starts with "Resets" reads as a reset; anything else ("ends 6/9/2026",
/// "Daily usage") is a provider line of its own.
pub fn localize_reset_description(description: &str, lang: Language) -> Option<String> {
    let trimmed = description.trim();
    if trimmed.is_empty() {
        return None;
    }
    if lang == Language::English {
        return Some(description.to_string());
    }
    if ["reset", "resets"]
        .iter()
        .any(|w| trimmed.eq_ignore_ascii_case(w))
    {
        return Some(get_text(lang, K::DetailCostResets));
    }
    let after = |prefixes: [&str; 2]| prefixes.iter().find_map(|p| strip_prefix_ci(trimmed, p));
    if let Some(body) = after(["resets in ", "reset in "]) {
        return Some(localize_reset_countdown(body.trim(), lang));
    }
    let Some(body) = after(["resets ", "reset "]) else {
        return Some(localize_provider_text(trimmed, lang));
    };
    let body = body.trim();
    Some(match strip_prefix_ci(body, "at ") {
        Some(time) => format_locale(lang, K::ResetsAtTime, &[&localize_dates(time.trim(), lang)]),
        None => format_locale(lang, K::ResetsAtLabel, &[&localize_dates(body, lang)]),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_lines_are_translated_and_values_kept() {
        let zh = |text: &str| localize_provider_text(text, Language::Chinese);
        for text in [
            "$5.00 left",
            "1,234 / 5,000 credits",
            "Expires in 3d 4h",
            "12 of 50 credits",
        ] {
            let out = zh(text);
            assert!(
                !out.bytes().any(|b| b.is_ascii_alphabetic()),
                "{text} -> {out}"
            );
        }
        assert!(zh("$5.00 left").contains("$5.00"));
        assert!(zh("5 minutes used").contains('5'));
        assert_eq!(
            zh("$5.00 left · Acme Corp"),
            format!("{} · Acme Corp", zh("$5.00 left"))
        );
        assert_eq!(zh("$5.00"), "$5.00");
        assert_eq!(zh("Résumé 你好"), "Résumé 你好");
    }

    #[test]
    fn english_keeps_the_provider_wording() {
        for text in [
            "$5.00 Left",
            "Pay as you go",
            "Resets in 2h 10m",
            "Expires Jan 5, 2027",
        ] {
            assert_eq!(localize_provider_text(text, Language::English), text);
        }
    }

    #[test]
    fn every_line_shape_compiles_and_fills_its_template() {
        for (pattern, key) in PATTERNS {
            let groups = regex(pattern).captures_len() - 1;
            let slots = get_text(Language::English, *key).matches("{}").count();
            assert_eq!(groups, slots, "{pattern}");
        }
    }

    #[test]
    fn dates_follow_the_language_and_keep_the_zone() {
        let dates = |text: &str, lang| localize_dates(text, lang);
        assert_eq!(
            dates("Jan 5 at 3:04 PM UTC", Language::Chinese),
            "1月5日 15:04 UTC"
        );
        assert_eq!(dates("Jan 5, 2027", Language::Russian), "5 янв. 2027 г.");
        assert_eq!(dates("Feb 31", Language::Russian), "Feb 31");
        assert_eq!(
            dates("Jan 5 at 3:04 PM", Language::English),
            "Jan 5 at 3:04 PM"
        );
    }

    #[test]
    fn reset_descriptions_are_translated() {
        let reset = |text: &str, lang| localize_reset_description(text, lang).unwrap();
        assert_eq!(
            reset("Resets in 2h 10m", Language::English),
            "Resets in 2h 10m"
        );
        assert_eq!(
            reset("Resets in 2h 10m", Language::Chinese),
            "2 小时 10 分钟后重置"
        );
        assert_eq!(
            reset("Resets in 40 seconds", Language::Chinese),
            "1 分钟后重置"
        );
        assert_eq!(reset("Resets Jan 5", Language::Chinese), "重置 1月5日");
        assert_eq!(reset("Jan 5", Language::Chinese), "1月5日");
        for text in ["ends 6/9/2026", "renews in 14 days", "12 of 50 credits"] {
            assert_eq!(reset(text, Language::English), text);
            let zh = reset(text, Language::Chinese);
            assert_eq!(zh, localize_provider_text(text, Language::Chinese));
            assert!(!zh.contains("重置"), "{zh}");
            assert!(!zh.bytes().any(|b| b.is_ascii_alphabetic()), "{zh}");
        }
        assert_eq!(localize_reset_description(" ", Language::Chinese), None);
    }
}
