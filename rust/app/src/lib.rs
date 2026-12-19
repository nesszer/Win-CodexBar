//! Thin application crate for CodexBar.
//!
//! Re-exports the whole `codexbar_base` surface plus the provider modules so
//! every `codexbar::...` path keeps working, and adds the CLI, login runner
//! and the `codexbar` binary on top of it.

pub use codexbar_base::*;
pub use codexbar_providers::local_usage_summary;
pub use codexbar_providers::providers;

pub mod cli;
pub mod login;
