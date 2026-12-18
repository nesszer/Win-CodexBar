//! Shared helpers for provider implementations.
//!
//! This crate holds the helpers every provider module shares: bounded
//! response reads, browser-cookie sessions, API-key resolution, URL
//! validation, and the small format/JSON readers. Shared types come from
//! `codexbar-base`; the private glob import keeps the moved modules'
//! `crate::core::...`, `crate::browser::...` paths resolving unchanged.
//! `codexbar-providers` re-exports this crate's `providers` module so
//! `crate::providers::<helper>` paths in provider code keep working.

use codexbar_base::*;

pub mod providers;
