use crate::core::{FetchContext, ProviderId, SourceMode};
use crate::providers::{
    instantiate_provider, manual_cookie_fails_closed, manual_cookie_keeps_auto,
};
use crate::settings::{ManualCookies, Settings};

/// Fill a missing API region from the saved provider settings.
///
/// An explicitly supplied fetch-context value takes precedence over settings.
pub(crate) fn populate_api_region_from_settings(
    provider_id: ProviderId,
    settings: &Settings,
    ctx: &mut FetchContext,
) {
    if ctx.api_region.is_none() {
        let region = settings.api_region(provider_id);
        ctx.api_region = (!region.is_empty()).then(|| region.to_string());
    }
}

/// The saved manual cookie, under a Manual cookie source, for Auto or Web
/// fetches without another credential. With none saved, the provider's
/// fail-closed rule (shared with the app) applies, also next to a token
/// account's key, so no fallback reads a browser. Cookies off sends no saved
/// cookie and gets the same gate, keeping the requested source and key.
pub(crate) fn populate_saved_cookie(
    provider: ProviderId,
    settings: &Settings,
    load_cookies: impl FnOnce() -> ManualCookies,
    ctx: &mut FetchContext,
) {
    // A cookie the caller already supplied keeps its own immediate error, and a
    // selected token account keeps its isolated lanes.
    if ctx.manual_cookie_header.is_some() || ctx.manual_cookie_missing || ctx.token_account_isolated
    {
        return;
    }
    // A stored Off forbids every browser read for every cookie provider, under
    // any source.
    if settings.cookie_source(provider) == "off" {
        ctx.manual_cookie_missing = true;
        return;
    }
    if settings.cookie_source(provider) != "manual"
        || !matches!(ctx.source_mode, SourceMode::Auto | SourceMode::Web)
    {
        return;
    }
    ctx.manual_cookie_header = load_cookies()
        .get(provider.cli_name())
        .filter(|cookie| !cookie.trim().is_empty())
        .map(str::to_owned);
    // The User-Agent saved with manual cookies goes only with that saved cookie.
    if ctx.manual_cookie_header.is_some() {
        ctx.manual_user_agent = Some(settings.manual_user_agent(provider))
            .filter(|agent| !agent.is_empty())
            .map(str::to_owned);
    } else {
        let provider = instantiate_provider(provider);
        ctx.manual_cookie_missing =
            manual_cookie_fails_closed(provider.as_ref(), "manual", None, ctx.source_mode);
    }
}

/// Keep an Auto fetch off the browser when the cookie source is Manual and no
/// cookie is saved, for a provider that then tries its other sources (the rule
/// is shared with the app). A selected token account keeps its own sources.
pub(crate) fn skip_browser_without_saved_cookie(
    provider: ProviderId,
    settings: &Settings,
    account_selected: bool,
    load_cookies: impl FnOnce() -> ManualCookies,
    ctx: &mut FetchContext,
) {
    let keeps_auto = |cookie: Option<&str>| {
        manual_cookie_keeps_auto(
            instantiate_provider(provider).as_ref(),
            settings.cookie_source(provider),
            cookie,
            ctx.source_mode,
        )
    };
    if !account_selected
        && keeps_auto(ctx.manual_cookie_header.as_deref())
        && keeps_auto(load_cookies().get(provider.cli_name()))
    {
        ctx.manual_cookie_missing = true;
    }
}

/// The web timeout a CLI command uses: `--web-timeout 0` means the default
/// 60 seconds, any other value passes through unchanged.
pub(crate) fn effective_web_timeout(secs: u64) -> u64 {
    if secs == 0 { 60 } else { secs }
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::settings::ManualCookies;

    /// The saved cookies, with a cookie for `provider` saved right after this
    /// read. A second read would find it.
    pub(crate) fn cookies_then_save_one(provider: crate::core::ProviderId) -> ManualCookies {
        let cookies = ManualCookies::load();
        let mut later = cookies.clone();
        later.set(provider.cli_name(), "sessionKey=saved-later");
        later.save().expect("save cookies");
        cookies
    }

    /// Runs `check` in a child test process whose saved settings, cookies and
    /// token accounts are in an empty folder, never the user's own.
    pub(crate) fn with_empty_config(check: impl FnOnce()) {
        const CHILD_MARKER: &str = "CODEXBAR_EMPTY_CONFIG_TEST";
        const CHILD_DONE: &str = "empty config check done";
        if std::env::var_os(CHILD_MARKER).is_some() {
            crate::settings::apply_config_path_env().expect("config path is set");
            check();
            println!("{CHILD_DONE}");
            return;
        }
        let dir = tempfile::tempdir().expect("temp dir");
        let test_thread = std::thread::current();
        let test_name = test_thread.name().expect("test harness names this thread");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", test_name, "--nocapture"])
            .env(CHILD_MARKER, "1")
            .env(
                crate::settings::CONFIG_PATH_ENV,
                dir.path().join("settings.json"),
            )
            .output()
            .expect("spawn child test");
        assert!(
            output.status.success() && String::from_utf8_lossy(&output.stdout).contains(CHILD_DONE),
            "child test failed\nstdout:\n{}\nstderr:\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::kimi::KimiRegion;

    #[test]
    fn effective_web_timeout_zero_means_the_sixty_second_default() {
        assert_eq!(effective_web_timeout(0), 60);
        assert_eq!(effective_web_timeout(1), 1);
        assert_eq!(effective_web_timeout(45), 45);
    }

    fn fetch_context(api_region: Option<&str>) -> FetchContext {
        FetchContext {
            source_mode: crate::core::SourceMode::Auto,
            include_credits: true,
            web_timeout: 60,
            verbose: false,
            manual_cookie_header: None,
            manual_cookie_missing: false,
            automatic_cookie_source: false,
            api_key: None,
            token_account_kind: None,
            token_account_isolated: false,
            workspace_id: None,
            organization_id: None,
            manual_user_agent: None,
            seat_credit_entitlement: None,
            api_region: api_region.map(str::to_string),
            gateway_url: None,
            auto_prefer_web: false,
            browser_cookie_import: false,
            requires_optional_usage_completeness: false,
            optional_details_enabled: false,
            live_usage_enabled: false,
            key_lane_allowed: false,
        }
    }

    #[test]
    fn a_saved_t3_chat_curl_is_passed_only_under_a_manual_source() {
        let curl = "curl 'https://t3.chat/api' -H 'accept: x'";
        for (cookie_source, expected) in [("manual", Some(curl)), ("auto", None)] {
            let mut settings = Settings::default();
            settings.set_cookie_source(ProviderId::T3Chat, cookie_source);
            let mut ctx = fetch_context(None);

            populate_saved_cookie(
                ProviderId::T3Chat,
                &settings,
                || {
                    let mut cookies = ManualCookies::default();
                    cookies.set(ProviderId::T3Chat.cli_name(), curl);
                    cookies
                },
                &mut ctx,
            );

            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                expected,
                "{cookie_source}"
            );
            assert!(!ctx.automatic_cookie_source, "{cookie_source}");
        }
    }

    #[test]
    fn cookies_off_blocks_browser_reads_for_every_cookie_provider() {
        for &provider in crate::core::ProviderId::all() {
            if provider.cookie_domain().is_none() {
                continue;
            }
            let mut settings = Settings::default();
            settings.set_cookie_source(provider, "off");
            for mode in [
                SourceMode::Auto,
                SourceMode::Web,
                SourceMode::Cli,
                SourceMode::OAuth,
            ] {
                let mut ctx = fetch_context(None);
                ctx.source_mode = mode;
                let loaded = std::cell::Cell::new(false);
                populate_saved_cookie(
                    provider,
                    &settings,
                    || {
                        loaded.set(true);
                        let mut cookies = ManualCookies::default();
                        cookies.set(provider.cli_name(), "synthetic=saved");
                        cookies
                    },
                    &mut ctx,
                );
                assert_eq!(ctx.manual_cookie_header, None, "{provider:?} {mode:?}");
                assert!(ctx.manual_cookie_missing, "{provider:?} {mode:?}");
                assert!(!loaded.get(), "{provider:?} {mode:?} never loads cookies");
            }

            // A cookie the caller already supplied keeps its immediate error.
            let mut provided = fetch_context(None);
            provided.manual_cookie_header = Some("provided=fixture".to_string());
            populate_saved_cookie(provider, &settings, ManualCookies::default, &mut provided);
            assert_eq!(
                provided.manual_cookie_header.as_deref(),
                Some("provided=fixture"),
                "{provider:?}"
            );
            assert!(!provided.manual_cookie_missing, "{provider:?}");
        }
    }

    #[test]
    fn a_stored_off_lets_no_provider_fetch_read_a_browser() {
        test_support::with_empty_config(|| {
            let mut settings = Settings::default();
            let cookie_providers: Vec<_> = ProviderId::all()
                .iter()
                .copied()
                .filter(|id| id.cookie_domain().is_some())
                .collect();
            for &id in &cookie_providers {
                settings.set_cookie_source(id, "off");
            }
            settings.save().expect("save settings");

            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            for &id in &cookie_providers {
                let allowed = runtime.block_on(crate::browser::choice::scoped_for(id, async {
                    crate::browser::detection::BrowserType::all()
                        .iter()
                        .any(|browser| crate::browser::choice::allows(*browser))
                }));
                assert!(!allowed, "{id:?} reads no browser under Off");
            }

            settings.set_cookie_source(ProviderId::Abacus, "auto");
            settings.save().expect("save settings");
            let allowed = runtime.block_on(crate::browser::choice::scoped_for(
                ProviderId::Abacus,
                async {
                    crate::browser::detection::BrowserType::all()
                        .iter()
                        .any(|browser| crate::browser::choice::allows(*browser))
                },
            ));
            assert!(allowed, "Abacus reads a browser under Auto");
        });
    }

    #[test]
    fn saved_kimi_international_region_populates_fetch_context() {
        let mut settings = Settings::default();
        settings.set_api_region(ProviderId::Kimi, "international");
        let mut ctx = fetch_context(None);

        populate_api_region_from_settings(ProviderId::Kimi, &settings, &mut ctx);

        assert_eq!(ctx.api_region.as_deref(), Some("international"));
    }

    #[test]
    fn empty_or_unset_saved_region_leaves_context_region_missing() {
        for configured_region in [None, Some("")] {
            let mut settings = Settings::default();
            if let Some(region) = configured_region {
                settings.set_api_region(ProviderId::Kimi, region);
            }
            let mut ctx = fetch_context(None);

            populate_api_region_from_settings(ProviderId::Kimi, &settings, &mut ctx);

            assert_eq!(ctx.api_region, None);
        }
    }

    #[test]
    fn explicit_fetch_context_region_is_preserved() {
        let mut settings = Settings::default();
        settings.set_api_region(ProviderId::Kimi, "international");
        let mut ctx = fetch_context(Some("caller-region"));

        populate_api_region_from_settings(ProviderId::Kimi, &settings, &mut ctx);

        assert_eq!(ctx.api_region.as_deref(), Some("caller-region"));
    }

    #[test]
    fn saved_international_region_selects_kimi_ai_domains() {
        let mut settings = Settings::default();
        settings.set_api_region(ProviderId::Kimi, "international");
        let mut ctx = fetch_context(None);

        populate_api_region_from_settings(ProviderId::Kimi, &settings, &mut ctx);

        let region = KimiRegion::from_settings(ctx.api_region.as_deref());
        assert_eq!(region, KimiRegion::International);
        assert_eq!(region.code_api_base_url(), "https://api.kimi.ai");
        assert_eq!(region.web_base_url(), "https://www.kimi.ai");
        assert_eq!(region.cookie_domains(), &["www.kimi.ai", "kimi.ai"][..]);
    }
}
