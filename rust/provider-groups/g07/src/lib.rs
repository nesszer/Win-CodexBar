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
    pub mod abliteration;
    pub mod aerostack;
    pub mod aiand;
    pub mod atlascloud;
    pub mod azureopenai;
    pub mod codebuff;
    pub mod crossmodel;
    pub mod deepgram;
    pub mod fal;
    pub mod fireworks;
    pub mod higgsfield;
    pub mod infini;
    pub mod linkup;
    pub mod longcat;
    pub mod lumo;
    pub mod meshy;
    pub mod meta;
    pub mod nanogpt;
    pub mod pi;
    pub mod poe;
    pub mod refuseless;
    pub mod sailresearch;
    pub mod t3chat;
    pub mod tripo;
    pub mod trustedrouter;
    pub mod typesafe;
    pub mod v0;
    pub mod warp;
    pub mod wayfinder;
    pub mod windsurf;
    pub mod xkiro;
    pub mod zenmux;
    pub use abliteration::AbliterationProvider;
    pub use aerostack::AerostackProvider;
    pub use aiand::AiAndProvider;
    pub use atlascloud::AtlasCloudProvider;
    pub use azureopenai::AzureOpenAIProvider;
    pub use codebuff::CodebuffProvider;
    pub use crossmodel::CrossModelProvider;
    pub use deepgram::DeepgramProvider;
    pub use fal::FalProvider;
    pub use fireworks::FireworksProvider;
    pub use higgsfield::HiggsfieldProvider;
    pub use infini::InfiniProvider;
    pub use linkup::LinkupProvider;
    pub use longcat::LongCatProvider;
    pub use lumo::LumoProvider;
    pub use meshy::MeshyProvider;
    pub use meta::MetaProvider;
    pub use nanogpt::NanoGPTProvider;
    pub use pi::PiProvider;
    pub use poe::PoeProvider;
    pub use refuseless::RefuselessProvider;
    pub use sailresearch::SailResearchProvider;
    pub use t3chat::T3ChatProvider;
    pub use tripo::TripoProvider;
    pub use trustedrouter::TrustedRouterProvider;
    pub use typesafe::TypeSafeProvider;
    pub use v0::V0Provider;
    pub use warp::WarpProvider;
    pub use wayfinder::WayfinderProvider;
    pub use windsurf::WindsurfProvider;
    pub use xkiro::XKiroProvider;
    pub use zenmux::ZenMuxProvider;
}
