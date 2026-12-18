//! Provider implementations for CodexBar.
//!
//! This crate holds the per-provider fetch, parse and auth code. Shared types
//! and helpers come from `codexbar-base`; the private glob import keeps the
//! moved modules' `crate::core::...`, `crate::browser::...` paths resolving
//! unchanged. Consumers reach providers through `codexbar::providers` (the
//! `codexbar` facade re-exports this module).

use codexbar_base::*;

pub mod providers {
    #![allow(
        dead_code,
        reason = "provider traits and helpers are shared across modules; not all are consumed in every build"
    )]

    pub use codexbar_provider_kit::providers::*;
    pub mod amp;
    pub mod commandcode;
    pub mod gemini;
    pub mod googledeveloper;
    pub mod jetbrains;
    pub mod kiro;
    pub mod ollama;
    pub mod openrouter;
    pub mod qoder;
    pub mod venice;
    pub use amp::AmpProvider;
    pub use commandcode::CommandCodeProvider;
    pub use gemini::GeminiProvider;
    pub use googledeveloper::GoogleDeveloperProvider;
    pub use jetbrains::JetBrainsProvider;
    pub use kiro::KiroProvider;
    pub use ollama::OllamaProvider;
    pub use openrouter::OpenRouterProvider;
    pub use qoder::QoderProvider;
    pub use venice::VeniceProvider;
}
