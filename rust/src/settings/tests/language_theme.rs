//! UI language and theme preference defaults, tags and round trips.

use super::*;

#[test]
fn test_language_table_pins_display_names_serde_tags_and_aliases() {
    // (variant, display name, serde tag, extra inputs `resolve` must accept)
    let table: [(Language, &str, &str, &[&str]); 11] = [
        (Language::English, "English", "english", &[]),
        (Language::Chinese, "中文", "chinese", &[]),
        (
            Language::ChineseTraditional,
            "繁體中文",
            "chinesetraditional",
            &["zh-tw", "zh-hant-tw", "繁體中文"],
        ),
        (Language::Japanese, "日本語", "japanese", &[]),
        (Language::Korean, "한국어", "korean", &[]),
        (Language::Spanish, "Español", "spanish", &[]),
        (
            Language::PortugueseBrazil,
            "Português (Brasil)",
            "portuguesebrazil",
            &[
                "pt",
                "pt-BR",
                "Portuguese",
                "Português",
                "portugues",
                "Português (Brasil)",
            ],
        ),
        (
            Language::Russian,
            "Русский",
            "russian",
            &["ru-RU", "Русский"],
        ),
        (
            Language::Turkish,
            "Türkçe",
            "turkish",
            &["tr-TR", "Türkçe", "turkce"],
        ),
        (
            Language::Ukrainian,
            "Українська",
            "ukrainian",
            &["uk", "uk-UA", "Українська"],
        ),
        (
            Language::Czech,
            "Čeština",
            "czech",
            &["cs", "cs-CZ", "Čeština", "cestina"],
        ),
    ];
    let listed: Vec<Language> = table.iter().map(|row| row.0).collect();
    assert_eq!(Language::all(), listed.as_slice());
    for (language, display_name, tag, aliases) in table {
        assert_eq!(language.display_name(), display_name);
        let quoted = format!("\"{tag}\"");
        assert_eq!(serde_json::to_string(&language).unwrap(), quoted);
        assert_eq!(serde_json::from_str::<Language>(&quoted).unwrap(), language);
        for input in std::iter::once(tag).chain(aliases.iter().copied()) {
            assert_eq!(
                Language::resolve(input),
                Some(language),
                "failed to resolve {input}"
            );
        }
    }
}

#[test]
fn test_settings_load_missing_language_field_defaults_to_english() {
    // Legacy settings JSON written before the ui_language field existed.
    let legacy_json = r#"{
            "enabled_providers": ["claude", "codex"],
            "refresh_interval_secs": 300,
            "start_minimized": false
        }"#;

    let settings: Settings = serde_json::from_str(legacy_json).expect("legacy settings parse");
    assert_eq!(settings.ui_language, Language::English);
}

#[test]
fn test_settings_load_unknown_language_as_default_and_keep_other_settings() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{
            "enabled_providers": ["claude", "codex"],
            "refresh_interval_secs": 900,
            "ui_language": "hindi",
            "ui_language_follows_system": false,
            "show_pace": false,
            "provider_configs": { "kimi": { "cookie_source": "off" } }
        }"#,
    )
    .expect("write");

    let mut settings = Settings::load_from_path(Some(&path));
    assert!(!settings.load_state.is_unreadable_file());
    assert_eq!(settings.ui_language, Language::English);
    assert!(!settings.ui_language_follows_system);
    assert_eq!(settings.refresh_interval_secs, 900);
    assert!(settings.enabled_providers.contains("claude"));
    assert!(settings.enabled_providers.contains("codex"));
    assert!(!settings.show_pace);
    assert_eq!(settings.cookie_source(ProviderId::Kimi), "off");

    settings.refresh_interval_secs = 1200;
    settings.save_to_path(&path).expect("save");
    let reloaded = Settings::load_from_path(Some(&path));
    assert_eq!(reloaded.ui_language, Language::English);
    assert!(!reloaded.ui_language_follows_system);
    assert_eq!(reloaded.refresh_interval_secs, 1200);
    assert_eq!(reloaded.enabled_providers, settings.enabled_providers);
    assert!(!reloaded.show_pace);
    assert_eq!(reloaded.cookie_source(ProviderId::Kimi), "off");
}

#[test]
fn test_settings_load_keeps_a_known_language_next_to_the_fallback() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("settings.json");
    std::fs::write(
        &path,
        r#"{ "ui_language": "japanese", "refresh_interval_secs": 900 }"#,
    )
    .expect("write");

    let settings = Settings::load_from_path(Some(&path));
    assert_eq!(settings.ui_language, Language::Japanese);
    assert_eq!(settings.refresh_interval_secs, 900);
}

#[test]
fn test_settings_roundtrip_with_language() {
    let settings = Settings {
        ui_language: Language::Chinese,
        ..Settings::default()
    };
    let (_, loaded) = round_trip(&settings);
    assert_eq!(loaded.ui_language, Language::Chinese);
}

#[test]
fn test_settings_with_utf8_bom_parses_perprovider_tray_mode() {
    let json = "\u{feff}{\n            \"enabled_providers\": [\"claude\", \"codex\"],\n            \"refresh_interval_secs\": 300,\n            \"tray_icon_mode\": \"perprovider\"\n        }";

    let settings: Settings = serde_json::from_str(json.trim_start_matches('\u{feff}')).unwrap();

    assert_eq!(settings.tray_icon_mode, TrayIconMode::PerProvider);
}

#[test]
fn stacked_tray_mode_preserves_provider_preferences() {
    let json = r#"{
        "tray_icon_mode": "stacked",
        "stacked_tray_top_provider": "claude",
        "stacked_tray_bottom_provider": "codex"
    }"#;

    let settings: Settings = serde_json::from_str(json).unwrap();

    assert_eq!(settings.tray_icon_mode, TrayIconMode::Stacked);
    assert_eq!(
        settings.stacked_tray_top_provider.as_deref(),
        Some("claude")
    );
    assert_eq!(
        settings.stacked_tray_bottom_provider.as_deref(),
        Some("codex")
    );

    let (_, reloaded) = round_trip(&settings);
    assert_eq!(
        reloaded.stacked_tray_top_provider.as_deref(),
        Some("claude")
    );
    assert_eq!(
        reloaded.stacked_tray_bottom_provider.as_deref(),
        Some("codex")
    );
}

#[test]
fn test_theme_variants_serialize_to_stable_tags() {
    let table = [
        (ThemePreference::Auto, "\"auto\""),
        (ThemePreference::Light, "\"light\""),
        (ThemePreference::Dark, "\"dark\""),
    ];
    let listed: Vec<ThemePreference> = table.iter().map(|row| row.0).collect();
    assert_eq!(ThemePreference::all(), listed.as_slice());
    for (variant, quoted) in table {
        assert_eq!(serde_json::to_string(&variant).unwrap(), quoted);
        assert_eq!(
            serde_json::from_str::<ThemePreference>(quoted).unwrap(),
            variant
        );
    }
}

#[test]
fn test_settings_missing_theme_defaults_to_auto() {
    // Legacy settings JSON without the theme field should still parse.
    let legacy_json = r#"{
            "enabled_providers": ["claude", "codex"],
            "refresh_interval_secs": 300,
            "ui_language": "english"
        }"#;

    let settings: Settings = serde_json::from_str(legacy_json).unwrap();
    assert_eq!(settings.theme, ThemePreference::Auto);
}

#[test]
fn test_settings_roundtrip_with_theme() {
    let settings = Settings {
        theme: ThemePreference::Dark,
        ..Settings::default()
    };
    let (_, loaded) = round_trip(&settings);
    assert_eq!(loaded.theme, ThemePreference::Dark);
}
