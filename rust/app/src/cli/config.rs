//! Config command implementation
//!
//! Utilities for validating and inspecting configuration.

use clap::{Parser, Subcommand};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::future::Future;
use std::io::Write;
use std::path::Path;

use super::usage::OutputFormat;
use crate::browser::choice::set_browser_id;
use crate::browser::detection::BrowserType;
use crate::core::{ProviderId, SourceMode, TokenAccountStore};
use crate::providers::copilot::CopilotApi;
use crate::providers::copilot::device_flow::CopilotDeviceFlow;
use crate::providers::copilot::login::{
    SavedCopilotAccount, finish_device_login, start_device_login,
};
use crate::providers::instantiate_provider;
use crate::settings::{ApiKeys, ManualCookies, PreferencesDocument, Settings};

mod cli_login;
mod login;

pub use login::ConfigLoginError;
use login::{ConfigLoginEvent, LoginFailure, report_outcome, write_event};

/// Arguments for the config command
#[derive(Parser, Debug)]
pub struct ConfigArgs {
    #[command(subcommand)]
    pub command: ConfigCommand,
}

#[derive(Subcommand, Debug)]
pub enum ConfigCommand {
    /// Validate configuration files
    Validate,
    /// Dump configuration to stdout
    Dump {
        /// Output format: json or toml
        #[arg(short, long, default_value = "json")]
        format: String,
        /// Include raw secrets (default: redact)
        #[arg(long = "show-secrets", default_value_t = false)]
        show_secrets: bool,
    },
    /// List providers and enabled state
    Providers {
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Enable a provider
    Enable {
        #[command(flatten)]
        target: ConfigProviderArg,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Disable a provider
    Disable {
        #[command(flatten)]
        target: ConfigProviderArg,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Store a provider's usage data source (auto clears the override)
    SetSource {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// Persistent source: auto, web, cli, or oauth
        #[arg(long)]
        source: String,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Store an API key for a provider
    SetApiKey {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// API key to store
        #[arg(long = "api-key")]
        api_key: Option<String>,
        /// Read API key from stdin
        #[arg(long)]
        stdin: bool,
        /// Store the key without enabling the provider
        #[arg(long = "no-enable")]
        no_enable: bool,
    },
    /// Store a manual cookie header for a provider and select the Manual cookie source
    SetCookie {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// Cookie header to store
        #[arg(long)]
        cookie: Option<String>,
        /// Read the cookie header from stdin
        #[arg(long)]
        stdin: bool,
        /// Store the cookie without enabling the provider
        #[arg(long = "no-enable")]
        no_enable: bool,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Set a provider's cookie source (auto or manual)
    SetCookieSource {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// Cookie source: auto or manual
        #[arg(long)]
        source: String,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Set the browser for automatic cookie import
    SetBrowser {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// Browser key, or auto
        #[arg(long)]
        browser: String,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Remove a provider's stored API key and/or manual cookie (both by default)
    ClearCredential {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// Clear only the stored API key
        #[arg(long = "api-key")]
        api_key: bool,
        /// Clear only the stored manual cookie
        #[arg(long)]
        cookie: bool,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Log in to a provider through its own sign-in (GitHub Copilot, Grok, Kiro),
    /// or save a Claude Platform session piped with --stdin
    Login {
        #[command(flatten)]
        target: ConfigProviderArg,
        /// Read the Claude Platform Cookie header from stdin (claudeplatform only)
        #[arg(long)]
        stdin: bool,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
    /// Show configuration file paths
    Path,
    /// Export or import portable preferences (no secrets, no machine state)
    Preferences {
        #[command(subcommand)]
        action: PreferencesAction,
    },
    /// Allow or deny reading (and refreshing) Claude Code's own credentials
    /// (~/.claude/.credentials.json or Credential Manager), or show the
    /// current choice. Off by default; without it Claude Auto falls back to
    /// reduced-fidelity CLI usage.
    ClaudeCodeCredentials {
        /// allow, deny, or status
        #[arg(value_enum)]
        action: ConsentAction,
        #[command(flatten)]
        output: ConfigOutputArgs,
    },
}

#[derive(Subcommand, Debug)]
pub enum PreferencesAction {
    /// Write portable preferences as JSON (to stdout unless --file is given)
    Export {
        /// Destination file
        #[arg(long)]
        file: Option<std::path::PathBuf>,
    },
    /// Apply a preferences file; restart a running CodexBar afterwards
    Import {
        /// Preferences file to read
        #[arg(long)]
        file: std::path::PathBuf,
    },
}

/// `config claude-code-credentials` action.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsentAction {
    /// Let CodexBar read and refresh Claude Code's credentials
    Allow,
    /// Keep Claude Code's credentials closed (the default)
    Deny,
    /// Show the current choice without changing it
    Status,
}

/// `--format`, `--json`, and `--pretty` for the config subcommands that
/// report a result (upstream `CLICommonOptions`).
#[derive(clap::Args, Debug, Clone, Copy, Default)]
pub struct ConfigOutputArgs {
    /// Output format: text or json
    #[arg(short, long, default_value = "text")]
    pub format: OutputFormat,

    /// Shorthand for --format json
    #[arg(long)]
    pub json: bool,

    /// Pretty-print JSON output
    #[arg(long)]
    pub pretty: bool,
}

impl ConfigOutputArgs {
    fn is_json(self) -> bool {
        self.json || self.format == OutputFormat::Json
    }

    fn print_json<T: Serialize>(self, value: &T) -> anyhow::Result<()> {
        super::print_json(value, self.pretty)
    }
}

/// The provider a config subcommand acts on: positional, or `-p/--provider`
/// as upstream spells it.
#[derive(clap::Args, Debug, Clone, Default)]
pub struct ConfigProviderArg {
    /// Provider CLI name or alias
    #[arg(value_name = "PROVIDER", required_unless_present = "provider_option")]
    pub provider: Option<String>,

    /// Provider CLI name or alias (same as the positional PROVIDER)
    #[arg(
        id = "provider_option",
        short = 'p',
        long = "provider",
        value_name = "PROVIDER",
        conflicts_with = "provider"
    )]
    pub provider_option: Option<String>,
}

impl ConfigProviderArg {
    fn name(&self) -> &str {
        self.provider_option
            .as_deref()
            .or(self.provider.as_deref())
            .unwrap_or_default()
    }
}

/// Run the config command
pub async fn run(args: ConfigArgs) -> anyhow::Result<()> {
    match args.command {
        ConfigCommand::Validate => validate_config().await,
        ConfigCommand::Dump {
            format,
            show_secrets,
        } => dump_config(&format, show_secrets).await,
        ConfigCommand::Providers { output } => list_providers(output).await,
        ConfigCommand::Enable { target, output } => {
            set_provider_enabled(target.name(), true, output).await
        }
        ConfigCommand::Disable { target, output } => {
            set_provider_enabled(target.name(), false, output).await
        }
        ConfigCommand::SetSource {
            target,
            source,
            output,
        } => set_provider_source(target.name(), &source, output).await,
        ConfigCommand::SetApiKey {
            target,
            api_key,
            stdin,
            no_enable,
        } => set_api_key(target.name(), api_key.as_deref(), stdin, !no_enable).await,
        ConfigCommand::SetCookie {
            target,
            cookie,
            stdin,
            no_enable,
            output,
        } => set_cookie(target.name(), cookie.as_deref(), stdin, !no_enable, output),
        ConfigCommand::SetCookieSource {
            target,
            source,
            output,
        } => set_cookie_source(target.name(), &source, output),
        ConfigCommand::SetBrowser {
            target,
            browser,
            output,
        } => set_browser(target.name(), &browser, output),
        ConfigCommand::ClearCredential {
            target,
            api_key,
            cookie,
            output,
        } => clear_credential(target.name(), api_key, cookie, output),
        ConfigCommand::Login {
            target,
            stdin,
            output,
        } => login(target.name(), stdin, output)
            .await
            .map_err(anyhow::Error::from),
        ConfigCommand::Path => show_paths().await,
        ConfigCommand::Preferences { action } => transfer_preferences(action),
        ConfigCommand::ClaudeCodeCredentials { action, output } => {
            claude_code_credentials(action, output).await
        }
    }
}

/// Export or import the portable preferences document.
fn transfer_preferences(action: PreferencesAction) -> anyhow::Result<()> {
    match action {
        PreferencesAction::Export { file } => {
            let document = PreferencesDocument::from_settings(&Settings::load())?;
            match file {
                Some(path) => {
                    document.write_file(&path)?;
                    println!(
                        "Config: exported {} preferences to {}",
                        document.len(),
                        path.display()
                    );
                }
                None => print!("{}", document.to_json()),
            }
        }
        PreferencesAction::Import { file: path } => {
            let document = PreferencesDocument::read_file(&path)?;
            let mut settings = Settings::load();
            let applied = document.apply_to(&mut settings)?;
            settings.save()?;
            println!(
                "Config: imported {applied} preferences from {}. Restart CodexBar to apply them to a running app.",
                path.display()
            );
        }
    }
    Ok(())
}

/// Validate configuration files
async fn validate_config() -> anyhow::Result<()> {
    let mut report = ValidationReport::default();
    validate_settings_config(&mut report);
    validate_manual_cookies_config(&mut report);
    validate_token_accounts_config(&mut report);
    report.finish()
}

#[derive(Default)]
struct ValidationReport {
    errors: Vec<String>,
    warnings: Vec<String>,
}

impl ValidationReport {
    fn error(&mut self, message: impl Into<String>) {
        self.errors.push(message.into());
    }

    fn warning(&mut self, message: impl Into<String>) {
        self.warnings.push(message.into());
    }

    fn finish(self) -> anyhow::Result<()> {
        print_validation_summary(&self.errors, &self.warnings)
    }
}

fn validate_settings_config(report: &mut ValidationReport) {
    print!("Checking settings.json... ");
    let Some(path) = Settings::settings_path() else {
        println!("ERROR");
        report.error("settings.json: Could not determine config path");
        return;
    };

    if validate_optional_json_file::<Settings>(&path, "settings.json", report) {
        return;
    }

    println!("NOT FOUND (using defaults)");
    report.warning("settings.json: File does not exist, using defaults");
}

fn validate_manual_cookies_config(report: &mut ValidationReport) {
    print!("Checking manual_cookies.json... ");
    let Some(path) = ManualCookies::cookies_path() else {
        println!("SKIP");
        return;
    };

    if !validate_optional_json_file::<ManualCookies>(&path, "manual_cookies.json", report) {
        println!("NOT FOUND (none configured)");
    }
}

fn validate_optional_json_file<T>(path: &Path, label: &str, report: &mut ValidationReport) -> bool
where
    T: DeserializeOwned,
{
    if !path.exists() {
        return false;
    }

    match read_json_config::<T>(path) {
        Ok(()) => println!("OK"),
        Err(ConfigFileError::Read(e)) => {
            println!("ERROR");
            report.error(format!("{label}: Could not read file: {e}"));
        }
        Err(ConfigFileError::Parse(e)) => {
            println!("INVALID");
            report.error(format!("{label}: {e}"));
        }
    }

    true
}

fn read_json_config<T>(path: &Path) -> Result<(), ConfigFileError>
where
    T: DeserializeOwned,
{
    // Match the application loaders so validation supports DPAPI-protected
    // config files without materializing plaintext on disk.
    let content = crate::secure_file::read_string(path).map_err(ConfigFileError::Read)?;
    serde_json::from_str::<T>(&content)
        .map(|_| ())
        .map_err(ConfigFileError::Parse)
}

enum ConfigFileError {
    Read(std::io::Error),
    Parse(serde_json::Error),
}

fn validate_token_accounts_config(report: &mut ValidationReport) {
    print!("Checking token-accounts.json... ");
    let path = TokenAccountStore::default_path();
    if !path.exists() {
        println!("NOT FOUND (none configured)");
        return;
    }

    match TokenAccountStore::new().load() {
        Ok(_) => println!("OK"),
        Err(e) => {
            println!("INVALID");
            report.error(format!("token-accounts.json: {e}"));
        }
    }
}

fn print_validation_summary(errors: &[String], warnings: &[String]) -> anyhow::Result<()> {
    println!();
    if errors.is_empty() && warnings.is_empty() {
        println!("Configuration is valid.");
    } else {
        if !warnings.is_empty() {
            println!("Warnings:");
            for w in warnings {
                println!("  - {}", w);
            }
        }
        if !errors.is_empty() {
            println!("Errors:");
            for e in errors {
                println!("  - {}", e);
            }
            anyhow::bail!(
                "Configuration validation failed with {} error(s).",
                errors.len()
            );
        }
    }

    Ok(())
}

/// Dump configuration to stdout
async fn dump_config(format: &str, show_secrets: bool) -> anyhow::Result<()> {
    let value = build_dump_value()?;
    let value = sanitize_settings_for_dump(value, show_secrets);

    match format.to_lowercase().as_str() {
        "json" => {
            let json = serde_json::to_string_pretty(&value)?;
            println!("{}", json);
        }
        "toml" => {
            let toml = toml::to_string_pretty(&value)
                .map_err(|e| anyhow::anyhow!("Failed to convert dump to TOML: {e}"))?;
            println!("{}", toml);
        }
        _ => {
            anyhow::bail!("Unknown format '{}'. Supported formats: json, toml", format);
        }
    }

    Ok(())
}

fn build_dump_value() -> anyhow::Result<serde_json::Value> {
    let settings = Settings::load();
    let mut root = serde_json::to_value(&settings)?;

    if let Some(obj) = root.as_object_mut() {
        obj.insert(
            "api_keys".to_string(),
            serde_json::to_value(ApiKeys::load())?,
        );
        obj.insert(
            "manual_cookies".to_string(),
            serde_json::to_value(ManualCookies::load())?,
        );

        let token_accounts = TokenAccountStore::new()
            .load()
            .unwrap_or_default()
            .into_iter()
            .map(|(id, data)| (id.cli_name().to_string(), data))
            .collect::<std::collections::BTreeMap<_, _>>();
        obj.insert(
            "token_accounts".to_string(),
            serde_json::to_value(token_accounts)?,
        );
    }

    Ok(root)
}

/// Recursively redact secret-shaped fields for `config dump`.
///
/// When `show_secrets` is true the value is returned unchanged.
fn sanitize_settings_for_dump(value: serde_json::Value, show_secrets: bool) -> serde_json::Value {
    if show_secrets {
        return value;
    }
    redact_secrets_value(value)
}

fn is_secret_field_name(key: &str) -> bool {
    let normalized: String = key
        .chars()
        .filter(|c| *c != '_')
        .flat_map(|c| c.to_lowercase())
        .collect();
    matches!(
        normalized.as_str(),
        "apikey"
            | "secretkey"
            | "cookieheader"
            | "manualcookieheader"
            | "token"
            | "apitoken"
            | "managementapitoken"
            | "httpproxypassword"
            | "password"
    )
}

fn redact_secrets_value(value: serde_json::Value) -> serde_json::Value {
    match value {
        serde_json::Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, child) in map {
                if is_secret_field_name(&key) {
                    out.insert(key, serde_json::Value::String("[REDACTED]".to_string()));
                } else {
                    out.insert(key, redact_secrets_value(child));
                }
            }
            serde_json::Value::Object(out)
        }
        serde_json::Value::Array(items) => {
            serde_json::Value::Array(items.into_iter().map(redact_secrets_value).collect())
        }
        other => other,
    }
}

/// One `config providers` row; the JSON shape matches upstream's
/// `ConfigProviderStatusResult`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigProviderStatus {
    provider: String,
    display_name: String,
    enabled: bool,
    default_enabled: bool,
    authentication: ConfigProviderAuthentication,
    setup: crate::core::ProviderSetup,
}

/// The `authentication` object upstream reports, for the parts this CLI supports.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigProviderAuthentication {
    /// Source modes the provider accepts, sorted.
    source_modes: Vec<&'static str>,
    /// True when `config set-api-key` accepts the provider.
    #[serde(rename = "supportsConfigAPIKey")]
    supports_config_api_key: bool,
    /// True when `config set-cookie` accepts the provider.
    supports_config_cookie_header: bool,
    /// Sorted, de-duplicated env names from the setup route inputs only.
    environment_variables: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    login_command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    token_accounts: Option<ConfigTokenAccounts>,
}

/// Token-account wording the desktop app shows for a provider.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigTokenAccounts {
    title: &'static str,
    setup_hint: &'static str,
}

/// Providers `config login` signs in to. `login()` refuses every other provider before it dispatches.
/// Grok and Kiro are a Windows addition; upstream sets `loginCommand` for Copilot only.
const CONFIG_LOGIN_PROVIDERS: [ProviderId; 3] =
    [ProviderId::Copilot, ProviderId::Grok, ProviderId::Kiro];

const LOGIN_UNSUPPORTED_MESSAGE: &str = "Login is supported for copilot, grok, kiro and claudeplatform. Use --provider copilot, grok or kiro, or --provider claudeplatform --stdin.";
const CLAUDE_PLATFORM_STDIN_REQUIRED: &str =
    "Claude Platform login reads a Cookie header from stdin. Pipe it with --stdin.";
const STDIN_CLAUDE_PLATFORM_ONLY: &str =
    "--stdin is only supported with --provider claudeplatform.";
const CLAUDE_PLATFORM_COOKIE_MISSING: &str =
    "Paste a platform.claude.com Cookie header containing sessionKey.";

/// Checks the provider and `--stdin` pairing before any network call.
/// Claude Platform needs `--stdin`; every other login rejects it.
fn config_login_provider(raw: &str, read_from_stdin: bool) -> Result<ProviderId, ConfigLoginError> {
    let id = parse_provider(raw).map_err(ConfigLoginError::usage)?;
    if id != ProviderId::ClaudePlatform && !CONFIG_LOGIN_PROVIDERS.contains(&id) {
        return Err(ConfigLoginError::usage(LOGIN_UNSUPPORTED_MESSAGE));
    }
    match (id == ProviderId::ClaudePlatform, read_from_stdin) {
        (true, false) => Err(ConfigLoginError::usage(CLAUDE_PLATFORM_STDIN_REQUIRED)),
        (false, true) => Err(ConfigLoginError::usage(STDIN_CLAUDE_PLATFORM_ONLY)),
        _ => Ok(id),
    }
}

/// Returns the `sessionKey` Cookie header for a Claude Platform login. The
/// `Cookie:` label is stripped; a header with control characters or without a
/// non-empty `sessionKey` is rejected. The error never echoes the input.
fn claude_platform_login_cookie(raw: &str) -> Result<String, ConfigLoginError> {
    let header = crate::providers::normalize_cookie_header(raw)
        .ok_or_else(|| ConfigLoginError::usage(CLAUDE_PLATFORM_COOKIE_MISSING))?;
    let has_session = crate::providers::cookie_values(&header, "sessionKey")
        .iter()
        .any(|value| !value.is_empty());
    if !has_session {
        return Err(ConfigLoginError::usage(CLAUDE_PLATFORM_COOKIE_MISSING));
    }
    Ok(header)
}

/// Reads a piped Cookie header, capped at the desktop field's size. The input
/// is never echoed.
fn read_login_stdin(reader: impl std::io::Read) -> anyhow::Result<String> {
    use std::io::Read;
    let mut buffer = String::new();
    reader
        .take(MAX_COOKIE_HEADER_LEN as u64 + 1)
        .read_to_string(&mut buffer)?;
    if buffer.len() > MAX_COOKIE_HEADER_LEN {
        anyhow::bail!("The piped Cookie header is too large.");
    }
    Ok(buffer)
}

/// Reads the piped Cookie header for `config login --stdin`. A read failure
/// happens before validation, so it goes through the same reporter as the
/// Console checks; JSON mode then always ends with an event.
fn read_claude_platform_stdin(
    reader: impl std::io::Read,
    json: bool,
    out: &mut impl Write,
) -> Result<String, ConfigLoginError> {
    match read_login_stdin(reader) {
        Ok(raw) => Ok(raw),
        Err(error) => report_outcome(json, out, Err(ConfigLoginError::other(error))),
    }
}

/// The `config login` command for `id`, when `config login` supports it.
fn config_login_command(id: ProviderId) -> Option<String> {
    CONFIG_LOGIN_PROVIDERS
        .contains(&id)
        .then(|| format!("codexbar config login --provider {}", id.cli_name()))
}

/// One `config providers` text row, built from the provider's static metadata.
fn provider_text_line(
    cli_name: &str,
    enabled: bool,
    default_enabled: bool,
    display_name: &str,
) -> String {
    let state = if enabled { "enabled" } else { "disabled" };
    let default_marker = if default_enabled { " default" } else { "" };
    format!("{cli_name}: {state}{default_marker} ({display_name})")
}

#[cfg(test)]
impl ConfigProviderStatus {
    fn text_line(&self) -> String {
        provider_text_line(
            &self.provider,
            self.enabled,
            self.default_enabled,
            &self.display_name,
        )
    }
}

fn provider_statuses(settings: &Settings) -> Vec<ConfigProviderStatus> {
    let api_key_providers = crate::settings::get_api_key_providers();
    ProviderId::all()
        .iter()
        .filter(|id| settings.is_provider_listed(**id))
        .map(|id| {
            let provider = instantiate_provider(*id);
            let setup = provider.setup();
            let mut source_modes: Vec<&'static str> = provider
                .available_sources()
                .into_iter()
                .map(source_mode_name)
                .collect();
            source_modes.sort_unstable();
            let mut environment_variables: Vec<&'static str> = setup
                .routes
                .iter()
                .flat_map(|route| route.required_inputs)
                .flat_map(|input| input.environment_variables.iter().copied())
                .collect();
            environment_variables.sort_unstable();
            environment_variables.dedup();
            ConfigProviderStatus {
                provider: id.cli_name().to_string(),
                display_name: id.display_name().to_string(),
                enabled: settings.is_provider_enabled(*id),
                default_enabled: provider.metadata().default_enabled,
                authentication: ConfigProviderAuthentication {
                    source_modes,
                    supports_config_api_key: api_key_providers.iter().any(|info| info.id == *id),
                    supports_config_cookie_header: id.cookie_domain().is_some(),
                    environment_variables,
                    login_command: config_login_command(*id),
                    token_accounts: crate::core::TokenAccountSupport::for_provider(*id).map(
                        |support| ConfigTokenAccounts {
                            title: support.title,
                            setup_hint: support.subtitle,
                        },
                    ),
                },
                setup,
            }
        })
        .collect()
}

/// List provider enabled state. Text needs only static metadata, so it builds no provider; JSON also reports setup and sources, which come from the provider itself.
async fn list_providers(output: ConfigOutputArgs) -> anyhow::Result<()> {
    let settings = Settings::load();
    if output.is_json() {
        return output.print_json(&provider_statuses(&settings));
    }
    for id in ProviderId::all()
        .iter()
        .filter(|id| settings.is_provider_listed(**id))
    {
        println!(
            "{}",
            provider_text_line(
                id.cli_name(),
                settings.is_provider_enabled(*id),
                id.metadata().default_enabled,
                id.display_name(),
            )
        );
    }
    Ok(())
}

/// `config enable|disable` JSON result (upstream `ConfigProviderToggleResult`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigProviderToggle {
    provider: String,
    display_name: String,
    enabled: bool,
    config_path: Option<String>,
}

/// Enable or disable a provider by CLI name.
async fn set_provider_enabled(
    provider: &str,
    enabled: bool,
    output: ConfigOutputArgs,
) -> anyhow::Result<()> {
    let id = parse_provider(provider)?;
    let mut settings = Settings::load();
    if enabled {
        settings.enable_provider(id);
    } else {
        settings.disable_provider(id);
    }
    settings.save()?;
    if output.is_json() {
        return output.print_json(&ConfigProviderToggle {
            provider: id.cli_name().to_string(),
            display_name: id.display_name().to_string(),
            enabled,
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    let state = if enabled { "enabled" } else { "disabled" };
    println!("Config: {state} {}", id.display_name());
    Ok(())
}

/// `config set-source` JSON result (upstream `ConfigSetSourceResult`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigSetSourceResult {
    provider: String,
    display_name: String,
    enabled: bool,
    source: String,
    config_path: Option<String>,
}

const SET_SOURCE_CHOICES: &str = "auto|web|cli|oauth";

fn source_mode_name(mode: SourceMode) -> &'static str {
    match mode {
        SourceMode::Auto => "auto",
        SourceMode::OAuth => "oauth",
        SourceMode::Web => "web",
        SourceMode::Cli => "cli",
    }
}

/// Validate `set-source` arguments without reading settings, so argument
/// errors surface before the config file is touched (upstream ordering).
fn config_source_selection(
    raw_provider: &str,
    raw_source: &str,
) -> anyhow::Result<(ProviderId, SourceMode)> {
    let id = parse_provider(raw_provider)?;
    let source = SourceMode::parse(raw_source.trim()).ok_or_else(|| {
        anyhow::anyhow!("Unknown source '{raw_source}'. Use --source {SET_SOURCE_CHOICES}.")
    })?;
    let mut supported: Vec<&str> = instantiate_provider(id)
        .available_sources()
        .into_iter()
        .map(source_mode_name)
        .collect();
    if !supported.contains(&source_mode_name(source)) {
        supported.sort_unstable();
        supported.dedup();
        anyhow::bail!(
            "Source {} is not supported for {}. Supported sources: {}.",
            source_mode_name(source),
            id.cli_name(),
            supported.join(", ")
        );
    }
    Ok((id, source))
}

/// Store a provider's usage source without touching its enablement.
async fn set_provider_source(
    provider: &str,
    source: &str,
    output: ConfigOutputArgs,
) -> anyhow::Result<()> {
    let (id, mode) = config_source_selection(provider, source)?;
    let mut settings = Settings::load();
    settings.set_usage_source(id, source_mode_name(mode));
    settings.save()?;
    if output.is_json() {
        return output.print_json(&ConfigSetSourceResult {
            provider: id.cli_name().to_string(),
            display_name: id.display_name().to_string(),
            enabled: settings.is_provider_enabled(id),
            source: source_mode_name(mode).to_string(),
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    println!(
        "Config: {} source set to {}",
        id.display_name(),
        source_mode_name(mode)
    );
    Ok(())
}

/// `config claude-code-credentials` JSON result.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ClaudeCodeCredentialsConsent {
    allowed: bool,
    config_path: Option<String>,
}

/// Apply a consent action to the settings `claude_allow_reading_claude_code_credentials`
/// flag; returns whether it changed (and so needs saving).
fn apply_consent_action(settings: &mut Settings, action: ConsentAction) -> bool {
    let allowed = match action {
        ConsentAction::Allow => true,
        ConsentAction::Deny => false,
        ConsentAction::Status => return false,
    };
    let changed = settings.claude_allow_reading_claude_code_credentials != allowed;
    settings.claude_allow_reading_claude_code_credentials = allowed;
    changed
}

fn consent_text(allowed: bool) -> &'static str {
    if allowed {
        "Claude Code credentials: allowed (CodexBar may read and refresh Claude Code's OAuth credentials)"
    } else {
        "Claude Code credentials: not allowed (Claude Auto falls back to reduced-fidelity CLI usage)"
    }
}

/// Allow, deny, or show consent to read Claude Code's own credentials.
async fn claude_code_credentials(
    action: ConsentAction,
    output: ConfigOutputArgs,
) -> anyhow::Result<()> {
    let mut settings = Settings::load();
    if apply_consent_action(&mut settings, action) {
        settings.save()?;
    }
    let allowed = settings.claude_allow_reading_claude_code_credentials;
    if output.is_json() {
        return output.print_json(&ClaudeCodeCredentialsConsent {
            allowed,
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    println!("{}", consent_text(allowed));
    Ok(())
}

/// Store an API key and optionally enable the provider.
async fn set_api_key(
    provider: &str,
    api_key: Option<&str>,
    read_from_stdin: bool,
    enable_provider: bool,
) -> anyhow::Result<()> {
    let id = parse_provider(provider)?;
    ensure_provider_accepts_api_key(id)?;
    let api_key = resolve_api_key_input(api_key, read_from_stdin)?;

    let mut keys = ApiKeys::load();
    keys.set(id.cli_name(), &api_key, None);
    keys.save()?;

    if enable_provider {
        let mut settings = Settings::load();
        settings.enable_provider(id);
        settings.save()?;
    }

    let suffix = if enable_provider { " and enabled" } else { "" };
    println!("Config: stored API key for {}{suffix}", id.display_name());
    Ok(())
}

fn parse_provider(raw: &str) -> anyhow::Result<ProviderId> {
    ProviderId::from_cli_name(raw).ok_or_else(|| {
        anyhow::anyhow!(
            "Unknown provider '{}'. Run `codexbar config providers` to list providers.",
            raw
        )
    })
}

fn ensure_provider_accepts_api_key(id: ProviderId) -> anyhow::Result<()> {
    if crate::settings::get_api_key_providers()
        .iter()
        .any(|provider| provider.id == id)
    {
        return Ok(());
    }
    anyhow::bail!("{} does not support stored API keys.", id.display_name())
}

fn resolve_api_key_input(api_key: Option<&str>, read_from_stdin: bool) -> anyhow::Result<String> {
    if api_key.is_some() && read_from_stdin {
        anyhow::bail!("Use either --api-key or --stdin, not both.");
    }

    let raw = if read_from_stdin {
        let mut buffer = String::new();
        use std::io::Read;
        std::io::stdin().read_to_string(&mut buffer)?;
        Some(buffer)
    } else {
        api_key.map(ToString::to_string)
    };

    let mut value = raw
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Missing API key. Pass --api-key <key> or use --stdin."))?;

    if (value.starts_with('"') && value.ends_with('"'))
        || (value.starts_with('\'') && value.ends_with('\''))
    {
        value.remove(0);
        value.pop();
    }

    let value = value.trim().to_string();
    if value.is_empty() {
        anyhow::bail!("Missing API key. Pass --api-key <key> or use --stdin.");
    }
    Ok(value)
}

/// `config set-cookie` JSON result (upstream `ConfigSetCookieResult`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigSetCookieResult {
    provider: String,
    enabled: bool,
    config_path: Option<String>,
}

/// Loads a credential store that the command may save again. A missing file
/// is an empty store. A file that exists but cannot be read or parsed stops the
/// command, so the save cannot replace it with a store that lost its entries.
/// The parse error is not shown because serde can quote stored values.
fn load_credential_store<T: DeserializeOwned + Default>(
    path: Option<std::path::PathBuf>,
    name: &str,
) -> anyhow::Result<T> {
    let Some(path) = path else {
        return Ok(T::default());
    };
    let content = match crate::secure_file::read_string(&path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(T::default()),
        Err(error) => anyhow::bail!("{name} could not be read ({error}); nothing was changed."),
    };
    serde_json::from_str(&content)
        .map_err(|_| anyhow::anyhow!("{name} could not be parsed; nothing was changed."))
}

/// Same ceiling the desktop manual-cookie field enforces.
const MAX_COOKIE_HEADER_LEN: usize = 64 * 1024;

/// Store a manual cookie header, select the Manual cookie source, and
/// optionally enable the provider. The cookie is never echoed.
fn set_cookie(
    provider: &str,
    cookie: Option<&str>,
    read_from_stdin: bool,
    enable_provider: bool,
    output: ConfigOutputArgs,
) -> anyhow::Result<()> {
    let id = config_cookie_provider(provider)?;
    if cookie.is_some() && read_from_stdin {
        anyhow::bail!("Use either --cookie or --stdin, not both.");
    }
    let raw = if read_from_stdin {
        let mut buffer = String::new();
        use std::io::Read;
        std::io::stdin().read_to_string(&mut buffer)?;
        Some(buffer)
    } else {
        cookie.map(ToString::to_string)
    };
    let cookie_header = clean_cookie_header(raw.as_deref())?;

    let mut cookies: ManualCookies =
        load_credential_store(ManualCookies::cookies_path(), "manual_cookies.json")?;
    let mut settings = Settings::load();
    if settings.load_state.is_unreadable_file() {
        anyhow::bail!("settings.json could not be read; nothing was changed.");
    }
    apply_set_cookie(
        &mut settings,
        &mut cookies,
        id,
        &cookie_header,
        enable_provider,
    );
    cookies.save()?;
    settings.save()?;

    let enabled = settings.is_provider_enabled(id);
    if output.is_json() {
        return output.print_json(&ConfigSetCookieResult {
            provider: id.cli_name().to_string(),
            enabled,
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    let suffix = if enabled { " and enabled" } else { "" };
    println!(
        "Config: stored manual cookie for {}{suffix}",
        id.display_name()
    );
    Ok(())
}

/// `config set-cookie-source` JSON result.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigSetCookieSourceResult {
    provider: String,
    cookie_source: String,
    config_path: Option<String>,
}

/// Validate `set-cookie-source` arguments without reading settings, so
/// argument errors surface before the config file is touched.
fn config_cookie_source_selection(
    raw_provider: &str,
    raw_source: &str,
) -> anyhow::Result<(ProviderId, &'static str)> {
    let id = config_cookie_provider(raw_provider)?;
    let source = match raw_source.trim() {
        "auto" => "auto",
        "manual" => "manual",
        other => {
            anyhow::bail!("Unknown cookie source '{other}'. Use --source auto|manual.");
        }
    };
    Ok((id, source))
}

/// Store a provider's cookie source without touching its stored cookie or
/// enablement.
fn set_cookie_source(provider: &str, source: &str, output: ConfigOutputArgs) -> anyhow::Result<()> {
    let (id, source) = config_cookie_source_selection(provider, source)?;
    let mut settings = Settings::load();
    if settings.load_state.is_unreadable_file() {
        anyhow::bail!("settings.json could not be read; nothing was changed.");
    }
    settings.set_cookie_source(id, source);
    settings.save()?;
    if output.is_json() {
        return output.print_json(&ConfigSetCookieSourceResult {
            provider: id.cli_name().to_string(),
            cookie_source: source.to_string(),
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    println!(
        "Config: {} cookie source set to {}",
        id.display_name(),
        source
    );
    Ok(())
}

/// `config set-browser` JSON result.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigSetBrowserResult {
    provider: String,
    browser: String,
    config_path: Option<String>,
}

/// Validate `set-browser` arguments without reading settings, so argument
/// errors surface before the config file is touched.
fn config_browser_selection(
    raw_provider: &str,
    raw_browser: &str,
) -> anyhow::Result<(ProviderId, &'static str)> {
    let id = config_cookie_provider(raw_provider)?;
    if !id.imports_browser_cookies() {
        anyhow::bail!("{raw_provider} does not import browser cookies automatically.");
    }
    let browser = match raw_browser.trim() {
        "auto" => "",
        other => match BrowserType::from_key(other) {
            Some(browser) => browser.key(),
            None => {
                let keys = BrowserType::all()
                    .iter()
                    .map(|browser| browser.key())
                    .collect::<Vec<_>>()
                    .join(", ");
                anyhow::bail!("Unknown browser '{other}'. Use auto or one of: {keys}.");
            }
        },
    };
    Ok((id, browser))
}

/// Store a provider's browser choice for automatic cookie imports, clearing
/// its cached cookie header when the choice changes.
fn set_browser(provider: &str, browser: &str, output: ConfigOutputArgs) -> anyhow::Result<()> {
    let (id, browser) = config_browser_selection(provider, browser)?;
    let mut settings = Settings::load();
    if settings.load_state.is_unreadable_file() {
        anyhow::bail!("settings.json could not be read; nothing was changed.");
    }
    set_browser_id(&mut settings, id, browser);
    settings.save()?;
    let label = if browser.is_empty() { "auto" } else { browser };
    if output.is_json() {
        return output.print_json(&ConfigSetBrowserResult {
            provider: id.cli_name().to_string(),
            browser: label.to_string(),
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    println!("Config: {} browser set to {}", id.display_name(), label);
    Ok(())
}

/// Only providers with a cookie domain read a stored manual cookie; the
/// desktop manual-cookie field applies the same rule.
fn config_cookie_provider(raw: &str) -> anyhow::Result<ProviderId> {
    let id = parse_provider(raw)?;
    if id.cookie_domain().is_none() {
        anyhow::bail!("{raw} does not support config cookies.");
    }
    Ok(id)
}

fn clean_cookie_header(raw: Option<&str>) -> anyhow::Result<String> {
    let value = raw
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("Missing cookie. Pass --cookie <header> or pipe it with --stdin.")
        })?;
    if value.contains(['\r', '\n']) {
        anyhow::bail!("Cookie header must be a single line.");
    }
    if value.len() > MAX_COOKIE_HEADER_LEN {
        anyhow::bail!("Cookie header is too long.");
    }
    Ok(value.to_string())
}

fn apply_set_cookie(
    settings: &mut Settings,
    cookies: &mut ManualCookies,
    id: ProviderId,
    cookie_header: &str,
    enable_provider: bool,
) {
    cookies.set(id.cli_name(), cookie_header);
    settings.set_cookie_source(id, "manual");
    if enable_provider {
        settings.enable_provider(id);
    }
}

/// A stored credential `config clear-credential` can remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
enum CredentialField {
    ApiKey,
    CookieHeader,
}

impl CredentialField {
    const ALL: [CredentialField; 2] = [CredentialField::ApiKey, CredentialField::CookieHeader];

    fn description(self) -> &'static str {
        match self {
            CredentialField::ApiKey => "API key",
            CredentialField::CookieHeader => "manual cookie",
        }
    }
}

/// `config clear-credential` JSON result (upstream `ConfigClearCredentialResult`).
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct ConfigClearCredentialResult {
    provider: String,
    cleared: Vec<CredentialField>,
    config_path: Option<String>,
}

/// Both credentials unless a flag narrows the command to one of them.
fn credential_fields(api_key: bool, cookie: bool) -> Vec<CredentialField> {
    if !api_key && !cookie {
        return CredentialField::ALL.to_vec();
    }
    CredentialField::ALL
        .into_iter()
        .filter(|field| match field {
            CredentialField::ApiKey => api_key,
            CredentialField::CookieHeader => cookie,
        })
        .collect()
}

/// Removes the requested stored credentials and reports which ones existed.
/// Enablement, cookie and usage sources, and token accounts are untouched,
/// so a cleared cookie leaves Manual selected.
fn clear_stored_credentials(
    keys: &mut ApiKeys,
    cookies: &mut ManualCookies,
    id: ProviderId,
    fields: &[CredentialField],
) -> Vec<CredentialField> {
    let name = id.cli_name();
    let mut cleared = Vec::new();
    if fields.contains(&CredentialField::ApiKey) && keys.has_key(name) {
        keys.remove(name);
        cleared.push(CredentialField::ApiKey);
    }
    if fields.contains(&CredentialField::CookieHeader) && cookies.get(name).is_some() {
        cookies.remove(name);
        cleared.push(CredentialField::CookieHeader);
    }
    cleared
}

fn describe_credentials(fields: &[CredentialField], joiner: &str) -> String {
    fields
        .iter()
        .map(|field| field.description())
        .collect::<Vec<_>>()
        .join(&format!(" {joiner} "))
}

fn clear_credential(
    provider: &str,
    api_key: bool,
    cookie: bool,
    output: ConfigOutputArgs,
) -> anyhow::Result<()> {
    let id = parse_provider(provider)?;
    let fields = credential_fields(api_key, cookie);
    let mut keys: ApiKeys = if fields.contains(&CredentialField::ApiKey) {
        load_credential_store(ApiKeys::keys_path(), "api_keys.json")?
    } else {
        ApiKeys::default()
    };
    let mut cookies: ManualCookies = if fields.contains(&CredentialField::CookieHeader) {
        load_credential_store(ManualCookies::cookies_path(), "manual_cookies.json")?
    } else {
        ManualCookies::default()
    };
    let cleared = clear_stored_credentials(&mut keys, &mut cookies, id, &fields);
    // Nothing stored means nothing to write; a missing file stays missing.
    if cleared.contains(&CredentialField::ApiKey) {
        keys.save()?;
    }
    if cleared.contains(&CredentialField::CookieHeader) {
        cookies.save()?;
    }

    if output.is_json() {
        return output.print_json(&ConfigClearCredentialResult {
            provider: id.cli_name().to_string(),
            cleared,
            config_path: Settings::settings_path().map(|path| path.display().to_string()),
        });
    }
    if cleared.is_empty() {
        println!(
            "Config: no stored {} for {}",
            describe_credentials(&fields, "or"),
            id.display_name()
        );
    } else {
        println!(
            "Config: cleared {} for {}",
            describe_credentials(&cleared, "and"),
            id.display_name()
        );
    }
    Ok(())
}

/// Run `config login`. GitHub Copilot uses a device code; Grok and Kiro run
/// their own CLI sign-in.
///
/// Output goes through `std::io::stdout()` rather than a held lock, because
/// the Kiro sign-in link is written from the login thread.
async fn login(
    provider: &str,
    read_from_stdin: bool,
    output: ConfigOutputArgs,
) -> Result<(), ConfigLoginError> {
    let id = config_login_provider(provider, read_from_stdin)?;
    let json = output.is_json();
    let out = &mut std::io::stdout();
    match id {
        ProviderId::Copilot => {
            let flow = CopilotDeviceFlow::new();
            let api = CopilotApi::new();
            let store = TokenAccountStore::new();
            run_copilot_login(&flow, &api, &store, json, out, login::ctrl_c(), || {
                enable_provider(ProviderId::Copilot)
            })
            .await
            .map(|_| ())
        }
        ProviderId::Grok => cli_login::login_grok(json, out).await,
        ProviderId::Kiro => cli_login::login_kiro(json, out).await,
        ProviderId::ClaudePlatform => {
            let raw = read_claude_platform_stdin(std::io::stdin(), json, out)?;
            let cookie = claude_platform_login_cookie(&raw)?;
            let (Some(settings), Some(cookies)) =
                (Settings::settings_path(), ManualCookies::cookies_path())
            else {
                return report_outcome(
                    json,
                    out,
                    Err(ConfigLoginError::other(
                        "Could not determine the config path.",
                    )),
                );
            };
            let provider = crate::providers::claudeplatform::ClaudePlatformProvider::new();
            let paths = cli_login::ClaudePlatformPaths {
                settings: &settings,
                cookies: &cookies,
            };
            cli_login::login_claude_platform(&provider, &cookie, json, out, login::ctrl_c(), paths)
                .await
        }
        _ => Err(ConfigLoginError::usage(LOGIN_UNSUPPORTED_MESSAGE)),
    }
}

/// Turns `id` on after a saved login. Only `config login` does this; the
/// desktop sign-in keeps its current behavior.
fn enable_provider(id: ProviderId) -> anyhow::Result<()> {
    let mut settings = Settings::load();
    settings.enable_provider(id);
    settings.save()
}

/// The error for a sign-in that finished but whose settings write failed.
/// `saved_account` is true when CodexBar itself stored the credential, so the
/// message tells the user the account is already there.
fn enable_failed(
    id: ProviderId,
    saved_account: bool,
    error: impl std::fmt::Display,
) -> ConfigLoginError {
    let done = if saved_account {
        "Signed in and saved the account"
    } else {
        "Signed in"
    };
    ConfigLoginError::other(format!(
        "{done}, but could not enable {}: {error}",
        id.display_name()
    ))
}

/// Runs the Copilot device login and writes progress to `out`. In JSON mode
/// each event is one line; in text mode the URL and code are two lines.
///
/// The account is saved before `enable` runs, and `enable` runs before the
/// `authorized` event. `cancel` (Ctrl-C in the CLI) is checked first, so once
/// it fires the flow stops before it can save anything else.
async fn run_copilot_login(
    flow: &CopilotDeviceFlow,
    api: &CopilotApi,
    store: &TokenAccountStore,
    json: bool,
    out: &mut impl Write,
    cancel: impl Future<Output = ()>,
    enable: impl FnOnce() -> anyhow::Result<()>,
) -> Result<SavedCopilotAccount, ConfigLoginError> {
    let result = tokio::select! {
        biased;
        () = cancel => Err(ConfigLoginError::new(LoginFailure::Cancelled, "Login cancelled.")),
        saved = copilot_steps(flow, api, store, json, out) => saved,
    };
    let result = result.and_then(|mut saved| {
        enable().map_err(|error| enable_failed(ProviderId::Copilot, true, error))?;
        saved.enabled = true;
        Ok(saved)
    });
    report_outcome(json, out, result)
}

async fn copilot_steps(
    flow: &CopilotDeviceFlow,
    api: &CopilotApi,
    store: &TokenAccountStore,
    json: bool,
    out: &mut impl Write,
) -> Result<SavedCopilotAccount, ConfigLoginError> {
    let device = start_device_login(flow).await?;
    write_event(
        out,
        json,
        &ConfigLoginEvent::pending(
            &device.verification_uri,
            &device.user_code,
            device.expires_in,
        ),
    )?;
    Ok(finish_device_login(flow, api, store, &device).await?)
}

/// Show configuration file paths
async fn show_paths() -> anyhow::Result<()> {
    println!("Configuration paths:");

    if let Some(path) = Settings::settings_path() {
        let exists = if path.exists() { "" } else { " (not found)" };
        println!("  Settings:       {}{}", path.display(), exists);
    } else {
        println!("  Settings:       (could not determine path)");
    }

    if let Some(path) = ManualCookies::cookies_path() {
        let exists = if path.exists() { "" } else { " (not found)" };
        println!("  Manual cookies: {}{}", path.display(), exists);
    } else {
        println!("  Manual cookies: (could not determine path)");
    }

    let token_path = TokenAccountStore::default_path();
    let exists = if token_path.exists() {
        ""
    } else {
        " (not found)"
    };
    println!("  Token accounts: {}{}", token_path.display(), exists);

    if crate::settings::settings_file_override().is_some() {
        println!();
        println!(
            "Settings file from {}; the stores above sit beside it.",
            crate::settings::CONFIG_PATH_ENV
        );
    }

    // Show config directory
    if let Some(codexbar_dir) = crate::settings::config_store_dir() {
        println!();
        println!("Config directory: {}", codexbar_dir.display());
    }

    Ok(())
}

#[cfg(test)]
mod tests;
