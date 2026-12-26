//! Usage command implementation

use super::fetch_context::effective_web_timeout;
use clap::Args;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::core::{FetchContext, ProviderId, SourceMode};
use crate::settings::Settings;

mod claude_swap;
mod fetch_helpers;
mod parallel;
mod render;

pub(super) use fetch_helpers::{
    LoadedAccounts, apply_stored_credentials, load_cli_accounts, scope_key_lane, scope_key_lane_to,
};
use fetch_helpers::{fetch_provider_json_output, fetch_provider_text_output};
pub(super) use parallel::fetch_in_selection_order;
#[cfg(test)]
use render::render_text;
use render::status_json;
pub(super) use render::{
    append_status_line, format_percent, render_status_indicator, render_text_error, usage_pace_json,
};
use render::{is_terminal, print_usage_output};
pub use render::{render_brief_text, render_text_with_status};

pub(super) enum UsageOutput {
    Text(Vec<String>),
    Json {
        results: Vec<serde_json::Value>,
        pretty: bool,
    },
    Toon(Vec<serde_json::Value>),
}

/// `usage --provider` help: without the flag, the enabled providers are read.
pub const PROVIDER_ARG_HELP: &str = "Provider to query (for example: codex, claude, pi, gemini, antigravity/agy, nanogpt, deepseek, codebuff, windsurf, all, both). Default: the providers enabled in settings";

/// Arguments for the usage command
#[derive(Args, Debug, Default)]
pub struct UsageArgs {
    #[arg(short, long, help = PROVIDER_ARG_HELP)]
    pub provider: Option<String>,

    /// Output format: text, json, or toon
    #[arg(short, long, default_value = "text")]
    pub format: UsageOutputFormat,

    /// Shorthand for --format json
    #[arg(long)]
    pub json: bool,

    /// Skip credits line in output
    #[arg(long = "no-credits")]
    pub no_credits: bool,

    /// Disable ANSI colors in text output
    #[arg(long = "no-color")]
    pub no_color: bool,

    /// Pretty-print JSON output
    #[arg(long)]
    pub pretty: bool,

    /// Fetch and include provider status pages
    #[arg(long)]
    pub status: bool,

    /// Fetch all token accounts where supported
    #[arg(long = "all-accounts")]
    pub all_accounts: bool,

    /// Token-account label or 1-based index (requires a single provider)
    #[arg(long = "account")]
    pub account: Option<String>,

    /// Data source: auto, oauth, web, cli (auto follows a saved Mistral usage source)
    #[arg(long, default_value = "auto", value_parser = ["auto", "web", "cli", "oauth"])]
    pub source: String,

    /// Web fetch timeout in seconds
    #[arg(long = "web-timeout", default_value = "60")]
    pub web_timeout: u64,

    /// Print one compact line per provider
    #[arg(long)]
    pub brief: bool,
}

/// Output format enum
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputFormat {
    #[default]
    Text,
    Json,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum UsageOutputFormat {
    #[default]
    Text,
    Json,
    Toon,
}

impl std::str::FromStr for OutputFormat {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "text" => Ok(OutputFormat::Text),
            "json" => Ok(OutputFormat::Json),
            _ => Err(format!("Invalid format: {}. Use 'text' or 'json'", s)),
        }
    }
}

impl std::str::FromStr for UsageOutputFormat {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.to_lowercase().as_str() {
            "text" => Ok(UsageOutputFormat::Text),
            "json" => Ok(UsageOutputFormat::Json),
            "toon" => Ok(UsageOutputFormat::Toon),
            _ => Err(format!(
                "Invalid format: {}. Use 'text', 'json', or 'toon'",
                s
            )),
        }
    }
}

/// Provider selection from CLI args
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderSelection {
    Single(ProviderId),
    Both,
    All,
    /// An explicit provider list in display order: the enabled-provider
    /// default when it is neither one provider nor exactly Codex + Claude
    /// (upstream `ProviderSelection.custom`). Empty when nothing is enabled.
    Custom(Vec<ProviderId>),
}

impl ProviderSelection {
    pub fn from_arg(arg: Option<&str>) -> anyhow::Result<Self> {
        match arg.map(|s| s.to_lowercase()).as_deref() {
            Some("all") => Ok(ProviderSelection::All),
            Some("both") => Ok(ProviderSelection::Both),
            Some(name) => {
                if let Some(id) = ProviderId::from_cli_name(name) {
                    Ok(ProviderSelection::Single(id))
                } else {
                    anyhow::bail!(
                        "Unknown provider: '{}'. Use --help to see available providers.",
                        name
                    )
                }
            }
            None => Ok(ProviderSelection::Single(ProviderId::Claude)), // Default to Claude
        }
    }

    /// Selection for `usage` and serve `/usage`: an explicit provider wins;
    /// without one, the providers enabled in settings decide (upstream
    /// `CodexBarCLI.providerSelection`). `enabled` runs only when no provider
    /// was passed, so an explicit `--provider` never reads settings.
    pub fn from_arg_or_enabled(
        arg: Option<&str>,
        enabled: impl FnOnce() -> Vec<ProviderId>,
    ) -> anyhow::Result<Self> {
        match arg {
            Some(raw) => Self::from_arg(Some(raw)),
            None => Ok(Self::for_enabled(enabled())),
        }
    }

    /// Upstream `providerSelection(rawOverride: nil, enabled:)`: exactly
    /// Codex + Claude is `Both`; any other two or more providers keep the
    /// given display order; one provider is `Single`; nothing enabled is an
    /// empty list.
    pub fn for_enabled(enabled: Vec<ProviderId>) -> Self {
        match enabled.as_slice() {
            [] => ProviderSelection::Custom(Vec::new()),
            [only] => ProviderSelection::Single(*only),
            [ProviderId::Codex, ProviderId::Claude] | [ProviderId::Claude, ProviderId::Codex] => {
                ProviderSelection::Both
            }
            _ => ProviderSelection::Custom(enabled),
        }
    }

    pub fn as_list(&self) -> Vec<ProviderId> {
        match self {
            ProviderSelection::Single(id) => vec![*id],
            ProviderSelection::Both => vec![ProviderId::Codex, ProviderId::Claude],
            ProviderSelection::All => ProviderId::all().to_vec(),
            ProviderSelection::Custom(ids) => ids.clone(),
        }
    }
}

/// Run the usage command
pub async fn run(args: UsageArgs) -> anyhow::Result<()> {
    let command = UsageCommand::from_args(args)?;
    command.log();
    if command.providers.is_empty() && command.format == UsageOutputFormat::Text {
        // JSON and TOON print an empty list; text explains the empty answer.
        eprintln!(
            "No providers are enabled. Enable one with `codexbar config enable <provider>` \
             or pass --provider <name>."
        );
        return Ok(());
    }
    let output = claude_swap::collect_usage_output(&command).await;
    print_usage_output(output)?;
    if command.usage_unavailable.load(Ordering::Relaxed) {
        anyhow::bail!("Usage unavailable.");
    }
    Ok(())
}

struct UsageCommand {
    format: UsageOutputFormat,
    providers: Vec<ProviderId>,
    use_color: bool,
    brief: bool,
    fetch_status: bool,
    pretty: bool,
    /// Optional token-account label/index for a single-provider fetch.
    account: Option<String>,
    /// Read every external claude-swap account for Claude (read-only).
    all_accounts: bool,
    /// `Settings::weekly_progress_work_days` for weekly pace lines (upstream
    /// `CLIRenderer.computePace(weeklyWorkDays:)`).
    weekly_work_days: Option<u8>,
    ctx: FetchContext,
    /// The user shares the app's usage with the CLI
    /// ([crate::cli_usage_cache::cli_opted_in]).
    app_cache_opted_in: bool,
    /// The app's usage cache; None under CODEXBAR_CONFIG, whose settings
    /// the app never sees, and in tests.
    app_cache_path: Option<std::path::PathBuf>,
    /// Set when an Auto active-slot claude-swap row had no usage to show;
    /// `run` fails after printing that output.
    usage_unavailable: AtomicBool,
}

impl UsageCommand {
    fn from_args(args: UsageArgs) -> anyhow::Result<Self> {
        let settings = Settings::load();
        let mut command = Self::from_args_with(args, || settings.get_enabled_provider_ids())?;
        command.weekly_work_days = settings.weekly_progress_work_days;
        command.app_cache_opted_in = crate::cli_usage_cache::cli_opted_in(
            !settings.load_state.is_unreadable_file(),
            settings.share_usage_with_cli,
        );
        if crate::settings::settings_file_override().is_none() {
            command.app_cache_path = crate::cli_usage_cache::default_path();
        }
        Ok(command)
    }

    /// `enabled` supplies the enabled providers for a plain `usage` (no
    /// `--provider`); tests inject it so they never read real settings.
    fn from_args_with(
        args: UsageArgs,
        enabled: impl FnOnce() -> Vec<ProviderId>,
    ) -> anyhow::Result<Self> {
        let format = effective_format(&args);
        let source_mode = SourceMode::parse(&args.source).unwrap_or(SourceMode::Auto);
        if args.all_accounts && args.account.is_some() {
            anyhow::bail!("--all-accounts cannot be combined with --account");
        }
        let providers =
            ProviderSelection::from_arg_or_enabled(args.provider.as_deref(), enabled)?.as_list();
        if args.account.is_some() && providers.len() != 1 {
            anyhow::bail!(
                "--account requires a single --provider (not all, both, or several enabled providers)"
            );
        }

        Ok(Self {
            format,
            providers,
            use_color: !args.no_color && is_terminal(),
            brief: args.brief,
            fetch_status: args.status,
            pretty: args.pretty,
            account: args.account.clone(),
            all_accounts: args.all_accounts,
            weekly_work_days: None,
            ctx: build_usage_fetch_context(&args, source_mode),
            app_cache_opted_in: false,
            app_cache_path: None,
            usage_unavailable: AtomicBool::new(false),
        })
    }

    /// Fallback gate for a failed fetch, read after the fetch so a DPAPI
    /// failure during it counts.
    fn app_cache_gate(&self) -> crate::cli_usage_cache::FallbackGate {
        crate::cli_usage_cache::FallbackGate {
            opted_in: self.app_cache_opted_in,
            default_account_fetch: self.ctx.source_mode == SourceMode::Auto
                && self.account.is_none()
                && !self.all_accounts,
            dpapi_failure_observed: crate::cli_usage_cache::dpapi_decrypt_failure_observed(),
        }
    }

    fn log(&self) {
        tracing::debug!(
            "Running usage command: providers={:?}, format={:?}, source={:?}, status={}",
            self.providers,
            self.format,
            self.ctx.source_mode,
            self.fetch_status
        );
    }
}

fn effective_format(args: &UsageArgs) -> UsageOutputFormat {
    if args.json {
        UsageOutputFormat::Json
    } else {
        args.format
    }
}

fn build_usage_fetch_context(args: &UsageArgs, source_mode: SourceMode) -> FetchContext {
    FetchContext {
        source_mode,
        include_credits: !args.no_credits,
        web_timeout: effective_web_timeout(args.web_timeout),
        // `codexbar usage` is a foreground read: optional enrichment (e.g. the
        // OpenCode Go Zen balance) is worth its full bounded wait (#2583).
        requires_optional_usage_completeness: true,
        // Per-provider opt-ins live in settings, which this shared context
        // does not load; the optional breakdowns stay off here.
        optional_details_enabled: false,
        ..FetchContext::default()
    }
}

#[cfg(test)]
#[path = "usage_tests.rs"]
mod tests;
