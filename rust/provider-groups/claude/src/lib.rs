//! Claude provider implementation.
//!
//! This crate holds the Claude fetch, parse and auth code. Shared helpers
//! come from `codexbar-provider-kit` and shared types from `codexbar-base`;
//! the private glob import keeps the moved modules' `crate::core::...`,
//! `crate::browser::...` paths resolving unchanged. `crate::providers::X`
//! resolves through the kit re-export, and `crate::providers::claude` is
//! this crate's provider module. `codexbar-providers` re-exports it so
//! `codexbar::providers::claude::...` paths keep working.

use codexbar_base::*;

pub mod providers {
    #![allow(
        dead_code,
        reason = "provider traits and helpers are shared across modules; not all are consumed in every build"
    )]

    pub use codexbar_provider_kit::providers::*;
    pub mod claude;
}
