//! Provider identity: the [`ProviderId`] enum and its registry lookups.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use super::spec::{ALL, ProviderMetadata, ProviderSpec, SPECS};

/// A provider-declared extra rate window that can be the menu bar metric.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NamedExtraMetric {
    /// The extra rate window id (`NamedRateWindow::id`).
    pub id: &'static str,
    /// Label used when the snapshot carries no title for the window.
    pub label: &'static str,
    /// Snapshot primary label under which the provider has folded this
    /// allowance into the primary window. A saved choice then reads the
    /// primary instead of an absent extra window.
    pub promoted_primary_label: Option<&'static str>,
}

/// Unique identifier for a provider
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderId {
    Codex,
    Claude,
    Pi,
    Cursor,
    Factory,
    Gemini,
    Antigravity,
    Copilot,
    Zai,
    MiniMax,
    Kiro,
    VertexAI,
    Augment,
    OpenCode,
    Kimi,
    KimiK2,
    Amp,
    Warp,
    Ollama,
    AzureOpenAI,
    T3Chat,
    OpenRouter,
    JetBrains,
    Alibaba,
    AlibabaTokenPlan,
    NanoGPT,
    Infini,
    Perplexity,
    Abacus,
    Mistral,
    OpenCodeGo,
    Kilo,
    Bedrock,
    Codebuff,
    CodeRabbit,
    DeepSeek,
    DeepInfra,
    AiAnd,
    Windsurf,
    Manus,
    MiMo,
    Doubao,
    CommandCode,
    StepFun,
    Venice,
    OpenAIApi,
    Grok,
    ElevenLabs,
    Deepgram,
    Groq,
    HuggingFace,
    Helmcode,
    V0,
    TinyApi,
    TypeSafe,
    LLMProxy,
    Chutes,
    LiteLLM,
    Poe,
    Devin,
    Zed,
    CrossModel,
    Qoder,
    CodeBuddy,
    Sakana,
    Sofya,
    Sub2Api,
    Wayfinder,
    ZenMux,
    ClinePass,
    LongCat,
    Neuralwatt,
    ZoomMate,
    QwenCloud,
    Notion,
    Xai,
    Xapi,
    Fireworks,
    AtlasCloud,
    #[serde(alias = "metaspark")]
    Meta,
    Muse,
    Replicate,
    Nous,
    Hyper,
    GitKraken,
    Bifrost,
    Aixy,
    LLMMan,
    DevPass,
    XKiro,
    Raycast,
    Vercel,
    Synthetic,
    ClawRouter,
    IBMBob,
    Langdock,
    LithosAI,
    Linkup,
    MuseAI,
    WorkBuddy,
    SailResearch,
    Tavily,
    Exa,
    Cosmic,
    Aerostack,
    Parallel,
    Fal,
    Flora,
    FutureAgi,
    Munito,
    ClaudePlatform,
    Soniox,
    TraeCn,
    Chatbox,
    Abliteration,
    TrustedRouter,
    Tripo,
    SiliconFlow,
    OpenDesign,
    GoogleDeveloper,
    Meshy,
    Higgsfield,
    Lumo,
    Refuseless,
}

impl ProviderId {
    /// Get all provider IDs
    pub fn all() -> &'static [ProviderId] {
        &ALL
    }

    /// The registry row for this provider.
    pub(crate) fn spec(self) -> &'static ProviderSpec {
        &SPECS[self as usize]
    }

    /// Whether the status module polls this provider's status page.
    pub(crate) fn status_page_polled(self) -> bool {
        self.spec().status_page_polled
    }

    /// Cookie sources for this provider's Settings picker, in display order.
    /// The first is the default. Empty when the provider declares no list here (its picker, if any, is still in the shell's per-id table).
    pub fn cookie_source_values(self) -> &'static [&'static str] {
        self.spec().cookie_source_values
    }

    /// Help text for one cookie source of this provider, if it has any.
    pub fn cookie_source_help_key(self, value: &str) -> Option<crate::locale::LocaleKey> {
        self.spec()
            .cookie_source_help
            .iter()
            .find(|(source, _)| *source == value)
            .map(|(_, key)| *key)
    }

    /// Static metadata for this provider.
    pub fn metadata(self) -> &'static ProviderMetadata {
        &self.spec().metadata
    }

    /// Get the CLI name for this provider
    pub fn cli_name(&self) -> &'static str {
        self.spec().cli_name
    }

    /// Upstream `usageDecreaseTolerance` for this provider's burndown history:
    /// the percent drop allowed between readings that share the same known reset.
    pub fn usage_decrease_tolerance_percent(&self) -> f64 {
        self.spec().usage_decrease_tolerance_percent
    }

    /// Get the display name for this provider
    pub fn display_name(&self) -> &'static str {
        self.spec().display_name
    }

    /// Get the cookie domain for this provider.
    /// Returns the domain used for cookie extraction, or None if the provider
    /// doesn't use cookies for authentication.
    pub fn cookie_domain(&self) -> Option<&'static str> {
        self.spec().cookie_domain
    }

    /// How the desktop sign-in window signs in to this provider, or `None` when
    /// the provider has not opted in.
    pub fn cookie_sign_in(&self) -> Option<&'static super::CookieSignInSpec> {
        self.spec().cookie_sign_in
    }

    /// Whether automatic cookie imports read browser cookies for this provider.
    pub fn imports_browser_cookies(self) -> bool {
        self.spec().imports_browser_cookies
    }

    /// Shell accent color override for this provider, if any.
    pub fn shell_accent(self) -> Option<u32> {
        self.spec().shell_accent
    }

    /// Route selected by a labeled token account, if any.
    pub fn token_account_route(self) -> super::TokenAccountRoute {
        self.spec().token_account_route
    }

    /// Cookie domain driven by the provider's selected API region, if any.
    pub fn region_cookie_domain(self, region: Option<&str>) -> Option<&'static str> {
        self.spec()
            .region_cookie_domain
            .map(|domain| domain(region))
    }

    /// Whether Automatic metric selection keeps the session window while it
    /// has room and otherwise uses the secondary window, so an exhausted
    /// session does not hide spare credits.
    pub fn automatic_prefers_window_with_room(self) -> bool {
        self.spec().automatic_prefers_window_with_room
    }

    /// Fetch timeout for this provider, floored by the context web timeout
    /// (+5s, capped at 65s).
    pub fn fetch_timeout(
        self,
        optional_details_enabled: bool,
        web_timeout: u64,
    ) -> std::time::Duration {
        let spec = self.spec();
        let provider_secs = match spec.optional_details_fetch_timeout_secs {
            Some(secs) if optional_details_enabled => secs,
            _ => spec.fetch_timeout_secs,
        };
        let context = web_timeout.saturating_add(5).min(65);
        std::time::Duration::from_secs(provider_secs.max(context))
    }

    /// A desktop app cookie store the user can pick as a cookie source for
    /// this provider only. Generic browser scans never include it.
    pub fn app_cookie_store(&self) -> Option<crate::browser::detection::BrowserType> {
        match self {
            ProviderId::Claude => Some(crate::browser::detection::BrowserType::ClaudeDesktop),
            _ => None,
        }
    }

    /// Id of the longer pool that blocks this provider's shorter windows once
    /// exhausted (upstream 0.69.0 #4091). See [`crate::core::BlockedWindows`].
    pub fn blocking_quota_window_id(&self) -> Option<&'static str> {
        match self {
            ProviderId::Kimi => Some(crate::provider_config::defaults::KIMI_MONTHLY_WINDOW_ID),
            _ => None,
        }
    }

    /// Whether this provider reports a Tokens/min rate, which offers the
    /// Tokens/min menu bar metric (upstream 0.75.0 #4495). Shared by the
    /// provider trait and shell code that has no provider instance.
    pub fn reports_tokens_per_minute(self) -> bool {
        matches!(self, ProviderId::OpenAIApi)
    }

    /// Whether usage spend scans this provider's own local history for cost; import-only providers return false.
    pub fn has_native_cost_history(self) -> bool {
        self.spec().has_native_cost_history
    }

    /// Whether this provider's local history repeats sessions that other providers' native scanners also read.
    pub fn replays_other_provider_sessions(self) -> bool {
        self.spec().replays_other_provider_sessions
    }

    /// Named extra allowances this provider declares as menu bar metrics
    /// (see [`crate::core::Provider::named_extra_metrics`]). The declarations
    /// are static data in `crate::provider_config::extra_metrics`.
    pub fn named_extra_metrics(self) -> &'static [NamedExtraMetric] {
        super::pace_dispatch::named_extra_metrics(self)
    }

    /// The declared named extra allowance with this extra rate window id.
    pub fn named_extra_metric(self, id: &str) -> Option<NamedExtraMetric> {
        self.named_extra_metrics()
            .iter()
            .find(|metric| metric.id == id)
            .copied()
    }

    /// `display_details` ids that carry this provider's balance, in preference
    /// order. Empty when the provider reports no balance (upstream #4319).
    pub fn balance_display_detail_ids(self) -> &'static [&'static str] {
        self.spec().balance_detail_ids
    }

    /// Whether the provider reports a balance instead of a quota meter
    /// (upstream `ProviderMetadata.balanceOnly`). The tray status and the
    /// float bar show the headline description as balance text where a
    /// percentage would otherwise appear.
    pub fn is_balance_only(self) -> bool {
        self.spec().balance_only
    }

    /// Whether the Automatic tray status shows the prepaid wallet balance when
    /// the provider reports no quota meter (upstream #5134, Grok).
    pub fn shows_prepaid_balance_in_auto_status(self) -> bool {
        self.spec().prepaid_balance_in_auto_status
    }

    /// Parse from CLI name string
    pub fn from_cli_name(name: &str) -> Option<Self> {
        let name = name.to_lowercase();
        SPECS
            .iter()
            .find(|spec| spec.accepts(&name))
            .map(|spec| spec.id)
    }

    /// Soft-removed providers (upstream #2254: Kimi K2 + CrossModel).
    ///
    /// Modules and CLI resolution stay so existing configs and `--provider kimik2`
    /// still work. Settings UI hides them unless already enabled in settings.
    pub fn is_deprecated(&self) -> bool {
        matches!(self, ProviderId::KimiK2 | ProviderId::CrossModel)
    }

    /// Lowercase CLI aliases that `from_cli_name` also resolves to this provider,
    /// excluding `cli_name` itself. Feeds the Settings provider search.
    pub fn cli_aliases(&self) -> Vec<&'static str> {
        let spec = self.spec();
        spec.aliases
            .iter()
            .chain(spec.parse_aliases)
            .copied()
            .collect()
    }

    /// Reset-window pace rule (upstream `ProviderDescriptor.pace`, v0.70.0).
    /// Each provider declares its rule in `crate::provider_config::pace`; the
    /// dispatch lives in `provider::pace_dispatch`.
    pub fn pace_capability(&self) -> crate::core::ProviderPaceCapability {
        super::pace_dispatch::pace_capability(*self)
    }

    /// Limit reset detector rule. Each provider declares its rule in
    /// `crate::provider_config::limit_reset`; the dispatch lives in
    /// `provider::pace_dispatch`.
    pub fn limit_reset_policy(&self) -> crate::core::ProviderLimitResetPolicy {
        super::pace_dispatch::limit_reset_policy(*self)
    }
}

impl std::fmt::Display for ProviderId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.cli_name())
    }
}

/// Get the CLI name map for argument parsing
pub fn cli_name_map() -> HashMap<&'static str, ProviderId> {
    let mut map = HashMap::new();
    for spec in &SPECS {
        map.insert(spec.cli_name, spec.id);
        for alias in spec.aliases {
            map.insert(*alias, spec.id);
        }
    }
    map
}

/// The shipped brand color (hex) for a provider, mirroring the frontend
/// `PROVIDER_ICON_REGISTRY` in `providerIcons.ts` and the `--chart-<id>`
/// tokens in `styles.css` (`providerIcons.test.ts` checks both). Used as the
/// default accent color before any per-provider override (#2972).
///
/// Upstream 0.70.0 audited the palette (#4075, `docs/provider-palette.md`).
/// The 16 accents it adopted are pinned in the tests below; changing one
/// must not materially reduce contrast on white or `#222222`.
pub fn brand_color(id: ProviderId) -> &'static str {
    id.spec().brand_color
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_claude_offers_an_app_cookie_store() {
        for id in ProviderId::all() {
            let expected = (*id == ProviderId::Claude)
                .then_some(crate::browser::detection::BrowserType::ClaudeDesktop);
            assert_eq!(id.app_cookie_store(), expected, "{id:?}");
        }
    }

    #[test]
    fn deprecated_providers_are_kimik2_and_crossmodel() {
        assert!(ProviderId::KimiK2.is_deprecated());
        assert!(ProviderId::CrossModel.is_deprecated());
        assert!(!ProviderId::Kimi.is_deprecated());
        assert!(!ProviderId::AiAnd.is_deprecated());
        assert!(ProviderId::KimiK2.display_name().contains("(removed)"));
        assert!(ProviderId::CrossModel.display_name().contains("(removed)"));
        assert_eq!(
            ProviderId::from_cli_name("kimik2"),
            Some(ProviderId::KimiK2)
        );
        assert_eq!(
            ProviderId::from_cli_name("crossmodel"),
            Some(ProviderId::CrossModel)
        );
    }

    #[test]
    fn aiand_cli_aliases_resolve() {
        assert_eq!(ProviderId::from_cli_name("aiand"), Some(ProviderId::AiAnd));
        assert_eq!(ProviderId::from_cli_name("ai&"), Some(ProviderId::AiAnd));
        assert_eq!(ProviderId::from_cli_name("ai-and"), Some(ProviderId::AiAnd));
        assert_eq!(ProviderId::AiAnd.cli_name(), "aiand");
        assert_eq!(ProviderId::AiAnd.display_name(), "ai&");
    }

    #[test]
    fn test_provider_id_from_cli_name() {
        assert_eq!(
            ProviderId::from_cli_name("claude"),
            Some(ProviderId::Claude)
        );
        assert_eq!(
            ProviderId::from_cli_name("anthropic"),
            Some(ProviderId::Claude)
        );
        assert_eq!(
            ProviderId::from_cli_name("CLAUDE"),
            Some(ProviderId::Claude)
        );
        assert_eq!(ProviderId::from_cli_name("codex"), Some(ProviderId::Codex));
        assert_eq!(
            ProviderId::from_cli_name("hf"),
            Some(ProviderId::HuggingFace)
        );
        assert_eq!(ProviderId::from_cli_name("openai"), Some(ProviderId::Codex));
        assert_eq!(
            ProviderId::from_cli_name("factory"),
            Some(ProviderId::Factory)
        );
        assert_eq!(
            ProviderId::from_cli_name("agy"),
            Some(ProviderId::Antigravity)
        );
        assert_eq!(ProviderId::from_cli_name("zed"), Some(ProviderId::Zed));
        assert_eq!(ProviderId::from_cli_name("crof"), None);
        assert_eq!(ProviderId::from_cli_name("unknown"), None);
        assert_eq!(
            ProviderId::from_cli_name("code-rabbit"),
            Some(ProviderId::CodeRabbit)
        );
    }

    #[test]
    fn test_provider_id_from_display_name_aliases() {
        for provider_id in ProviderId::all() {
            assert_eq!(
                ProviderId::from_cli_name(provider_id.display_name()),
                Some(*provider_id),
                "display name should round-trip for {}",
                provider_id.display_name()
            );
        }
    }

    #[test]
    fn test_provider_id_cookie_domain() {
        // Cookie-based providers
        assert_eq!(ProviderId::Claude.cookie_domain(), Some("claude.ai"));
        assert_eq!(ProviderId::Cursor.cookie_domain(), Some("cursor.com"));
        assert_eq!(ProviderId::Factory.cookie_domain(), Some("app.factory.ai"));
        assert_eq!(ProviderId::Codex.cookie_domain(), Some("chatgpt.com"));
        assert_eq!(
            ProviderId::Gemini.cookie_domain(),
            Some("gemini.google.com")
        );
        assert_eq!(ProviderId::Kiro.cookie_domain(), Some("kiro.dev"));
        assert_eq!(ProviderId::Zed.cookie_domain(), Some("zed.dev"));
        assert_eq!(ProviderId::Kimi.cookie_domain(), Some("kimi.moonshot.cn"));
        assert_eq!(ProviderId::OpenCode.cookie_domain(), Some("opencode.ai"));
        assert_eq!(ProviderId::Venice.cookie_domain(), Some("venice.ai"));
        assert_eq!(ProviderId::Groq.cookie_domain(), Some("groq.com"));

        // Token-based providers (no cookies)
        assert_eq!(ProviderId::Copilot.cookie_domain(), None);
        assert_eq!(ProviderId::Zai.cookie_domain(), None);
        assert_eq!(ProviderId::VertexAI.cookie_domain(), None);
        assert_eq!(ProviderId::JetBrains.cookie_domain(), None);
        assert_eq!(ProviderId::HuggingFace.cookie_domain(), None);
        assert_eq!(ProviderId::CodeRabbit.cookie_domain(), None);
    }

    #[test]
    fn browser_imports_skip_exactly_six_cookie_providers() {
        let excluded = [
            ProviderId::Codex,
            ProviderId::Antigravity,
            ProviderId::Kiro,
            ProviderId::Augment,
            ProviderId::KimiK2,
            ProviderId::Lumo,
        ];
        for &id in ProviderId::all() {
            assert_eq!(
                id.cookie_domain().is_some() && !id.imports_browser_cookies(),
                excluded.contains(&id),
                "{id:?}"
            );
        }
        assert_eq!(
            ProviderId::Gemini.cookie_source_values(),
            &["manual", "auto", "off"]
        );
        assert_eq!(
            crate::settings::Settings::default().cookie_source(ProviderId::Gemini),
            "manual"
        );
    }

    #[test]
    fn test_provider_id_alibaba() {
        assert_eq!(ProviderId::Alibaba.cli_name(), "alibaba");
        assert_eq!(ProviderId::Alibaba.display_name(), "Alibaba");
        assert_eq!(
            ProviderId::Alibaba.cookie_domain(),
            Some("modelstudio.console.alibabacloud.com")
        );
        assert_eq!(
            ProviderId::from_cli_name("alibaba"),
            Some(ProviderId::Alibaba)
        );
        assert_eq!(
            ProviderId::from_cli_name("tongyi"),
            Some(ProviderId::Alibaba)
        );
        assert_eq!(
            ProviderId::from_cli_name("qianwen"),
            Some(ProviderId::Alibaba)
        );
    }

    #[test]
    fn test_provider_id_qwen_cloud() {
        assert_eq!(ProviderId::QwenCloud.cli_name(), "qwen-cloud");
        assert_eq!(ProviderId::QwenCloud.display_name(), "Qwen Cloud");
        assert_eq!(ProviderId::QwenCloud.cookie_domain(), Some("qwencloud.com"));
        assert_eq!(
            ProviderId::from_cli_name("qwen-cloud"),
            Some(ProviderId::QwenCloud)
        );
        assert_eq!(
            ProviderId::from_cli_name("qwencloud"),
            Some(ProviderId::QwenCloud)
        );
        assert_eq!(
            ProviderId::from_cli_name("qwen"),
            Some(ProviderId::QwenCloud)
        );
        assert_eq!(
            ProviderId::from_cli_name("qwen-token-plan"),
            Some(ProviderId::QwenCloud)
        );
        assert_eq!(
            ProviderId::from_cli_name("qwen cloud"),
            Some(ProviderId::QwenCloud)
        );
        // Bare "qwen" must not resolve to Alibaba Coding Plan.
        assert_ne!(ProviderId::from_cli_name("qwen"), Some(ProviderId::Alibaba));
    }

    #[test]
    fn test_provider_id_notion() {
        assert_eq!(ProviderId::Notion.cli_name(), "notion");
        assert_eq!(ProviderId::Notion.display_name(), "Notion AI");
        assert_eq!(ProviderId::Notion.cookie_domain(), Some("app.notion.com"));
        assert_eq!(
            ProviderId::from_cli_name("notion"),
            Some(ProviderId::Notion)
        );
        assert_eq!(
            ProviderId::from_cli_name("notion-ai"),
            Some(ProviderId::Notion)
        );
        assert_eq!(
            ProviderId::from_cli_name("notionai"),
            Some(ProviderId::Notion)
        );
        assert_eq!(
            ProviderId::from_cli_name("notion ai"),
            Some(ProviderId::Notion)
        );
    }

    #[test]
    fn test_provider_id_meta() {
        assert_eq!(ProviderId::Meta.cli_name(), "meta");
        assert_eq!(ProviderId::Meta.display_name(), "Meta");
        assert_eq!(ProviderId::Meta.cookie_domain(), None);
        assert_eq!(ProviderId::from_cli_name("meta"), Some(ProviderId::Meta));
        assert_eq!(
            ProviderId::from_cli_name("metaspark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(
            ProviderId::from_cli_name("meta-spark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(ProviderId::from_cli_name("meta"), Some(ProviderId::Meta));
        assert_eq!(
            ProviderId::from_cli_name("muse-spark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(
            ProviderId::from_cli_name("musespark"),
            Some(ProviderId::Meta)
        );
        // Display name round-trips (also covered by the generic alias test).
        assert_eq!(ProviderId::from_cli_name("Meta"), Some(ProviderId::Meta));
        // Backwards-compat aliases still resolve.
        assert_eq!(
            ProviderId::from_cli_name("Meta Muse Spark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(brand_color(ProviderId::Meta), "#0467DF");
    }

    #[test]
    fn test_provider_id_muse() {
        assert_eq!(ProviderId::Muse.cli_name(), "muse");
        assert_eq!(ProviderId::Muse.display_name(), "Muse Code");
        assert_eq!(ProviderId::Muse.cookie_domain(), Some("dev.meta.ai"));
        assert_eq!(ProviderId::from_cli_name("muse"), Some(ProviderId::Muse));
        assert_eq!(
            ProviderId::from_cli_name("muse-code"),
            Some(ProviderId::Muse)
        );
        assert_eq!(brand_color(ProviderId::Muse), "#0668E1");
    }

    // The "muse *" alias family spans two providers: bare `muse` / `muse code`
    // are the Muse Code CLI, while `muse spark` belongs to Meta (Meta Muse
    // Spark). Pin the boundary so a future alias edit cannot silently re-route
    // either side (review finding: latent UX/triage trap).
    #[test]
    fn muse_alias_family_boundary() {
        assert_eq!(
            ProviderId::from_cli_name("muse code"),
            Some(ProviderId::Muse)
        );
        assert_eq!(ProviderId::from_cli_name("muse"), Some(ProviderId::Muse));
        assert_eq!(
            ProviderId::from_cli_name("muse spark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(
            ProviderId::from_cli_name("muse-spark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(
            ProviderId::from_cli_name("musespark"),
            Some(ProviderId::Meta)
        );
        assert_eq!(
            ProviderId::from_cli_name("meta muse spark"),
            Some(ProviderId::Meta)
        );
    }

    #[test]
    fn test_provider_id_xai() {
        assert_eq!(ProviderId::Xai.cli_name(), "xai");
        assert_eq!(ProviderId::Xai.display_name(), "xAI");
        assert_eq!(ProviderId::Xai.cookie_domain(), None);
        assert_eq!(ProviderId::from_cli_name("xai"), Some(ProviderId::Xai));
        assert_eq!(ProviderId::from_cli_name("x.ai"), Some(ProviderId::Xai));
        assert_eq!(ProviderId::from_cli_name("x-ai"), Some(ProviderId::Xai));
        // Grok keeps consumer aliases; xai is the developer-platform provider.
        assert_eq!(ProviderId::from_cli_name("grok"), Some(ProviderId::Grok));
        assert_eq!(
            ProviderId::from_cli_name("supergrok"),
            Some(ProviderId::Grok)
        );
    }

    /// The 16 accents upstream 0.70.0 adopted in its palette audit (#4075),
    /// each with the accent Windows shipped before this port.
    const ADOPTED_ACCENTS: [(ProviderId, &str, &str); 16] = [
        (ProviderId::Abacus, "#7C3AED", "#814EE8"),
        (ProviderId::Amp, "#DC2626", "#F34E3F"),
        (ProviderId::Augment, "#6366F1", "#1AA049"),
        (ProviderId::Bedrock, "#FF9900", "#01A88D"),
        (ProviderId::ClinePass, "#61A3FA", "#5487C8"),
        (ProviderId::Codebuff, "#44FF00", "#00FF95"),
        (ProviderId::CommandCode, "#44FF00", "#8C4EDD"),
        (ProviderId::Cursor, "#00BFA5", "#F54E00"),
        (ProviderId::DeepSeek, "#527DF0", "#4D6BFE"),
        (ProviderId::Devin, "#111827", "#317CFF"),
        (ProviderId::Kiro, "#FF9900", "#9046FF"),
        (ProviderId::LongCat, "#FFD100", "#29E154"),
        (ProviderId::Mistral, "#FF500F", "#FF5229"),
        (ProviderId::Neuralwatt, "#38D98C", "#D55934"),
        (ProviderId::Sub2Api, "#2DC6D8", "#14B8A6"),
        (ProviderId::Venice, "#111827", "#3C8FDD"),
    ];

    /// Audited providers whose accent upstream kept, where the Windows accent
    /// already equals upstream's final value. The audited providers whose
    /// older Windows accents differed are aligned in `MAC_PARITY_ACCENTS`.
    const RETAINED_ACCENTS: [(ProviderId, &str); 7] = [
        (ProviderId::AiAnd, "#E25C2B"),
        (ProviderId::Copilot, "#A855F7"),
        (ProviderId::Fireworks, "#F25B1C"),
        (ProviderId::JetBrains, "#FF3399"),
        (ProviderId::Kimi, "#FE603C"),
        (ProviderId::Notion, "#337EA9"),
        (ProviderId::OpenCode, "#3B82F6"),
    ];

    /// Mac CodexBar descriptor colors adopted for parity: (provider, previous
    /// Windows accent, Mac color). Source: the `color:` of each
    /// `CodexBarCore/Providers/<Name>/<Name>ProviderDescriptor.swift`. Pi is
    /// the later upstream change to its official brand color (#4690).
    const MAC_PARITY_ACCENTS: [(ProviderId, &str, &str); 25] = [
        (ProviderId::Chutes, "#FF5C35", "#3184FF"),
        (ProviderId::Deepgram, "#13EF93", "#6467F2"),
        (ProviderId::Doubao, "#2563EB", "#3370FF"),
        (ProviderId::Grok, "#111827", "#10A37F"),
        (ProviderId::Groq, "#F55036", "#F56844"),
        (ProviderId::Helmcode, "#4F46E5", "#4934E1"),
        (ProviderId::Kilo, "#5D87FF", "#F27027"),
        (ProviderId::LiteLLM, "#0EA5E9", "#4C89F0"),
        (ProviderId::LLMProxy, "#4F46E5", "#24B47E"),
        (ProviderId::Ollama, "#8B95B0", "#888888"),
        (ProviderId::OpenAIApi, "#10A37F", "#0F826E"),
        (ProviderId::OpenRouter, "#6B7280", "#6467F2"),
        (ProviderId::Perplexity, "#1FB8CD", "#20B2AA"),
        (ProviderId::Pi, "#7C3AED", "#4D9ABF"),
        (ProviderId::Poe, "#5D5FEF", "#5D5CDE"),
        (ProviderId::Qoder, "#2563EB", "#10B981"),
        (ProviderId::Sakana, "#0EA5E9", "#2975DB"),
        (ProviderId::StepFun, "#999999", "#2196F2"),
        (ProviderId::T3Chat, "#8B5CF6", "#F56647"),
        (ProviderId::TypeSafe, "#2563EB", "#111111"),
        (ProviderId::V0, "#111827", "#111111"),
        (ProviderId::Warp, "#6366F1", "#938BB4"),
        (ProviderId::Wayfinder, "#14B8A6", "#10A37F"),
        (ProviderId::Windsurf, "#22C55E", "#34E8BB"),
        (ProviderId::Zed, "#084CCF", "#084EFF"),
    ];

    /// Mac-parity accents that fail the regression rule on one surface. They
    /// are bar fills and icon tints, not text, and the Mac ships them as is;
    /// the user chose exact Mac colors (2026-10-10). Each entry names the
    /// only surface it is exempt on; every other check still applies.
    const MAC_PARITY_CONTRAST_EXEMPTIONS: [(ProviderId, &str); 4] = [
        // Mac green, 6.29 -> 2.66 on white.
        (ProviderId::LLMProxy, "#FFFFFF"),
        // Mac emerald, 5.17 -> 2.54 on white.
        (ProviderId::Qoder, "#FFFFFF"),
        // Mac near-black, 3.08 -> 1.19 on #222222.
        (ProviderId::TypeSafe, "#222222"),
        // Mac mint, 2.28 -> 1.57 on white.
        (ProviderId::Windsurf, "#FFFFFF"),
    ];

    /// WCAG relative luminance of a `#RRGGBB` color, as upstream's
    /// `ProviderPaletteRegressionTests` computes it.
    fn relative_luminance(hex: &str) -> f64 {
        let digits = hex.strip_prefix('#').expect("hex color starts with #");
        assert_eq!(digits.len(), 6, "{hex} is not #RRGGBB");
        let linear = |offset: usize| {
            let channel =
                f64::from(u8::from_str_radix(&digits[offset..offset + 2], 16).expect("hex digits"))
                    / 255.0;
            if channel <= 0.04045 {
                channel / 12.92
            } else {
                ((channel + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(0) + 0.7152 * linear(2) + 0.0722 * linear(4)
    }

    fn contrast_ratio(color: &str, background: &str) -> f64 {
        let foreground = relative_luminance(color);
        let backdrop = relative_luminance(background);
        (foreground.max(backdrop) + 0.05) / (foreground.min(backdrop) + 0.05)
    }

    #[test]
    fn contrast_ratio_matches_upstream_audit_values() {
        // Rows of upstream docs/provider-palette.md, rounded to two decimals.
        let rounded = |value: f64| (value * 100.0).round() / 100.0;
        assert_eq!(rounded(contrast_ratio("#814EE8", "#FFFFFF")), 5.01);
        assert_eq!(rounded(contrast_ratio("#814EE8", "#222222")), 3.17);
        assert_eq!(rounded(contrast_ratio("#FF9900", "#FFFFFF")), 2.14);
        assert_eq!(rounded(contrast_ratio("#01A88D", "#222222")), 5.29);
        assert_eq!(rounded(contrast_ratio("#00FF95", "#FFFFFF")), 1.33);
        assert_eq!(rounded(contrast_ratio("#FFFFFF", "#FFFFFF")), 1.0);
    }

    #[test]
    fn adopted_upstream_palette_accents_are_pinned() {
        for (id, _, adopted) in ADOPTED_ACCENTS {
            assert_eq!(brand_color(id), adopted, "{id:?}");
        }
        for (id, retained) in RETAINED_ACCENTS {
            assert_eq!(brand_color(id), retained, "{id:?}");
        }
    }

    #[test]
    fn adopted_palette_accents_do_not_materially_regress_contrast() {
        // Upstream's controlled light and dark menu surfaces. A material
        // regression falls below 3:1 while losing at least 0.5 of contrast
        // against the accent Windows shipped before.
        for (id, previous, _) in ADOPTED_ACCENTS {
            for background in ["#FFFFFF", "#222222"] {
                let current = contrast_ratio(brand_color(id), background);
                let before = contrast_ratio(previous, background);
                assert!(
                    current >= 3.0 || before - current < 0.5,
                    "{id:?} on {background}: {before:.2} -> {current:.2}"
                );
            }
        }
    }

    #[test]
    fn mac_parity_accents_are_pinned() {
        for (id, _, mac) in MAC_PARITY_ACCENTS {
            assert_eq!(brand_color(id), mac, "{id:?}");
        }
        // Mac ships #FFFFFF, invisible on the light track (user decision 2026-10-10).
        assert_eq!(brand_color(ProviderId::Vercel), "#737373");
    }

    #[test]
    fn mac_parity_accents_do_not_materially_regress_contrast() {
        // Same rule as the upstream audit above, applied to the Mac-parity
        // pass. Only the listed provider/surface pairs are exempt.
        for (id, previous, _) in MAC_PARITY_ACCENTS {
            for background in ["#FFFFFF", "#222222"] {
                let current = contrast_ratio(brand_color(id), background);
                let before = contrast_ratio(previous, background);
                let passes = current >= 3.0 || before - current < 0.5;
                let exempt = MAC_PARITY_CONTRAST_EXEMPTIONS.contains(&(id, background));
                assert!(
                    passes != exempt,
                    "{id:?} on {background}: {before:.2} -> {current:.2} (exempt: {exempt})"
                );
            }
        }
    }

    #[test]
    fn pi_uses_its_official_brand_color_and_current_repository() {
        // Upstream #4690: Pi's logo blue, and the project link it points to.
        assert_eq!(brand_color(ProviderId::Pi), "#4D9ABF");
        assert_eq!(
            ProviderId::Pi.spec().metadata.dashboard_url,
            Some("https://github.com/earendil-works/pi")
        );
        // `pi-mono` is kept as a parse alias for existing configs and CLI use.
        assert_eq!(ProviderId::from_cli_name("pi-mono"), Some(ProviderId::Pi));
    }

    #[test]
    fn cli_aliases_resolve_back_to_their_provider_and_are_unique() {
        let mut seen = std::collections::HashMap::new();
        for id in ProviderId::all() {
            for alias in id.cli_aliases() {
                assert_ne!(alias, id.cli_name(), "alias repeats cli_name for {id:?}");
                assert_eq!(
                    ProviderId::from_cli_name(alias),
                    Some(*id),
                    "alias {alias:?} does not resolve to {id:?}"
                );
                assert_eq!(
                    alias.to_lowercase(),
                    alias,
                    "alias {alias:?} must be lowercase"
                );
                assert!(
                    seen.insert(alias, *id).is_none(),
                    "alias {alias:?} is claimed by more than one provider"
                );
            }
        }
    }

    #[test]
    fn cli_aliases_cover_the_documented_search_aliases() {
        assert!(ProviderId::Codex.cli_aliases().contains(&"openai"));
        assert!(ProviderId::Claude.cli_aliases().contains(&"anthropic"));
        assert!(ProviderId::Factory.cli_aliases().contains(&"droid"));
        assert!(ProviderId::Antigravity.cli_aliases().contains(&"agy"));
        assert!(!ProviderId::Zai.cli_aliases().is_empty());
        assert!(!ProviderId::Codex.cli_aliases().contains(&"codex"));
    }

    #[test]
    fn brand_colors_are_uppercase_hex() {
        for id in ProviderId::all() {
            let color = brand_color(*id);
            assert!(
                color.len() == 7
                    && color.starts_with('#')
                    && color[1..]
                        .chars()
                        .all(|c| c.is_ascii_digit() || matches!(c, 'A'..='F')),
                "{id:?} has {color}"
            );
        }
    }

    #[test]
    fn test_provider_id_xkiro() {
        assert_eq!(ProviderId::XKiro.cli_name(), "xkiro");
        assert_eq!(ProviderId::XKiro.display_name(), "xKiro");
        assert_eq!(ProviderId::XKiro.cookie_domain(), None);
        assert_eq!(ProviderId::from_cli_name("xkiro"), Some(ProviderId::XKiro));
        assert_eq!(ProviderId::from_cli_name("x-kiro"), Some(ProviderId::XKiro));
        assert_eq!(cli_name_map().get("xkiro"), Some(&ProviderId::XKiro));
        assert_eq!(cli_name_map().get("x-kiro"), Some(&ProviderId::XKiro));
        // xKiro is a separate provider from Kiro and shares none of its aliases.
        assert_eq!(ProviderId::from_cli_name("kiro"), Some(ProviderId::Kiro));
        assert_eq!(ProviderId::from_cli_name("aws"), Some(ProviderId::Kiro));
    }

    #[test]
    fn alibaba_cookie_domain_matches_its_default_region() {
        assert_eq!(
            ProviderId::Alibaba.cookie_domain(),
            Some(
                crate::provider_config::alibaba_region::AlibabaRegion::Singapore
                    .primary_cookie_domain(),
            )
        );
    }

    #[test]
    fn native_cost_history_is_codex_claude_pi_and_opencodego() {
        for id in [
            ProviderId::Codex,
            ProviderId::Claude,
            ProviderId::Pi,
            ProviderId::OpenCodeGo,
        ] {
            assert!(id.has_native_cost_history(), "{id:?}");
        }
        for name in ["kimi", "deepseek", "nous"] {
            let id = ProviderId::from_cli_name(name).expect(name);
            assert!(!id.has_native_cost_history(), "{name}");
        }
    }

    #[test]
    fn replays_other_provider_sessions_is_only_pi() {
        assert!(ProviderId::Pi.replays_other_provider_sessions());
        for &id in ProviderId::all() {
            if id != ProviderId::Pi {
                assert!(!id.replays_other_provider_sessions(), "{id:?}");
            }
        }
    }

    #[test]
    fn balance_detail_ids_are_declared_only_by_the_listed_providers() {
        assert_eq!(
            ProviderId::Nous.balance_display_detail_ids(),
            &["total-usable", "top-up-credits"]
        );
        assert_eq!(
            ProviderId::LithosAI.balance_display_detail_ids(),
            &["balance"]
        );
        assert_eq!(
            ProviderId::TrustedRouter.balance_display_detail_ids(),
            &["remaining"]
        );
        assert_eq!(
            ProviderId::SiliconFlow.balance_display_detail_ids(),
            &["balance"]
        );
        assert_eq!(ProviderId::Tripo.balance_display_detail_ids(), &["balance"]);
        assert_eq!(ProviderId::Meshy.balance_display_detail_ids(), &["balance"]);
        assert_eq!(
            ProviderId::Higgsfield.balance_display_detail_ids(),
            &["balance"]
        );
        assert_eq!(ProviderId::Lumo.balance_display_detail_ids(), &["balance"]);
        assert_eq!(
            ProviderId::Refuseless.balance_display_detail_ids(),
            &["available"]
        );
        for &id in ProviderId::all() {
            if id != ProviderId::Nous
                && id != ProviderId::LithosAI
                && id != ProviderId::TrustedRouter
                && id != ProviderId::SiliconFlow
                && id != ProviderId::Tripo
                && id != ProviderId::Meshy
                && id != ProviderId::Higgsfield
                && id != ProviderId::Lumo
                && id != ProviderId::Refuseless
            {
                assert!(id.balance_display_detail_ids().is_empty(), "{id:?}");
            }
        }
    }

    #[test]
    fn only_grok_shows_prepaid_balance_in_auto_status() {
        assert!(ProviderId::Grok.shows_prepaid_balance_in_auto_status());
        for &id in ProviderId::all() {
            if id != ProviderId::Grok {
                assert!(!id.shows_prepaid_balance_in_auto_status(), "{id:?}");
            }
        }
    }

    #[test]
    fn only_deepseek_and_lumo_are_balance_only() {
        for &id in ProviderId::all() {
            let expected = matches!(id, ProviderId::DeepSeek | ProviderId::Lumo);
            assert_eq!(id.is_balance_only(), expected, "{id:?}");
        }
    }

    #[test]
    fn fetch_timeouts_and_shell_accents_match_the_old_tables() {
        for id in ProviderId::all() {
            let slow = matches!(
                *id,
                ProviderId::Claude | ProviderId::Codex | ProviderId::Copilot
            );
            let expected_default = if slow { 75 } else { 35 };
            assert_eq!(
                id.fetch_timeout(false, 0),
                std::time::Duration::from_secs(expected_default),
                "{id:?}"
            );
            let expected_optional = if *id == ProviderId::LiteLLM {
                40
            } else {
                expected_default
            };
            assert_eq!(
                id.fetch_timeout(true, 0),
                std::time::Duration::from_secs(expected_optional),
                "{id:?}"
            );
            let expected_web = if slow { 75 } else { 65 };
            assert_eq!(
                id.fetch_timeout(false, 100),
                std::time::Duration::from_secs(expected_web),
                "{id:?}"
            );
            let expected_accent = match id {
                ProviderId::Codex => Some(0x49a3b0),
                ProviderId::Claude => Some(0xcc7c5e),
                ProviderId::Gemini => Some(0xab87ea),
                _ => None,
            };
            assert_eq!(id.shell_accent(), expected_accent, "{id:?}");
        }
    }
}
