//! Account command implementation
//!
//! Manages token accounts for providers that support multiple accounts.

use clap::{Parser, Subcommand};

use crate::core::{
    LockedTokenAccounts, ProviderAccountData, ProviderId, TokenAccount, TokenAccountStore,
    TokenAccountSupport,
};
use crate::settings::{Settings, TokenAccountActivation};

/// Arguments for the account command
#[derive(Parser, Debug)]
pub struct AccountArgs {
    #[command(subcommand)]
    pub command: AccountCommand,
}

#[derive(Subcommand, Debug)]
pub enum AccountCommand {
    /// List accounts for a provider
    List {
        /// Provider name (e.g., claude, cursor, zai)
        provider: String,
    },
    /// Add a new account
    Add {
        /// Provider name (e.g., claude, cursor, zai)
        provider: String,
        /// Label for the account (e.g., "Personal", "Work")
        #[arg(short, long)]
        label: String,
        /// Token or cookie value
        #[arg(short, long)]
        token: String,
    },
    /// Replace an account's token; its id, label, position and active state stay
    Update {
        /// Provider name (e.g., claude, cursor, zai)
        provider: String,
        /// Account label, ID or ID prefix to update
        account: String,
        /// New token or cookie value
        #[arg(short, long)]
        token: String,
    },
    /// Remove an account
    Remove {
        /// Provider name (e.g., claude, cursor, zai)
        provider: String,
        /// Account label or ID to remove
        account: String,
    },
    /// Switch active account
    Switch {
        /// Provider name (e.g., claude, cursor, zai)
        provider: String,
        /// Account label or ID to switch to
        account: String,
    },
}

/// Run the account command
pub async fn run(args: AccountArgs) -> anyhow::Result<()> {
    match args.command {
        AccountCommand::List { provider } => list_accounts(&provider).await,
        AccountCommand::Add {
            provider,
            label,
            token,
        } => add_account(&provider, &label, &token).await,
        AccountCommand::Update {
            provider,
            account,
            token,
        } => update_account(&provider, &account, &token).await,
        AccountCommand::Remove { provider, account } => remove_account(&provider, &account).await,
        AccountCommand::Switch { provider, account } => switch_account(&provider, &account).await,
    }
}

/// List accounts for a provider
async fn list_accounts(provider_name: &str) -> anyhow::Result<()> {
    let provider = parse_provider(provider_name)?;

    if !TokenAccountSupport::is_supported(provider) {
        println!(
            "{} does not support token accounts.",
            provider.display_name()
        );
        return Ok(());
    }

    let store = TokenAccountStore::new();
    let data = store.load_provider(provider)?;

    if data.accounts.is_empty() {
        println!("No accounts configured for {}.", provider.display_name());
        println!(
            "Use 'codexbar account add {}' to add one.",
            provider.cli_name()
        );
        return Ok(());
    }

    println!("{} accounts:", provider.display_name());
    let settings = Settings::load();
    for (i, account) in data.accounts.iter().enumerate() {
        let active = active_marker(&settings, provider, &data, i);
        let masked_token = mask_token(&account.token);
        println!("  {}. {}{}", i + 1, account.label, active);
        println!("     Token: {}", masked_token);
        println!(
            "     Added: {}",
            account.added_at_datetime().format("%Y-%m-%d %H:%M")
        );
        if let Some(last_used) = account.last_used_datetime() {
            println!("     Last used: {}", last_used.format("%Y-%m-%d %H:%M"));
        }
    }

    Ok(())
}

/// " (active)" for the selected account, unless Automatic leaves it inactive.
fn active_marker(
    settings: &Settings,
    provider: ProviderId,
    data: &ProviderAccountData,
    index: usize,
) -> &'static str {
    if index == data.clamped_active_index()
        && !settings.token_account_is_inactive(provider, &data.accounts[index])
    {
        " (active)"
    } else {
        ""
    }
}

/// Add a new account
async fn add_account(provider_name: &str, label: &str, token: &str) -> anyhow::Result<()> {
    let (provider, accounts, mut data) = lock_supported_accounts(provider_name)?;

    // Check for duplicate label
    if data
        .accounts
        .iter()
        .any(|a| a.label.eq_ignore_ascii_case(label))
    {
        anyhow::bail!("An account with label '{}' already exists.", label);
    }

    let account = TokenAccount::new(label, token);
    data.add_account(account);
    accounts.save_provider(provider, &data)?;
    if data.accounts.len() == 1
        && let Some(active) = data.active_account()
    {
        activate_saved_token_account(provider, active)?;
    }

    println!("Added account '{}' for {}.", label, provider.display_name());
    Ok(())
}

/// Replace the token of an existing account in place
async fn update_account(provider_name: &str, account_ref: &str, token: &str) -> anyhow::Result<()> {
    let (provider, accounts, mut data) = lock_supported_accounts(provider_name)?;
    let label = replace_token(&mut data, account_ref, token)?;
    accounts.save_provider(provider, &data)?;

    println!(
        "Updated account '{}' for {}.",
        label,
        provider.display_name()
    );
    Ok(())
}

/// Give the account its new token; returns its label.
fn replace_token(
    data: &mut ProviderAccountData,
    account_ref: &str,
    token: &str,
) -> anyhow::Result<String> {
    if token.trim().is_empty() {
        anyhow::bail!("The token is empty.");
    }
    let account = find_account(data, account_ref)?;
    let (id, label) = (account.id, account.label.clone());
    data.update_account(id, None, Some(token))?;
    Ok(label)
}

/// Remove an account
async fn remove_account(provider_name: &str, account_ref: &str) -> anyhow::Result<()> {
    let (provider, accounts, mut data) = lock_supported_accounts(provider_name)?;

    let account = find_account(&data, account_ref)?;
    let label = account.label.clone();
    let id = account.id;

    data.remove_account(id);
    accounts.save_provider(provider, &data)?;

    println!(
        "Removed account '{}' from {}.",
        label,
        provider.display_name()
    );
    Ok(())
}

/// Switch active account
async fn switch_account(provider_name: &str, account_ref: &str) -> anyhow::Result<()> {
    let (provider, accounts, mut data) = lock_supported_accounts(provider_name)?;

    let account = find_account(&data, account_ref)?;
    let label = account.label.clone();
    let id = account.id;

    data.set_active_by_id(id);
    accounts.save_provider(provider, &data)?;
    if let Some(active) = data.active_account() {
        activate_saved_token_account(provider, active)?;
    }

    println!(
        "Switched to account '{}' for {}.",
        label,
        provider.display_name()
    );
    Ok(())
}

/// Selecting an inactive cookie account switches its cookie source back to
/// Manual. The account is already saved, so an error says how to finish.
fn activate_saved_token_account(
    provider: ProviderId,
    account: &TokenAccount,
) -> anyhow::Result<()> {
    let store = TokenAccountStore::new();
    match Settings::activate_saved_token_account(&store, provider, account.id) {
        Ok(TokenAccountActivation::SelectionChanged) => {
            Err(selection_changed_error(provider, account))
        }
        Ok(TokenAccountActivation::Unchanged | TokenAccountActivation::SwitchedToManual) => Ok(()),
        Err(error) => Err(activation_error(provider, account, &error)),
    }
}

fn selection_changed_error(provider: ProviderId, account: &TokenAccount) -> anyhow::Error {
    anyhow::anyhow!(
        "Account '{}' is not in use: another program changed the selected account at the same \
         time. To use it, run: codexbar account switch {} {}",
        account.label,
        provider.cli_name(),
        account.id
    )
}

fn activation_error(
    provider: ProviderId,
    account: &TokenAccount,
    error: &anyhow::Error,
) -> anyhow::Error {
    anyhow::anyhow!(
        "Account '{}' is saved, but its cookie source couldn't be switched to Manual: {error:#}. \
         To finish, run: codexbar account switch {} {}",
        account.label,
        provider.cli_name(),
        account.id
    )
}

/// Resolve a provider that supports token accounts, then lock and load its
/// stored accounts for a change.
fn lock_supported_accounts(
    provider_name: &str,
) -> anyhow::Result<(ProviderId, LockedTokenAccounts, ProviderAccountData)> {
    let provider = parse_provider(provider_name)?;
    if !TokenAccountSupport::is_supported(provider) {
        anyhow::bail!(
            "{} does not support token accounts.",
            provider.display_name()
        );
    }
    let accounts = TokenAccountStore::new().lock()?;
    let data = accounts.load_provider(provider)?;
    Ok((provider, accounts, data))
}

/// Parse provider name to ProviderId
fn parse_provider(name: &str) -> anyhow::Result<ProviderId> {
    ProviderId::from_cli_name(name)
        .ok_or_else(|| anyhow::anyhow!("Unknown provider: '{}'. Use 'codexbar usage --provider all' to see available providers.", name))
}

/// Find account by label or index
fn find_account<'a>(
    data: &'a ProviderAccountData,
    account_ref: &str,
) -> anyhow::Result<&'a TokenAccount> {
    // Every ID starts with "", so an empty reference would match the first account.
    if account_ref.trim().is_empty() {
        anyhow::bail!("Choose an account label, ID or number.");
    }

    // Try parsing as index first (1-based)
    if let Ok(idx) = account_ref.parse::<usize>()
        && idx > 0
        && idx <= data.accounts.len()
    {
        return Ok(&data.accounts[idx - 1]);
    }

    // Try matching by label (case-insensitive)
    if let Some(account) = data
        .accounts
        .iter()
        .find(|a| a.label.eq_ignore_ascii_case(account_ref))
    {
        return Ok(account);
    }

    // Try matching by UUID prefix
    if let Some(account) = data
        .accounts
        .iter()
        .find(|a| a.id.to_string().starts_with(account_ref))
    {
        return Ok(account);
    }

    anyhow::bail!(
        "Account '{}' not found. Use 'codexbar account list' to see available accounts.",
        account_ref
    )
}

/// Mask a token for display (show first 4 and last 4 chars)
fn mask_token(token: &str) -> String {
    let trimmed = token.trim();
    let count = trimmed.chars().count();
    let first: String = trimmed.chars().take(4).collect();
    if count > 12 {
        let last: String = trimmed.chars().skip(count - 4).collect();
        format!("{first}...{last}")
    } else if count > 4 {
        format!("{first}...")
    } else {
        "****".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two_accounts() -> ProviderAccountData {
        let mut data = ProviderAccountData::new();
        data.add_account(TokenAccount::new("Work", "old-work"));
        data.add_account(TokenAccount::new("Home", "old-home"));
        data.set_active(1);
        data
    }

    #[test]
    fn a_failed_activation_says_the_account_is_saved_and_how_to_finish() {
        let data = two_accounts();
        let account = &data.accounts[0];
        let message =
            activation_error(ProviderId::Kimi, account, &anyhow::anyhow!("disk full")).to_string();
        assert!(message.contains("'Work' is saved"), "{message}");
        assert!(message.contains("disk full"), "{message}");
        let finish = format!("codexbar account switch kimi {}", account.id);
        assert!(message.ends_with(&finish), "{message}");
    }

    #[test]
    fn a_selection_changed_meanwhile_is_an_error_that_says_how_to_switch() {
        let data = two_accounts();
        let account = &data.accounts[0];
        let message = selection_changed_error(ProviderId::Kimi, account).to_string();
        assert!(message.contains("'Work' is not in use"), "{message}");
        let finish = format!("codexbar account switch kimi {}", account.id);
        assert!(message.ends_with(&finish), "{message}");
    }

    #[test]
    fn update_by_id_replaces_only_the_token_and_keeps_the_rest() {
        let mut data = two_accounts();
        let before = data.accounts[0].clone();

        let label = replace_token(&mut data, &before.id.to_string(), "new-work").unwrap();

        assert_eq!(label, "Work");
        assert_eq!(data.accounts[0].id, before.id);
        assert_eq!(data.accounts[0].label, "Work");
        assert_eq!(data.accounts[0].token, "new-work");
        assert_eq!(data.accounts[0].added_at, before.added_at);
        assert_eq!(data.accounts[1].token, "old-home");
        assert_eq!(data.active_index, 1);
    }

    #[test]
    fn update_refuses_an_empty_account_reference_without_changes() {
        let mut data = two_accounts();

        assert!(replace_token(&mut data, "", "new").is_err());
        assert!(replace_token(&mut data, "  ", "new").is_err());
        assert_eq!(data.accounts[0].token, "old-work");
        assert_eq!(data.accounts[1].token, "old-home");
    }

    #[test]
    fn update_refuses_an_unknown_account_or_an_empty_token_without_changes() {
        let mut data = two_accounts();

        assert!(replace_token(&mut data, "Nobody", "new").is_err());
        assert!(replace_token(&mut data, "Work", "  ").is_err());
        assert_eq!(data.accounts[0].token, "old-work");
        assert_eq!(data.accounts[1].token, "old-home");
    }

    #[test]
    fn automatic_hides_the_active_marker_of_a_cookie_account() {
        let mut data = ProviderAccountData::new();
        data.add_account(TokenAccount::new("Work", "kimi-auth=fixture"));
        let mut settings = Settings::default();

        assert_eq!(
            active_marker(&settings, ProviderId::Kimi, &data, 0),
            " (active)"
        );

        settings.set_cookie_source(ProviderId::Kimi, "auto");

        assert_eq!(active_marker(&settings, ProviderId::Kimi, &data, 0), "");
    }

    #[test]
    fn masks_tokens_by_character() {
        for (token, masked) in [
            ("", "****"),
            ("abcd", "****"),
            ("abcde", "abcd..."),
            ("abcdefghijkl", "abcd..."),
            ("abcdefghijklm", "abcd...jklm"),
            ("aaaé", "****"),
            ("aaaéb", "aaaé..."),
            ("ééééééé", "éééé..."),
            ("aaaébbbbbbéccc", "aaaé...éccc"),
        ] {
            assert_eq!(mask_token(token), masked, "{token:?}");
        }
    }

    #[test]
    fn an_empty_reference_never_picks_an_account() {
        let data = two_accounts();
        for empty in ["", "  "] {
            assert!(find_account(&data, empty).is_err(), "{empty:?}");
        }
    }
}
