//! Provider implementations for CodexBar.
//!
//! This crate holds the per-provider fetch, parse and auth code. Shared types
//! and helpers come from `codexbar-base`; the private glob import keeps the
//! moved modules' `crate::core::...`, `crate::browser::...` paths resolving
//! unchanged. Consumers reach providers through `codexbar::providers` (the
//! `codexbar` facade re-exports this module).

use codexbar_base::*;

pub mod local_usage_summary;
pub mod providers;
