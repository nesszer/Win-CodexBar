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
    pub mod abacus;
    pub mod aixy;
    pub mod chatbox;
    pub mod clawrouter;
    pub mod doubao;
    pub mod factory;
    pub mod ibmbob;
    pub mod kilo;
    pub mod lithosai;
    pub mod llmproxy;
    pub mod neuralwatt;
    pub mod perplexity;
    pub mod sub2api;
    pub mod synthetic;
    pub mod traecn;
    pub mod zed;
    pub mod zoommate;
    pub use abacus::AbacusProvider;
    pub use aixy::AixyProvider;
    pub use chatbox::ChatboxProvider;
    pub use clawrouter::ClawRouterProvider;
    pub use doubao::DoubaoProvider;
    pub use factory::FactoryProvider;
    pub use ibmbob::IBMBobProvider;
    pub use kilo::KiloProvider;
    pub use lithosai::LithosAIProvider;
    pub use llmproxy::LLMProxyProvider;
    pub use neuralwatt::NeuralwattProvider;
    pub use perplexity::PerplexityProvider;
    pub use sub2api::Sub2ApiProvider;
    pub use synthetic::SyntheticProvider;
    pub use traecn::TraeCnProvider;
    pub use zed::ZedProvider;
    pub use zoommate::ZoomMateProvider;
}
