use super::*;

#[test]
fn cookie_options_for_cookie_supporting_provider() {
    let opts = crate::commands::cookie_source_options_for("codex", Language::English);
    let values: Vec<_> = opts.iter().map(|o| o.value.as_str()).collect();
    assert_eq!(values, vec!["auto", "manual", "off"]);
    assert!(opts.iter().any(|o| o.label == "Automatic"));
    assert!(opts.iter().any(|o| o.label == "Manual"));
    assert!(opts.iter().any(|o| o.label == "Disabled"));
}

#[test]
fn replicate_cookie_options_allow_automatic_and_manual_sessions() {
    let opts = crate::commands::cookie_source_options_for("replicate", Language::English);
    let values: Vec<_> = opts.iter().map(|option| option.value.as_str()).collect();
    assert_eq!(values, vec!["auto", "manual"]);
}

#[test]
fn raycast_cookie_options_include_off_and_a_pinned_manual_session() {
    let opts = crate::commands::cookie_source_options_for("raycast", Language::English);
    let values: Vec<_> = opts.iter().map(|option| option.value.as_str()).collect();
    assert_eq!(values, vec!["auto", "manual", "off"]);
}

#[test]
fn cookie_options_empty_for_providers_without_picker() {
    assert!(crate::commands::cookie_source_options_for("anthropic", Language::English).is_empty());
    assert!(crate::commands::cookie_source_options_for("unknown", Language::English).is_empty());
}

#[test]
fn cookie_source_picker_is_offered_only_to_providers_with_a_cookie_domain() {
    for provider in codexbar::core::ProviderId::all() {
        let options =
            crate::commands::cookie_source_options_for(provider.cli_name(), Language::English);
        if !options.is_empty() {
            assert!(
                provider.cookie_domain().is_some(),
                "{} offers a cookie source without a cookie domain",
                provider.cli_name()
            );
        }
    }
    assert!(codexbar::core::ProviderId::Vercel.cookie_domain().is_none());
    assert!(crate::commands::cookie_source_options_for("vercel", Language::English).is_empty());
    assert!(codexbar::core::ProviderId::Claude.cookie_domain().is_some());
    assert!(!crate::commands::cookie_source_options_for("claude", Language::English).is_empty());
}

#[test]
fn region_options_for_regional_provider() {
    let opts = crate::commands::region_options_for("alibaba", Language::English);
    let values: Vec<_> = opts.iter().map(|o| o.value.as_str()).collect();
    assert_eq!(values, vec!["singapore", "us", "germany", "hongkong", "cn"]);
}

#[test]
fn alibaba_token_plan_region_options() {
    let opts = crate::commands::region_options_for("alibabatokenplan", Language::English);
    let values: Vec<_> = opts.iter().map(|o| o.value.as_str()).collect();
    let labels: Vec<_> = opts.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(values, vec!["cn", "intl", "cn-personal", "intl-personal"]);
    assert_eq!(
        labels,
        vec![
            "China Team",
            "International Team",
            "China Personal/Solo",
            "International Personal/Solo"
        ]
    );
}

#[test]
fn minimax_region_options_match_upstream_hosts() {
    let opts = crate::commands::region_options_for("minimax", Language::English);
    let values: Vec<_> = opts.iter().map(|o| o.value.as_str()).collect();
    let labels: Vec<_> = opts.iter().map(|o| o.label.as_str()).collect();
    assert_eq!(values, vec!["global", "cn"]);
    assert_eq!(
        labels,
        vec![
            "Global (platform.minimax.io)",
            "China mainland (platform.minimaxi.com)"
        ]
    );
}

#[test]
fn kimi_region_options_match_regional_hosts() {
    let opts = crate::commands::region_options_for("kimi", Language::English);
    let values: Vec<_> = opts.iter().map(|option| option.value.as_str()).collect();
    assert_eq!(values, vec!["china", "international"]);
}

#[test]
fn siliconflow_region_options_match_regional_hosts() {
    let opts = crate::commands::region_options_for("siliconflow", Language::English);
    let values: Vec<_> = opts.iter().map(|option| option.value.as_str()).collect();
    assert_eq!(values, vec!["cn", "global"]);
}

#[test]
fn gemini_region_options_are_account_slots() {
    let opts = crate::commands::region_options_for("gemini", Language::English);
    let values: Vec<_> = opts.iter().map(|option| option.value.as_str()).collect();
    let labels: Vec<_> = opts.iter().map(|option| option.label.as_str()).collect();
    assert_eq!(
        values,
        vec!["auto", "0", "1", "2", "3", "4", "5", "6", "7", "8", "9"]
    );
    assert_eq!(
        labels,
        vec![
            "Automatic",
            "/u/0",
            "/u/1",
            "/u/2",
            "/u/3",
            "/u/4",
            "/u/5",
            "/u/6",
            "/u/7",
            "/u/8",
            "/u/9"
        ]
    );
    let es = crate::commands::region_options_for("gemini", Language::Spanish);
    assert_eq!(es[0].label, "Automático");
    assert_eq!(es[1].label, "/u/0");
}

#[test]
fn cookie_and_region_options_are_localized_for_every_provider() {
    // Every description and region label must come from the locale catalog: none may stay
    // English in another language, except the labels in ALLOWED_SAME_AS_ENGLISH, which the
    // catalogs legitimately keep identical to the English text (proper names).
    const ALLOWED_SAME_AS_ENGLISH: &[(Language, &str, &str)] = &[
        (Language::Spanish, "kimi", "china"),
        (Language::Spanish, "minimax", "global"),
        (Language::Spanish, "zai", "global"),
        (Language::Spanish, "siliconflow", "cn"),
        (Language::PortugueseBrazil, "kimi", "china"),
        (Language::PortugueseBrazil, "siliconflow", "cn"),
        (Language::PortugueseBrazil, "minimax", "global"),
        (Language::PortugueseBrazil, "zai", "global"),
    ];
    for provider in codexbar::core::ProviderId::all() {
        let id = provider.cli_name();
        let en_cookies = crate::commands::cookie_source_options_for(id, Language::English);
        let en_regions = crate::commands::region_options_for(id, Language::English);
        for &lang in Language::all() {
            if lang == Language::English {
                continue;
            }
            let other = crate::commands::cookie_source_options_for(id, lang);
            assert_eq!(en_cookies.len(), other.len(), "{lang:?} {id}");
            for (en, other) in en_cookies.iter().zip(&other) {
                if let Some(text) = &en.description {
                    assert_ne!(
                        Some(text),
                        other.description.as_ref(),
                        "{lang:?} {id} {} description",
                        en.value
                    );
                }
            }
            let other = crate::commands::region_options_for(id, lang);
            assert_eq!(en_regions.len(), other.len(), "{lang:?} {id} regions");
            for (en, other) in en_regions.iter().zip(&other) {
                if id == "gemini" && en.value != "auto" {
                    continue;
                }
                if ALLOWED_SAME_AS_ENGLISH.contains(&(lang, id, en.value.as_str())) {
                    continue;
                }
                assert_ne!(en.label, other.label, "{lang:?} {id} region {}", en.value);
            }
        }
    }
}

#[test]
fn english_region_labels_match_the_provider_display_names() {
    use codexbar::providers::{AlibabaRegion, AlibabaTokenPlanRegion, KimiRegion, MiniMaxRegion};
    let labels = |id| {
        crate::commands::region_options_for(id, Language::English)
            .into_iter()
            .map(|option| option.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(
        labels("alibaba"),
        AlibabaRegion::ALL
            .iter()
            .map(|r| r.display_name())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        labels("alibabatokenplan"),
        AlibabaTokenPlanRegion::ALL
            .iter()
            .map(|r| r.display_name())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        labels("kimi"),
        KimiRegion::ALL
            .iter()
            .map(|r| r.display_name())
            .collect::<Vec<_>>()
    );
    assert_eq!(
        labels("minimax"),
        [MiniMaxRegion::Global, MiniMaxRegion::ChinaMainland].map(|r| r.display_name())
    );
}

#[test]
fn region_options_empty_for_non_regional_provider() {
    assert!(crate::commands::region_options_for("claude", Language::English).is_empty());
    assert!(crate::commands::region_options_for("codex", Language::English).is_empty());
}
