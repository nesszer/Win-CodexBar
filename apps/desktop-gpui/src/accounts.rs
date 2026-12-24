//! "Show all accounts in Overview": one card per cached account, a port of
//! TrayPanel's `expandOverviewAccountRows` (lib/overviewAccountRows.ts).
//! Codex expands over its managed accounts. Claude expands over its
//! claude-swap or tcr pool when two or more accounts are listed, else over its
//! saved token accounts. Reads only the disk caches the Tauri shell keeps;
//! never fetches. Each row uses its own account's data and never borrows the
//! active card's quota, plan or email.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use codexbar::codex_accounts::{
    AccountStore, AccountUsageSnapshot, CodexAccount, CodexAccountManager, SnapshotStore,
    UsageWindowSnapshot, display_names_by_id, ordinals_by_id,
};
use codexbar::core::{ProviderId, TokenAccountStore};
use codexbar::providers::claude::claude_swap::ClaudeSwapAccountSource;
use codexbar::settings::Settings;
use serde_json::Value;

use crate::model::{Lane, Provider, RateWindow};

/// One usage window as an account row renders it.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub used: f64,
    pub minutes: Option<f64>,
    pub resets_at: Option<DateTime<Utc>>,
}

/// One cached account. `ordinal` is the number "Account N" uses under Hide
/// personal information: the Codex ordinal, the token list position, or the
/// pool slot.
#[derive(Clone, Debug, PartialEq)]
pub struct Account {
    pub id: String,
    pub label: String,
    pub ordinal: Option<u32>,
    pub plan: Option<String>,
    pub primary: Option<Window>,
    pub secondary: Option<Window>,
    pub updated_at: Option<f64>,
}

impl Account {
    fn has_usage(&self) -> bool {
        self.primary.is_some() || self.secondary.is_some()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sources {
    pub codex: Vec<Account>,
    pub claude_tokens: Vec<Account>,
    pub claude_swap: Vec<Account>,
}

impl Sources {
    /// Drops the cached account rows for one provider whose credentials changed.
    pub fn clear(&mut self, provider: ProviderId) {
        match provider {
            ProviderId::Codex => self.codex.clear(),
            ProviderId::Claude => {
                self.claude_tokens.clear();
                self.claude_swap.clear();
            }
            _ => {}
        }
    }
}

/// A card in the stack: a provider card, or one account's row.
#[derive(Clone, Debug)]
pub struct Entry {
    pub provider: Provider,
    pub account: bool,
}

/// Localized "Account", "No usage data" and the row labels. Account rows
/// carry no window labels, so the card falls back to Primary and Secondary
/// (MenuCard.tsx `cardMetrics`).
pub struct Words {
    pub account: String,
    pub unavailable: String,
    pub primary: String,
    pub secondary: String,
}

impl Words {
    pub fn current() -> Self {
        use codexbar::locale::{LocaleKey, current_language, get_text};
        let lang = current_language();
        Self {
            account: get_text(lang, LocaleKey::Account),
            unavailable: get_text(lang, LocaleKey::CodexAccountsUsageUnavailable),
            primary: get_text(lang, LocaleKey::DetailWindowPrimary),
            secondary: get_text(lang, LocaleKey::DetailWindowSecondary),
        }
    }
}

pub fn plain(providers: &[Provider]) -> Vec<Entry> {
    providers
        .iter()
        .map(|p| Entry {
            provider: p.clone(),
            account: false,
        })
        .collect()
}

pub fn expand(providers: &[Provider], sources: &Sources, hide: bool, words: &Words) -> Vec<Entry> {
    providers
        .iter()
        .flat_map(|p| {
            let accounts = match p.id.as_str() {
                "codex" if sources.codex.len() > 1 => Some(&sources.codex),
                "claude" if sources.claude_swap.len() > 1 => Some(&sources.claude_swap),
                "claude" if sources.claude_tokens.len() > 1 => Some(&sources.claude_tokens),
                _ => None,
            };
            match accounts {
                Some(list) => list
                    .iter()
                    .map(|a| Entry {
                        provider: account_card(p, a, hide, words),
                        account: true,
                    })
                    .collect(),
                None => vec![Entry {
                    provider: p.clone(),
                    account: false,
                }],
            }
        })
        .collect()
}

fn account_card(base: &Provider, a: &Account, hide: bool, words: &Words) -> Provider {
    let label = if hide {
        match a.ordinal {
            Some(n) => format!("{} {n}", words.account.trim()),
            None => "••••".to_string(),
        }
    } else {
        a.label.trim().to_string()
    };
    let mut windows = Vec::new();
    if a.has_usage() {
        let primary = a.primary.as_ref().map_or_else(empty, rate_window);
        windows.push((words.primary.clone(), primary, Lane::Primary));
        if let Some(w) = &a.secondary {
            windows.push((words.secondary.clone(), rate_window(w), Lane::Secondary));
        }
    }
    Provider {
        hidden_windows: Vec::new(),
        id: base.id.clone(),
        name: base.name.clone(),
        plan: a.plan.clone(),
        email: (!label.is_empty()).then_some(label),
        updated_at: a.updated_at,
        error: (!a.has_usage()).then(|| words.unavailable.clone()),
        pace_authoritative: false,
        windows,
        source_label: base.source_label.clone(),
        cost: None,
        error_state: codexbar::core::ProviderStateKind::Ready,
        token_account_id: None,
        organization: None,
        account_identity: None,
        has_successful_claude_cli_quota: false,
    }
}

fn rate_window(w: &Window) -> RateWindow {
    let used = w.used.clamp(0.0, 100.0);
    RateWindow {
        used,
        remaining: 100.0 - used,
        minutes: w.minutes,
        reset: None,
        resets_at: w.resets_at,
        regenerates: false,
        hidden: false,
        informational: false,
        exhausted: used >= 100.0,
        extra_id: None,
        pace: None,
        description_is_detail: false,
        daily_target: None,
        block: None,
    }
}

fn empty() -> RateWindow {
    rate_window(&Window {
        used: 0.0,
        minutes: None,
        resets_at: None,
    })
}

// ── Codex: the managed account store ──────────────────────────────────

fn codex_window(w: &UsageWindowSnapshot) -> Window {
    Window {
        used: w.used_percent,
        minutes: (w.limit_window_seconds > 0)
            .then(|| (w.limit_window_seconds as f64 / 60.0).round()),
        resets_at: w.reset_at,
    }
}

/// Codex windows drop out when missing, so a lone weekly window is the first row.
pub fn codex_account(
    id: String,
    label: String,
    ordinal: Option<u32>,
    usage: Option<&AccountUsageSnapshot>,
    fallback_updated: Option<f64>,
) -> Account {
    let mut windows = usage
        .into_iter()
        .flat_map(|u| [u.primary_window.as_ref(), u.secondary_window.as_ref()])
        .flatten()
        .map(codex_window);
    Account {
        id,
        label,
        ordinal,
        plan: usage.and_then(|u| u.plan.clone()),
        primary: windows.next(),
        secondary: windows.next(),
        updated_at: usage.map_or(fallback_updated, |u| Some(u.updated_at.timestamp() as f64)),
    }
}

/// The shell's `reconcile_codex_accounts`: managed and ambient discovery
/// merged into the stored list, stored order first.
fn reconcile(
    existing: &[CodexAccount],
    managed: &[CodexAccount],
    ambient: Option<CodexAccount>,
) -> Vec<CodexAccount> {
    let mut merged: Vec<CodexAccount> = managed.to_vec();
    if let Some(ambient) = ambient {
        if let Some(entry) = merged.iter_mut().find(|a| a.matches(&ambient)) {
            entry.merge_from(&ambient);
        } else {
            merged.push(ambient);
        }
    }
    let mut out: Vec<CodexAccount> = existing
        .iter()
        .filter(|a| a.source.owns_files())
        .filter(|a| {
            !managed.iter().any(|fresh| {
                fresh.standardized_home_path() == a.standardized_home_path() && !fresh.matches(a)
            })
        })
        .map(|a| {
            let mut a = a.clone();
            if let Some(fresh) = managed.iter().find(|fresh| fresh.matches(&a)) {
                a.merge_from(fresh);
            }
            a
        })
        .collect();
    for candidate in &merged {
        if !out.iter().any(|a| a.matches(candidate)) {
            out.push(candidate.clone());
        }
    }
    out
}

/// A snapshot counts only for the workspace it was fetched for.
fn snapshot_belongs(account: &CodexAccount, s: &AccountUsageSnapshot) -> bool {
    let workspace = s
        .provider_account_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_lowercase);
    match (account.effective_workspace_account_id(), workspace) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

fn load_codex(fallback_updated: Option<f64>) -> Vec<Account> {
    let Ok(existing) = AccountStore::new().load_accounts() else {
        return Vec::new();
    };
    let manager = CodexAccountManager::new();
    let managed = manager
        .discover_managed_accounts(&existing)
        .unwrap_or_default();
    let ambient = manager.discover_ambient_account(&existing);
    let accounts = reconcile(&existing, &managed, ambient);
    let names = display_names_by_id(&accounts);
    let ordinals = ordinals_by_id(&accounts);
    let snapshots: HashMap<_, _> = SnapshotStore::new().load().unwrap_or_default();
    accounts
        .iter()
        .map(|a| {
            let usage = snapshots.get(&a.id).filter(|s| snapshot_belongs(a, s));
            codex_account(
                a.id.to_string(),
                names.get(&a.id).cloned().unwrap_or_default(),
                ordinals.get(&a.id).map(|&n| n as u32),
                usage,
                fallback_updated,
            )
        })
        .collect()
}

// ── Claude: token accounts and the claude-swap / tcr pool ─────────────

fn read_store(name: &str) -> Option<Value> {
    let path = codexbar::settings::config_store_dir()?.join(name);
    let raw = codexbar::secure_file::read_string(&path).ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    (v.get("version").and_then(Value::as_u64) == Some(1)).then_some(v)
}

fn entry_window(v: Option<&Value>) -> Option<Window> {
    let v = v?.as_object()?;
    Some(Window {
        used: v.get("usedPercent")?.as_f64()?,
        minutes: v.get("windowMinutes").and_then(Value::as_f64),
        resets_at: v
            .get("resetsAt")
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc)),
    })
}

/// An `AccountUsageEntry` (provider-account-usage and claude-swap caches).
/// A missing entry has no update time ("Not fetched yet").
pub fn claude_account(
    id: String,
    label: String,
    ordinal: Option<u32>,
    entry: Option<&Value>,
) -> Account {
    Account {
        id,
        label,
        ordinal,
        plan: None,
        primary: entry_window(entry.and_then(|e| e.get("primary"))),
        secondary: entry_window(entry.and_then(|e| e.get("secondary"))),
        updated_at: entry
            .and_then(|e| e.get("updatedAt"))
            .and_then(Value::as_str)
            .and_then(|s| DateTime::parse_from_rfc3339(s.trim()).ok())
            .map(|d| d.timestamp() as f64),
    }
}

pub(crate) fn load_claude_tokens() -> Vec<Account> {
    let Ok(data) = TokenAccountStore::new().load_provider(ProviderId::Claude) else {
        return Vec::new();
    };
    let usage = read_store("provider-account-usage-v1.json");
    let usage = usage
        .as_ref()
        .and_then(|v| v.get("providers"))
        .and_then(|p| p.get("claude"));
    data.accounts
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let id = a.id.to_string();
            let entry = usage.and_then(|u| u.get(&id));
            claude_account(id, a.label.clone(), Some(i as u32 + 1), entry)
        })
        .collect()
}

/// The shell's `overview_accounts`: the cached pool, only when it came from
/// the integration that is on now, sorted by slot.
pub fn pool_accounts(store: &Value, active: Option<ClaudeSwapAccountSource>) -> Vec<Account> {
    let source = store
        .get("source")
        .cloned()
        .and_then(|s| serde_json::from_value::<ClaudeSwapAccountSource>(s).ok());
    if active.is_none() || source != active {
        return Vec::new();
    }
    let Some(accounts) = store.get("accounts").and_then(Value::as_object) else {
        return Vec::new();
    };
    let mut out: Vec<Account> = accounts
        .iter()
        .filter_map(|(id, r)| {
            let slot = r.get("slot")?.as_u64()? as u32;
            let label = r.get("label")?.as_str()?.to_string();
            Some(claude_account(
                id.clone(),
                label,
                Some(slot),
                r.get("usage"),
            ))
        })
        .collect();
    out.sort_by_key(|a| a.ordinal);
    out
}

fn load_claude_swap(settings: &Settings) -> Vec<Account> {
    let active = (settings.claude_swap_enabled()
        && !settings.claude_swap_executable_path().trim().is_empty())
    .then(|| settings.claude_swap_source());
    read_store("claude-swap-usage-v1.json")
        .map(|v| pool_accounts(&v, active))
        .unwrap_or_default()
}

/// Every account source, or None while the setting is off. Blocking.
pub fn load(settings: &Settings, providers: &[Provider]) -> Option<Sources> {
    if !settings.merged_overview_all_accounts {
        return None;
    }
    let codex_updated = providers
        .iter()
        .find(|p| p.id == "codex")
        .and_then(|p| p.updated_at);
    Some(Sources {
        codex: load_codex(codex_updated),
        claude_tokens: load_claude_tokens(),
        claude_swap: load_claude_swap(settings),
    })
}

/// CODEXBAR_SEED_ACCOUNTS_JSON for the eval: `{"codex": [...], "claudeTokens":
/// [...], "claudeSwap": [...]}`, each account `{id, label, ordinal, plan?,
/// primary?, secondary?, updatedAt?}` with windows in the cache shape.
pub fn from_seed(raw: &str) -> Option<Sources> {
    let v: Value = serde_json::from_str(raw).ok()?;
    let list = |key: &str| -> Vec<Account> {
        v.get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|e| {
                        let mut a = claude_account(
                            e.get("id")?.as_str()?.to_string(),
                            e.get("label")?.as_str()?.to_string(),
                            e.get("ordinal").and_then(Value::as_u64).map(|n| n as u32),
                            Some(e),
                        );
                        a.plan = e.get("plan").and_then(Value::as_str).map(str::to_owned);
                        Some(a)
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(Sources {
        codex: list("codex"),
        claude_tokens: list("claudeTokens"),
        claude_swap: list("claudeSwap"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn words() -> Words {
        Words {
            account: "Account".into(),
            unavailable: "No usage data".into(),
            primary: "Primary".into(),
            secondary: "Secondary".into(),
        }
    }

    fn provider(id: &str, email: &str) -> Provider {
        Provider {
            hidden_windows: Vec::new(),
            id: id.into(),
            name: id.into(),
            plan: Some("Active plan".into()),
            email: Some(email.into()),
            updated_at: Some(100.0),
            error: None,
            pace_authoritative: true,
            windows: vec![("Session".into(), rate_window(&win(99.0)), Lane::Primary)],
            source_label: String::new(),
            cost: None,
            error_state: codexbar::core::ProviderStateKind::Ready,
            token_account_id: None,
            organization: None,
            account_identity: None,
            has_successful_claude_cli_quota: false,
        }
    }

    fn win(used: f64) -> Window {
        Window {
            used,
            minutes: Some(300.0),
            resets_at: None,
        }
    }

    fn account(id: &str, label: &str, ordinal: u32, used: Option<f64>) -> Account {
        Account {
            id: id.into(),
            label: label.into(),
            ordinal: Some(ordinal),
            plan: used.map(|_| format!("{id} plan")),
            primary: used.map(win),
            secondary: used.map(|u| win(u + 1.0)),
            updated_at: used.map(|_| 50.0),
        }
    }

    fn two_codex() -> Sources {
        Sources {
            codex: vec![
                account("w", "work@example.com", 1, Some(34.0)),
                account("p", "personal@example.com", 2, Some(9.0)),
            ],
            ..Default::default()
        }
    }

    #[test]
    fn keeps_one_card_with_at_most_one_account() {
        let providers = [provider("codex", "dev@example.com")];
        let one = Sources {
            codex: vec![account("w", "work@example.com", 1, Some(1.0))],
            ..Default::default()
        };
        let rows = expand(&providers, &one, false, &words());
        assert_eq!(rows.len(), 1);
        assert!(!rows[0].account);
    }

    #[test]
    fn expands_only_codex_from_each_accounts_own_data() {
        let providers = [
            provider("codex", "dev@example.com"),
            provider("claude", "c@example.com"),
        ];
        let rows = expand(&providers, &two_codex(), false, &words());
        assert_eq!(rows.len(), 3);
        let work = &rows[0].provider;
        assert_eq!(work.email.as_deref(), Some("work@example.com"));
        assert_eq!(work.plan.as_deref(), Some("w plan"));
        assert_eq!(work.windows[0].1.used, 34.0);
        assert_eq!(work.windows[1].1.used, 35.0);
        // Account rows carry no window labels: Primary and Secondary.
        assert_eq!(work.windows[0].0, "Primary");
        assert_eq!(work.windows[1].0, "Secondary");
        assert_eq!(work.updated_at, Some(50.0));
        assert_eq!(rows[1].provider.windows[0].1.used, 9.0);
        assert!(rows[0].account && rows[1].account && !rows[2].account);
        assert_eq!(rows[2].provider.email.as_deref(), Some("c@example.com"));
    }

    #[test]
    fn missing_usage_is_unavailable_with_no_metrics() {
        let providers = [provider("claude", "c@example.com")];
        let sources = Sources {
            claude_tokens: vec![
                account("a", "Work", 1, Some(22.0)),
                account("b", "Personal", 2, None),
            ],
            ..Default::default()
        };
        let rows = expand(&providers, &sources, false, &words());
        let personal = &rows[1].provider;
        assert_eq!(personal.error.as_deref(), Some("No usage data"));
        assert!(personal.windows.is_empty());
        assert_eq!(personal.updated_at, None);
        assert_eq!(personal.plan, None);
    }

    #[test]
    fn hidden_personal_info_uses_account_n_for_every_row() {
        let providers = [provider("codex", "dev@example.com")];
        let rows = expand(&providers, &two_codex(), true, &words());
        let labels: Vec<_> = rows.iter().map(|r| r.provider.email.clone()).collect();
        assert_eq!(
            labels,
            [Some("Account 1".to_string()), Some("Account 2".to_string())]
        );
    }

    #[test]
    fn claude_swap_pool_wins_over_token_accounts() {
        let providers = [provider("claude", "c@example.com")];
        let sources = Sources {
            claude_tokens: vec![account("a", "Work", 1, None), account("b", "Home", 2, None)],
            claude_swap: vec![
                account("claude-swap:1", "one@example.com", 1, Some(1.0)),
                account("claude-swap:2", "two@example.com", 2, Some(2.0)),
            ],
            ..Default::default()
        };
        let rows = expand(&providers, &sources, false, &words());
        assert_eq!(rows[0].provider.email.as_deref(), Some("one@example.com"));
        assert_eq!(rows.len(), 2);
    }

    #[test]
    fn pool_reads_only_the_active_source_in_slot_order() {
        let store = json!({
            "version": 1,
            "source": "tcr",
            "accounts": {
                "tcr:2": {"slot": 2, "label": "b@example.com"},
                "tcr:1": {"slot": 1, "label": "a@example.com", "usage": {
                    "primary": {"usedPercent": 42.0, "windowMinutes": 300},
                    "updatedAt": "2026-12-17T00:00:00Z"
                }}
            }
        });
        let rows = pool_accounts(&store, Some(ClaudeSwapAccountSource::Tcr));
        assert_eq!(rows[0].label, "a@example.com");
        assert_eq!(rows[0].primary.as_ref().map(|w| w.used), Some(42.0));
        assert_eq!(rows[1].updated_at, None);
        assert!(pool_accounts(&store, Some(ClaudeSwapAccountSource::ClaudeSwap)).is_empty());
        assert!(pool_accounts(&store, None).is_empty());
    }

    #[test]
    fn a_lone_codex_weekly_window_becomes_the_first_row() {
        let usage: AccountUsageSnapshot = serde_json::from_value(json!({
            "email": null, "providerAccountId": null, "plan": "Plus",
            "allowed": true, "limitReached": false, "primaryWindow": null,
            "secondaryWindow": {"usedPercent": 17.0, "resetAt": null, "limitWindowSeconds": 604800},
            "credits": null, "updatedAt": "2026-12-17T00:00:00Z"
        }))
        .expect("snapshot");
        let a = codex_account("x".into(), "x".into(), Some(1), Some(&usage), None);
        assert_eq!(
            a.primary.as_ref().map(|w| (w.used, w.minutes)),
            Some((17.0, Some(10080.0)))
        );
        assert!(a.secondary.is_none());
    }
}
