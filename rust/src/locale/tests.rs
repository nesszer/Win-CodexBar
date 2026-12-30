use super::*;
use std::collections::HashSet;

#[test]
fn test_japanese_tray_panel_locale_values_are_translated() {
    // CUA-verified English strings that must not appear in the Japanese tray panel.
    let cases = [
        (LocaleKey::ProviderWeekly, "週間"),
        (LocaleKey::TrayWeeklyPercent, "週間 {}%"),
        (
            LocaleKey::TrayWeeklyExhausted,
            "週間の割り当てを使い切りました",
        ),
        (LocaleKey::ProviderWeeklyLabel, "週間"),
        (LocaleKey::MetricResetsIn, "リセットまで"),
        (LocaleKey::ResetsInShort, "リセットまで"),
        (LocaleKey::ResetsInDaysHours, "リセットまで {}日 {}時間"),
        (LocaleKey::ResetsInHoursMinutes, "リセットまで {}時間 {}分"),
        (LocaleKey::TrayResetsInLabel, "リセットまで {}"),
        (LocaleKey::UpdatedJustNow, "たった今"),
        (LocaleKey::UpdatedMinutesAgo, "{}分前"),
        (LocaleKey::UpdatedHoursAgo, "{}時間前"),
        (LocaleKey::UpdatedDaysAgo, "{}日前"),
        (
            LocaleKey::PanelEstimatedFromLocalLogs,
            "ローカルログから推定したもので、請求書と異なる場合があります",
        ),
        (LocaleKey::TrayStatusError, " (エラー)"),
        (LocaleKey::TrayStatusStale, " (古いデータ)"),
        (LocaleKey::TrayStatusIncident, " (インシデント)"),
        (LocaleKey::TrayStatusPartial, " (一部停止)"),
        (LocaleKey::TrayLoading, "CodexBar - 読み込み中..."),
        (LocaleKey::TrayStatusRowLoading, "読み込み中..."),
        (LocaleKey::TrayStatusRowError, "エラー"),
        (LocaleKey::TrayCreditsRemaining, "残りクレジット {}%"),
        (LocaleKey::TrayCreditsRow, "クレジット {}%"),
        (LocaleKey::ProviderStatusStale, "古い"),
        (LocaleKey::ProviderStatusError, "エラー"),
        (LocaleKey::ProviderStatusLoading, "読み込み中"),
        (LocaleKey::TrayCardErrorBadge, "エラー"),
        (LocaleKey::SummaryWithErrors, "エラーあり"),
        (
            LocaleKey::StateLoadingProviders,
            "プロバイダーを読み込み中...",
        ),
        (LocaleKey::StateError, "エラー"),
        (LocaleKey::PanelAllProviders, "すべてのプロバイダー"),
        (LocaleKey::PanelAllProvidersShort, "すべて"),
        (LocaleKey::PanelMenu, "メニュー"),
        (LocaleKey::PanelToday, "今日"),
        (LocaleKey::PanelLatestTokens, "最新トークン"),
        (LocaleKey::PanelTopModelPrefix, "トップモデル"),
        (LocaleKey::PanelUsedSuffix, "使用済み"),
        (LocaleKey::PanelLeftSuffix, "残り"),
        (LocaleKey::PanelOnPaceBudget, "ペース内の予算"),
        (LocaleKey::PanelNow, "現在"),
        (LocaleKey::PanelOneHour, "1時間"),
        (LocaleKey::PanelFiveHours, "5時間"),
        (LocaleKey::PanelTodayBudget, "今日"),
        (LocaleKey::PaceOnPace, "想定ペース"),
        (LocaleKey::PaceLastsUntilReset, "リセットまで持ちます"),
        (
            LocaleKey::PanelShowAllProviders,
            "すべてのプロバイダーを表示",
        ),
        (LocaleKey::PanelShowFewerProviders, "表示を減らす"),
        (LocaleKey::PanelExpected, "予測"),
        (LocaleKey::PanelActual, "実績"),
    ];

    for (key, expected) in cases {
        assert_eq!(get_text(Language::Japanese, key), expected, "{key:?}");
    }
}

#[test]
fn provider_switcher_shortcut_strings_are_translated_in_design_locales() {
    let keys = [
        LocaleKey::SwitcherShortcutsTitle,
        LocaleKey::SwitcherShortcutsHelper,
        LocaleKey::SwitcherShortcutPrevious,
        LocaleKey::SwitcherShortcutNext,
        LocaleKey::SwitcherShortcutSelect,
        LocaleKey::SwitcherShortcutNone,
        LocaleKey::SwitcherShortcutRecordingHint,
        LocaleKey::SwitcherShortcutReset,
        LocaleKey::SwitcherShortcutErrorUnknown,
        LocaleKey::SwitcherShortcutErrorDuplicate,
        LocaleKey::SwitcherShortcutErrorReserved,
        LocaleKey::SwitcherShortcutErrorInvalid,
    ];
    let languages = [
        (Language::Spanish, "es-MX"),
        (Language::Japanese, "ja-JP"),
        (Language::Korean, "ko-KR"),
        (Language::Russian, "ru-RU"),
    ];

    for (language, locale) in languages {
        for key in keys {
            assert_ne!(
                get_text(language, key),
                get_text(Language::English, key),
                "{key:?} is falling back to English in {locale}"
            );
        }
    }
}

#[test]
fn test_english_is_complete_and_other_languages_can_fallback() {
    let resources = [
        ("en-US", include_str!("en-US.ftl")),
        ("zh-CN", include_str!("zh-CN.ftl")),
        ("zh-TW", include_str!("zh-TW.ftl")),
        ("ja-JP", include_str!("ja-JP.ftl")),
        ("ko-KR", include_str!("ko-KR.ftl")),
        ("es-MX", include_str!("es-MX.ftl")),
        ("pt-BR", include_str!("pt-BR.ftl")),
        ("ru-RU", include_str!("ru-RU.ftl")),
        ("tr-TR", include_str!("tr-TR.ftl")),
        ("uk-UA", include_str!("uk-UA.ftl")),
        ("cs-CZ", include_str!("cs-CZ.ftl")),
    ];

    let resource_keys: Vec<(&str, HashSet<&str>)> = resources
        .into_iter()
        .map(|(locale, resource)| (locale, resource_key_names(resource)))
        .collect();
    let locale_key_names: HashSet<&str> = LocaleKey::ALL.iter().map(|(_, name)| *name).collect();
    let aixy_gateway_keys = [
        "AixyGatewayTitle",
        "AixyGatewayLabel",
        "AixyGatewayHelp",
        "ClawRouterGatewayTitle",
        "ClawRouterGatewayHelp",
    ];
    let credential_expiry_keys = [
        "CredentialExpiryNotifications",
        "CredentialExpiryNotificationsHelper",
        "CredentialExpiryTitle",
        "CredentialExpiryBody",
    ];

    for (locale, keys) in &resource_keys {
        for name in aixy_gateway_keys {
            assert!(
                keys.contains(name),
                "missing gateway Fluent key {name} in {locale}"
            );
        }
        for name in keys {
            assert!(
                locale_key_names.contains(name),
                "unknown Fluent key {name} in {locale}"
            );
        }
        for name in credential_expiry_keys {
            assert!(
                keys.contains(name),
                "missing credential-expiry localization {name} in {locale}"
            );
        }
    }

    for (key, name) in LocaleKey::ALL {
        assert_eq!(key.name(), *name);
        assert!(
            resource_keys[0].1.contains(name),
            "missing Fluent key {name} in en-US"
        );
        for lang in Language::all() {
            let text = lookup(*lang, name).unwrap_or_default();
            assert!(
                !text.trim().is_empty(),
                "missing or empty Fluent text for {:?} in {:?}",
                key,
                lang
            );
        }
    }
}

#[test]
fn test_fluent_preserves_literal_placeholders_and_status_spacing() {
    assert_eq!(
        get_text(Language::English, LocaleKey::TrayStatusError),
        " (Error)"
    );
    assert_eq!(
        get_text(Language::English, LocaleKey::TrayCreditsRemaining),
        "Credits remaining {}%"
    );
    assert_eq!(
        get_text(Language::English, LocaleKey::UsedPercent),
        "{:.0}% used"
    );
    assert_eq!(
        get_text(Language::English, LocaleKey::RemainingAmount),
        "{:.2} remaining"
    );
    assert_eq!(
        get_text(Language::English, LocaleKey::UsageSpendKnownSubtotal),
        "≥{} known"
    );
}

#[test]
fn test_brazilian_portuguese_preserves_placeholders_and_status_spacing() {
    assert_eq!(
        get_text(Language::PortugueseBrazil, LocaleKey::TrayStatusError),
        " (Erro)"
    );
    assert_eq!(
        get_text(Language::PortugueseBrazil, LocaleKey::TrayCreditsRemaining),
        "Créditos restantes {}%"
    );
    assert_eq!(
        get_text(Language::PortugueseBrazil, LocaleKey::UsedPercent),
        "{:.0}% usado"
    );
}

#[test]
fn test_settings_tab_names_are_translated() {
    let keys = [
        LocaleKey::TabGeneral,
        LocaleKey::TabProviders,
        LocaleKey::TabNotifications,
        LocaleKey::TabMenuBar,
        LocaleKey::TabMenu,
        LocaleKey::TabUsageSpend,
        LocaleKey::TabAdvanced,
        LocaleKey::TabAbout,
        LocaleKey::UsageSpendTitle,
    ];
    // Words that are spelled the same as English in that language.
    let same_word = [
        (Language::Spanish, LocaleKey::TabGeneral),
        (Language::PortugueseBrazil, LocaleKey::TabMenu),
    ];

    for &language in Language::all() {
        if language == Language::English {
            continue;
        }
        for key in keys {
            if same_word.contains(&(language, key)) {
                continue;
            }
            assert_ne!(
                get_text(language, key),
                get_text(Language::English, key),
                "{language:?} {key:?} falls back to English"
            );
        }
    }
}

#[test]
fn test_every_language_translates_every_key_with_the_same_format_placeholders() {
    let english = resource_entries(include_str!("en-US.ftl"));
    let resources = [
        ("zh-CN", include_str!("zh-CN.ftl")),
        ("zh-TW", include_str!("zh-TW.ftl")),
        ("ja-JP", include_str!("ja-JP.ftl")),
        ("ko-KR", include_str!("ko-KR.ftl")),
        ("es-MX", include_str!("es-MX.ftl")),
        ("pt-BR", include_str!("pt-BR.ftl")),
        ("ru-RU", include_str!("ru-RU.ftl")),
        ("tr-TR", include_str!("tr-TR.ftl")),
        ("uk-UA", include_str!("uk-UA.ftl")),
        ("cs-CZ", include_str!("cs-CZ.ftl")),
    ];

    for (locale, resource) in resources {
        let entries = resource_entries(resource);
        let missing: Vec<&str> = english
            .keys()
            .filter(|name| !entries.contains_key(*name))
            .copied()
            .collect();
        assert!(missing.is_empty(), "{locale} is missing keys: {missing:?}");
        for (name, value) in &entries {
            if let Some(english_value) = english.get(name) {
                assert_eq!(
                    placeables(value),
                    placeables(english_value),
                    "{locale} {name} format placeholders differ from en-US"
                );
            }
        }
    }
}

#[test]
fn every_locale_tag_names_its_own_file() {
    for &lang in Language::all() {
        let tag = get_text(lang, LocaleKey::LocaleTag);
        assert_eq!(tag, language_id(lang).to_string(), "{lang:?}");
    }
}

#[test]
fn slavic_relative_times_carry_one_few_and_many_forms() {
    let ru = Language::Russian;
    assert_eq!(
        get_text(ru, LocaleKey::UpdatedMinutesAgoOne),
        "{} минуту назад"
    );
    assert_eq!(
        get_text(ru, LocaleKey::UpdatedMinutesAgoFew),
        "{} минуты назад"
    );
    assert_eq!(
        get_text(ru, LocaleKey::UpdatedMinutesAgoMany),
        "{} минут назад"
    );
    assert_eq!(get_text(ru, LocaleKey::UpdatedHoursAgoFew), "{} часа назад");
    assert_eq!(get_text(ru, LocaleKey::UpdatedDaysAgoMany), "{} дней назад");

    let uk = Language::Ukrainian;
    assert_eq!(
        get_text(uk, LocaleKey::UpdatedMinutesAgoOne),
        "{} хвилину тому"
    );
    assert_eq!(
        get_text(uk, LocaleKey::UpdatedMinutesAgoFew),
        "{} хвилини тому"
    );
    assert_eq!(
        get_text(uk, LocaleKey::UpdatedMinutesAgoMany),
        "{} хвилин тому"
    );
    assert_eq!(get_text(uk, LocaleKey::UpdatedDaysAgoOne), "{} день тому");
    assert_eq!(get_text(uk, LocaleKey::UpdatedDaysAgoFew), "{} дні тому");
    assert_eq!(get_text(uk, LocaleKey::UpdatedDaysAgoMany), "{} днів тому");

    let cs = Language::Czech;
    assert_eq!(
        get_text(cs, LocaleKey::UpdatedMinutesAgoOne),
        "před {} minutou"
    );
    assert_eq!(
        get_text(cs, LocaleKey::UpdatedMinutesAgoFew),
        "před {} minutami"
    );
    assert_eq!(get_text(cs, LocaleKey::UpdatedDaysAgoMany), "před {} dne");

    assert_eq!(
        get_text(Language::English, LocaleKey::UpdatedDaysAgoOne),
        "{} day ago"
    );
}

fn resource_entries(resource: &str) -> std::collections::HashMap<&str, &str> {
    resource
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(name, value)| (name.trim(), value.trim()))
        .filter(|(name, _)| !name.is_empty())
        .collect()
}

fn placeables(value: &str) -> Vec<&str> {
    value
        .match_indices("{ \"{")
        .filter_map(|(start, _)| {
            value[start..]
                .find("\" }")
                .map(|end| &value[start..start + end + 3])
        })
        .collect()
}

fn resource_key_names(resource: &str) -> HashSet<&str> {
    resource
        .lines()
        .filter_map(|line| line.split_once('=').map(|(name, _)| name.trim()))
        .filter(|name| !name.is_empty())
        .collect()
}
