//! Canonical provider factory.
//!
//! All call sites (CLI, Tauri desktop shell, legacy native UI) must construct
//! provider instances through [`instantiate`] so that adding a new provider
//! only requires editing `ProviderId`, the matching `providers/` module, and
//! this one match arm.

use crate::core::{AccountList, AutoResumeRules, CostCliExtension, Provider, ProviderId};
use crate::providers::AbliterationProvider;
use crate::providers::AerostackProvider;
use crate::providers::AtlasCloudProvider;
use crate::providers::ChatboxProvider;
use crate::providers::ClaudePlatformProvider;
use crate::providers::ClawRouterProvider;
use crate::providers::CosmicProvider;
use crate::providers::ExaProvider;
use crate::providers::FalProvider;
use crate::providers::FloraProvider;
use crate::providers::FutureAgiProvider;
use crate::providers::GoogleDeveloperProvider;
use crate::providers::HiggsfieldProvider;
use crate::providers::IBMBobProvider;
use crate::providers::LangdockProvider;
use crate::providers::LinkupProvider;
use crate::providers::LithosAIProvider;
use crate::providers::LumoProvider;
use crate::providers::MeshyProvider;
use crate::providers::MunitoProvider;
use crate::providers::MuseAIProvider;
use crate::providers::OpenDesignProvider;
use crate::providers::ParallelProvider;
use crate::providers::SiliconFlowProvider;
use crate::providers::SyntheticProvider;
use crate::providers::TavilyProvider;
use crate::providers::TraeCnProvider;
use crate::providers::TripoProvider;
use crate::providers::TrustedRouterProvider;
use crate::providers::WorkBuddyProvider;
use crate::providers::{
    AbacusProvider, AiAndProvider, AixyProvider, AlibabaProvider, AlibabaTokenPlanProvider,
    AmpProvider, AntigravityProvider, AugmentProvider, AzureOpenAIProvider, BedrockProvider,
    BifrostProvider, ChutesProvider, ClaudeProvider, ClinePassProvider, CodeBuddyProvider,
    CodeRabbitProvider, CodebuffProvider, CodexProvider, CommandCodeProvider, CopilotProvider,
    CrossModelProvider, CursorProvider, DeepInfraProvider, DeepSeekProvider, DeepgramProvider,
    DevPassProvider, DevinProvider, DoubaoProvider, ElevenLabsProvider, FactoryProvider,
    FireworksProvider, GeminiProvider, GitKrakenProvider, GrokProvider, GroqProvider,
    HelmcodeProvider, HuggingFaceProvider, HyperProvider, InfiniProvider, JetBrainsProvider,
    KiloProvider, KimiK2Provider, KimiProvider, KiroProvider, LLMManProvider, LLMProxyProvider,
    LiteLLMProvider, LongCatProvider, ManusProvider, MetaProvider, MiMoProvider, MiniMaxProvider,
    MistralProvider, MuseProvider, NanoGPTProvider, NeuralwattProvider, NotionProvider,
    NousProvider, OllamaProvider, OpenAIApiProvider, OpenCodeGoProvider, OpenCodeProvider,
    OpenRouterProvider, PerplexityProvider, PiProvider, PoeProvider, QoderProvider,
    QwenCloudProvider, RaycastProvider, ReplicateProvider, SailResearchProvider, SakanaProvider,
    SofyaProvider, SonioxProvider, StepFunProvider, Sub2ApiProvider, T3ChatProvider,
    TinyApiProvider, TypeSafeProvider, V0Provider, VeniceProvider, VercelProvider,
    VertexAIProvider, WarpProvider, WayfinderProvider, WindsurfProvider, XKiroProvider,
    XaiProvider, XapiProvider, ZaiProvider, ZedProvider, ZenMuxProvider, ZoomMateProvider,
};
use crate::settings::Settings;

/// Instantiate the concrete [`Provider`] implementation for a given [`ProviderId`].
///
/// Exhaustive over [`ProviderId`]: adding a new variant is a compile error until
/// the corresponding provider type is wired in below.
pub fn instantiate(id: ProviderId) -> Box<dyn Provider> {
    match id {
        ProviderId::Claude => Box::new(ClaudeProvider::new()),
        ProviderId::Codex => Box::new(CodexProvider::new()),
        ProviderId::Pi => Box::new(PiProvider::new()),
        ProviderId::Cursor => Box::new(CursorProvider::new()),
        ProviderId::Gemini => Box::new(GeminiProvider::new()),
        ProviderId::Copilot => Box::new(CopilotProvider::new()),
        ProviderId::Antigravity => Box::new(AntigravityProvider::new()),
        ProviderId::AtlasCloud => Box::new(AtlasCloudProvider::new()),
        ProviderId::Synthetic => Box::new(SyntheticProvider::new()),
        ProviderId::ClawRouter => Box::new(ClawRouterProvider::new()),
        ProviderId::IBMBob => Box::new(IBMBobProvider::new()),
        ProviderId::Langdock => Box::new(LangdockProvider::new()),
        ProviderId::Linkup => Box::new(LinkupProvider::new()),
        ProviderId::LithosAI => Box::new(LithosAIProvider::new()),
        ProviderId::MuseAI => Box::new(MuseAIProvider::new()),
        ProviderId::WorkBuddy => Box::new(WorkBuddyProvider::new()),
        ProviderId::Tavily => Box::new(TavilyProvider::new()),
        ProviderId::Exa => Box::new(ExaProvider::new()),
        ProviderId::Factory => Box::new(FactoryProvider::new()),
        ProviderId::Zai => Box::new(ZaiProvider::new()),
        ProviderId::Kiro => Box::new(KiroProvider::new()),
        ProviderId::VertexAI => Box::new(VertexAIProvider::new()),
        ProviderId::Augment => Box::new(AugmentProvider::new()),
        ProviderId::MiniMax => Box::new(MiniMaxProvider::new()),
        ProviderId::OpenCode => Box::new(OpenCodeProvider::new()),
        ProviderId::Kimi => Box::new(KimiProvider::new()),
        ProviderId::KimiK2 => Box::new(KimiK2Provider::new()),
        ProviderId::Amp => Box::new(AmpProvider::new()),
        ProviderId::Warp => Box::new(WarpProvider::new()),
        ProviderId::Ollama => Box::new(OllamaProvider::new()),
        ProviderId::AzureOpenAI => Box::new(AzureOpenAIProvider::new()),
        ProviderId::T3Chat => Box::new(T3ChatProvider::new()),
        ProviderId::OpenRouter => Box::new(OpenRouterProvider::new()),
        ProviderId::JetBrains => Box::new(JetBrainsProvider::new()),
        ProviderId::Alibaba => Box::new(AlibabaProvider::new()),
        ProviderId::AlibabaTokenPlan => Box::new(AlibabaTokenPlanProvider::new()),
        ProviderId::NanoGPT => Box::new(NanoGPTProvider::new()),
        ProviderId::Infini => Box::new(InfiniProvider::default()),
        ProviderId::Perplexity => Box::new(PerplexityProvider::new()),
        ProviderId::Abacus => Box::new(AbacusProvider::new()),
        ProviderId::Mistral => Box::new(MistralProvider::new()),
        ProviderId::OpenCodeGo => Box::new(OpenCodeGoProvider::new()),
        ProviderId::Kilo => Box::new(KiloProvider::new()),
        ProviderId::Bedrock => Box::new(BedrockProvider::new()),
        ProviderId::Codebuff => Box::new(CodebuffProvider::new()),
        ProviderId::CodeRabbit => Box::new(CodeRabbitProvider::new()),
        ProviderId::DeepSeek => Box::new(DeepSeekProvider::new()),
        ProviderId::DeepInfra => Box::new(DeepInfraProvider::new()),
        ProviderId::AiAnd => Box::new(AiAndProvider::new()),
        ProviderId::Windsurf => Box::new(WindsurfProvider::new()),
        ProviderId::Manus => Box::new(ManusProvider::new()),
        ProviderId::MiMo => Box::new(MiMoProvider::new()),
        ProviderId::Doubao => Box::new(DoubaoProvider::new()),
        ProviderId::CommandCode => Box::new(CommandCodeProvider::new()),
        ProviderId::StepFun => Box::new(StepFunProvider::new()),
        ProviderId::Venice => Box::new(VeniceProvider::new()),
        ProviderId::OpenAIApi => Box::new(OpenAIApiProvider::new()),
        ProviderId::Grok => Box::new(GrokProvider::new()),
        ProviderId::ElevenLabs => Box::new(ElevenLabsProvider::new()),
        ProviderId::Deepgram => Box::new(DeepgramProvider::new()),
        ProviderId::Groq => Box::new(GroqProvider::new()),
        ProviderId::HuggingFace => Box::new(HuggingFaceProvider::new()),
        ProviderId::Helmcode => Box::new(HelmcodeProvider::new()),
        ProviderId::V0 => Box::new(V0Provider::new()),
        ProviderId::TinyApi => Box::new(TinyApiProvider::new()),
        ProviderId::TypeSafe => Box::new(TypeSafeProvider::new()),
        ProviderId::LLMProxy => Box::new(LLMProxyProvider::new()),
        ProviderId::Chutes => Box::new(ChutesProvider::new()),
        ProviderId::LiteLLM => Box::new(LiteLLMProvider::new()),
        ProviderId::Poe => Box::new(PoeProvider::new()),
        ProviderId::Devin => Box::new(DevinProvider::new()),
        ProviderId::Zed => Box::new(ZedProvider::new()),
        ProviderId::CrossModel => Box::new(CrossModelProvider::new()),
        ProviderId::Qoder => Box::new(QoderProvider::new()),
        ProviderId::CodeBuddy => Box::new(CodeBuddyProvider::new()),
        ProviderId::Sakana => Box::new(SakanaProvider::new()),
        ProviderId::Sofya => Box::new(SofyaProvider::new()),
        ProviderId::Sub2Api => Box::new(Sub2ApiProvider::new()),
        ProviderId::Wayfinder => Box::new(WayfinderProvider::new()),
        ProviderId::ZenMux => Box::new(ZenMuxProvider::new()),
        ProviderId::ClinePass => Box::new(ClinePassProvider::new()),
        ProviderId::LongCat => Box::new(LongCatProvider::new()),
        ProviderId::Neuralwatt => Box::new(NeuralwattProvider::new()),
        ProviderId::ZoomMate => Box::new(ZoomMateProvider::new()),
        ProviderId::QwenCloud => Box::new(QwenCloudProvider::new()),
        ProviderId::Replicate => Box::new(ReplicateProvider::new()),
        ProviderId::SailResearch => Box::new(SailResearchProvider::new()),
        ProviderId::Notion => Box::new(NotionProvider::new()),
        ProviderId::Xai => Box::new(XaiProvider::new()),
        ProviderId::Xapi => Box::new(XapiProvider::new()),
        ProviderId::Fireworks => Box::new(FireworksProvider::new()),
        ProviderId::Meta => Box::new(MetaProvider::new()),
        ProviderId::Muse => Box::new(MuseProvider::new()),
        ProviderId::Nous => Box::new(NousProvider::new()),
        ProviderId::Hyper => Box::new(HyperProvider::new()),
        ProviderId::GitKraken => Box::new(GitKrakenProvider::new()),
        ProviderId::Bifrost => Box::new(BifrostProvider::new()),
        ProviderId::Aixy => Box::new(AixyProvider::new()),
        ProviderId::LLMMan => Box::new(LLMManProvider::new()),
        ProviderId::DevPass => Box::new(DevPassProvider::new()),
        ProviderId::XKiro => Box::new(XKiroProvider::new()),
        ProviderId::Raycast => Box::new(RaycastProvider::new()),
        ProviderId::Vercel => Box::new(VercelProvider::new()),
        ProviderId::Cosmic => Box::new(CosmicProvider::new()),
        ProviderId::Aerostack => Box::new(AerostackProvider::new()),
        ProviderId::Parallel => Box::new(ParallelProvider::new()),
        ProviderId::Fal => Box::new(FalProvider::new()),
        ProviderId::Flora => Box::new(FloraProvider::new()),
        ProviderId::FutureAgi => Box::new(FutureAgiProvider::new()),
        ProviderId::Munito => Box::new(MunitoProvider::new()),
        ProviderId::Soniox => Box::new(SonioxProvider::new()),
        ProviderId::ClaudePlatform => Box::new(ClaudePlatformProvider::new()),
        ProviderId::TraeCn => Box::new(TraeCnProvider::new()),
        ProviderId::Chatbox => Box::new(ChatboxProvider::new()),
        ProviderId::Abliteration => Box::new(AbliterationProvider::new()),
        ProviderId::SiliconFlow => Box::new(SiliconFlowProvider::new()),
        ProviderId::TrustedRouter => Box::new(TrustedRouterProvider::new()),
        ProviderId::Tripo => Box::new(TripoProvider::new()),
        ProviderId::OpenDesign => Box::new(OpenDesignProvider::new()),
        ProviderId::GoogleDeveloper => Box::new(GoogleDeveloperProvider::new()),
        ProviderId::Meshy => Box::new(MeshyProvider::new()),
        ProviderId::Higgsfield => Box::new(HiggsfieldProvider::new()),
        ProviderId::Lumo => Box::new(LumoProvider::new()),
    }
}

/// Account lists the Overview expands `id` over, in preference order.
pub fn account_lists_for(id: ProviderId) -> &'static [AccountList] {
    match id {
        ProviderId::Codex => crate::providers::codex::ACCOUNT_LISTS,
        ProviderId::Claude => crate::providers::claude::ACCOUNT_LISTS,
        _ => &[],
    }
}

/// Whether the provider records remaining-quota burndown history.
pub fn records_quota_burndown(id: ProviderId) -> bool {
    matches!(id, ProviderId::Codex | ProviderId::Claude)
}

/// Shared auto-resume rules for providers that support reopening a CLI session.
pub fn auto_resume_rules_for(id: ProviderId) -> Option<&'static AutoResumeRules> {
    match id {
        ProviderId::Codex => Some(&crate::providers::codex::AUTO_RESUME_RULES),
        ProviderId::Claude => Some(&crate::providers::claude::AUTO_RESUME_RULES),
        _ => None,
    }
}

/// Providers that support auto-resume, in [`ProviderId::all`] order.
pub fn auto_resume_providers() -> Vec<ProviderId> {
    ProviderId::all()
        .iter()
        .copied()
        .filter(|id| auto_resume_rules_for(*id).is_some())
        .collect()
}

/// Provider-owned local log views for providers with their own log scanner.
pub fn own_log_usage_for(
    id: ProviderId,
) -> Option<&'static dyn crate::local_usage_summary::OwnLogUsage> {
    match id {
        ProviderId::Muse => Some(&crate::providers::muse_usage_views::MUSE_USAGE_VIEWS),
        ProviderId::Grok => Some(&crate::providers::grok::usage_views::GROK_USAGE_VIEWS),
        _ => None,
    }
}

/// Same as [`own_log_usage_for`], accepting only an exact provider CLI name.
pub fn own_log_usage(
    provider_id: &str,
) -> Option<&'static dyn crate::local_usage_summary::OwnLogUsage> {
    ProviderId::from_cli_name(provider_id)
        .filter(|id| id.cli_name() == provider_id)
        .and_then(own_log_usage_for)
}

/// `codexbar cost` extension declared by a provider's module. Exhaustive over
/// [`ProviderId`]: a new variant is a compile error until it is listed here,
/// and providers without extra cost modes map to `None`.
pub fn cost_cli_extension_for(id: ProviderId) -> Option<&'static dyn CostCliExtension> {
    match id {
        ProviderId::Codex => Some(&crate::codex_costs::CODEX_COST_CLI),
        ProviderId::OpenCodeGo => {
            Some(&crate::providers::opencodego::cost_cli::OPENCODEGO_COST_CLI)
        }
        ProviderId::Pi => Some(&crate::providers::pi::cost_cli::PI_COST_CLI),
        ProviderId::Claude => Some(&crate::providers::claude::cost_cli::CLAUDE_COST_CLI),
        ProviderId::TinyApi
        | ProviderId::Xapi
        | ProviderId::Langdock
        | ProviderId::Exa
        | ProviderId::Copilot
        | ProviderId::Cursor
        | ProviderId::Grok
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
        | ProviderId::Gemini
        | ProviderId::Antigravity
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
        | ProviderId::Lumo => None,
    }
}

/// Whether `id` declares [`Provider::extra_fetch_inputs`], so a settings save
/// builds only these providers. A test keeps the list complete.
fn has_extra_fetch_inputs(id: ProviderId) -> bool {
    matches!(
        id,
        ProviderId::Claude
            | ProviderId::Codex
            | ProviderId::JetBrains
            | ProviderId::OpenRouter
            | ProviderId::Vercel
            | ProviderId::WorkBuddy
    )
}

/// Providers whose fetch reads a setting that differs between the two.
///
/// Compares the common per-provider settings plus each provider's
/// [`Provider::extra_fetch_inputs`]. Values are only compared, never logged.
pub fn providers_with_changed_inputs(before: &Settings, after: &Settings) -> Vec<ProviderId> {
    fn common(settings: &Settings, id: ProviderId) -> [&str; 7] {
        [
            settings.usage_source(id),
            settings.cookie_source(id),
            settings.browser_id(id),
            settings.api_region(id),
            settings.workspace_id(id),
            settings.gateway_url(id),
            settings.organization_id(id),
        ]
    }
    ProviderId::all()
        .iter()
        .copied()
        .filter(|&id| {
            if common(before, id) != common(after, id) {
                return true;
            }
            if !has_extra_fetch_inputs(id) {
                return false;
            }
            let provider = instantiate(id);
            provider.extra_fetch_inputs(before) != provider.extra_fetch_inputs(after)
        })
        .collect()
}

/// Whether a save changed a value that needs a forced refresh. Compares values,
/// because the UI can send an unedited field (the Copilot seat field on blur).
pub fn provider_data_settings_differ(before: &Settings, after: &Settings) -> bool {
    before.enabled_providers != after.enabled_providers
        || before.claude_allow_reading_claude_code_credentials
            != after.claude_allow_reading_claude_code_credentials
        || before.codex_openai_web_extras() != after.codex_openai_web_extras()
        || before.live_usage_enabled(ProviderId::OpenAIApi)
            != after.live_usage_enabled(ProviderId::OpenAIApi)
        || before.organization_id(ProviderId::OpenAIApi)
            != after.organization_id(ProviderId::OpenAIApi)
        || before.manual_user_agent(ProviderId::WorkBuddy)
            != after.manual_user_agent(ProviderId::WorkBuddy)
        || before.codex_external_oauth_sources_allowed != after.codex_external_oauth_sources_allowed
        || before.api_region(ProviderId::AlibabaTokenPlan)
            != after.api_region(ProviderId::AlibabaTokenPlan)
        || before.seat_credit_entitlement(ProviderId::Copilot)
            != after.seat_credit_entitlement(ProviderId::Copilot)
        || before.weekly_progress_work_days != after.weekly_progress_work_days
}

/// Every registered `codexbar cost` extension, in [`ProviderId::all`] order.
pub fn cost_cli_extensions() -> impl Iterator<Item = &'static dyn CostCliExtension> {
    ProviderId::all()
        .iter()
        .filter_map(|&id| cost_cli_extension_for(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_extra_fetch_inputs_list_names_every_provider_that_declares_them() {
        let settings = Settings::default();
        for &id in ProviderId::all() {
            assert_eq!(
                has_extra_fetch_inputs(id),
                !instantiate(id).extra_fetch_inputs(&settings).is_empty(),
                "{id}"
            );
        }
    }

    #[test]
    fn every_provider_id_is_instantiable() {
        for &id in ProviderId::all() {
            let provider = instantiate(id);
            assert_eq!(
                provider.id(),
                id,
                "factory returned wrong provider for {id}"
            );
        }
    }

    #[test]
    fn limit_reset_policies_match_the_provider_rules() {
        use crate::core::pace_dispatch::limit_reset_policy;
        use crate::core::{MissingIdentityRule, ProviderLimitResetPolicy, WeeklyResetRule};

        assert_eq!(
            limit_reset_policy(ProviderId::Claude),
            ProviderLimitResetPolicy {
                supported: true,
                weekly: WeeklyResetRule::RecoveryObservations { count: 2 },
                missing_identity: MissingIdentityRule::Track {
                    requires_low_confirmation: true,
                },
            }
        );
        assert_eq!(
            limit_reset_policy(ProviderId::Codex),
            ProviderLimitResetPolicy {
                supported: true,
                weekly: WeeklyResetRule::AdvancedBoundary {
                    reset_threshold_percent: 5.0,
                    requires_previous_boundary: true,
                },
                missing_identity: MissingIdentityRule::Skip,
            }
        );
        assert_eq!(
            limit_reset_policy(ProviderId::Grok),
            ProviderLimitResetPolicy {
                supported: true,
                weekly: WeeklyResetRule::ElapsedBoundary,
                missing_identity: MissingIdentityRule::Track {
                    requires_low_confirmation: false,
                },
            }
        );
        assert_eq!(
            limit_reset_policy(ProviderId::Antigravity),
            ProviderLimitResetPolicy {
                supported: true,
                weekly: WeeklyResetRule::ElapsedFutureBoundary,
                missing_identity: MissingIdentityRule::Track {
                    requires_low_confirmation: false,
                },
            }
        );
        let unsupported = [
            ProviderId::TinyApi,
            ProviderId::Xapi,
            ProviderId::Langdock,
            ProviderId::Exa,
        ];
        for id in unsupported {
            assert_eq!(
                limit_reset_policy(id),
                ProviderLimitResetPolicy::UNSUPPORTED,
                "{id}"
            );
        }
        for &id in ProviderId::all() {
            if !unsupported.contains(&id)
                && !matches!(
                    id,
                    ProviderId::Claude
                        | ProviderId::Codex
                        | ProviderId::Grok
                        | ProviderId::Antigravity
                )
            {
                assert_eq!(
                    id.limit_reset_policy(),
                    ProviderLimitResetPolicy::DEFAULT,
                    "{id}"
                );
            }
        }
        assert_eq!(
            ProviderLimitResetPolicy::UNSUPPORTED,
            ProviderLimitResetPolicy {
                supported: false,
                ..ProviderLimitResetPolicy::DEFAULT
            }
        );
    }

    #[test]
    fn only_codex_opencodego_pi_and_claude_register_a_cost_cli_extension() {
        for &id in ProviderId::all() {
            assert_eq!(
                cost_cli_extension_for(id).is_some(),
                matches!(
                    id,
                    ProviderId::Codex
                        | ProviderId::OpenCodeGo
                        | ProviderId::Pi
                        | ProviderId::Claude
                ),
                "{id}"
            );
        }
        assert_eq!(cost_cli_extensions().count(), 4);
    }

    #[test]
    fn provider_cookie_domain_matches_the_region_rules() {
        use crate::providers::provider_cookie_domain;

        let settings = Settings::default();
        for &id in ProviderId::all() {
            let expected = match id {
                ProviderId::MiniMax => Some(
                    crate::provider_config::minimax_region::cookie_domain_for_region(Some(
                        settings.api_region(id),
                    )),
                ),
                ProviderId::Alibaba => Some(
                    crate::provider_config::alibaba_region::cookie_domain_for_region(Some(
                        settings.api_region(id),
                    )),
                ),
                _ => id.cookie_domain(),
            };
            assert_eq!(provider_cookie_domain(id, &settings), expected, "{id}");
        }
    }

    #[test]
    fn account_lists_and_burndown_match_the_provider_rules() {
        for &id in ProviderId::all() {
            let expected_lists: &[AccountList] = match id {
                ProviderId::Codex => &[AccountList::CodexManaged],
                ProviderId::Claude => &[AccountList::ClaudeSwapPool, AccountList::ClaudeTokens],
                _ => &[],
            };
            assert_eq!(account_lists_for(id), expected_lists, "{id}");
            assert_eq!(
                records_quota_burndown(id),
                matches!(id, ProviderId::Codex | ProviderId::Claude),
                "{id}"
            );
        }
    }

    #[test]
    fn provider_login_region_and_automatic_window_rules_match_the_provider_traits() {
        use crate::locale::LocaleKey;

        for &id in ProviderId::all() {
            let provider = instantiate(id);
            assert_eq!(
                provider.opens_cli_login("auto"),
                id == ProviderId::Antigravity,
                "{id}"
            );
            assert!(!provider.opens_cli_login("cli"), "{id}");
            let expected_heading = if id == ProviderId::Gemini {
                LocaleKey::Account
            } else {
                LocaleKey::ProviderRegion
            };
            assert_eq!(provider.api_region_heading(), expected_heading, "{id}");
            assert_eq!(
                id.automatic_prefers_window_with_room(),
                id == ProviderId::Qoder,
                "{id}"
            );
        }
    }

    #[test]
    fn own_log_usage_is_only_grok_and_muse() {
        for &id in ProviderId::all() {
            let expected = matches!(id, ProviderId::Grok | ProviderId::Muse);
            let logs = own_log_usage_for(id);
            assert_eq!(logs.is_some(), expected, "{id}");
            assert_eq!(own_log_usage(id.cli_name()).is_some(), expected, "{id}");
            let expected_source = match id {
                ProviderId::Grok => Some("local Grok sessions"),
                ProviderId::Muse => Some("local Muse logs"),
                _ => None,
            };
            assert_eq!(logs.map(|logs| logs.spend_source_name()), expected_source);
        }
        assert!(own_log_usage("Grok").is_none());
        assert!(own_log_usage("groks").is_none());
        assert!(own_log_usage("").is_none());
    }

    #[test]
    fn auto_resume_rules_exist_only_for_codex_and_claude() {
        use crate::core::auto_resume::{ResumeSource, ResumeTarget, resume_command};
        use std::path::PathBuf;

        for &id in ProviderId::all() {
            let expected = matches!(id, ProviderId::Codex | ProviderId::Claude);
            assert_eq!(auto_resume_rules_for(id).is_some(), expected, "{id}");
        }
        assert_eq!(
            auto_resume_providers(),
            vec![ProviderId::Codex, ProviderId::Claude]
        );

        let codex = auto_resume_rules_for(ProviderId::Codex).expect("codex rules");
        assert_eq!(codex.resume_arg, "resume");
        assert_eq!(
            (codex.quota_source)("pat", true),
            Some(ResumeSource::CodexPat)
        );
        assert_eq!(
            (codex.quota_source)(" OAuth ", true),
            Some(ResumeSource::CodexOAuth)
        );
        assert_eq!(
            (codex.quota_source)("pat", false),
            Some(ResumeSource::CodexPat)
        );
        assert_eq!((codex.quota_source)("web", true), None);

        let claude = auto_resume_rules_for(ProviderId::Claude).expect("claude rules");
        assert_eq!(claude.resume_arg, "--resume");
        assert_eq!(
            (claude.quota_source)("cli", true),
            Some(ResumeSource::ClaudeCli)
        );
        assert_eq!(
            (claude.quota_source)(" CLI (reduced fidelity) ", true),
            Some(ResumeSource::ClaudeCli)
        );
        assert_eq!((claude.quota_source)("cli", false), None);
        assert_eq!((claude.quota_source)("web", true), None);

        let target = |provider, quota_source| ResumeTarget {
            provider,
            quota_source,
            session_id: "12345678-1234-1234-1234-123456789abc".to_string(),
            cwd: PathBuf::from(if cfg!(windows) {
                r"C:\work space"
            } else {
                "/tmp/work space"
            }),
            transcript_path: None,
            token_account_id: None,
        };
        let codex_command = resume_command(
            codex,
            &target(ProviderId::Codex, ResumeSource::CodexOAuth),
            PathBuf::from("codex"),
        )
        .expect("codex command");
        assert_eq!(
            codex_command.args,
            vec!["resume", "12345678-1234-1234-1234-123456789abc"]
        );
        let claude_command = resume_command(
            claude,
            &target(ProviderId::Claude, ResumeSource::ClaudeCli),
            PathBuf::from("claude"),
        )
        .expect("claude command");
        assert_eq!(
            claude_command.args,
            vec!["--resume", "12345678-1234-1234-1234-123456789abc"]
        );
    }
}
