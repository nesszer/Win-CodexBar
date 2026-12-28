use crate::core::{FetchContext, ProviderId, SourceMode};
use crate::providers::{instantiate_provider, manual_cookie_fails_closed};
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
    let cookies_off = settings.cookie_source(provider) == "off";
    if !(cookies_off || settings.cookie_source(provider) == "manual")
        || !matches!(ctx.source_mode, SourceMode::Auto | SourceMode::Web)
        || ctx.manual_cookie_header.is_some()
        || ctx.manual_cookie_missing
        || ctx.token_account_isolated
    {
        return;
    }
    ctx.manual_cookie_header = (!cookies_off).then(load_cookies).and_then(|cookies| {
        cookies
            .get(provider.cli_name())
            .filter(|cookie| !cookie.trim().is_empty())
            .map(str::to_owned)
    });
    // The User-Agent saved with manual cookies goes only with that saved cookie.
    if ctx.manual_cookie_header.is_some() {
        ctx.manual_user_agent = Some(settings.manual_user_agent(provider))
            .filter(|agent| !agent.is_empty())
            .map(str::to_owned);
    } else {
        let provider = instantiate_provider(provider);
        ctx.manual_cookie_missing = (cookies_off && provider.cookies_off_keeps_key_lane())
            || manual_cookie_fails_closed(provider.as_ref(), "manual", None, ctx.source_mode);
    }
}

/// The web timeout a CLI command uses: `--web-timeout 0` means the default
/// 60 seconds, any other value passes through unchanged.
pub(crate) fn effective_web_timeout(secs: u64) -> u64 {
    if secs == 0 { 60 } else { secs }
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
            manual_cookie_replaces_account: false,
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
