//! Provider implementations

#![allow(
    dead_code,
    reason = "provider traits and helpers are shared across modules; not all are consumed in every build"
)]

pub mod chart;
pub mod codebuddy;
pub mod dispatch;
#[cfg(test)]
mod dispatch_tests;
pub mod fetch_context_builder;
pub mod grok;
pub mod groq;
pub mod mimo;
pub mod minimax;
pub mod mistral;
pub mod muse_usage_views;
pub mod openaiapi;
pub mod opencode;
pub mod opencodego;
pub mod opendesign;
#[cfg(test)]
mod provider_registry_snapshot_tests;
pub mod workbuddy;

// Re-export provider implementations
pub use abacus::AbacusProvider;
pub use abliteration::AbliterationProvider;
pub use aerostack::AerostackProvider;
pub use aiand::AiAndProvider;
pub use aixy::AixyProvider;
pub use alibaba::{AlibabaProvider, AlibabaRegion};
pub use alibabatokenplan::{AlibabaTokenPlanProvider, AlibabaTokenPlanRegion};
pub use amp::AmpProvider;
pub use antigravity::AntigravityProvider;
pub use atlascloud::AtlasCloudProvider;
pub use augment::AugmentProvider;
pub use azureopenai::AzureOpenAIProvider;
pub use bedrock::BedrockProvider;
pub use bifrost::BifrostProvider;
pub use chatbox::ChatboxProvider;
pub use chutes::ChutesProvider;
pub use claude::ClaudeProvider;
pub use claudeplatform::ClaudePlatformProvider;
pub use clawrouter::ClawRouterProvider;
pub use clinepass::ClinePassProvider;
pub use codebuddy::CodeBuddyProvider;
pub use codebuff::CodebuffProvider;
pub use coderabbit::CodeRabbitProvider;
pub use codex::CodexProvider;
pub use codexbar_providers_antigravity::providers::antigravity;
pub use codexbar_providers_claude::providers::claude;
pub use codexbar_providers_g01::providers::{codex, cursor, kimi, openai};
pub use codexbar_providers_g02::providers::{
    alibabatokenplan, copilot, deepseek, litellm, munito, muse, qwencloud, zai,
};
pub use codexbar_providers_g03::providers::{
    amp, commandcode, gemini, googledeveloper, jetbrains, kiro, ollama, openrouter, qoder, venice,
};
pub use codexbar_providers_g04::providers::{
    bedrock, bifrost, chutes, claudeplatform, helmcode, huggingface, hyper, museai, notion, nous,
    raycast, soniox, vercel, xai,
};
pub use codexbar_providers_g05::providers::{
    abacus, aixy, chatbox, clawrouter, doubao, factory, ibmbob, kilo, lithosai, llmproxy,
    neuralwatt, perplexity, sub2api, synthetic, traecn, zed, zoommate,
};
pub use codexbar_providers_g06::providers::{
    alibaba, augment, clinepass, coderabbit, cosmic, deepinfra, devin, devpass, elevenlabs, exa,
    flora, futureagi, gitkraken, kimik2, langdock, llmman, manus, parallel, replicate, sakana,
    siliconflow, sofya, stepfun, tavily, tinyapi, vertexai, xapi,
};
pub use codexbar_providers_g07::providers::{
    abliteration, aerostack, aiand, atlascloud, azureopenai, codebuff, crossmodel, deepgram, fal,
    fireworks, higgsfield, infini, linkup, longcat, lumo, meshy, meta, nanogpt, pi, poe,
    refuseless, sailresearch, t3chat, tripo, trustedrouter, typesafe, v0, warp, wayfinder,
    windsurf, xkiro, zenmux,
};
pub use commandcode::CommandCodeProvider;
pub use copilot::CopilotProvider;
pub use cosmic::CosmicProvider;
pub use crossmodel::CrossModelProvider;
pub use cursor::CursorProvider;
pub use deepgram::DeepgramProvider;
pub use deepinfra::DeepInfraProvider;
pub use deepseek::DeepSeekProvider;
pub use devin::DevinProvider;
pub use devpass::DevPassProvider;
pub use doubao::DoubaoProvider;
pub use elevenlabs::ElevenLabsProvider;
pub use exa::ExaProvider;
pub use factory::FactoryProvider;
pub use fal::FalProvider;
pub use fireworks::FireworksProvider;
pub use flora::FloraProvider;
pub use futureagi::FutureAgiProvider;
pub use gemini::GeminiProvider;
pub use gitkraken::GitKrakenProvider;
pub use googledeveloper::GoogleDeveloperProvider;
pub use grok::GrokProvider;
pub use groq::GroqProvider;
pub use helmcode::HelmcodeProvider;
pub use higgsfield::HiggsfieldProvider;
pub use huggingface::HuggingFaceProvider;
pub use hyper::HyperProvider;
pub use ibmbob::IBMBobProvider;
pub use infini::InfiniProvider;
pub use jetbrains::JetBrainsProvider;
pub use kilo::KiloProvider;
pub use kimi::{KimiProvider, KimiRegion};
pub use kimik2::KimiK2Provider;
pub use kiro::KiroProvider;
pub use langdock::LangdockProvider;
pub use linkup::LinkupProvider;
pub use litellm::LiteLLMProvider;
pub use lithosai::LithosAIProvider;
pub use llmman::LLMManProvider;
pub use llmproxy::LLMProxyProvider;
pub use longcat::LongCatProvider;
pub use lumo::LumoProvider;
pub use manus::ManusProvider;
pub use meshy::MeshyProvider;
pub use meta::MetaProvider;
pub use mimo::MiMoProvider;
pub use minimax::{MiniMaxProvider, MiniMaxRegion};
pub use mistral::MistralProvider;
pub use munito::MunitoProvider;
pub use muse::MuseProvider;
pub use museai::MuseAIProvider;
pub use nanogpt::NanoGPTProvider;
pub use neuralwatt::NeuralwattProvider;
pub use notion::NotionProvider;
pub use nous::NousProvider;
pub use ollama::OllamaProvider;
pub use openaiapi::OpenAIApiProvider;
pub use opencode::OpenCodeProvider;
pub use opencodego::OpenCodeGoProvider;
pub use opendesign::OpenDesignProvider;
pub use openrouter::OpenRouterProvider;
pub use parallel::ParallelProvider;
pub use perplexity::PerplexityProvider;
pub use pi::PiProvider;
pub use poe::PoeProvider;
pub use qoder::QoderProvider;
pub use qwencloud::QwenCloudProvider;
pub use raycast::RaycastProvider;
pub use refuseless::RefuselessProvider;
pub use replicate::ReplicateProvider;
pub use sailresearch::SailResearchProvider;
pub use sakana::SakanaProvider;
pub use siliconflow::SiliconFlowProvider;
pub use sofya::SofyaProvider;
pub use soniox::SonioxProvider;
pub use stepfun::StepFunProvider;
pub use sub2api::Sub2ApiProvider;
pub use synthetic::SyntheticProvider;
pub use t3chat::T3ChatProvider;
pub use tavily::TavilyProvider;
pub use tinyapi::TinyApiProvider;
pub use traecn::TraeCnProvider;
pub use tripo::TripoProvider;
pub use trustedrouter::TrustedRouterProvider;
pub use typesafe::TypeSafeProvider;
pub use v0::V0Provider;
pub use venice::VeniceProvider;
pub use vercel::VercelProvider;
pub use vertexai::VertexAIProvider;
pub use warp::WarpProvider;
pub use wayfinder::WayfinderProvider;
pub use windsurf::WindsurfProvider;
pub use workbuddy::WorkBuddyProvider;
pub use xai::XaiProvider;
pub use xapi::XapiProvider;
pub use xkiro::XKiroProvider;
pub use zai::ZaiProvider;
pub use zed::ZedProvider;
pub use zenmux::ZenMuxProvider;
pub use zoommate::ZoomMateProvider;

pub use codexbar_provider_kit::providers::*;

// Provider dispatch and fetch-context orchestration
pub use dispatch::instantiate as instantiate_provider;
pub use dispatch::{
    account_lists_for, cost_cli_extension_for, cost_cli_extensions, provider_data_settings_differ,
    providers_with_changed_inputs, records_quota_burndown,
};
#[cfg(test)]
pub(crate) use fetch_context_builder::test_browser_cookie;
pub use fetch_context_builder::{
    admit_key_lane, browser_choice_applies, build_fetch_context, close_unknown_account_lanes,
    manual_cookie_fails_closed, manual_cookie_keeps_auto, manual_cookie_saved,
    provider_cookie_domain, token_account_session_is_passive, unreadable_accounts_fail_closed,
};
