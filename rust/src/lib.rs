//! Shared library surface for CodexBar.
//!
//! This keeps the current Rust implementation usable from the existing CLI/bin
//! while giving the rewrite a stable crate dependency for future shells.

pub mod agent_sessions;
pub mod atomic_file;
pub mod browser;
pub mod claude_cli;
pub mod claude_cost_account;
pub mod claude_quota_history;
pub mod cli_usage_cache;
pub mod codex_accounts;
pub mod codex_cli;
pub mod codex_workspaces;
pub mod core;
pub mod cost_reporting_period;
pub mod cost_scanner;
pub mod currency;
pub mod error_reporting;
pub mod host;
pub mod locale;
pub mod logging;
#[cfg(windows)]
pub mod managed_process;
pub mod notifications;
pub mod openai_subscription;
pub mod opencodego_local;
pub mod power_assertion;
pub mod process_environment;
pub mod provider_config;
pub mod refresh_slots;
pub mod secure_file;
pub mod settings;
pub mod sound;
pub mod spend_contract;
pub mod spend_model_ranking;
pub mod spend_trend;

pub mod status;
pub mod switcher_shortcuts;
pub mod system_accent;
pub mod tray;
pub mod tty;
pub mod updater;
pub mod wsl;

pub mod codex_costs;
mod codex_sessions;
mod pi_session_cost;

// The CLI's cost tests build Pi breakdown fixtures; the types are already
// public through `CostSummary`'s fields, so re-export them by name.
pub use pi_session_cost::{PiProjectBreakdown, PiSessionBreakdown, PiUsageTotals};
