//! Dispatch tests that need real provider instances. They live beside the
//! providers so `core` never has to name `crate::providers`.

use std::time::Duration;

use crate::core::{FetchContext, ProviderId};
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

#[test]
fn fetch_timeout_matches_each_providers_budget() {
    let default_ctx = FetchContext {
        web_timeout: 30,
        ..FetchContext::default()
    };
    let optional_ctx = FetchContext {
        optional_details_enabled: true,
        ..default_ctx.clone()
    };

    for &id in ProviderId::all() {
        let provider = instantiate_provider(id);
        let expected_default = match id {
            ProviderId::Claude | ProviderId::Codex | ProviderId::Copilot => Duration::from_secs(75),
            _ => Duration::from_secs(35),
        };
        assert_eq!(
            provider.effective_fetch_timeout(&default_ctx),
            expected_default,
            "{id:?} default timeout"
        );

        let expected_optional = match id {
            ProviderId::Claude | ProviderId::Codex | ProviderId::Copilot => Duration::from_secs(75),
            ProviderId::LiteLLM => Duration::from_secs(40),
            _ => Duration::from_secs(35),
        };
        assert_eq!(
            provider.effective_fetch_timeout(&optional_ctx),
            expected_optional,
            "{id:?} optional-details timeout"
        );
    }
}

#[test]
fn effective_fetch_timeout_respects_web_timeout_floor_and_cap() {
    let deepseek = instantiate_provider(ProviderId::DeepSeek);
    let claude = instantiate_provider(ProviderId::Claude);

    for (web_timeout, expected_default, expected_claude) in [
        (0, 35, 75),
        (30, 35, 75),
        (45, 50, 75),
        (60, 65, 75),
        (120, 65, 75),
        (u64::MAX, 65, 75),
    ] {
        let ctx = FetchContext {
            web_timeout,
            ..FetchContext::default()
        };
        assert_eq!(
            deepseek.effective_fetch_timeout(&ctx),
            Duration::from_secs(expected_default),
            "web_timeout={web_timeout} (default provider)"
        );
        assert_eq!(
            claude.effective_fetch_timeout(&ctx),
            Duration::from_secs(expected_claude),
            "web_timeout={web_timeout} (slow provider)"
        );
    }
}
