//! Dispatch tests that need real provider instances. They live beside the
//! providers so `core` never has to name `crate::providers`.

use crate::core::ProviderId;
use crate::providers::{instantiate_provider, providers_with_changed_inputs};
use crate::settings::Settings;

#[test]
fn named_extra_metrics_are_the_provider_declarations_on_every_call() {
    for id in ProviderId::all() {
        let first = id.named_extra_metrics();
        let second = id.named_extra_metrics();
        assert!(std::ptr::eq(first, second), "{id:?}");
        assert_eq!(
            first,
            instantiate_provider(*id).named_extra_metrics(),
            "{id:?}"
        );
    }
    assert_eq!(
        ProviderId::Perplexity
            .named_extra_metric("org-credits")
            .map(|metric| metric.label),
        Some("Organization")
    );
}

#[test]
fn only_workbuddy_accepts_a_manual_user_agent() {
    for id in ProviderId::all() {
        assert_eq!(
            instantiate_provider(*id).accepts_manual_user_agent(),
            *id == ProviderId::WorkBuddy,
            "{id:?}"
        );
    }
}

#[test]
fn changed_settings_inputs_map_to_the_providers_that_read_them() {
    let before = Settings::default();
    assert!(providers_with_changed_inputs(&before, &before).is_empty());

    type Change = fn(&mut Settings);
    let cases: Vec<(&str, ProviderId, Change)> = vec![
        ("usage_source", ProviderId::Claude, |s| {
            s.set_usage_source(ProviderId::Claude, "cli")
        }),
        ("cookie_source", ProviderId::Codex, |s| {
            s.set_cookie_source(ProviderId::Codex, "off")
        }),
        ("api_region", ProviderId::Zai, |s| {
            s.set_api_region(ProviderId::Zai, "test-region")
        }),
        ("workspace_id", ProviderId::Devin, |s| {
            s.set_workspace_id(ProviderId::Devin, "w")
        }),
        ("gateway_url", ProviderId::Bifrost, |s| {
            s.set_gateway_url(ProviderId::Bifrost, "http://127.0.0.1:1")
        }),
        ("organization_id", ProviderId::OpenAIApi, |s| {
            s.set_organization_id(ProviderId::OpenAIApi, "org-test")
        }),
        ("jetbrains_ide_base_path", ProviderId::JetBrains, |s| {
            s.set_jetbrains_ide_base_path("C:/ide")
        }),
        (
            "claude_allow_reading_claude_code_credentials",
            ProviderId::Claude,
            |s| {
                s.claude_allow_reading_claude_code_credentials =
                    !s.claude_allow_reading_claude_code_credentials;
            },
        ),
        ("claude_desktop_cookies_enabled", ProviderId::Claude, |s| {
            s.set_claude_desktop_cookies_enabled(true)
        }),
        (
            "codex_external_oauth_sources_allowed",
            ProviderId::Codex,
            |s| {
                s.codex_external_oauth_sources_allowed = !s.codex_external_oauth_sources_allowed;
            },
        ),
        (
            "openrouter_management_api_token",
            ProviderId::OpenRouter,
            |s| s.set_management_api_token(ProviderId::OpenRouter, Some("test-token".into())),
        ),
        ("vercel_management_api_token", ProviderId::Vercel, |s| {
            s.set_management_api_token(ProviderId::Vercel, Some("test-token".into()))
        }),
        ("codex_openai_web_extras", ProviderId::Codex, |s| {
            s.set_openai_web_extras(ProviderId::Codex, !s.codex_openai_web_extras())
        }),
        ("manual_user_agent", ProviderId::WorkBuddy, |s| {
            s.set_manual_user_agent(ProviderId::WorkBuddy, "Agent/1.0")
        }),
    ];

    for (name, expected, change) in cases {
        let mut after = before.clone();
        change(&mut after);
        assert_eq!(
            providers_with_changed_inputs(&before, &after),
            vec![expected],
            "change {name} should invalidate only {expected:?}"
        );
    }
}

#[test]
fn instantiated_provider_metadata_matches_the_registry() {
    for &id in ProviderId::all() {
        let provider = instantiate_provider(id);
        assert_eq!(provider.id(), id);
        assert_eq!(
            format!("{:?}", provider.metadata()),
            format!("{:?}", id.metadata()),
            "{id:?}"
        );
    }
}
