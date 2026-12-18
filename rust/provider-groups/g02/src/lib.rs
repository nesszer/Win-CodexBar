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
    pub mod alibabatokenplan;
    pub mod copilot;
    pub mod deepseek;
    pub mod litellm;
    pub mod munito;
    pub mod muse;
    pub mod qwencloud;
    pub mod zai;
    pub use alibabatokenplan::{AlibabaTokenPlanProvider, AlibabaTokenPlanRegion};
    pub use copilot::CopilotProvider;
    pub use deepseek::DeepSeekProvider;
    pub use litellm::LiteLLMProvider;
    pub use munito::MunitoProvider;
    pub use muse::MuseProvider;
    pub use qwencloud::QwenCloudProvider;
    pub use zai::ZaiProvider;
}
