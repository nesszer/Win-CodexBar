//! Thin application crate for CodexBar.
//!
//! Re-exports the whole `codexbar_base` surface so every `codexbar::...` path
//! keeps working, and adds the CLI, login runner and the `codexbar` binary on
//! top of it.

pub use codexbar_base::*;

pub mod cli;
pub mod login;
