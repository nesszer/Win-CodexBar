//! Display-only projection of parsed cswap rows.
//!
//! Projection is where external identity and status become the provider-neutral
//! snapshot the UI and CLI consume. Identity is the source-issued numeric slot
//! (`<source>:<slot>`), never email or credential-derived values, and
//! personal information collapses to `Account N` ordinals when hidden.

use chrono::{Datelike, TimeZone, Utc};
use serde::Serialize;

use super::{
    ClaudeSwapAccountList, ClaudeSwapAccountRow, ClaudeSwapAccountSource,
    ClaudeSwapHistoricalUsage, ClaudeSwapScopedWindow, ClaudeSwapSessionForecastDto,
    ClaudeSwapSpendWindow, ClaudeSwapUsageMeasurement, ClaudeSwapUsageStatus,
    ClaudeSwapUsageWindow,
};

pub const HISTORICAL_USAGE_PROVENANCE: &str = "source_reported_last_good";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeSwapAccountAction {
    Switch,
    Reauthenticate,
}

/// Bridge-facing external account row. Identity is the source-issued numeric
/// slot (`claude-swap:<slot>` or `tcr:<slot>`), never email or
/// credential-derived values.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapAccount {
    pub id: String,
    /// The tool that reported the row; also the card's source label.
    pub source: ClaudeSwapAccountSource,
    pub slot: u32,
    pub label: String,
    pub email: Option<String>,
    pub organization: Option<String>,
    pub alias: Option<String>,
    pub is_active: bool,
    pub action: Option<ClaudeSwapAccountAction>,
    pub is_disabled: bool,
    pub status: String,
    pub error: Option<String>,
    pub five_hour: Option<ClaudeSwapUsageWindowDto>,
    pub seven_day: Option<ClaudeSwapUsageWindowDto>,
    pub scoped: Vec<ClaudeSwapScopedWindowDto>,
    pub spend: Option<ClaudeSwapSpendWindowDto>,
    /// When the live measurement above was fetched (claude-swap's per-account
    /// cache can be minutes old). `None` when the row reported no live usage.
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub usage_fetched_at: Option<chrono::DateTime<chrono::Utc>>,
    pub historical_usage: Option<ClaudeSwapHistoricalUsageDto>,
    /// Filled by [`super::attach_session_forecasts`]; projection alone never
    /// has the account's history.
    pub session_equivalent_forecast: Option<ClaudeSwapSessionForecastDto>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapUsageWindowDto {
    pub used_percent: f64,
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapScopedWindowDto {
    pub name: String,
    pub used_percent: f64,
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapSpendWindowDto {
    pub used: f64,
    pub limit: f64,
    pub used_percent: f64,
    pub currency_code: Option<String>,
    #[cfg_attr(feature = "ts", ts(as = "Option<String>"))]
    pub resets_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(
    feature = "ts",
    derive(ts_rs::TS),
    ts(export_to = "../../src/types/generated/")
)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeSwapHistoricalUsageDto {
    pub five_hour: Option<ClaudeSwapUsageWindowDto>,
    pub seven_day: Option<ClaudeSwapUsageWindowDto>,
    pub scoped: Vec<ClaudeSwapScopedWindowDto>,
    pub spend: Option<ClaudeSwapSpendWindowDto>,
    #[cfg_attr(feature = "ts", ts(as = "String"))]
    pub fetched_at: chrono::DateTime<chrono::Utc>,
    pub provenance: &'static str,
}

fn normalized_email(email: &str) -> String {
    email.trim().to_lowercase()
}

fn collision_labels(rows: &[&ClaudeSwapAccountRow]) -> Vec<String> {
    let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for email in rows.iter().map(|row| normalized_email(&row.email)) {
        if !email.is_empty() {
            *counts.entry(email).or_default() += 1;
        }
    }
    let duplicates = counts
        .into_iter()
        .filter(|(_, count)| *count > 1)
        .map(|(email, _)| email)
        .collect::<std::collections::HashSet<_>>();

    let labels = rows
        .iter()
        .map(|row| candidate_label(row, &duplicates))
        .collect::<Vec<_>>();
    let mut label_counts: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for (row, label) in rows.iter().zip(labels.iter()) {
        if row.alias.is_none() && duplicates.contains(&normalized_email(&row.email)) {
            *label_counts.entry(label.to_lowercase()).or_default() += 1;
        }
    }
    rows.iter()
        .zip(labels)
        .map(|(row, label)| {
            let colliding = row.alias.is_none()
                && duplicates.contains(&normalized_email(&row.email))
                && label_counts
                    .get(&label.to_lowercase())
                    .is_some_and(|count| *count > 1);
            if colliding {
                format!("{label} · Account {}", row.number)
            } else {
                label
            }
        })
        .collect()
}

fn candidate_label(
    row: &ClaudeSwapAccountRow,
    duplicates: &std::collections::HashSet<String>,
) -> String {
    if let Some(alias) = &row.alias {
        return alias.clone();
    }
    if row.email.is_empty() {
        return format!("Account {}", row.number);
    }
    if !duplicates.contains(&normalized_email(&row.email)) {
        return row.email.clone();
    }
    if !row.organization_name.is_empty() {
        return format!("{} · {}", row.email, row.organization_name);
    }
    format!("{} · Account {}", row.email, row.number)
}

fn error_text_for(row: &ClaudeSwapAccountRow, source: ClaudeSwapAccountSource) -> Option<String> {
    let tool = source.label();
    match row.usage_status {
        ClaudeSwapUsageStatus::Ok => {
            if !row.usage.is_empty() {
                None
            } else {
                Some("No usage windows reported.".to_string())
            }
        }
        ClaudeSwapUsageStatus::TokenExpired => Some(format!(
            "Token expired. Switch to this account in {tool} to refresh it."
        )),
        ClaudeSwapUsageStatus::ReloginRequired => Some(format!(
            "Re-login required. Re-authenticate this account in {tool}."
        )),
        ClaudeSwapUsageStatus::ApiKey => {
            Some("API-key account; subscription usage is unavailable.".to_string())
        }
        ClaudeSwapUsageStatus::KeychainUnavailable => Some(format!(
            "{tool} could not read the active account's Keychain entry."
        )),
        ClaudeSwapUsageStatus::NoCredentials => {
            Some(format!("No stored credentials. Sign in again with {tool}."))
        }
        ClaudeSwapUsageStatus::ForeignCredential => Some(format!(
            "{tool} reports the live credential belongs to a different account. Re-authenticate this account in {tool} to restore its saved login."
        )),
        ClaudeSwapUsageStatus::Unavailable => Some("Usage unavailable.".to_string()),
        ClaudeSwapUsageStatus::Unknown => Some(format!("Unrecognized {tool} status.")),
    }
}

fn to_window(window: &Option<ClaudeSwapUsageWindow>) -> Option<ClaudeSwapUsageWindowDto> {
    window.as_ref().map(|window| ClaudeSwapUsageWindowDto {
        used_percent: window.used_percent,
        resets_at: window.resets_at,
    })
}

fn to_scoped_window(window: &ClaudeSwapScopedWindow) -> ClaudeSwapScopedWindowDto {
    ClaudeSwapScopedWindowDto {
        name: window.name.clone(),
        used_percent: window.used_percent,
        resets_at: window.resets_at,
    }
}

fn to_spend(spend: &Option<ClaudeSwapSpendWindow>) -> Option<ClaudeSwapSpendWindowDto> {
    spend.as_ref().map(|spend| ClaudeSwapSpendWindowDto {
        used: spend.used,
        limit: spend.limit,
        used_percent: spend.used_percent,
        currency_code: spend.currency_code.clone(),
        resets_at: spend.resets_at,
    })
}

fn to_measurement(
    measurement: &ClaudeSwapUsageMeasurement,
    fetched_at: chrono::DateTime<chrono::Utc>,
) -> ClaudeSwapHistoricalUsageDto {
    ClaudeSwapHistoricalUsageDto {
        five_hour: to_window(&measurement.five_hour),
        seven_day: to_window(&measurement.seven_day),
        scoped: measurement.scoped.iter().map(to_scoped_window).collect(),
        spend: to_spend(&measurement.spend),
        fetched_at,
        provenance: HISTORICAL_USAGE_PROVENANCE,
    }
}

fn to_historical_usage(
    historical: &Option<ClaudeSwapHistoricalUsage>,
) -> Option<ClaudeSwapHistoricalUsageDto> {
    historical
        .as_ref()
        .map(|historical| to_measurement(&historical.measurement, historical.fetched_at))
}

/// Action a row offers within `list`. Read-only adapters
/// (`supports_account_switching == false`) and sources that never switch (tcr)
/// offer none: usage, details and the active marker still render, but
/// switching and re-authentication do not.
pub fn action_for_account(
    list: &ClaudeSwapAccountList,
    row: &ClaudeSwapAccountRow,
    source: ClaudeSwapAccountSource,
) -> Option<ClaudeSwapAccountAction> {
    if !list.supports_account_switching || !source.supports_switching() {
        None
    } else if row.is_active {
        (row.usage_status == ClaudeSwapUsageStatus::ForeignCredential)
            .then_some(ClaudeSwapAccountAction::Reauthenticate)
    } else if row.usage_status.can_switch_to() {
        Some(ClaudeSwapAccountAction::Switch)
    } else {
        None
    }
}

/// Project parsed rows into the provider-neutral account snapshot consumed by
/// the settings UI. When personal information is hidden, labels collapse to
/// stable `Account N` ordinals and identity is omitted from the bridge payload.
pub fn project_accounts(
    list: &ClaudeSwapAccountList,
    source: ClaudeSwapAccountSource,
    hide_personal_info: bool,
) -> Vec<ClaudeSwapAccount> {
    let mut ordered = list.accounts.iter().collect::<Vec<_>>();
    ordered.sort_by(|lhs, rhs| {
        if lhs.is_active != rhs.is_active {
            return rhs.is_active.cmp(&lhs.is_active);
        }
        lhs.number.cmp(&rhs.number)
    });
    let labels = collision_labels(&ordered);

    ordered
        .into_iter()
        .zip(labels)
        .map(|(row, label)| {
            let display_label = if hide_personal_info {
                format!("Account {}", row.number)
            } else {
                label
            };
            let action = action_for_account(list, row, source);
            ClaudeSwapAccount {
                id: format!("{}:{}", source.label(), row.number),
                source,
                slot: row.number,
                label: display_label,
                email: if hide_personal_info || row.email.is_empty() {
                    None
                } else {
                    Some(row.email.clone())
                },
                organization: if hide_personal_info || row.organization_name.is_empty() {
                    None
                } else {
                    Some(row.organization_name.clone())
                },
                alias: if hide_personal_info {
                    None
                } else {
                    row.alias.clone()
                },
                is_active: row.is_active,
                action,
                is_disabled: row.is_disabled,
                status: row.usage_status.as_label().to_string(),
                error: error_text_for(row, source),
                five_hour: to_window(&row.usage.five_hour),
                seven_day: to_window(&row.usage.seven_day),
                scoped: row.usage.scoped.iter().map(to_scoped_window).collect(),
                spend: to_spend(&row.usage.spend),
                usage_fetched_at: row.usage_fetched_at,
                historical_usage: to_historical_usage(&row.historical_usage),
                session_equivalent_forecast: None,
            }
        })
        .collect()
}

const FIVE_HOUR_MINUTES: i64 = 300;
const SEVEN_DAY_MINUTES: i64 = 10080;

/// Retire usage that no longer describes the account's current window, in
/// place. Run it right after [`project_accounts`]; the raw list is untouched.
///
/// `ok` keeps its live values. `unavailable` keeps only windows that still
/// reset in the future while one of them is exhausted; otherwise its last good
/// numbers move to `historical_usage`. Other statuses drop their live values.
/// Historical windows then expire at their reset, or by age when the source
/// gave no reset.
pub fn expire_stale_usage(accounts: &mut [ClaudeSwapAccount], now: chrono::DateTime<chrono::Utc>) {
    for account in accounts.iter_mut() {
        if account.status == ClaudeSwapUsageStatus::Unavailable.as_label() {
            retire_unavailable(account, now);
        } else if account.status != ClaudeSwapUsageStatus::Ok.as_label() {
            clear_live(account);
        }
        expire_historical(account, now);
    }
}

fn retire_unavailable(account: &mut ClaudeSwapAccount, now: chrono::DateTime<chrono::Utc>) {
    if is_exhausted(account, now) {
        account.five_hour = account
            .five_hour
            .take()
            .filter(|window| is_future_reset(window.resets_at, now));
        account.seven_day = account
            .seven_day
            .take()
            .filter(|window| is_future_reset(window.resets_at, now));
        account
            .scoped
            .retain(|window| is_future_reset(window.resets_at, now));
        account.spend = match account.usage_fetched_at {
            Some(_) => account
                .spend
                .take()
                .filter(|spend| is_future_reset(spend.resets_at, now)),
            None => None,
        };
        account.historical_usage = None;
    } else if account.historical_usage.is_some() {
        clear_live(account);
    } else if let Some(fetched_at) = account.usage_fetched_at {
        account.historical_usage = Some(ClaudeSwapHistoricalUsageDto {
            five_hour: account.five_hour.take(),
            seven_day: account.seven_day.take(),
            scoped: std::mem::take(&mut account.scoped),
            spend: account.spend.take(),
            fetched_at,
            provenance: HISTORICAL_USAGE_PROVENANCE,
        });
        clear_live(account);
    } else {
        clear_live(account);
    }
}

fn is_exhausted(account: &ClaudeSwapAccount, now: chrono::DateTime<chrono::Utc>) -> bool {
    let exhausted = |used_percent: f64, resets_at: Option<chrono::DateTime<chrono::Utc>>| {
        used_percent >= 100.0 && is_future_reset(resets_at, now)
    };
    account
        .five_hour
        .as_ref()
        .is_some_and(|window| exhausted(window.used_percent, window.resets_at))
        || account
            .seven_day
            .as_ref()
            .is_some_and(|window| exhausted(window.used_percent, window.resets_at))
        || account
            .scoped
            .iter()
            .any(|window| exhausted(window.used_percent, window.resets_at))
}

fn clear_live(account: &mut ClaudeSwapAccount) {
    account.five_hour = None;
    account.seven_day = None;
    account.scoped.clear();
    account.spend = None;
}

fn expire_historical(account: &mut ClaudeSwapAccount, now: chrono::DateTime<chrono::Utc>) {
    let Some(historical) = account.historical_usage.as_mut() else {
        return;
    };
    let fetched_at = historical.fetched_at;
    historical.five_hour = historical
        .five_hour
        .take()
        .filter(|window| window_is_live(window.resets_at, fetched_at, now, FIVE_HOUR_MINUTES));
    historical.seven_day = historical
        .seven_day
        .take()
        .filter(|window| window_is_live(window.resets_at, fetched_at, now, SEVEN_DAY_MINUTES));
    historical
        .scoped
        .retain(|window| window_is_live(window.resets_at, fetched_at, now, SEVEN_DAY_MINUTES));
    historical.spend = historical
        .spend
        .take()
        .filter(|spend| spend_is_live(spend.resets_at, fetched_at, now));
}

fn is_future_reset(
    resets_at: Option<chrono::DateTime<chrono::Utc>>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    resets_at.is_some_and(|resets_at| resets_at > now)
}

/// A window with a reset is live until it; one without lives for its length
/// from when it was fetched.
fn window_is_live(
    resets_at: Option<chrono::DateTime<chrono::Utc>>,
    fetched_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
    minutes: i64,
) -> bool {
    match resets_at {
        Some(resets_at) => resets_at > now,
        None => now - fetched_at < chrono::Duration::minutes(minutes),
    }
}

/// A spend window with a reset is live until it; one without lives until the
/// start of the UTC month after it was fetched.
fn spend_is_live(
    resets_at: Option<chrono::DateTime<chrono::Utc>>,
    fetched_at: chrono::DateTime<chrono::Utc>,
    now: chrono::DateTime<chrono::Utc>,
) -> bool {
    match resets_at {
        Some(resets_at) => resets_at > now,
        None => now < next_month_start(fetched_at),
    }
}

fn next_month_start(at: chrono::DateTime<chrono::Utc>) -> chrono::DateTime<chrono::Utc> {
    let (year, month) = if at.month() == 12 {
        (at.year() + 1, 1)
    } else {
        (at.year(), at.month() + 1)
    };
    Utc.with_ymd_and_hms(year, month, 1, 0, 0, 0)
        .single()
        .unwrap_or(at)
}

#[cfg(test)]
mod tests {
    use super::super::parse_account_list;
    use super::*;
    use serde_json::json;

    fn list_fixture() -> ClaudeSwapAccountList {
        let raw = json!({
            "schemaVersion": 1,
            "activeAccountNumber": 2,
            "accounts": [
                {
                    "number": 1,
                    "email": "same@example.com",
                    "organizationName": "Work",
                    "active": false,
                    "usageStatus": "ok",
                    "usage": { "fiveHour": { "pct": 10.0 } }
                },
                {
                    "number": 2,
                    "email": "same@example.com",
                    "organizationName": "Personal",
                    "active": true,
                    "usageStatus": "ok",
                    "usage": { "fiveHour": { "pct": 81.0 } }
                },
                {
                    "number": 3,
                    "email": "expired@example.com",
                    "organizationName": "",
                    "alias": "Backup",
                    "active": false,
                    "usageStatus": "token_expired"
                }
            ]
        });
        parse_account_list(&raw.to_string()).unwrap()
    }

    /// Parse and project a list holding only `account`.
    fn project_one(account: serde_json::Value, active: Option<u32>) -> ClaudeSwapAccount {
        let raw = json!({
            "schemaVersion": 1,
            "activeAccountNumber": active,
            "accounts": [account]
        });
        let parsed = parse_account_list(&raw.to_string()).unwrap();
        project_accounts(&parsed, ClaudeSwapAccountSource::ClaudeSwap, false).remove(0)
    }

    #[test]
    fn same_email_accounts_get_distinct_stable_ids_and_labels() {
        let projected =
            project_accounts(&list_fixture(), ClaudeSwapAccountSource::ClaudeSwap, false);
        // Active row sorts first.
        assert_eq!(projected[0].id, "claude-swap:2");
        let work = projected.iter().find(|a| a.slot == 1).unwrap();
        let personal = projected.iter().find(|a| a.slot == 2).unwrap();
        assert_ne!(work.id, personal.id);
        assert_eq!(work.label, "same@example.com · Work");
        assert_eq!(personal.label, "same@example.com · Personal");
        // Alias wins over email and expired slots are not actionable.
        let backup = projected.iter().find(|a| a.slot == 3).unwrap();
        assert_eq!(backup.label, "Backup");
        assert!(backup.action.is_none());
        assert_eq!(personal.status, "ok");
        assert!(
            projected
                .iter()
                .find(|a| a.slot == 1)
                .unwrap()
                .action
                .is_some()
        );
    }

    #[test]
    fn read_only_adapter_suppresses_actions_but_keeps_usage_and_active_marker() {
        let mut list = list_fixture();
        assert!(list.supports_account_switching);
        list.supports_account_switching = false;
        list.accounts[1].usage_status = ClaudeSwapUsageStatus::ForeignCredential;

        let projected = project_accounts(&list, ClaudeSwapAccountSource::ClaudeSwap, false);
        assert_eq!(projected.len(), 3);
        assert!(projected.iter().all(|account| account.action.is_none()));
        // Active marker, identity and usage remain.
        assert!(projected[0].is_active);
        assert_eq!(projected[0].slot, 2);
        assert_eq!(projected[0].status, "foreign_credential");
        let inactive = projected.iter().find(|a| a.slot == 1).unwrap();
        assert_eq!(inactive.email.as_deref(), Some("same@example.com"));
        assert_eq!(inactive.five_hour.as_ref().unwrap().used_percent, 10.0);
    }

    #[test]
    fn supporting_adapter_keeps_row_actions() {
        let projected =
            project_accounts(&list_fixture(), ClaudeSwapAccountSource::ClaudeSwap, false);
        let actionable = projected.iter().find(|a| a.slot == 1).unwrap();
        assert_eq!(actionable.action, Some(ClaudeSwapAccountAction::Switch));
    }

    #[test]
    fn hiding_personal_info_collapses_to_ordinals() {
        let projected =
            project_accounts(&list_fixture(), ClaudeSwapAccountSource::ClaudeSwap, true);
        let ids = projected
            .iter()
            .map(|account| account.id.as_str())
            .collect::<std::collections::HashSet<_>>();
        assert_eq!(ids.len(), projected.len());
        for account in &projected {
            assert_eq!(account.label, format!("Account {}", account.slot));
            assert!(account.email.is_none());
            assert!(account.organization.is_none());
            assert!(account.alias.is_none());
        }
    }

    #[test]
    fn unknown_status_is_neither_echoed_nor_actionable() {
        let account = project_one(
            json!({
                "number": 1,
                "email": "x@example.com",
                "active": false,
                "usageStatus": "super_secret_token\u{1b}]0;leak\u{07}",
                "usage": { "fiveHour": { "pct": 1.0 } }
            }),
            None,
        );
        assert_eq!(account.status, "unknown");
        assert!(account.action.is_none());
        let error = account.error.as_deref().unwrap();
        assert!(!error.contains("super_secret_token"));
        assert!(!error.contains('\u{1b}'));
    }

    #[test]
    fn foreign_credentials_expose_explicit_reauthentication_action() {
        let account = project_one(
            json!({
                "number": 1,
                "email": "x@example.com",
                "active": true,
                "usageStatus": "foreign_credential"
            }),
            Some(1),
        );
        assert_eq!(
            account.action,
            Some(ClaudeSwapAccountAction::Reauthenticate)
        );
        assert!(
            account
                .error
                .as_deref()
                .unwrap()
                .contains("different account")
        );
    }

    #[test]
    fn historical_usage_is_typed_and_marked_as_source_reported() {
        let account = project_one(
            json!({
                "number": 1,
                "email": "x@example.com",
                "active": false,
                "usageStatus": "token_expired",
                "disabled": true,
                "lastGoodUsage": {
                    "fiveHour": { "pct": 42.0 },
                    "spend": { "used": 2.0, "limit": 20.0, "pct": 10.0, "currency": "USD" }
                },
                "lastGoodFetchedAt": "2026-09-12T00:45:00Z"
            }),
            None,
        );
        assert!(account.is_disabled);
        assert_eq!(
            account.historical_usage.as_ref().unwrap().provenance,
            HISTORICAL_USAGE_PROVENANCE
        );
        assert_eq!(
            account
                .historical_usage
                .as_ref()
                .unwrap()
                .five_hour
                .as_ref()
                .unwrap()
                .used_percent,
            42.0
        );
    }

    #[test]
    fn spend_only_ok_usage_is_not_reported_as_empty() {
        let account = project_one(
            json!({
                "number": 1,
                "email": "spend@example.com",
                "active": false,
                "usageStatus": "ok",
                "usage": {
                    "spend": { "used": 2.0, "limit": 20.0, "pct": 10.0 }
                }
            }),
            None,
        );
        assert!(account.spend.is_some());
        assert!(account.error.is_none());
    }

    /// tcr (teamclaude-rs) prints claude-swap's list schema v1 from
    /// `tcr list --json`; upstream's synthetic contract fixture.
    const TCR_FIXTURE: &str = include_str!("../../fixtures/claude/tcr-list-v1.json");

    #[test]
    fn tcr_fixture_parses_unchanged_as_a_pool_with_no_active_account_and_no_switching() {
        let list = parse_account_list(TCR_FIXTURE).unwrap();
        assert_eq!(list.active_account_number, None);
        assert!(!list.supports_account_switching);
        assert_eq!(
            list.accounts
                .iter()
                .map(|row| row.number)
                .collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5, 6]
        );
        assert!(list.accounts.iter().all(|row| !row.is_active));
        assert_eq!(
            list.accounts
                .iter()
                .filter(|row| row.is_disabled)
                .map(|row| row.number)
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
    }

    #[test]
    fn tcr_rows_project_with_their_own_identity_and_label_and_are_read_only() {
        let list = parse_account_list(TCR_FIXTURE).unwrap();
        let accounts = project_accounts(&list, ClaudeSwapAccountSource::Tcr, false);

        assert_eq!(
            accounts.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(),
            vec!["tcr:1", "tcr:2", "tcr:3", "tcr:4", "tcr:5", "tcr:6"]
        );
        assert!(accounts.iter().all(|a| {
            a.source == ClaudeSwapAccountSource::Tcr && !a.is_active && a.action.is_none()
        }));
        let alice = &accounts[0];
        assert_eq!(alice.label, "alice@example.com");
        assert_eq!(alice.five_hour.as_ref().unwrap().used_percent, 40.0);
        assert_eq!(alice.seven_day.as_ref().unwrap().used_percent, 60.0);
        assert_eq!(alice.scoped[0].used_percent, 10.0);
        assert!(accounts[2].is_disabled);
        assert_eq!(
            accounts[4].error.as_deref(),
            Some("Re-login required. Re-authenticate this account in tcr.")
        );
        assert_eq!(serde_json::to_value(alice).unwrap()["source"], json!("tcr"));
    }

    #[test]
    fn tcr_source_stays_read_only_even_if_the_adapter_claims_switching() {
        let mut list = parse_account_list(TCR_FIXTURE).unwrap();
        list.supports_account_switching = true;
        let accounts = project_accounts(&list, ClaudeSwapAccountSource::Tcr, false);
        assert!(accounts.iter().all(|a| a.action.is_none()));
        let claude_swap = project_accounts(&list, ClaudeSwapAccountSource::ClaudeSwap, false);
        assert!(claude_swap.iter().any(|a| a.action.is_some()));
    }

    #[test]
    fn claude_swap_source_keeps_its_identity_and_tool_name_in_errors() {
        let list = parse_account_list(TCR_FIXTURE).unwrap();
        let accounts = project_accounts(&list, ClaudeSwapAccountSource::ClaudeSwap, false);
        assert_eq!(accounts[0].id, "claude-swap:1");
        assert_eq!(accounts[0].source, ClaudeSwapAccountSource::ClaudeSwap);
        assert_eq!(
            accounts[4].error.as_deref(),
            Some("Re-login required. Re-authenticate this account in claude-swap.")
        );
    }
}

#[cfg(test)]
mod expiry_tests {
    use super::super::parse_account_list;
    use super::*;
    use serde_json::json;

    fn now() -> chrono::DateTime<Utc> {
        at(10, 20, 12, 0)
    }

    fn at(month: u32, day: u32, hour: u32, minute: u32) -> chrono::DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, month, day, hour, minute, 0)
            .unwrap()
    }

    fn account(status: &str) -> ClaudeSwapAccount {
        ClaudeSwapAccount {
            id: "claude-swap:1".to_string(),
            source: ClaudeSwapAccountSource::ClaudeSwap,
            slot: 1,
            label: "Account 1".to_string(),
            email: None,
            organization: None,
            alias: None,
            is_active: false,
            action: None,
            is_disabled: false,
            status: status.to_string(),
            error: None,
            five_hour: None,
            seven_day: None,
            scoped: Vec::new(),
            spend: None,
            usage_fetched_at: None,
            historical_usage: None,
            session_equivalent_forecast: None,
        }
    }

    fn window(
        used_percent: f64,
        resets_at: Option<chrono::DateTime<Utc>>,
    ) -> ClaudeSwapUsageWindowDto {
        ClaudeSwapUsageWindowDto {
            used_percent,
            resets_at,
        }
    }

    fn spend(resets_at: Option<chrono::DateTime<Utc>>) -> ClaudeSwapSpendWindowDto {
        ClaudeSwapSpendWindowDto {
            used: 5.0,
            limit: 20.0,
            used_percent: 25.0,
            currency_code: Some("USD".to_string()),
            resets_at,
        }
    }

    fn history(
        fetched_at: chrono::DateTime<Utc>,
        five_hour: Option<ClaudeSwapUsageWindowDto>,
        seven_day: Option<ClaudeSwapUsageWindowDto>,
    ) -> ClaudeSwapHistoricalUsageDto {
        ClaudeSwapHistoricalUsageDto {
            five_hour,
            seven_day,
            scoped: Vec::new(),
            spend: None,
            fetched_at,
            provenance: HISTORICAL_USAGE_PROVENANCE,
        }
    }

    #[test]
    fn ok_status_keeps_live_values_and_adds_no_history() {
        let mut a = account("ok");
        a.usage_fetched_at = Some(at(10, 20, 11, 58));
        a.five_hour = Some(window(40.0, Some(at(10, 20, 14, 0))));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        assert_eq!(
            accounts[0].five_hour.as_ref().map(|w| w.used_percent),
            Some(40.0)
        );
        assert!(accounts[0].historical_usage.is_none());
    }

    #[test]
    fn exhausted_unavailable_keeps_only_windows_that_still_reset() {
        let mut a = account("unavailable");
        a.usage_fetched_at = Some(at(10, 20, 11, 58));
        a.five_hour = Some(window(100.0, Some(at(10, 20, 14, 0))));
        a.seven_day = Some(window(20.0, None));
        a.scoped = vec![
            ClaudeSwapScopedWindowDto {
                name: "Opus".to_string(),
                used_percent: 30.0,
                resets_at: Some(at(10, 20, 10, 0)),
            },
            ClaudeSwapScopedWindowDto {
                name: "Sonnet".to_string(),
                used_percent: 10.0,
                resets_at: Some(at(10, 21, 0, 0)),
            },
        ];
        a.spend = Some(spend(Some(at(11, 1, 0, 0))));
        a.historical_usage = Some(history(at(10, 20, 9, 0), None, None));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        let a = &accounts[0];
        assert_eq!(a.five_hour.as_ref().map(|w| w.used_percent), Some(100.0));
        assert!(a.seven_day.is_none());
        let names: Vec<&str> = a.scoped.iter().map(|w| w.name.as_str()).collect();
        assert_eq!(names, vec!["Sonnet"]);
        assert!(a.spend.is_some());
        assert!(a.historical_usage.is_none());
    }

    #[test]
    fn exhausted_unavailable_without_fetch_time_drops_spend() {
        let mut a = account("unavailable");
        a.five_hour = Some(window(100.0, Some(at(10, 20, 14, 0))));
        a.spend = Some(spend(Some(at(11, 1, 0, 0))));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        assert!(accounts[0].five_hour.is_some());
        assert!(accounts[0].spend.is_none());
    }

    #[test]
    fn unavailable_without_exhaustion_moves_last_good_values_to_history() {
        let mut a = account("unavailable");
        a.usage_fetched_at = Some(at(10, 20, 11, 50));
        a.five_hour = Some(window(55.0, Some(at(10, 20, 14, 0))));
        a.spend = Some(spend(None));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        let a = &accounts[0];
        assert!(a.five_hour.is_none());
        assert!(a.spend.is_none());
        let historical = a.historical_usage.as_ref().expect("last good values kept");
        assert_eq!(historical.fetched_at, at(10, 20, 11, 50));
        assert_eq!(historical.provenance, HISTORICAL_USAGE_PROVENANCE);
        assert_eq!(
            historical.five_hour.as_ref().map(|w| w.used_percent),
            Some(55.0)
        );
        assert!(historical.spend.is_some());
    }

    #[test]
    fn unavailable_without_fetch_time_or_history_clears_live_values() {
        let mut a = account("unavailable");
        a.five_hour = Some(window(55.0, Some(at(10, 20, 14, 0))));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        assert!(accounts[0].five_hour.is_none());
        assert!(accounts[0].historical_usage.is_none());
    }

    #[test]
    fn unavailable_with_history_clears_live_values_and_keeps_history() {
        let mut a = account("unavailable");
        a.usage_fetched_at = Some(at(10, 20, 11, 58));
        a.five_hour = Some(window(55.0, Some(at(10, 20, 14, 0))));
        a.historical_usage = Some(history(
            at(10, 20, 10, 0),
            Some(window(30.0, Some(at(10, 20, 13, 0)))),
            None,
        ));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        assert!(accounts[0].five_hour.is_none());
        assert_eq!(
            accounts[0]
                .historical_usage
                .as_ref()
                .and_then(|h| h.five_hour.as_ref())
                .map(|w| w.used_percent),
            Some(30.0)
        );
    }

    #[test]
    fn other_statuses_clear_live_values_but_keep_history() {
        let mut a = account("relogin_required");
        a.usage_fetched_at = Some(at(10, 20, 11, 58));
        a.five_hour = Some(window(10.0, Some(at(10, 20, 14, 0))));
        a.seven_day = Some(window(10.0, None));
        a.spend = Some(spend(None));
        a.historical_usage = Some(history(
            at(10, 20, 10, 0),
            Some(window(30.0, Some(at(10, 20, 13, 0)))),
            None,
        ));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        let a = &accounts[0];
        assert!(a.five_hour.is_none());
        assert!(a.seven_day.is_none());
        assert!(a.scoped.is_empty());
        assert!(a.spend.is_none());
        assert!(a.historical_usage.as_ref().unwrap().five_hour.is_some());
    }

    #[test]
    fn historical_windows_without_reset_expire_by_age() {
        // Age is from fetched_at: five-hour lasts 300 minutes, seven-day 10080.
        let fetched = [299, 300, 10079, 10080];
        let mut accounts: Vec<ClaudeSwapAccount> = fetched
            .iter()
            .map(|minutes_ago| {
                let mut a = account("token_expired");
                a.historical_usage = Some(history(
                    now() - chrono::Duration::minutes(*minutes_ago),
                    Some(window(30.0, None)),
                    Some(window(30.0, None)),
                ));
                a
            })
            .collect();
        expire_stale_usage(&mut accounts, now());
        let live: Vec<(bool, bool)> = accounts
            .iter()
            .map(|a| {
                let h = a.historical_usage.as_ref().unwrap();
                (h.five_hour.is_some(), h.seven_day.is_some())
            })
            .collect();
        assert_eq!(
            live,
            vec![(true, true), (false, true), (false, true), (false, false)]
        );
    }

    #[test]
    fn historical_window_with_a_past_reset_expires_even_when_fetched_recently() {
        let mut a = account("token_expired");
        a.historical_usage = Some(history(
            now() - chrono::Duration::minutes(5),
            Some(window(30.0, Some(now() - chrono::Duration::minutes(1)))),
            None,
        ));
        let mut accounts = vec![a];
        expire_stale_usage(&mut accounts, now());
        assert!(
            accounts[0]
                .historical_usage
                .as_ref()
                .unwrap()
                .five_hour
                .is_none()
        );
    }

    #[test]
    fn undated_historical_spend_expires_at_the_utc_month_end() {
        let fetched = at(10, 31, 23, 0);
        let history_with_spend = |resets_at| ClaudeSwapHistoricalUsageDto {
            five_hour: None,
            seven_day: None,
            scoped: Vec::new(),
            spend: Some(spend(resets_at)),
            fetched_at: fetched,
            provenance: HISTORICAL_USAGE_PROVENANCE,
        };
        let build = || {
            let mut undated = account("token_expired");
            undated.historical_usage = Some(history_with_spend(None));
            let mut dated = account("token_expired");
            dated.historical_usage = Some(history_with_spend(Some(at(11, 5, 0, 0))));
            vec![undated, dated]
        };

        let mut before_month_end = build();
        expire_stale_usage(&mut before_month_end, at(10, 31, 23, 30));
        assert!(
            before_month_end[0]
                .historical_usage
                .as_ref()
                .unwrap()
                .spend
                .is_some()
        );

        let mut after_month_end = build();
        expire_stale_usage(&mut after_month_end, at(11, 1, 0, 30));
        assert!(
            after_month_end[0]
                .historical_usage
                .as_ref()
                .unwrap()
                .spend
                .is_none()
        );
        assert!(
            after_month_end[1]
                .historical_usage
                .as_ref()
                .unwrap()
                .spend
                .is_some()
        );
    }

    #[test]
    fn no_credentials_error_names_the_tool_and_the_next_step() {
        let raw = json!({
            "schemaVersion": 1,
            "activeAccountNumber": 2,
            "accounts": [
                {
                    "number": 1,
                    "email": "a@example.com",
                    "active": false,
                    "usageStatus": "no_credentials"
                },
                {
                    "number": 2,
                    "email": "b@example.com",
                    "active": true,
                    "usageStatus": "ok",
                    "usage": { "fiveHour": { "pct": 10.0 } }
                }
            ]
        });
        let list = parse_account_list(&raw.to_string()).unwrap();
        let accounts = project_accounts(&list, ClaudeSwapAccountSource::ClaudeSwap, false);
        let slot1 = accounts.iter().find(|a| a.slot == 1).unwrap();
        assert_eq!(
            slot1.error.as_deref(),
            Some("No stored credentials. Sign in again with claude-swap.")
        );
    }
}
