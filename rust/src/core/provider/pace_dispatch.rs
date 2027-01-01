//! Exhaustive per-provider dispatch for the declarations provider modules
//! used to own: reset-window pace capability, limit-reset policy and named
//! extra metrics. The values live in `crate::provider_config` (`pace`,
//! `limit_reset`, `extra_metrics`) so core
//! never has to ask a provider for them.

use crate::core::{NamedExtraMetric, ProviderId, ProviderLimitResetPolicy, ProviderPaceCapability};
use crate::provider_config::{extra_metrics, limit_reset, pace};

/// Reset-window pace rule declared by each provider's module (upstream
/// `ProviderDescriptor.pace`, v0.70.0). Exhaustive over [`ProviderId`]: a new
/// variant is a compile error until it is listed here, and providers that
/// upstream does not opt in map to [`ProviderPaceCapability::UNSUPPORTED`].
pub fn pace_capability(id: ProviderId) -> ProviderPaceCapability {
    match id {
        ProviderId::Copilot => pace::COPILOT_PACE_CAPABILITY,
        ProviderId::Cursor => pace::CURSOR_PACE_CAPABILITY,
        ProviderId::Grok => pace::GROK_PACE_CAPABILITY,
        ProviderId::Kimi => pace::KIMI_PACE_CAPABILITY,
        ProviderId::Zai => pace::ZAI_PACE_CAPABILITY,
        ProviderId::Amp => pace::AMP_PACE_CAPABILITY,
        ProviderId::Alibaba => pace::ALIBABA_PACE_CAPABILITY,
        ProviderId::AlibabaTokenPlan => pace::ALIBABATOKENPLAN_PACE_CAPABILITY,
        ProviderId::CommandCode => pace::COMMANDCODE_PACE_CAPABILITY,
        ProviderId::Doubao => pace::DOUBAO_PACE_CAPABILITY,
        ProviderId::MiMo => pace::MIMO_PACE_CAPABILITY,
        ProviderId::StepFun => pace::STEPFUN_PACE_CAPABILITY,
        ProviderId::Notion => pace::NOTION_PACE_CAPABILITY,
        ProviderId::Ollama => pace::OLLAMA_PACE_CAPABILITY,
        ProviderId::OpenCodeGo => pace::OPENCODEGO_PACE_CAPABILITY,
        ProviderId::Claude => pace::CLAUDE_PACE_CAPABILITY,
        ProviderId::Kiro => pace::KIRO_PACE_CAPABILITY,
        ProviderId::Codex => pace::CODEX_PACE_CAPABILITY,
        ProviderId::Pi
        | ProviderId::Gemini
        | ProviderId::Antigravity
        | ProviderId::AtlasCloud
        | ProviderId::Synthetic
        | ProviderId::ClawRouter
        | ProviderId::IBMBob
        | ProviderId::Langdock
        | ProviderId::Linkup
        | ProviderId::LithosAI
        | ProviderId::MuseAI
        | ProviderId::WorkBuddy
        | ProviderId::Tavily
        | ProviderId::Exa
        | ProviderId::Factory
        | ProviderId::VertexAI
        | ProviderId::Augment
        | ProviderId::MiniMax
        | ProviderId::OpenCode
        | ProviderId::KimiK2
        | ProviderId::Warp
        | ProviderId::AzureOpenAI
        | ProviderId::T3Chat
        | ProviderId::OpenRouter
        | ProviderId::JetBrains
        | ProviderId::NanoGPT
        | ProviderId::Infini
        | ProviderId::Perplexity
        | ProviderId::Abacus
        | ProviderId::Mistral
        | ProviderId::Kilo
        | ProviderId::Bedrock
        | ProviderId::Codebuff
        | ProviderId::CodeRabbit
        | ProviderId::DeepSeek
        | ProviderId::DeepInfra
        | ProviderId::AiAnd
        | ProviderId::Windsurf
        | ProviderId::Manus
        | ProviderId::Venice
        | ProviderId::OpenAIApi
        | ProviderId::ElevenLabs
        | ProviderId::Deepgram
        | ProviderId::Groq
        | ProviderId::HuggingFace
        | ProviderId::Helmcode
        | ProviderId::V0
        | ProviderId::TinyApi
        | ProviderId::TypeSafe
        | ProviderId::LLMProxy
        | ProviderId::Chutes
        | ProviderId::LiteLLM
        | ProviderId::Poe
        | ProviderId::Devin
        | ProviderId::Zed
        | ProviderId::CrossModel
        | ProviderId::Qoder
        | ProviderId::CodeBuddy
        | ProviderId::Sakana
        | ProviderId::Sofya
        | ProviderId::Sub2Api
        | ProviderId::Wayfinder
        | ProviderId::ZenMux
        | ProviderId::ClinePass
        | ProviderId::LongCat
        | ProviderId::Neuralwatt
        | ProviderId::ZoomMate
        | ProviderId::QwenCloud
        | ProviderId::Replicate
        | ProviderId::SailResearch
        | ProviderId::Xai
        | ProviderId::Xapi
        | ProviderId::Fireworks
        | ProviderId::Meta
        | ProviderId::Muse
        | ProviderId::Nous
        | ProviderId::Hyper
        | ProviderId::GitKraken
        | ProviderId::Bifrost
        | ProviderId::Aixy
        | ProviderId::LLMMan
        | ProviderId::DevPass
        | ProviderId::XKiro
        | ProviderId::Raycast
        | ProviderId::Vercel
        | ProviderId::Cosmic
        | ProviderId::Aerostack
        | ProviderId::Parallel
        | ProviderId::Fal
        | ProviderId::Flora
        | ProviderId::FutureAgi
        | ProviderId::Munito
        | ProviderId::Soniox
        | ProviderId::ClaudePlatform
        | ProviderId::TraeCn
        | ProviderId::Chatbox
        | ProviderId::Abliteration
        | ProviderId::SiliconFlow
        | ProviderId::TrustedRouter
        | ProviderId::Tripo
        | ProviderId::OpenDesign
        | ProviderId::GoogleDeveloper
        | ProviderId::Meshy
        | ProviderId::Higgsfield
        | ProviderId::Lumo
        | ProviderId::Refuseless => ProviderPaceCapability::UNSUPPORTED,
    }
}

/// Limit reset detector rule declared by each provider's module. Exhaustive
/// over [`ProviderId`]: a new variant is a compile error until it is listed
/// here, and providers without a specific rule map to
/// [`ProviderLimitResetPolicy::DEFAULT`].
pub fn limit_reset_policy(id: ProviderId) -> ProviderLimitResetPolicy {
    match id {
        ProviderId::Claude => limit_reset::CLAUDE_LIMIT_RESET_POLICY,
        ProviderId::Codex => limit_reset::CODEX_LIMIT_RESET_POLICY,
        ProviderId::TinyApi => limit_reset::TINYAPI_LIMIT_RESET_POLICY,
        ProviderId::Xapi => limit_reset::XAPI_LIMIT_RESET_POLICY,
        ProviderId::Langdock => limit_reset::LANGDOCK_LIMIT_RESET_POLICY,
        ProviderId::Exa => limit_reset::EXA_LIMIT_RESET_POLICY,
        ProviderId::Grok => limit_reset::GROK_LIMIT_RESET_POLICY,
        ProviderId::Antigravity => limit_reset::ANTIGRAVITY_LIMIT_RESET_POLICY,
        ProviderId::Copilot
        | ProviderId::Cursor
        | ProviderId::Kimi
        | ProviderId::Zai
        | ProviderId::Amp
        | ProviderId::Alibaba
        | ProviderId::AlibabaTokenPlan
        | ProviderId::CommandCode
        | ProviderId::Doubao
        | ProviderId::MiMo
        | ProviderId::StepFun
        | ProviderId::Notion
        | ProviderId::Ollama
        | ProviderId::OpenCodeGo
        | ProviderId::Pi
        | ProviderId::Gemini
        | ProviderId::AtlasCloud
        | ProviderId::Synthetic
        | ProviderId::ClawRouter
        | ProviderId::IBMBob
        | ProviderId::Linkup
        | ProviderId::LithosAI
        | ProviderId::MuseAI
        | ProviderId::WorkBuddy
        | ProviderId::Tavily
        | ProviderId::Factory
        | ProviderId::Kiro
        | ProviderId::VertexAI
        | ProviderId::Augment
        | ProviderId::MiniMax
        | ProviderId::OpenCode
        | ProviderId::KimiK2
        | ProviderId::Warp
        | ProviderId::AzureOpenAI
        | ProviderId::T3Chat
        | ProviderId::OpenRouter
        | ProviderId::JetBrains
        | ProviderId::NanoGPT
        | ProviderId::Infini
        | ProviderId::Perplexity
        | ProviderId::Abacus
        | ProviderId::Mistral
        | ProviderId::Kilo
        | ProviderId::Bedrock
        | ProviderId::Codebuff
        | ProviderId::CodeRabbit
        | ProviderId::DeepSeek
        | ProviderId::DeepInfra
        | ProviderId::AiAnd
        | ProviderId::Windsurf
        | ProviderId::Manus
        | ProviderId::Venice
        | ProviderId::OpenAIApi
        | ProviderId::ElevenLabs
        | ProviderId::Deepgram
        | ProviderId::Groq
        | ProviderId::HuggingFace
        | ProviderId::Helmcode
        | ProviderId::V0
        | ProviderId::TypeSafe
        | ProviderId::LLMProxy
        | ProviderId::Chutes
        | ProviderId::LiteLLM
        | ProviderId::Poe
        | ProviderId::Devin
        | ProviderId::Zed
        | ProviderId::CrossModel
        | ProviderId::Qoder
        | ProviderId::CodeBuddy
        | ProviderId::Sakana
        | ProviderId::Sofya
        | ProviderId::Sub2Api
        | ProviderId::Wayfinder
        | ProviderId::ZenMux
        | ProviderId::ClinePass
        | ProviderId::LongCat
        | ProviderId::Neuralwatt
        | ProviderId::ZoomMate
        | ProviderId::QwenCloud
        | ProviderId::Replicate
        | ProviderId::SailResearch
        | ProviderId::Xai
        | ProviderId::Fireworks
        | ProviderId::Meta
        | ProviderId::Muse
        | ProviderId::Nous
        | ProviderId::Hyper
        | ProviderId::GitKraken
        | ProviderId::Bifrost
        | ProviderId::Aixy
        | ProviderId::LLMMan
        | ProviderId::DevPass
        | ProviderId::XKiro
        | ProviderId::Raycast
        | ProviderId::Vercel
        | ProviderId::Cosmic
        | ProviderId::Aerostack
        | ProviderId::Parallel
        | ProviderId::Fal
        | ProviderId::Flora
        | ProviderId::FutureAgi
        | ProviderId::Munito
        | ProviderId::Soniox
        | ProviderId::ClaudePlatform
        | ProviderId::TraeCn
        | ProviderId::Chatbox
        | ProviderId::Abliteration
        | ProviderId::SiliconFlow
        | ProviderId::TrustedRouter
        | ProviderId::Tripo
        | ProviderId::OpenDesign
        | ProviderId::GoogleDeveloper
        | ProviderId::Meshy
        | ProviderId::Higgsfield
        | ProviderId::Lumo
        | ProviderId::Refuseless => ProviderLimitResetPolicy::DEFAULT,
    }
}

/// Named extra metric declarations for `id`; empty for providers that declare
/// none (the `Provider::named_extra_metrics` default).
pub fn named_extra_metrics(id: ProviderId) -> &'static [NamedExtraMetric] {
    match id {
        ProviderId::Cursor => extra_metrics::CURSOR_NAMED_EXTRA_METRICS,
        ProviderId::Perplexity => extra_metrics::PERPLEXITY_NAMED_EXTRA_METRICS,
        _ => &[],
    }
}
