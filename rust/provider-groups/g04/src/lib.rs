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
    pub mod bedrock;
    pub mod bifrost;
    pub mod chutes;
    pub mod claudeplatform;
    pub mod helmcode;
    pub mod huggingface;
    pub mod hyper;
    pub mod museai;
    pub mod notion;
    pub mod nous;
    pub mod raycast;
    pub mod soniox;
    pub mod vercel;
    pub mod xai;
    pub use bedrock::BedrockProvider;
    pub use bifrost::BifrostProvider;
    pub use chutes::ChutesProvider;
    pub use claudeplatform::ClaudePlatformProvider;
    pub use helmcode::HelmcodeProvider;
    pub use huggingface::HuggingFaceProvider;
    pub use hyper::HyperProvider;
    pub use museai::MuseAIProvider;
    pub use notion::NotionProvider;
    pub use nous::NousProvider;
    pub use raycast::RaycastProvider;
    pub use soniox::SonioxProvider;
    pub use vercel::VercelProvider;
    pub use xai::XaiProvider;
}
