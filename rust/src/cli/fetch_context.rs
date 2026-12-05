use crate::core::{FetchContext, ProviderId, SourceMode, instantiate_provider};
use crate::settings::{ApiKeys, ManualCookies, Settings};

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
/// account's key, so no fallback reads a browser.
pub(crate) fn populate_saved_cookie(
    provider: ProviderId,
    settings: &Settings,
    load_cookies: impl FnOnce() -> ManualCookies,
    ctx: &mut FetchContext,
) {
    let cookie_source = settings.cookie_source(provider);
    if cookie_source == "off" {
        apply_cookie_source_off(provider, settings, ctx);
        return;
    }
    if cookie_source != "manual"
        || !matches!(ctx.source_mode, SourceMode::Auto | SourceMode::Web)
        || ctx.manual_cookie_header.is_some()
        || ctx.manual_cookie_missing
        || ctx.token_account_isolated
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
        ctx.manual_cookie_missing = crate::core::manual_cookie_fails_closed(
            instantiate_provider(provider).as_ref(),
            cookie_source,
            None,
            ctx.source_mode,
        );
    }
}

/// Cookie source off, mapped by the app's own `build_fetch_context`, which
/// reads no saved or browser cookie under off: its missing-cookie gate, and
/// for Auto and Web its source mode, keep every provider away from browser
/// cookies. An explicit OAuth or Cli source stays as typed. A token account
/// whose key or cookie reached the context keeps the CLI's routing, gated.
pub(crate) fn apply_cookie_source_off(
    provider: ProviderId,
    settings: &Settings,
    ctx: &mut FetchContext,
) {
    if settings.cookie_source(provider) != "off" {
        return;
    }
    if ctx.token_account_kind.is_some()
        && (ctx.api_key.is_some() || ctx.manual_cookie_header.is_some())
    {
        ctx.manual_cookie_missing |= ctx.manual_cookie_header.is_none();
        return;
    }
    let mut app_settings = settings.clone();
    app_settings.set_usage_source(provider, super::diagnose::source_mode_name(ctx.source_mode));
    let mut api_keys = ApiKeys::default();
    if let Some(key) = ctx.api_key.as_deref() {
        api_keys.set(provider.cli_name(), key, None);
    }
    let app = crate::core::build_fetch_context(
        provider,
        &app_settings,
        &ManualCookies::default(),
        &api_keys,
        None,
    );
    if matches!(ctx.source_mode, SourceMode::Auto | SourceMode::Web) {
        ctx.source_mode = app.source_mode;
    }
    ctx.manual_cookie_header = None;
    ctx.manual_user_agent = None;
    ctx.manual_cookie_missing = app.manual_cookie_missing;
    ctx.browser_cookie_import = app.browser_cookie_import;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::kimi::KimiRegion;

    fn fetch_context(api_region: Option<&str>) -> FetchContext {
        FetchContext {
            source_mode: crate::core::SourceMode::Auto,
            include_credits: true,
            web_timeout: 60,
            verbose: false,
            manual_cookie_header: None,
            manual_cookie_missing: false,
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
