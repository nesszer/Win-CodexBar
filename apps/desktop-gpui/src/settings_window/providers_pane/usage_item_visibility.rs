//! Tauri: apps/desktop-tauri/src/surfaces/settings/providers/sections/UsageItemVisibilitySection.tsx.
//! Ported: window titles localized through `localize_window_label`, a port of Tauri `localizeWindowLabel` (lib/windowLabels.ts): the 199-entry `PROVIDER_LABEL_KEYS` table, the Claude scoped-weekly label, the Chinese duration labels, `X only`, `Team X`, `X balance`, hour and day counts, and the brand-name split. Restore-defaults clears the hidden ids.
//! Rows come from `usage_items::usage_item_rows`, a port of Tauri `usage_item_descriptors`: window rows, detail sections, Claude section rows (subscription, reset credits, Extra usage) and placeholders for hidden ids with no current data. Available rows show a localized title; unavailable rows show the not-fetched note. Rows that need the cost summary show a note when the cost summary is hidden. Hidden ids are saved through `hidden_usage_item_ids`, and restore-defaults clears them (disabled when nothing is hidden).
//! Window ids are `metric:` + the raw key (`primary`, `extra-<id>`), the same ids Tauri saves.

use super::usage_items::{UsageItemSource, usage_item_rows};
use super::*;
use crate::model::Lane;
use codexbar::locale::get_text;
use codexbar::settings::{CostSummaryDisplayStyle, Language};

/// Tauri `PROVIDER_LABEL_KEYS` (lib/windowLabels.ts, lines 49-247), generated from that file.
/// Lowercase label to locale key.
static PROVIDER_LABEL_KEYS: &[(&str, K)] = &[
    ("credits", K::CreditsLabel),
    ("balance", K::DetailCostBalance),
    ("remaining", K::DetailCostRemaining),
    ("spend", K::UsageSpendSpend),
    ("usage", K::ProviderUsage),
    ("requests", K::OpenAIChartRequests),
    ("tokens", K::OpenAIChartMetricTokens),
    ("quota", K::WindowLabelQuota),
    ("daily", K::WindowLabelDaily),
    ("budget", K::WindowLabelBudget),
    ("weekly quota", K::WindowLabelWeeklyQuota),
    ("monthly quota", K::WindowLabelMonthlyQuota),
    ("status", K::WindowLabelStatus),
    ("shared pool", K::WindowLabelSharedPool),
    ("reviews", K::WindowLabelReviews),
    ("premium", K::WindowLabelPremium),
    ("premium weekly", K::WindowLabelPremiumWeekly),
    ("plan", K::WindowLabelPlan),
    ("personal", K::WindowLabelPersonal),
    ("models", K::WindowLabelModels),
    ("billing", K::WindowLabelBilling),
    ("api key limit", K::WindowLabelApiKeyLimit),
    ("weekly cost", K::WindowLabelWeeklyCost),
    ("daily cost", K::WindowLabelDailyCost),
    ("cost", K::WindowLabelCost),
    ("voices", K::WindowLabelVoices),
    ("team budget", K::WindowLabelTeamBudget),
    ("personal budget", K::WindowLabelPersonalBudget),
    ("secondary budget", K::WindowLabelSecondaryBudget),
    ("subscription", K::WindowLabelSubscription),
    ("standard", K::WindowLabelStandard),
    ("shared credits", K::WindowLabelSharedCredits),
    ("plan credits", K::WindowLabelPlanCredits),
    ("monthly credits", K::WindowLabelMonthlyCredits),
    ("bonus credits", K::WindowLabelBonusCredits),
    ("personal credits", K::WindowLabelPersonalCredits),
    ("standard remaining", K::WindowLabelStandardRemaining),
    ("select remaining", K::WindowLabelSelectRemaining),
    ("remaining credits", K::WindowLabelRemainingCredits),
    ("notion credits", K::WindowLabelNotionCredits),
    ("add-on credits", K::WindowLabelAddOnCredits),
    ("savings", K::WindowLabelSavings),
    ("rolling", K::WindowLabelRolling),
    ("refresh", K::WindowLabelRefresh),
    ("rate limit", K::WindowLabelRateLimit),
    ("points", K::WindowLabelPoints),
    ("packages", K::WindowLabelPackages),
    ("overage", K::WindowLabelOverage),
    ("on-demand", K::WindowLabelOnDemand),
    ("memory", K::WindowLabelMemory),
    ("key allowance", K::WindowLabelKeyAllowance),
    ("edits", K::WindowLabelEdits),
    ("deployment", K::WindowLabelDeployment),
    ("daily free tokens", K::WindowLabelDailyFreeTokens),
    ("cycle", K::WindowLabelCycle),
    ("chat", K::WindowLabelChat),
    ("cash", K::WindowLabelCash),
    ("base", K::WindowLabelBase),
    ("agent usage", K::WindowLabelAgentUsage),
    ("version", K::WindowLabelVersion),
    ("project", K::WindowLabelProject),
    ("key", K::WindowLabelKey),
    ("email", K::WindowLabelEmail),
    ("account", K::WindowLabelAccount),
    ("organization", K::DevinOrganizationLabel),
    ("usage (last 7 days)", K::WindowLabelUsageLast7Days),
    ("monthly", K::ProviderLabelMonthly),
    ("hourly", K::ProviderLabelHourly),
    ("quarterly", K::ProviderLabelQuarterly),
    ("yearly", K::ProviderLabelYearly),
    ("lifetime", K::ProviderLabelLifetime),
    ("today", K::ProviderLabelToday),
    ("this month", K::ProviderTextThisMonth),
    ("this week", K::ProviderLabelThisWeek),
    ("total", K::ProviderLabelTotal),
    ("expires", K::ProviderLabelExpires),
    ("renews", K::ProviderLabelRenews),
    ("tokens today", K::ProviderLabelTokensToday),
    ("requests today", K::ProviderLabelRequestsToday),
    ("tokens (month)", K::ProviderLabelTokensMonth),
    ("requests (month)", K::ProviderLabelRequestsMonth),
    ("tokens (30 days)", K::ProviderLabelTokens30Days),
    ("spend today", K::ProviderLabelSpendToday),
    ("spend (30 days)", K::ProviderLabelSpend30Days),
    ("daily spend", K::ProviderLabelDailySpend),
    ("weekly spend", K::ProviderLabelWeeklySpend),
    ("monthly spend", K::ProviderLabelMonthlySpend),
    ("limit reset credits", K::ProviderLabelLimitResetCredits),
    ("cloud credits", K::ProviderLabelCloudCredits),
    ("claude duet credit", K::ProviderLabelClaudeDuetCredit),
    ("token pass", K::ProviderLabelTokenPass),
    ("remaining credit", K::ProviderLabelRemainingCredit),
    ("monthly reset", K::ProviderLabelMonthlyReset),
    ("5-hour window", K::ProviderLabelFiveHourWindow),
    ("token pass 5-hour", K::ProviderLabelTokenPass5Hour),
    ("monthly usage", K::ProviderLabelMonthlyUsage),
    ("token pass monthly", K::ProviderLabelTokenPassMonthly),
    ("reset credits", K::ProviderLabelResetCredits),
    ("additional credits", K::ProviderLabelAdditionalCredits),
    ("overage usage", K::ProviderLabelOverageUsage),
    ("overage cost", K::ProviderLabelOverageCost),
    ("total usage", K::ProviderLabelTotalUsage),
    ("orb usage", K::ProviderLabelOrbUsage),
    ("voice slots", K::ProviderLabelVoiceSlots),
    ("professional voices", K::ProviderLabelProfessionalVoices),
    ("voucher balance", K::ProviderLabelVoucherBalance),
    ("cash balance", K::ProviderLabelCashBalance),
    ("rewards", K::ProviderLabelRewards),
    ("reward expiry", K::ProviderLabelRewardExpiry),
    ("flex credits", K::ProviderLabelFlexCredits),
    ("event credits", K::ProviderLabelEventCredits),
    ("monthly plan", K::ProviderLabelMonthlyPlan),
    ("daily limit", K::ProviderLabelDailyLimit),
    ("uncollected", K::ProviderLabelUncollected),
    ("key inactive", K::ProviderLabelKeyInactive),
    ("credits used", K::ProviderLabelCreditsUsed),
    ("ai credits", K::ProviderLabelAiCredits),
    ("completions", K::ProviderLabelCompletions),
    ("additional budget", K::ProviderLabelAdditionalBudget),
    ("top model", K::ProviderLabelTopModel),
    ("credit", K::ProviderLabelCredit),
    ("user", K::ProviderLabelUser),
    ("team", K::ProviderLabelTeam),
    ("usage billing", K::ProviderLabelUsageBilling),
    ("period resets", K::ProviderLabelPeriodResets),
    ("cycle used", K::ProviderLabelCycleUsed),
    ("cycle remaining", K::ProviderLabelCycleRemaining),
    ("all-time key usage", K::ProviderLabelAllTimeKeyUsage),
    ("key spending limit", K::ProviderLabelKeySpendingLimit),
    ("your shared usage", K::ProviderLabelYourSharedUsage),
    ("rest of organization", K::ProviderLabelRestOfOrganization),
    ("reset", K::ProviderLabelReset),
    (
        "billable inference usage",
        K::ProviderLabelBillableInferenceUsage,
    ),
    ("gross inference usage", K::ProviderLabelGrossInferenceUsage),
    (
        "included inference amount",
        K::ProviderLabelIncludedInferenceAmount,
    ),
    ("spending limit", K::ProviderLabelSpendingLimit),
    ("prepaid balance", K::ProviderLabelPrepaidBalance),
    ("loaded", K::ProviderLabelLoaded),
    ("stored", K::ProviderLabelStored),
    ("subscription credits", K::ProviderLabelSubscriptionCredits),
    ("monthly grant", K::ProviderLabelMonthlyGrant),
    ("rollover credits", K::ProviderLabelRolloverCredits),
    ("top-up credits", K::ProviderLabelTopUpCredits),
    ("total usable", K::ProviderLabelTotalUsable),
    ("credits remaining", K::ProviderLabelCreditsRemaining),
    ("credits total added", K::ProviderLabelCreditsTotalAdded),
    ("credits balance", K::ProviderLabelCreditsBalance),
    ("api key remaining", K::ProviderLabelApiKeyRemaining),
    ("api key used", K::ProviderLabelApiKeyUsed),
    ("activity tokens", K::ProviderLabelActivityTokens),
    ("activity requests", K::ProviderLabelActivityRequests),
    ("activity models", K::ProviderLabelActivityModels),
    (
        "spend history (last 30 days)",
        K::ProviderLabelSpendHistory30Days,
    ),
    ("reset window", K::ProviderLabelResetWindow),
    ("left", K::ProviderLabelLeft),
    ("spent this month", K::ProviderLabelSpentThisMonth),
    ("credit balance", K::ProviderLabelCreditBalance),
    ("billing remaining", K::ProviderLabelBillingRemaining),
    ("on-demand balance", K::ProviderLabelOnDemandBalance),
    ("rate-limit remaining", K::ProviderLabelRateLimitRemaining),
    ("billing type", K::ProviderLabelBillingType),
    ("scope", K::ProviderLabelScope),
    (
        "subscription credits available",
        K::ProviderLabelSubscriptionCreditsAvailable,
    ),
    (
        "total credits available",
        K::ProviderLabelTotalCreditsAvailable,
    ),
    ("total credits", K::ProviderLabelTotalCredits),
    ("used this cycle", K::ProviderLabelUsedThisCycle),
    ("bank cap", K::ProviderLabelBankCap),
    ("next refill", K::ProviderLabelNextRefill),
    ("lifetime spend", K::ProviderLabelLifetimeSpend),
    ("tokens used today", K::ProviderLabelTokensUsedToday),
    ("daily allowance", K::ProviderLabelDailyAllowance),
    ("tokens remaining", K::ProviderLabelTokensRemaining),
    ("daily reset", K::ProviderLabelDailyReset),
    ("additional quota", K::ProviderLabelAdditionalQuota),
    ("token spend", K::ProviderLabelTokenSpend),
    ("spend limit", K::ProviderLabelSpendLimit),
    ("remaining budget", K::ProviderLabelRemainingBudget),
    ("pay-as-you-go balance", K::ProviderLabelPayAsYouGoBalance),
    ("observed", K::ProviderLabelObserved),
    ("applicable budgets", K::ProviderLabelApplicableBudgets),
    ("requests (last 7 days)", K::ProviderLabelRequestsLast7Days),
    ("tokens (last 7 days)", K::ProviderLabelTokensLast7Days),
    (
        "attributed spend (last 7 days)",
        K::ProviderLabelAttributedSpendLast7Days,
    ),
    (
        "cost coverage (last 7 days)",
        K::ProviderLabelCostCoverageLast7Days,
    ),
    ("default", K::ProviderLabelDefault),
    ("other models", K::ProviderLabelOtherModels),
    ("models (last 24 hours)", K::ProviderLabelModelsLast24Hours),
    ("models (last 30 days)", K::ProviderLabelModelsLast30Days),
    ("daily requests (utc)", K::ProviderLabelDailyRequestsUtc),
    ("daily routines", K::ProviderLabelDailyRoutines),
    ("oauth apps", K::ProviderLabelOAuthApps),
    ("extra usage", K::ProviderLabelExtraUsage),
    ("extra usage balance", K::ProviderLabelExtraUsageBalance),
    ("pass", K::ProviderLabelPass),
    ("gateway", K::ProviderLabelGateway),
    ("unknown", K::ProviderLabelUnknown),
    ("custom", K::ProviderLabelCustom),
    ("live usage", K::ProviderLabelLiveUsage),
    ("browser teams", K::ProviderLabelBrowserTeams),
    ("input tokens", K::ProviderLabelInputTokens),
    ("output tokens", K::ProviderLabelOutputTokens),
];

/// The locale key for a lowercased label in the table.
fn provider_label_key(lower: &str) -> Option<K> {
    PROVIDER_LABEL_KEYS
        .iter()
        .find(|(label, _)| *label == lower)
        .map(|(_, key)| *key)
}

/// Tauri `fill`: replaces each `{}` in turn with the next value.
fn fill(template: &str, values: &[&str]) -> String {
    values.iter().fold(template.to_string(), |text, value| {
        text.replacen("{}", value, 1)
    })
}

/// `s` without a trailing `suffix`, matched ASCII case-insensitively.
fn strip_suffix_ci<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let split = s.len().checked_sub(suffix.len())?;
    if !s.is_char_boundary(split) {
        return None;
    }
    let (head, tail) = s.split_at(split);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

/// The ASCII digits before `suffix`, e.g. `5` for `5-hour` with `-hour` (regex `^(\d+)-hour$`).
fn digits_before<'a>(s: &'a str, suffix: &str) -> Option<&'a str> {
    let head = s.strip_suffix(suffix)?;
    (!head.is_empty() && head.bytes().all(|b| b.is_ascii_digit())).then_some(head)
}

/// Tauri `dot_ok`: a JS `.` does not match a line terminator.
fn no_line_break(s: &str) -> bool {
    !s.chars()
        .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
}

fn brand_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')
}

/// Tauri brand head: `^[A-Z][\w.-]*(?: [A-Z0-9][\w.-]*)*$`, words joined by single spaces.
fn is_brand_head(head: &str) -> bool {
    head.split(' ').enumerate().all(|(i, word)| {
        let first_ok = match word.chars().next() {
            Some(c) if i == 0 => c.is_ascii_uppercase(),
            Some(c) => c.is_ascii_uppercase() || c.is_ascii_digit(),
            None => false,
        };
        first_ok && word.chars().all(brand_char)
    })
}

/// Tauri `genericLabel`: labels that need no brand split. `None` when nothing matches.
fn generic_label(trimmed: &str, lang: Language) -> Option<String> {
    let normalized = trimmed.to_lowercase();
    if let Some(key) = provider_label_key(&normalized) {
        return Some(get_text(lang, key));
    }
    match normalized.as_str() {
        "session" => return Some(get_text(lang, K::ProviderSessionLabel)),
        "weekly" => return Some(get_text(lang, K::ProviderWeeklyLabel)),
        _ => {}
    }
    if let Some(inner) = normalized
        .strip_prefix("session (")
        .and_then(|s| s.strip_suffix(')'))
        && digits_before(inner, "h").is_some()
    {
        return Some(format!(
            "{} ({inner})",
            get_text(lang, K::ProviderSessionLabel)
        ));
    }
    if let Some(n) = ["-hour", "-hours", " hour", " hours"]
        .iter()
        .find_map(|suffix| digits_before(&normalized, suffix))
    {
        return Some(fill(&get_text(lang, K::WindowLabelHours), &[n]));
    }
    let (key, n) = [
        (K::WindowLabelHourQuota, "-hour quota"),
        (K::WindowLabelDays, "-day"),
        (K::ProviderLabelHourLimit, " hour limit"),
        (K::ProviderLabelDayLimit, " day limit"),
    ]
    .into_iter()
    .find_map(|(key, suffix)| digits_before(&normalized, suffix).map(|n| (key, n)))?;
    Some(fill(&get_text(lang, key), &[n]))
}

/// Tauri `translateLabel`: generic labels, then the suffix rules and the brand split.
fn translate_label(trimmed: &str, lang: Language) -> Option<String> {
    if let Some(label) = generic_label(trimmed, lang) {
        return Some(label);
    }
    if let Some(model) =
        strip_suffix_ci(trimmed, " only").filter(|m| !m.is_empty() && no_line_break(m))
    {
        return Some(fill(&get_text(lang, K::ProviderLabelModelOnly), &[model]));
    }
    if let Some(name) = trimmed.strip_prefix("Team ")
        && name.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit())
        && no_line_break(name)
    {
        return Some(fill(&get_text(lang, K::ProviderLabelTeamNamed), &[name]));
    }
    if let Some(head) =
        strip_suffix_ci(trimmed, " balance").filter(|h| !h.is_empty() && no_line_break(h))
    {
        return Some(fill(&get_text(lang, K::ProviderTextBalanceSuffix), &[head]));
    }
    brand_split(trimmed, lang)
}

/// Tauri `translateLabel` brand split: a brand head, then a rest that generic labels translate.
fn brand_split(trimmed: &str, lang: Language) -> Option<String> {
    let words: Vec<&str> = trimmed.split_whitespace().collect();
    for split in 1..words.len() {
        let head = words[..split].join(" ");
        if !is_brand_head(&head) || generic_label(&head, lang).is_some() {
            continue;
        }
        let rest = words[split..].join(" ");
        if !rest.starts_with(|c: char| c.is_ascii_uppercase() || c.is_ascii_digit()) {
            continue;
        }
        if let Some(tail) = generic_label(&rest, lang) {
            return Some(format!("{head} {tail}"));
        }
    }
    None
}

/// Tauri `localizeProviderLabel`: the translated label, or `raw` when nothing changes.
fn localize_provider_label(raw: &str, lang: Language) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return raw.to_string();
    }
    match translate_label(trimmed, lang) {
        Some(localized) if localized.to_lowercase() != trimmed.to_lowercase() => localized,
        _ => raw.to_string(),
    }
}

/// Port of Tauri `localizeWindowLabel`. `lang` is the translator's language (Tauri `t`).
/// `language`, `minutes` and `window_id` are the caller's arguments; only the Chinese duration
/// rule and the scoped-weekly rule read them.
pub(crate) fn localize_window_label(
    raw: &str,
    lang: Language,
    language: Option<Language>,
    minutes: Option<f64>,
    window_id: Option<&str>,
) -> String {
    let trimmed = raw.trim();
    let normalized = trimmed.to_lowercase();
    if window_id.is_some_and(|id| id.starts_with("claude-weekly-scoped-")) {
        let model = match strip_suffix_ci(trimmed, "only") {
            Some(head) if head.ends_with(char::is_whitespace) => head.trim(),
            _ => trimmed,
        };
        return fill(&get_text(lang, K::ClaudeScopedWeeklyLabel), &[model]);
    }
    if language == Some(Language::Chinese)
        && normalized == "session"
        && let Some(m) = minutes
    {
        if m == 7.0 * 24.0 * 60.0 {
            return get_text(lang, K::ProviderWeeklyLabel);
        }
        if (60.0..=720.0).contains(&m) && m % 60.0 == 0.0 {
            return format!("{} 小时", m / 60.0);
        }
    }
    match normalized.as_str() {
        "session" => get_text(lang, K::ProviderSessionLabel),
        "weekly" => get_text(lang, K::ProviderWeeklyLabel),
        "monthly" => get_text(lang, K::ProviderMonthly),
        _ => localize_provider_label(raw, lang),
    }
}

impl SettingsView {
    /// The title shown in the usage list: a translated label, or the raw title.
    fn window_title_label(&self, raw: &str) -> SharedString {
        localize_window_label(raw, self.lang(), None, None, None).into()
    }

    pub(crate) fn prov_usage_item_visibility(&self, id: ProviderId, cx: &mut Context<Self>) -> Div {
        let pal = self.pal;
        // (raw key, label). Keys match Tauri lib/usageItemVisibility.ts; rows add the `metric:` prefix.
        let mut windows: Vec<(String, String)> = Vec::new();
        let provider = self
            .providers
            .providers
            .iter()
            .find(|p| p.id == id.cli_name());
        if let Some(provider) = provider {
            for (title, w, lane) in &provider.windows {
                let key = match lane {
                    Lane::Primary => "primary".to_string(),
                    Lane::Secondary => "secondary".to_string(),
                    Lane::Tertiary if title == "Model-specific" => "model-specific".to_string(),
                    Lane::Tertiary => "tertiary".to_string(),
                    Lane::Extra => match w.extra_id.as_deref() {
                        Some(e) => format!("extra-{e}"),
                        None => continue,
                    },
                };
                if !windows.iter().any(|(k, _)| *k == key) {
                    windows.push((key, title.clone()));
                }
            }
        }
        let hidden = self.settings.hidden_usage_item_ids(id);
        let detail = crate::model::provider_detail(id.cli_name());
        let source = UsageItemSource {
            windows: &windows,
            detail: detail.as_ref(),
            is_claude: id.cli_name() == "claude",
            cost_present: provider.is_some_and(|p| p.cost.is_some()),
            source_label: provider.map_or("", |p| p.source_label.as_str()),
            hidden: &hidden,
            lang: self.lang(),
            hide_personal_info: self.settings.hide_personal_info,
        };
        let rows = usage_item_rows(&source);
        if rows.is_empty() {
            return div().hidden();
        }
        let cost_summary_hidden = matches!(
            self.settings.cost_summary_display_style,
            CostSummaryDisplayStyle::Hidden
        );
        let mut list = div().flex().flex_col().gap(px(2.0));
        for (n, row) in rows.iter().enumerate() {
            let key = row.id.clone();
            let visible = !hidden.contains(&key);
            let check = div()
                .flex_none()
                .size(px(14.0))
                .rounded(px(3.0))
                .border_1()
                .flex()
                .items_center()
                .justify_center();
            let check = if visible {
                check
                    .bg(rgb(pal.accent))
                    .border_color(rgb(pal.accent))
                    .child(div().size(px(6.0)).rounded(px(1.0)).bg(rgb(pal.ink)))
            } else {
                check.border_color(rgb(pal.text_2))
            };
            let label = if row.available {
                self.window_title_label(&row.title)
            } else {
                row.title.clone().into()
            };
            let mut line = div().flex().flex_col().gap(px(2.0)).child(label.clone());
            if !row.available {
                line = line.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(pal.text_2))
                        .child(self.t(K::ProviderUsageNotFetchedYet)),
                );
            } else if row.requires_cost_summary && cost_summary_hidden {
                line = line.child(
                    div()
                        .text_size(px(11.0))
                        .text_color(rgb(pal.text_2))
                        .child(self.t(K::UsageItemHiddenByCostSummary)),
                );
            }
            let row_el = div()
                .id(SharedString::from(format!(
                    "usage-item-{}-{n}",
                    id.cli_name()
                )))
                .flex()
                .items_center()
                .gap(px(8.0))
                .py(px(4.0))
                .text_size(px(12.5))
                .text_color(rgb(pal.text))
                .role(Role::CheckBox)
                .aria_label(label)
                .aria_toggled(if visible {
                    Toggled::True
                } else {
                    Toggled::False
                })
                .child(check)
                .child(line)
                .on_press(cx.listener({
                    let key = key.clone();
                    move |this, _, _, cx| {
                        let key = key.clone();
                        this.update(cx, move |s| {
                            let mut ids = s.hidden_usage_item_ids(id);
                            if ids.contains(&key) {
                                ids.retain(|v| *v != key);
                            } else {
                                ids.push(key);
                            }
                            ids.sort();
                            s.set_hidden_usage_item_ids(id, ids);
                        })
                    }
                }));
            list = list.child(row_el);
        }
        let restore = Self::button_in(
            pal,
            "usage-restore-defaults",
            self.t(K::ProviderRestoreDefaults),
            false,
        );
        let restore = if hidden.is_empty() {
            restore.opacity(0.5)
        } else {
            restore.on_press(cx.listener(move |this, _, _, cx| {
                this.update(cx, move |s| s.set_hidden_usage_item_ids(id, Vec::new()))
            }))
        };
        let body = div()
            .flex()
            .flex_col()
            .gap(px(8.0))
            .child(list)
            .child(div().flex().justify_end().child(restore));
        Self::group_in(
            pal,
            Some(self.t(K::ProviderVisibleUsageItems)),
            vec![body.into_any_element()],
            Some(
                self.t(K::ProviderVisibleUsageItemsFooter)
                    .into_any_element(),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn provider_label_table_maps_sample_entries_to_locale_keys() {
        let samples = [
            ("credits", K::CreditsLabel),
            ("balance", K::DetailCostBalance),
            ("remaining", K::DetailCostRemaining),
            ("spend", K::UsageSpendSpend),
            ("usage", K::ProviderUsage),
            ("requests", K::OpenAIChartRequests),
            ("tokens", K::OpenAIChartMetricTokens),
            ("quota", K::WindowLabelQuota),
            ("daily", K::WindowLabelDaily),
            ("budget", K::WindowLabelBudget),
        ];
        for (label, key) in samples {
            assert_eq!(provider_label_key(label), Some(key), "{label}");
        }
    }

    #[test]
    fn localize_window_label_matches_tauri_rules() {
        let en = Language::English;
        let text = |key: K| get_text(en, key);
        let plain = |raw: &str| localize_window_label(raw, en, None, None, None);
        assert_eq!(plain("Session"), text(K::ProviderSessionLabel));
        assert_eq!(plain("Credits"), text(K::CreditsLabel));
        assert_eq!(
            plain("Session (5h)"),
            format!("{} (5h)", text(K::ProviderSessionLabel))
        );
        assert_eq!(plain("5-hour"), fill(&text(K::WindowLabelHours), &["5"]));
        assert_eq!(
            plain("7 day limit"),
            fill(&text(K::ProviderLabelDayLimit), &["7"])
        );
        // English "Pro balance" is the same words, so Tauri keeps the raw casing.
        assert_eq!(plain("Pro BALANCE"), "Pro BALANCE");
        assert_eq!(
            localize_window_label("Pro BALANCE", Language::Chinese, None, None, None),
            fill(
                &get_text(Language::Chinese, K::ProviderTextBalanceSuffix),
                &["Pro"]
            )
        );
        assert_eq!(
            plain("Team Acme"),
            fill(&text(K::ProviderLabelTeamNamed), &["Acme"])
        );
        assert_eq!(plain("Team credits"), "Team credits");
        assert_eq!(plain("Gemini Pro"), "Gemini Pro");
        assert_eq!(
            localize_window_label(
                "Opus only",
                en,
                None,
                None,
                Some("claude-weekly-scoped-opus")
            ),
            fill(&text(K::ClaudeScopedWeeklyLabel), &["Opus"]),
        );
    }

    #[test]
    fn localize_window_label_chinese_durations_need_the_chinese_language() {
        let zh = Language::Chinese;
        let zh_text = |key: K| get_text(zh, key);
        let chinese =
            |minutes: f64| localize_window_label("Session", zh, Some(zh), Some(minutes), None);
        assert_eq!(chinese(300.0), "5 小时");
        assert_eq!(chinese(10080.0), zh_text(K::ProviderWeeklyLabel));
        assert_eq!(chinese(90.0), zh_text(K::ProviderSessionLabel));
        assert_eq!(
            localize_window_label("Session", zh, None, Some(300.0), None),
            zh_text(K::ProviderSessionLabel),
        );
    }
}
