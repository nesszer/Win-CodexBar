//! `codexbar codex-accounts list|promote` - list managed Codex accounts, or
//! make one the live system account.
//!
//! `list` is offline and read-only: it reads `accounts.json` and each saved
//! account's `auth.json`, then compares them with the live ambient auth. It
//! never refreshes, writes or moves auth files, takes the credential lock, or
//! makes network calls. Output carries account UUIDs and emails only; tokens
//! and filesystem paths are never printed.
//!
//! `promote` is offline too. It copies the selected account's `auth.json`
//! over the live one after keeping the displaced live account in an
//! app-managed home (`CodexAccountManager::promote_account`). It never prints
//! tokens; its messages can name the app-managed home or backup that holds a
//! preserved account.

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::codex_accounts::file_locations::accounts_file;
use crate::codex_accounts::{
    AccountStore, CodexAccount, CodexAccountManager, CodexAccountSource, load_identity,
};

#[derive(Args, Debug, Default)]
pub struct CodexAccountsArgs {
    #[command(subcommand)]
    pub command: Option<CodexAccountsCommand>,

    /// Print the account list as JSON
    #[arg(long, global = true)]
    pub json: bool,
}

#[derive(Subcommand, Debug)]
pub enum CodexAccountsCommand {
    /// List managed accounts without credential contents (default)
    List,
    /// Make a managed account the live system Codex account
    Promote {
        /// Exact managed account UUID or unambiguous email
        account: String,
    },
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexAccountRow {
    pub id: String,
    /// Saved email, else the auth-file email; empty when neither is known.
    pub email: String,
    /// Whether the saved identity's auth.json could be read and parsed.
    pub readable: bool,
    /// Whether the readable saved identity matches the live ambient auth.
    pub is_system_account: bool,
}

/// Read the saved accounts and the ambient auth. Read-only: no refresh,
/// no writes, no network.
pub(crate) fn collect_rows() -> anyhow::Result<Vec<CodexAccountRow>> {
    let accounts = load_saved_accounts()?;
    // Discovery only reads the ambient auth.json; it never refreshes or writes.
    let ambient = CodexAccountManager::new().discover_ambient_account(&accounts);

    Ok(accounts
        .iter()
        .map(|account| {
            let identity = load_identity(&account.codex_home_path);
            let is_system_account =
                identity.is_ok() && ambient.as_ref().is_some_and(|live| live.matches(account));
            let email = account
                .email_hint
                .clone()
                .or_else(|| {
                    identity
                        .as_ref()
                        .ok()
                        .and_then(|identity| identity.email.clone())
                })
                .unwrap_or_default();
            CodexAccountRow {
                id: account.id.to_string(),
                email,
                readable: identity.is_ok(),
                is_system_account,
            }
        })
        .collect())
}

fn load_saved_accounts() -> anyhow::Result<Vec<CodexAccount>> {
    AccountStore::with_path(accounts_file())
        .load_accounts()
        // Fixed text only: the underlying error can quote file contents.
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::InvalidData {
                anyhow::anyhow!(
                    "The Codex accounts file accounts.json is invalid; repair it or move it aside"
                )
            } else {
                anyhow::anyhow!(
                    "The Codex accounts file accounts.json could not be read ({:?})",
                    error.kind()
                )
            }
        })
}

/// Result of `codex-accounts promote`, in upstream's JSON shape.
#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodexPromoteReceipt {
    pub id: String,
    pub changed_system_auth: bool,
    /// Text-only note naming a backup of a replaced managed `auth.json`.
    #[serde(skip)]
    pub backup_note: Option<String>,
}

/// Pick the one saved managed account named by an exact UUID or a
/// case-insensitive email. The email is the one `list` shows: the saved email,
/// else the one in the account's `auth.json`. A shared email is ambiguous and
/// needs the UUID.
fn resolve_account<'a>(
    selector: &str,
    accounts: &'a [CodexAccount],
) -> anyhow::Result<&'a CodexAccount> {
    let selector = selector.trim();
    let id = uuid::Uuid::parse_str(selector).ok();
    let matches: Vec<&CodexAccount> = accounts
        .iter()
        // Only managed rows can be promoted; a saved system row is not one.
        .filter(|account| account.source == CodexAccountSource::ManagedByApp)
        .filter(|account| match id {
            Some(id) => account.id == id,
            None => account
                .email_hint
                .clone()
                .or_else(|| {
                    load_identity(&account.codex_home_path)
                        .ok()
                        .and_then(|identity| identity.email)
                })
                .is_some_and(|email| email.trim().eq_ignore_ascii_case(selector)),
        })
        .collect();
    match matches.as_slice() {
        [account] => Ok(*account),
        [] => anyhow::bail!("No matching managed Codex account."),
        _ => anyhow::bail!("Several managed accounts share that email. Use an exact UUID."),
    }
}

/// Promote the selected account. Blocking: it takes the credential and
/// accounts locks, so the async `run` calls it through `spawn_blocking`.
pub(crate) fn promote_selected(selector: &str) -> anyhow::Result<CodexPromoteReceipt> {
    let accounts = load_saved_accounts()?;
    let target = resolve_account(selector, &accounts)?;
    let result = CodexAccountManager::new().promote_account(target, &accounts)?;
    Ok(CodexPromoteReceipt {
        id: target.id.to_string(),
        changed_system_auth: result.replaced_live_auth,
        backup_note: result.replaced_managed_auth_backup.map(|path| {
            format!(
                "The managed home's previous auth.json is backed up in {}.",
                path.display()
            )
        }),
    })
}

fn render_receipt(receipt: &CodexPromoteReceipt, json: bool) -> anyhow::Result<String> {
    if json {
        return Ok(super::to_json(receipt, false)?);
    }
    let action = if receipt.changed_system_auth {
        "Promoted"
    } else {
        "Already system account:"
    };
    let mut text = format!(
        "{action} {}. Existing Codex processes may retain their current account.",
        receipt.id
    );
    if let Some(note) = &receipt.backup_note {
        text.push(' ');
        text.push_str(note);
    }
    Ok(text)
}

/// Render rows as a JSON array (upstream shape) or one line per account.
pub(crate) fn render(rows: &[CodexAccountRow], json: bool) -> anyhow::Result<String> {
    if json {
        return Ok(super::to_json(rows, false)?);
    }
    Ok(rows
        .iter()
        .map(|row| {
            let marker = if row.is_system_account { "*" } else { " " };
            let email = if row.email.is_empty() {
                "-"
            } else {
                row.email.as_str()
            };
            let status = if row.readable {
                ""
            } else {
                " (saved identity unreadable)"
            };
            format!("{marker} {} {email}{status}", row.id)
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

pub async fn run(args: CodexAccountsArgs) -> anyhow::Result<()> {
    if let Some(CodexAccountsCommand::Promote { account }) = args.command {
        // promote_account takes blocking locks; it must not run on a runtime
        // worker thread.
        let receipt = tokio::task::spawn_blocking(move || promote_selected(&account)).await??;
        println!("{}", render_receipt(&receipt, args.json)?);
        return Ok(());
    }

    let rows = collect_rows()?;
    let output = render(&rows, args.json)?;
    if !output.is_empty() {
        println!("{output}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex_accounts::file_locations::{
        with_ambient_codex_home, with_app_support_directory,
    };
    use crate::codex_accounts::{CodexAccount, CodexAccountSource, utc_now};
    use base64::Engine;
    use std::path::{Path, PathBuf};
    use uuid::Uuid;

    const ACCESS_A: &str = "FAKE-ACCESS-TOKEN-A";
    const REFRESH_A: &str = "FAKE-REFRESH-TOKEN-A";
    const ACCESS_B: &str = "FAKE-ACCESS-TOKEN-B";
    const REFRESH_B: &str = "FAKE-REFRESH-TOKEN-B";

    /// Temp app-support root plus a fake ambient `.codex` home. The overrides
    /// are thread-local, so parallel tests cannot see each other's paths.
    struct Sandbox {
        _dir: tempfile::TempDir,
        root: PathBuf,
        home: PathBuf,
    }

    fn sandbox() -> Sandbox {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("app");
        let home = dir.path().join("home").join(".codex");
        std::fs::create_dir_all(&home).unwrap();
        let _previous = with_app_support_directory(root.clone());
        with_ambient_codex_home(home.clone());
        Sandbox {
            _dir: dir,
            root,
            home,
        }
    }

    fn write_auth(home: &Path, email: &str, account_id: &str, access: &str, refresh: &str) {
        let payload = serde_json::json!({
            "email": email,
            "sub": format!("auth0|{account_id}"),
            "https://api.openai.com/auth": {
                "chatgpt_plan_type": "team",
                "chatgpt_account_id": account_id,
            },
        });
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .encode(serde_json::to_vec(&payload).unwrap());
        let auth = serde_json::json!({
            "tokens": {
                "access_token": access,
                "refresh_token": refresh,
                "id_token": format!("header.{encoded}.signature"),
                "account_id": account_id,
            },
            "last_refresh": "2026-04-23T00:00:00Z",
        });
        std::fs::create_dir_all(home).unwrap();
        std::fs::write(
            home.join("auth.json"),
            serde_json::to_vec_pretty(&auth).unwrap(),
        )
        .unwrap();
    }

    fn make_account(home: PathBuf, email: &str, account_id: &str) -> CodexAccount {
        CodexAccount::new(
            Uuid::new_v4(),
            None,
            Some(email.to_string()),
            Some(format!("auth0|{account_id}")),
            Some(account_id.to_string()),
            home,
            CodexAccountSource::ManagedByApp,
            utc_now(),
            utc_now(),
            Some(utc_now()),
        )
    }

    fn save_accounts(sb: &Sandbox, accounts: &[CodexAccount]) {
        AccountStore::with_path(sb.root.join("accounts.json"))
            .save(accounts, None)
            .unwrap();
    }

    fn row_for<'a>(rows: &'a [CodexAccountRow], id: &Uuid) -> &'a CodexAccountRow {
        rows.iter().find(|row| row.id == id.to_string()).unwrap()
    }

    /// Two managed accounts; the live ambient auth belongs to account A only.
    fn two_accounts_with_live_a(sb: &Sandbox) -> (CodexAccount, CodexAccount) {
        let a = make_account(
            sb.root.join("managed-homes").join("a"),
            "a@example.com",
            "acct-a",
        );
        let b = make_account(
            sb.root.join("managed-homes").join("b"),
            "b@example.com",
            "acct-b",
        );
        write_auth(
            &a.codex_home_path,
            "a@example.com",
            "acct-a",
            ACCESS_A,
            REFRESH_A,
        );
        write_auth(
            &b.codex_home_path,
            "b@example.com",
            "acct-b",
            ACCESS_B,
            REFRESH_B,
        );
        write_auth(&sb.home, "a@example.com", "acct-a", ACCESS_A, REFRESH_A);
        save_accounts(sb, &[a.clone(), b.clone()]);
        (a, b)
    }

    #[test]
    fn promote_resolves_uuid_and_case_insensitive_email() {
        let sb = sandbox();
        let (a, b) = two_accounts_with_live_a(&sb);
        let accounts = vec![a.clone(), b.clone()];
        assert_eq!(
            resolve_account(&b.id.to_string(), &accounts).unwrap().id,
            b.id
        );
        assert_eq!(
            resolve_account(" B@Example.com ", &accounts).unwrap().id,
            b.id
        );
        let unknown = resolve_account("nobody@example.com", &accounts).unwrap_err();
        assert!(unknown.to_string().contains("No matching"), "{unknown}");
    }

    #[test]
    fn promote_rejects_shared_email_without_uuid() {
        let sb = sandbox();
        let a = make_account(
            sb.root.join("managed-homes").join("a"),
            "same@example.com",
            "acct-a",
        );
        let b = make_account(
            sb.root.join("managed-homes").join("b"),
            "same@example.com",
            "acct-b",
        );
        let accounts = vec![a.clone(), b.clone()];
        let error = resolve_account("same@example.com", &accounts).unwrap_err();
        assert!(error.to_string().contains("Use an exact UUID"), "{error}");
        assert_eq!(
            resolve_account(&a.id.to_string(), &accounts).unwrap().id,
            a.id
        );
    }

    #[test]
    fn promote_replaces_live_auth_and_keeps_the_displaced_account() {
        let sb = sandbox();
        let (a, b) = two_accounts_with_live_a(&sb);
        let live_before = std::fs::read(sb.home.join("auth.json")).unwrap();

        let receipt = promote_selected("b@example.com").unwrap();
        assert_eq!(receipt.id, b.id.to_string());
        assert!(receipt.changed_system_auth);
        assert_eq!(
            std::fs::read(sb.home.join("auth.json")).unwrap(),
            std::fs::read(b.codex_home_path.join("auth.json")).unwrap()
        );
        // A's saved home already held the live bytes, so it still does.
        assert_eq!(
            std::fs::read(a.codex_home_path.join("auth.json")).unwrap(),
            live_before
        );

        let again = promote_selected(&b.id.to_string()).unwrap();
        assert!(!again.changed_system_auth);
        let rows = collect_rows().unwrap();
        assert!(row_for(&rows, &b.id).is_system_account);
        assert!(!row_for(&rows, &a.id).is_system_account);
    }

    #[test]
    fn promote_lists_a_displaced_account_that_was_not_saved_and_promotes_it_back() {
        let sb = sandbox();
        let b = make_account(
            sb.root.join("managed-homes").join("b"),
            "b@example.com",
            "acct-b",
        );
        write_auth(
            &b.codex_home_path,
            "b@example.com",
            "acct-b",
            ACCESS_B,
            REFRESH_B,
        );
        // The live account is not in accounts.json.
        write_auth(
            &sb.home,
            "live@example.com",
            "acct-live",
            ACCESS_A,
            REFRESH_A,
        );
        save_accounts(&sb, std::slice::from_ref(&b));
        let live_before = std::fs::read(sb.home.join("auth.json")).unwrap();

        assert!(
            promote_selected("b@example.com")
                .unwrap()
                .changed_system_auth
        );
        let rows = collect_rows().unwrap();
        let displaced = rows
            .iter()
            .find(|row| row.email == "live@example.com")
            .expect("the displaced account is listed");
        assert!(displaced.readable);
        assert!(!displaced.is_system_account);
        assert!(row_for(&rows, &b.id).is_system_account);

        let back = promote_selected(&displaced.id).unwrap();
        assert!(back.changed_system_auth);
        assert_eq!(
            std::fs::read(sb.home.join("auth.json")).unwrap(),
            live_before
        );
        let rows = collect_rows().unwrap();
        assert!(
            rows.iter()
                .any(|row| row.email == "live@example.com" && row.is_system_account)
        );
        assert!(!row_for(&rows, &b.id).is_system_account);
    }

    #[test]
    fn promote_subcommand_parses_selector_and_json_flag() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            args: CodexAccountsArgs,
        }
        let cli =
            Cli::try_parse_from(["codex-accounts", "promote", "B@Example.com", "--json"]).unwrap();
        assert!(cli.args.json);
        assert!(matches!(
            cli.args.command,
            Some(CodexAccountsCommand::Promote { ref account }) if account == "B@Example.com"
        ));
        assert!(Cli::try_parse_from(["codex-accounts", "promote"]).is_err());
        let list = Cli::try_parse_from(["codex-accounts"]).unwrap();
        assert!(list.args.command.is_none());
    }

    #[test]
    fn promote_ignores_saved_system_rows_and_accepts_the_listed_auth_email() {
        let sb = sandbox();
        let (a, b) = two_accounts_with_live_a(&sb);
        // A saved system row sharing B's email must not make B ambiguous.
        let mut system_row = make_account(sb.home.clone(), "b@example.com", "acct-other");
        system_row.source = CodexAccountSource::Ambient;
        // C has no saved email; `list` shows the one from its auth.json.
        let mut c = make_account(
            sb.root.join("managed-homes").join("c"),
            "c@example.com",
            "acct-c",
        );
        c.email_hint = None;
        write_auth(
            &c.codex_home_path,
            "c@example.com",
            "acct-c",
            ACCESS_B,
            REFRESH_B,
        );
        save_accounts(&sb, &[a.clone(), b.clone(), system_row.clone(), c.clone()]);

        let accounts = load_saved_accounts().unwrap();
        assert_eq!(
            resolve_account("b@example.com", &accounts).unwrap().id,
            b.id
        );
        assert!(resolve_account(&system_row.id.to_string(), &accounts).is_err());
        let rows = collect_rows().unwrap();
        assert_eq!(row_for(&rows, &c.id).email, "c@example.com");
        assert_eq!(
            resolve_account("C@example.com", &accounts).unwrap().id,
            c.id
        );
    }

    #[test]
    fn promote_receipt_json_matches_upstream_shape() {
        let receipt = CodexPromoteReceipt {
            id: "00000000-0000-0000-0000-000000000001".to_string(),
            changed_system_auth: true,
            backup_note: Some("note".to_string()),
        };
        assert_eq!(
            render_receipt(&receipt, true).unwrap(),
            r#"{"id":"00000000-0000-0000-0000-000000000001","changedSystemAuth":true}"#
        );
        let text = render_receipt(&receipt, false).unwrap();
        assert!(
            text.starts_with("Promoted 00000000-0000-0000-0000-000000000001."),
            "{text}"
        );
        assert!(text.ends_with(" note"), "{text}");
    }

    fn all_outputs(rows: &[CodexAccountRow]) -> String {
        let json = render(rows, true).unwrap();
        let text = render(rows, false).unwrap();
        format!("{json}\n{text}")
    }

    #[test]
    fn lists_both_accounts_and_marks_only_the_live_match() {
        let sb = sandbox();
        let (a, b) = two_accounts_with_live_a(&sb);

        let rows = collect_rows().unwrap();
        assert_eq!(rows.len(), 2);
        let row_a = row_for(&rows, &a.id);
        let row_b = row_for(&rows, &b.id);
        assert_eq!(row_a.email, "a@example.com");
        assert_eq!(row_b.email, "b@example.com");
        assert!(row_a.readable && row_b.readable);
        assert!(row_a.is_system_account, "live A should match system");
        assert!(!row_b.is_system_account, "B must not match system");

        let json: serde_json::Value = serde_json::from_str(&render(&rows, true).unwrap()).unwrap();
        let json_rows = json.as_array().unwrap();
        assert_eq!(json_rows.len(), 2);
        let json_a = json_rows
            .iter()
            .find(|v| v["id"] == a.id.to_string())
            .unwrap();
        assert_eq!(json_a["isSystemAccount"], true);
        assert_eq!(json_a["email"], "a@example.com");
        assert_eq!(json_a["readable"], true);

        let text = render(&rows, false).unwrap();
        assert!(text.contains(&format!("* {} a@example.com", a.id)));
        assert!(text.contains(&format!("  {} b@example.com", b.id)));
    }

    #[test]
    fn unreadable_saved_identity_is_reported_without_failing() {
        let sb = sandbox();
        let (a, _) = two_accounts_with_live_a(&sb);
        let corrupt = make_account(
            sb.root.join("managed-homes").join("corrupt"),
            "c@example.com",
            // Same workspace as the live account, so only the readable gate
            // keeps it unmarked.
            "acct-a",
        );
        std::fs::create_dir_all(&corrupt.codex_home_path).unwrap();
        std::fs::write(corrupt.codex_home_path.join("auth.json"), "{not json").unwrap();
        let missing = make_account(
            sb.root.join("managed-homes").join("missing"),
            "d@example.com",
            "acct-d",
        );
        save_accounts(&sb, &[a.clone(), corrupt.clone(), missing.clone()]);

        let rows = collect_rows().unwrap();
        let row_c = row_for(&rows, &corrupt.id);
        let row_d = row_for(&rows, &missing.id);
        assert!(!row_c.readable && !row_c.is_system_account);
        assert!(!row_d.readable && !row_d.is_system_account);
        assert!(row_for(&rows, &a.id).is_system_account);

        let text = render(&rows, false).unwrap();
        assert!(text.contains(&format!(
            "{} c@example.com (saved identity unreadable)",
            corrupt.id
        )));

        let run_result = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(run(CodexAccountsArgs {
                command: None,
                json: true,
            }));
        assert!(run_result.is_ok());
    }

    #[test]
    fn invalid_accounts_file_names_the_file_in_the_error() {
        let _sb = sandbox();
        let path = accounts_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "{not json").unwrap();
        let error = collect_rows().unwrap_err().to_string();
        assert!(
            error.contains("Codex accounts file accounts.json is invalid"),
            "{error}"
        );
        assert!(error.contains("accounts.json"), "{error}");
    }

    #[test]
    fn invalid_accounts_file_error_does_not_quote_file_contents() {
        let _sb = sandbox();
        let path = accounts_file();
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(
            &path,
            r#"{"format":"codexbar.secure-file","version":1,"protection":"C:\\private-marker","payload":""}"#,
        )
        .unwrap();
        let error = collect_rows().unwrap_err().to_string();
        assert!(
            error.contains("Codex accounts file accounts.json is invalid"),
            "{error}"
        );
        assert!(!error.contains("private-marker"), "{error}");
    }

    #[test]
    fn no_managed_accounts_gives_an_empty_list() {
        let _sb = sandbox();
        let rows = collect_rows().unwrap();
        assert!(rows.is_empty());
        assert_eq!(render(&rows, true).unwrap(), "[]");
        assert_eq!(render(&rows, false).unwrap(), "");
        let run_result = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(run(CodexAccountsArgs {
                command: Some(CodexAccountsCommand::List),
                json: false,
            }));
        assert!(run_result.is_ok());
    }

    #[test]
    fn output_never_contains_tokens_or_paths() {
        let sb = sandbox();
        let (_a, _b) = two_accounts_with_live_a(&sb);
        let corrupt = make_account(
            sb.root.join("managed-homes").join("corrupt"),
            "c@example.com",
            "acct-c",
        );
        std::fs::create_dir_all(&corrupt.codex_home_path).unwrap();
        std::fs::write(
            corrupt.codex_home_path.join("auth.json"),
            "{\"tokens\": {\"access_token\": \"FAKE-ACCESS-TOKEN-C\"",
        )
        .unwrap();
        let mut accounts = AccountStore::with_path(sb.root.join("accounts.json"))
            .load_accounts()
            .unwrap();
        accounts.push(corrupt);
        save_accounts(&sb, &accounts);

        let rows = collect_rows().unwrap();
        let combined = all_outputs(&rows);
        for secret in [
            ACCESS_A,
            REFRESH_A,
            ACCESS_B,
            REFRESH_B,
            "FAKE-ACCESS-TOKEN-C",
            "header.",
            "signature",
        ] {
            assert!(!combined.contains(secret), "output leaked {secret}");
        }
        let root = sb.root.parent().unwrap().to_string_lossy().to_string();
        assert!(!combined.contains(&root), "output leaked a filesystem path");
        assert!(
            !combined.contains(&root.replace('\\', "/")),
            "output leaked a filesystem path"
        );
        assert!(!combined.contains("managed-homes"));
    }

    #[test]
    fn same_email_different_workspace_ids_marks_only_the_live_one() {
        let sb = sandbox();
        let a = make_account(
            sb.root.join("managed-homes").join("a"),
            "same@example.com",
            "acct-a",
        );
        let b = make_account(
            sb.root.join("managed-homes").join("b"),
            "same@example.com",
            "acct-b",
        );
        write_auth(
            &a.codex_home_path,
            "same@example.com",
            "acct-a",
            ACCESS_A,
            REFRESH_A,
        );
        write_auth(
            &b.codex_home_path,
            "same@example.com",
            "acct-b",
            ACCESS_B,
            REFRESH_B,
        );
        write_auth(&sb.home, "same@example.com", "acct-a", ACCESS_A, REFRESH_A);
        save_accounts(&sb, &[a.clone(), b.clone()]);

        let rows = collect_rows().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(row_for(&rows, &a.id).is_system_account);
        assert!(!row_for(&rows, &b.id).is_system_account);
        assert_eq!(rows.iter().filter(|row| row.is_system_account).count(), 1);
    }

    #[test]
    fn selected_workspace_that_differs_from_auth_default_is_not_marked() {
        // Upstream parity: the row compares the saved account's effective
        // workspace (the explicit selection wins over the auth default), so a
        // legacy selection W does not match live auth whose default is D.
        let sb = sandbox();
        let mut a = make_account(
            sb.root.join("managed-homes").join("a"),
            "same@example.com",
            "acct-d",
        );
        a.workspace_account_id = Some("acct-w".to_string());
        write_auth(
            &a.codex_home_path,
            "same@example.com",
            "acct-d",
            ACCESS_A,
            REFRESH_A,
        );
        write_auth(&sb.home, "same@example.com", "acct-d", ACCESS_A, REFRESH_A);
        save_accounts(&sb, std::slice::from_ref(&a));

        let rows = collect_rows().unwrap();
        assert_eq!(rows.len(), 1);
        assert!(row_for(&rows, &a.id).readable);
        assert!(!row_for(&rows, &a.id).is_system_account);
    }

    #[test]
    fn same_email_and_subject_different_workspace_ids_marks_only_the_live_one() {
        let sb = sandbox();
        let a = make_account(
            sb.root.join("managed-homes").join("a"),
            "same@example.com",
            "acct-a",
        );
        let mut b = make_account(
            sb.root.join("managed-homes").join("b"),
            "same@example.com",
            "acct-b",
        );
        // Team workspaces of one ChatGPT user share the auth subject.
        b.auth_subject = a.auth_subject.clone();
        write_auth(
            &a.codex_home_path,
            "same@example.com",
            "acct-a",
            ACCESS_A,
            REFRESH_A,
        );
        write_auth(
            &b.codex_home_path,
            "same@example.com",
            "acct-b",
            ACCESS_B,
            REFRESH_B,
        );
        write_auth(&sb.home, "same@example.com", "acct-a", ACCESS_A, REFRESH_A);
        save_accounts(&sb, &[a.clone(), b.clone()]);

        let rows = collect_rows().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(row_for(&rows, &a.id).is_system_account);
        assert!(!row_for(&rows, &b.id).is_system_account);
        assert_eq!(rows.iter().filter(|row| row.is_system_account).count(), 1);
    }
}
