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
    pub mod alibaba;
    pub mod augment;
    pub mod clinepass;
    pub mod coderabbit;
    pub mod cosmic;
    pub mod deepinfra;
    pub mod devin;
    pub mod devpass;
    pub mod elevenlabs;
    pub mod exa;
    pub mod flora;
    pub mod futureagi;
    pub mod gitkraken;
    pub mod kimik2;
    pub mod langdock;
    pub mod llmman;
    pub mod manus;
    pub mod parallel;
    pub mod replicate;
    pub mod sakana;
    pub mod siliconflow;
    pub mod sofya;
    pub mod stepfun;
    pub mod tavily;
    pub mod tinyapi;
    pub mod vertexai;
    pub mod xapi;
    pub use alibaba::{AlibabaProvider, AlibabaRegion};
    pub use augment::AugmentProvider;
    pub use clinepass::ClinePassProvider;
    pub use coderabbit::CodeRabbitProvider;
    pub use cosmic::CosmicProvider;
    pub use deepinfra::DeepInfraProvider;
    pub use devin::DevinProvider;
    pub use devpass::DevPassProvider;
    pub use elevenlabs::ElevenLabsProvider;
    pub use exa::ExaProvider;
    pub use flora::FloraProvider;
    pub use futureagi::FutureAgiProvider;
    pub use gitkraken::GitKrakenProvider;
    pub use kimik2::KimiK2Provider;
    pub use langdock::LangdockProvider;
    pub use llmman::LLMManProvider;
    pub use manus::ManusProvider;
    pub use parallel::ParallelProvider;
    pub use replicate::ReplicateProvider;
    pub use sakana::SakanaProvider;
    pub use siliconflow::SiliconFlowProvider;
    pub use sofya::SofyaProvider;
    pub use stepfun::StepFunProvider;
    pub use tavily::TavilyProvider;
    pub use tinyapi::TinyApiProvider;
    pub use vertexai::VertexAIProvider;
    pub use xapi::XapiProvider;
}
