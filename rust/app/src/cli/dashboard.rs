//! `codexbar dashboard` — one-shot dashboard-v1 snapshot.
//!
//! Upstream 0.48.0: `CLIDashboardCommand.swift` (#2499 one-shot command,
//! #2716 `--identity redacted|full`, #2719 `--output <path>` atomic write).
//! POSIX `0644` mode bits are skipped per PORTING conventions (Windows).

use std::path::PathBuf;

use crate::atomic_file::write_atomic;

use clap::Args;

use super::serve::dashboard::snapshot::DashboardIdentity;
use super::serve::dashboard::source::SnapshotProducer;

#[derive(Args, Debug, Clone)]
pub struct DashboardArgs {
    /// Pretty-print JSON output
    #[arg(long, default_value_t = false)]
    pub pretty: bool,

    /// Overall fetch timeout in seconds, 0...86400 (30; 0 disables)
    #[arg(long, default_value = "30")]
    pub timeout: f64,

    /// Account identity detail: redacted or full. Defaults to redacted;
    /// with `--all-accounts` it hides identity unless set. `full` exposes
    /// real account emails — for one-shot snapshots on trusted surfaces only.
    #[arg(long, value_parser = ["redacted", "full"])]
    pub identity: Option<String>,

    /// Atomically write the snapshot to this file (temp sibling + fsync +
    /// rename) instead of stdout. The parent directory must already exist.
    #[arg(long, value_name = "PATH")]
    pub output: Option<PathBuf>,

    /// Skip the local cost scan and its cost fields; quota windows and accounts
    /// are unchanged. Provider-reported spend still shows when it is a USD
    /// "Last 30 days (UTC)" total.
    #[arg(long = "no-cost", default_value_t = false)]
    pub no_cost: bool,

    /// Fetch all visible accounts with identity hidden by default
    #[arg(long = "all-accounts", default_value_t = false)]
    pub all_accounts: bool,
}

pub async fn run(args: DashboardArgs) -> anyhow::Result<()> {
    let identity = resolve_identity(args.identity.as_deref(), args.all_accounts)?;
    let fetch_timeout = parse_timeout(args.timeout)?;

    let producer = SnapshotProducer::new(60, identity)
        .with_all_accounts(args.all_accounts)
        .with_fetch_timeout(fetch_timeout)
        .with_cost(!args.no_cost);
    let payload = producer.collect().await.map_err(anyhow::Error::msg)?;

    let body = super::to_json(&payload, args.pretty)?;

    match &args.output {
        Some(path) => {
            write_atomic(path, body.as_bytes())?;
            eprintln!("Dashboard snapshot written to {}", path.display());
        }
        None => println!("{body}"),
    }
    Ok(())
}

/// Identity passed to `SnapshotProducer::new`: an explicit `--identity` wins;
/// otherwise `--all-accounts` passes `None` (the producer's `resolve_identity`
/// then gives `DashboardIdentity::None`); ordinary snapshots stay redacted.
fn resolve_identity(
    explicit: Option<&str>,
    all_accounts: bool,
) -> anyhow::Result<Option<DashboardIdentity>> {
    if let Some(raw) = explicit {
        let Some(identity) = DashboardIdentity::parse(raw) else {
            anyhow::bail!("--identity must be redacted or full.");
        };
        return Ok(Some(identity));
    }
    if all_accounts {
        Ok(None)
    } else {
        Ok(Some(DashboardIdentity::Redacted))
    }
}

/// `--timeout <seconds>`: 0 disables the (outer) fetch envelope; otherwise
/// clamp to 0...86400 like upstream's Commander validation.
fn parse_timeout(seconds: f64) -> anyhow::Result<Option<std::time::Duration>> {
    if seconds.is_nan() || !(0.0..=86_400.0).contains(&seconds) {
        anyhow::bail!("--timeout must be within 0...86400 seconds.");
    }
    if seconds == 0.0 {
        Ok(None)
    } else {
        Ok(Some(std::time::Duration::from_secs_f64(seconds)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Unique scratch path per test case; leftovers in %TEMP% are harmless
    /// (harness policy: no delete APIs in tests either).
    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("codexbar-dashboard-{name}-{}", std::process::id()))
    }

    #[test]
    fn no_cost_flag_parses_and_defaults_off() {
        use clap::Parser;

        #[derive(clap::Parser, Debug)]
        struct DashboardCli {
            #[command(flatten)]
            args: DashboardArgs,
        }

        let on = DashboardCli::try_parse_from([
            "dashboard",
            "--pretty",
            "--timeout",
            "45",
            "--output",
            "snapshot.json",
            "--no-cost",
        ])
        .unwrap()
        .args;
        assert!(on.no_cost);
        assert!(on.pretty);
        assert_eq!(on.timeout, 45.0);

        let off = DashboardCli::try_parse_from(["dashboard"]).unwrap().args;
        assert!(!off.no_cost);
    }

    #[test]
    fn all_accounts_parses_with_no_cost() {
        use clap::Parser;

        #[derive(clap::Parser, Debug)]
        struct DashboardCli {
            #[command(flatten)]
            args: DashboardArgs,
        }

        let parsed = DashboardCli::try_parse_from(["dashboard", "--all-accounts", "--no-cost"])
            .unwrap()
            .args;
        assert!(parsed.all_accounts);
        assert!(parsed.no_cost);
        assert_eq!(parsed.identity, None);

        let ordinary = DashboardCli::try_parse_from(["dashboard"]).unwrap().args;
        assert!(!ordinary.all_accounts);
        assert_eq!(ordinary.identity, None);
    }

    #[test]
    fn identity_choice_explicit_wins_and_all_accounts_hides_by_default() {
        assert!(resolve_identity(None, true).unwrap().is_none());
        assert!(matches!(
            resolve_identity(None, false).unwrap(),
            Some(DashboardIdentity::Redacted)
        ));
        assert!(matches!(
            resolve_identity(Some("full"), true).unwrap(),
            Some(DashboardIdentity::Full)
        ));
        assert!(matches!(
            resolve_identity(Some("redacted"), true).unwrap(),
            Some(DashboardIdentity::Redacted)
        ));
        assert!(matches!(
            resolve_identity(Some("full"), false).unwrap(),
            Some(DashboardIdentity::Full)
        ));
        assert!(resolve_identity(Some("bogus"), false).is_err());
        assert!(resolve_identity(Some("bogus"), true).is_err());
    }

    #[test]
    fn timeout_validation() {
        assert!(parse_timeout(0.0).unwrap().is_none());
        assert_eq!(
            parse_timeout(30.0).unwrap().unwrap(),
            std::time::Duration::from_secs(30)
        );
        assert!(parse_timeout(-1.0).is_err());
        assert!(parse_timeout(86_401.0).is_err());
        assert!(parse_timeout(f64::NAN).is_err());
    }

    #[test]
    fn atomic_write_creates_and_replaces_without_temp_leftover() {
        let dir = scratch("replace");
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("snapshot.json");

        write_atomic(&target, b"{\"v\":1}").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"{\"v\":1}");

        write_atomic(&target, b"{\"v\":2}").unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"{\"v\":2}");

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp siblings must not survive: {leftovers:?}"
        );
    }

    #[test]
    fn atomic_write_refuses_missing_parent() {
        let target = scratch("missing-parent")
            .join("subdir")
            .join("snapshot.json");
        let err = write_atomic(&target, b"{}").unwrap_err();
        assert!(err.to_string().contains("does not exist"));
    }

    #[test]
    fn atomic_write_bare_relative_name_uses_cwd_as_parent() {
        // `--output bare-name.json` yields an empty `Path::parent()`; the fix
        // treats that as `.` so the snapshot lands in the working directory.
        // This is the only test that relies on the process CWD, and it restores
        // it before returning; every other test uses absolute temp paths, so a
        // transient chdir cannot corrupt their IO.
        let original = std::env::current_dir().unwrap();
        let dir = scratch("bare-relative");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        // A defer-style guard restores the CWD even if an assertion panics,
        // so a failed test cannot strand the suite in the temp directory.
        struct CwdGuard {
            original: PathBuf,
            restore: bool,
        }
        impl Drop for CwdGuard {
            fn drop(&mut self) {
                if self.restore {
                    // Best-effort CWD restore; a failed chdir only affects the already-failing test.
                    let _restored = std::env::set_current_dir(&self.original);
                }
            }
        }
        let mut cwd_guard = CwdGuard {
            original: original.clone(),
            restore: true,
        };
        let bare = PathBuf::from("bare-name.json");
        write_atomic(&bare, b"{\"v\":1}").unwrap();
        assert_eq!(std::fs::read(&bare).unwrap(), b"{\"v\":1}");

        // Replacement must reuse the same bare path.
        write_atomic(&bare, b"{\"v\":2}").unwrap();
        assert_eq!(std::fs::read(&bare).unwrap(), b"{\"v\":2}");

        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains(".tmp-"))
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp siblings must not survive: {leftovers:?}"
        );
        // Success: suppress the manual restore (the guard handles it) and
        // confirm the CWD is restored for the rest of the suite.
        cwd_guard.restore = false;
        std::env::set_current_dir(&original).unwrap();
    }
}
