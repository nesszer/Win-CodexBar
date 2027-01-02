//! Shared `FetchContext` resolution for one provider and an optional token
//! account. The desktop refresh path passes the active account; `codexbar
//! serve --all-accounts` passes each configured account in turn.

use crate::core::{
    FetchContext, ManualEmptyCookiePolicy, Provider, ProviderId, SourceMode, TokenAccount,
    TokenAccountOverride, TokenAccountRoute,
};
use crate::providers::instantiate_provider;
use crate::settings::{ApiKeys, ManualCookies, Settings};

/// Build a `FetchContext` for a provider using persisted cookies/keys and
/// the given token account, if any.
pub fn build_fetch_context(
    id: ProviderId,
    settings: &Settings,
    cookies: &ManualCookies,
    api_keys: &ApiKeys,
    token_account: Option<&TokenAccount>,
) -> FetchContext {
    let provider = instantiate_provider(id);
    let cookie_source = settings.cookie_source(id);
    let stored_cookie = cookies.get(id.cli_name()).map(|s| s.to_string());
    let stored_api_key = api_keys.get(id.cli_name()).map(|s| s.to_string());
    let token_override = token_account
        .cloned()
        .map(|account| TokenAccountOverride::from_account(id, account));
    let active_token_cookie = token_override
        .as_ref()
        .and_then(|override_data| override_data.cookie_header.clone());
    let defer_provider_browser_cookie_lookup = provider.owns_browser_cookie_resolution()
        && active_token_cookie.is_none()
        && stored_cookie.is_none();
    let active_token_env = token_override
        .as_ref()
        .and_then(|override_data| override_data.env_override.as_ref());
    let active_token_api_key = active_token_env.and_then(|env| env.values().next().cloned());
    let usage_source = SourceMode::parse(settings.usage_source(id)).unwrap_or_default();
    let token_account_kind = token_override.as_ref().map(|account| account.kind);
    // Selected token-account key overrides a stored provider apiKey (upstream #2271 / #1183).
    let api_key = active_token_api_key.clone().or(stored_api_key);
    let has_kimi_code_api_key =
        id == ProviderId::Kimi && api_key.as_deref().is_some_and(|key| !key.trim().is_empty());

    // Providers whose cookies only enrich an API result keep the configured
    // usage source. Off and the default manual-without-cookie state never read
    // a browser; only Automatic imports one (`browser_cookie_import`).
    let cookies_only_enrich_usage = provider.cookies_only_enrich_usage();
    let automatic_cookie_source = matches!(cookie_source, "auto" | "browser" | "web");
    let browser_cookie_import = cookies_only_enrich_usage && automatic_cookie_source;
    // #433: an explicitly selected, non-empty Claude manual cookie is
    // authoritative. Do not let an active OAuth token account silently
    // replace it; this keeps tray refresh behavior aligned with diagnose,
    // whose Claude Auto path tries the supplied Web cookie before OAuth.
    // A selected cookie account is itself a manual choice, so it keeps its own cookie.
    let manual_cookie_wins = cookie_source == "manual"
        && active_token_cookie.is_none()
        && provider.manual_cookie_precedes_token_account()
        && stored_cookie
            .as_deref()
            .is_some_and(|cookie| !cookie.trim().is_empty());
    let (mut source_mode, mut cookie_header, fails_closed_without_cookie) = if id
        .cookie_domain()
        .is_none()
    {
        // The #725 wallet rule (#725 keeps Auto for wallet providers) folds into
        // the account-source decision; other no-cookie providers still honor
        // cookie_source below (the account-source pack's fix for the #619 merge).
        // A wallet provider keeps its saved usage source even with a selected
        // token account: rewriting it to OAuth would skip the wallet read
        // (#725 / upstream base-source resolver).
        let keeps_auto =
            usage_source == SourceMode::Auto && provider.token_account_preserves_auto_source();
        if active_token_env.is_some() && keeps_auto {
            (usage_source, None, false)
        } else if active_token_env.is_some()
            && provider.web_is_opt_in()
            && usage_source != SourceMode::Web
        {
            // Opt-in web providers keep their default credential lane
            // unless the usage source is explicitly Web.
            (usage_source, None, false)
        } else if manual_cookie_wins {
            (SourceMode::Web, stored_cookie.clone(), false)
        } else if active_token_env.is_some() {
            (SourceMode::OAuth, None, false)
        } else {
            (usage_source, None, false)
        }
    } else if cookies_only_enrich_usage {
        let cookie_header = (cookie_source == "manual")
            .then(|| active_token_cookie.clone().or(stored_cookie))
            .flatten();
        (usage_source, cookie_header, false)
    } else {
        match cookie_source {
            _ if manual_cookie_wins => (SourceMode::Web, stored_cookie.clone(), false),
            _ if active_token_env.is_some() => (SourceMode::OAuth, None, false),
            // A provider whose API-key lane wins in Auto (MiMo) keeps Auto
            // when a key is stored, and its API source always, so neither
            // reads a browser or becomes Web because of a cookie.
            _ if provider.api_key_lane_precedes_cookies()
                && (usage_source == SourceMode::OAuth
                    || (usage_source == SourceMode::Auto
                        && api_key.as_deref().is_some_and(|key| !key.trim().is_empty()))) =>
            {
                (usage_source, None, false)
            }
            // Providers that pick their own API-key or cookie lane (Command
            // Code) keep Auto and API for every cookie source, so a configured
            // key is used without touching a browser. `off` marks the cookie
            // lane unavailable; `manual`/`auto` pass a stored header through.
            // A saved session is active only under `manual` (upstream #4774):
            // in Auto it routes to Web ahead of a configured key, while the
            // API source keeps it passive.
            _ if provider.owns_credential_lane_routing()
                && matches!(usage_source, SourceMode::Auto | SourceMode::OAuth) =>
            {
                let cookie_off = cookie_source == "off";
                let saved_session = (cookie_source == "manual")
                    .then(|| active_token_cookie.clone())
                    .flatten();
                let source_mode = if saved_session.is_some() && usage_source == SourceMode::Auto {
                    SourceMode::Web
                } else {
                    usage_source
                };
                let cookie_header = if cookie_off {
                    None
                } else {
                    saved_session.or(stored_cookie)
                };
                (source_mode, cookie_header, cookie_off)
            }
            // Opt-in web providers keep their default credential lane
            // unless the usage source is explicitly Web; a stored or
            // browser cookie must not turn Auto into Web.
            _ if provider.web_is_opt_in() && usage_source != SourceMode::Web => {
                (usage_source, None, false)
            }
            // Off with an explicit Web source fails closed on Web instead of
            // mapping to Cli, when Cli is a different account's credential lane.
            "off"
                if usage_source == SourceMode::Web
                    && provider.explicit_web_survives_cookie_off() =>
            {
                (SourceMode::Web, None, true)
            }
            // Charm Hyper: the cookie source only picks the session, and
            // the usage source keeps routing. Off and an empty Manual
            // source never import a browser session, while Auto keeps its
            // API-key fallback.
            "off" | "manual" if provider.cookie_source_scopes_session_only() => {
                let cookie_header = if cookie_source == "manual" {
                    active_token_cookie.clone().or(stored_cookie)
                } else {
                    None
                };
                let source_mode = if provider.available_sources().contains(&usage_source) {
                    usage_source
                } else {
                    SourceMode::Auto
                };
                let cookie_missing = cookie_header.is_none();
                (source_mode, cookie_header, cookie_missing)
            }
            "off" if usage_source != SourceMode::Web && provider.cookies_off_keeps_key_lane() => {
                (usage_source, None, true)
            }
            "off" if provider_uses_oauth_without_cookies(id, usage_source) => {
                (SourceMode::OAuth, None, false)
            }
            // OpenCode Go discovers browser sessions inside the provider; the
            // missing-cookie flag tells it that Off forbids that discovery.
            // Auto can still use the API key or the CLI login.
            "off" if id == ProviderId::OpenCodeGo => {
                let source_mode = if usage_source == SourceMode::Auto {
                    SourceMode::Auto
                } else {
                    SourceMode::Cli
                };
                (source_mode, None, true)
            }
            "off" if has_kimi_code_api_key && usage_source == SourceMode::Auto => {
                (SourceMode::Auto, None, false)
            }
            // Cursor's Cli source still runs its browser-session loop, so Off
            // carries the missing-cookie gate that forbids any browser read.
            "off" if id == ProviderId::Cursor => (SourceMode::Cli, None, true),
            // Cookie-off must never scrape browser cookies (Droid/Factory). Map to
            // Cli (API-only in the provider) so Auto does not fall through to web.
            "off" => (SourceMode::Cli, None, false),
            "manual" => {
                let cookie_header = active_token_cookie.clone().or(stored_cookie);
                let fails_closed_without_cookie = manual_cookie_fails_closed(
                    provider.as_ref(),
                    cookie_source,
                    cookie_header.as_deref(),
                    usage_source,
                );
                let keeps_auto_without_cookie = manual_cookie_keeps_auto(
                    provider.as_ref(),
                    cookie_source,
                    cookie_header.as_deref(),
                    usage_source,
                );
                let source_mode = if has_kimi_code_api_key && usage_source == SourceMode::Auto {
                    SourceMode::Auto
                } else if let Some(mode) = grok_source_mode_for_manual_cookie(id, usage_source) {
                    // Grok Switch writes ~/.grok/auth.json. Leftover grok.com
                    // cookies must not force Web, or Weekly/notifications keep
                    // showing the previous browser account.
                    mode
                } else if provider.manual_cookie_keeps_usage_source()
                    && provider.available_sources().contains(&usage_source)
                {
                    usage_source
                } else if keeps_auto_without_cookie {
                    SourceMode::Auto
                } else if cookie_header.is_some() {
                    SourceMode::Web
                } else if fails_closed_without_cookie {
                    // The provider owns this policy; Web with no header means
                    // it fails closed instead of importing a browser account
                    // the user did not select.
                    SourceMode::Web
                } else if provider_uses_oauth_without_cookies(id, usage_source) {
                    SourceMode::OAuth
                } else {
                    SourceMode::Cli
                };
                (
                    source_mode,
                    cookie_header,
                    fails_closed_without_cookie || keeps_auto_without_cookie,
                )
            }
            // `browser` is accepted as a legacy alias from older settings.
            "auto" | "browser" | "web" => {
                // Claude resolves its cached cookie and browser fallback inside
                // the provider; other providers retain the shell fallback.
                // A credential-lane provider's saved session is active only
                // under `manual`, so Web must not pick it up here either.
                let saved_session = active_token_cookie
                    .clone()
                    .filter(|_| !provider.owns_credential_lane_routing());
                let cookie_header = saved_session.or(stored_cookie).or_else(|| {
                    (!defer_provider_browser_cookie_lookup)
                        .then(|| browser_cookie_header(id, settings))
                        .flatten()
                });
                (usage_source, cookie_header, false)
            }
            _ => (usage_source, stored_cookie, false),
        }
    };

    // Cookie-web providers (Cursor, OpenCode, …) reject SourceMode::Cli. The shell
    // historically mapped "manual + no cookie" to Cli, which surfaces as
    // "Source mode 'Cli' not supported". Remap to Web and try browser cookies
    // unless the user explicitly disabled cookies ("off"). Providers whose
    // cookie source only scopes the session (Charm Hyper) or only enriches an
    // API result (Muse browser team quota) own this contract in the provider,
    // so the shell must not remap their source mode.
    if source_mode == SourceMode::Cli
        && cookie_source != "off"
        && !provider.supports_cli()
        && !provider.cookie_source_scopes_session_only()
        && !cookies_only_enrich_usage
    {
        // Providers that own browser cookie resolution try each browser's
        // session themselves; a pre-resolved first-browser header would pin
        // them to that browser.
        if !defer_provider_browser_cookie_lookup
            && cookie_header
                .as_deref()
                .map(str::trim)
                .is_none_or(|s| s.is_empty())
        {
            cookie_header = browser_cookie_header(id, settings);
        }
        source_mode = SourceMode::Web;
    }

    // The inverse case: some providers never fetch over the web and reject
    // SourceMode::Web outright (Codex since the 0.54 port only does OAuth/PAT/CLI).
    // The default cookie source is "manual", so a pasted chatgpt.com cookie flipped
    // Codex into Web and every refresh failed with
    // "Source mode 'Web' not supported for this provider". Fall back to the
    // configured usage source (or Auto) instead of handing the provider a mode it
    // advertises as unsupported.
    let available_sources = provider.available_sources();
    if source_mode == SourceMode::Web && !available_sources.contains(&SourceMode::Web) {
        source_mode = if available_sources.contains(&usage_source) {
            usage_source
        } else {
            SourceMode::Auto
        };
    }

    let workspace_id = settings.workspace_id(id).trim().to_string();
    let organization_id = settings.organization_id(id).trim().to_string();
    let manual_user_agent = Some(settings.manual_user_agent(id))
        .filter(|agent| cookie_source == "manual" && !agent.is_empty())
        .map(str::to_owned);
    let api_region = settings.api_region(id).trim().to_string();
    // Every gateway-style provider (Wayfinder, Bifrost, Aixy) stores its base
    // URL here; providers without one report an empty string.
    let gateway_url = Some(settings.gateway_url(id))
        .filter(|url| !url.is_empty())
        .map(str::to_owned);
    // Local-first Auto providers (OpenCode Go) flip to web-first when a
    // token account or manual cookie source scopes the session to web creds.
    // Manual is also the default cookie source, so for a provider that keeps
    // its usage source an empty one scopes nothing.
    let has_cookie = cookie_header
        .as_deref()
        .is_some_and(|header| !header.trim().is_empty());
    let auto_prefer_web = token_override.is_some()
        || (cookie_source == "manual"
            && (has_cookie || !provider.manual_cookie_keeps_usage_source()));

    // These upstream account types are explicit identity selections. Keep the
    // provider's saved region/source settings intact, but project the selected
    // credential into the route required by that account.
    let (cookie_header, api_key) =
        match (id.token_account_route(), token_account_kind, usage_source) {
            (TokenAccountRoute::WebCookie, Some(_), _) => (active_token_cookie.clone(), None),
            (TokenAccountRoute::OAuthApiKey, Some(_), _) => (None, active_token_api_key.clone()),
            (
                TokenAccountRoute::LocalFirst,
                Some(crate::core::TokenAccountKind::ApiKey),
                SourceMode::Auto,
            ) => (None, active_token_api_key.clone()),
            (TokenAccountRoute::LocalFirst, Some(crate::core::TokenAccountKind::ApiKey), _) => {
                (cookie_header, api_key)
            }
            (
                TokenAccountRoute::LocalFirst,
                Some(crate::core::TokenAccountKind::Cookie),
                SourceMode::Auto,
            ) => (active_token_cookie.clone(), api_key),
            _ => (cookie_header, api_key),
        };
    let source_mode = token_override
        .as_ref()
        .and_then(|account| account.effective_source_mode(usage_source))
        .unwrap_or(source_mode);
    let token_account_isolated = token_override.is_some()
        && matches!(
            id,
            ProviderId::Kimi | ProviderId::Doubao | ProviderId::OpenCodeGo
        );

    FetchContext {
        source_mode,
        manual_cookie_header: cookie_header,
        manual_cookie_missing: fails_closed_without_cookie,
        automatic_cookie_source,
        api_key,
        token_account_kind,
        token_account_isolated,
        workspace_id: (!workspace_id.is_empty()).then_some(workspace_id),
        organization_id: (!organization_id.is_empty()).then_some(organization_id),
        manual_user_agent,
        seat_credit_entitlement: settings.seat_credit_entitlement(id),
        api_region: (!api_region.is_empty()).then_some(api_region),
        gateway_url,
        auto_prefer_web: auto_prefer_web
            && !(id == ProviderId::OpenCodeGo
                && token_account_kind == Some(crate::core::TokenAccountKind::ApiKey)),
        browser_cookie_import,
        optional_details_enabled: settings.optional_details_enabled(id),
        live_usage_enabled: settings.live_usage_enabled(id),
        ..FetchContext::default()
    }
}

/// Whether an unreadable account store must stop a fetch: the provider could
/// answer with a key that belongs to another account than the one selected
/// there. An explicit Automatic cookie source leaves saved cookie accounts
/// inactive, so no account can be selected then.
pub fn unreadable_accounts_fail_closed(id: ProviderId, settings: &Settings) -> bool {
    instantiate_provider(id).cookies_off_keeps_key_lane()
        && !settings.cookie_source_is_explicitly_automatic(id)
        && !settings.prefer_manual_cookie(id)
}

/// Close every lane of a fetch whose selected account is unknown: neither a
/// browser, a saved cookie nor a key may stand in for it.
pub fn close_unknown_account_lanes(ctx: &mut FetchContext) {
    ctx.key_lane_allowed = false;
    ctx.api_key = None;
    ctx.manual_cookie_header = None;
    ctx.manual_cookie_missing = true;
    ctx.automatic_cookie_source = false;
    ctx.token_account_isolated = true;
}

/// Decide the key lane of a context built from the saved settings and the
/// selected account: allowed when the account store was read or cannot select
/// an account, otherwise every lane is closed.
pub fn admit_key_lane(
    id: ProviderId,
    settings: &Settings,
    accounts_readable: bool,
    ctx: &mut FetchContext,
) {
    if accounts_readable || !unreadable_accounts_fail_closed(id, settings) {
        ctx.key_lane_allowed = true;
    } else {
        close_unknown_account_lanes(ctx);
    }
}

/// Whether a Manual cookie source without a usable cookie fails closed
/// instead of reading browser cookies: the provider's policy says so, and its
/// web lane is not an opt-in that `source_mode` leaves unselected. Every
/// fetch-context builder (app, `diagnose`, `usage`, `hooks`) uses this rule.
pub fn manual_cookie_fails_closed(
    provider: &dyn Provider,
    cookie_source: &str,
    cookie_header: Option<&str>,
    source_mode: SourceMode,
) -> bool {
    cookie_source == "manual"
        && cookie_header.is_none_or(|header| header.trim().is_empty())
        && provider.manual_empty_cookie_policy() == ManualEmptyCookiePolicy::FailClosedWeb
        && !(provider.web_is_opt_in() && source_mode != SourceMode::Web)
}

/// Whether a Manual cookie source without a usable cookie keeps Auto but reads
/// no browser (`ManualEmptyCookiePolicy::KeepAuto`). The app, `usage`, `hooks`,
/// `guard`, `diagnose` and `serve` use this rule.
pub fn manual_cookie_keeps_auto(
    provider: &dyn Provider,
    cookie_source: &str,
    cookie_header: Option<&str>,
    source_mode: SourceMode,
) -> bool {
    cookie_source == "manual"
        && source_mode == SourceMode::Auto
        && cookie_header.is_none_or(|header| header.trim().is_empty())
        && provider.manual_empty_cookie_policy() == ManualEmptyCookiePolicy::KeepAuto
}

/// Whether the per-provider browser picker applies to `id` under `settings`:
/// a fetch would read a browser. An empty Manual source can (see
/// `build_fetch_context`); one with a saved cookie, which
/// `manual_cookie_saved` reports, never does.
pub fn browser_choice_applies(
    id: ProviderId,
    settings: &Settings,
    manual_cookie_saved: impl FnOnce() -> bool,
) -> bool {
    if !id.imports_browser_cookies() {
        return false;
    }
    let usage = SourceMode::parse(settings.usage_source(id)).unwrap_or_default();
    let provider = instantiate_provider(id);
    if provider.web_is_opt_in() && usage != SourceMode::Web {
        return false;
    }
    match settings.cookie_source(id) {
        "auto" | "browser" | "web" => true,
        "manual" => {
            provider.manual_empty_cookie_policy() != ManualEmptyCookiePolicy::FailClosedWeb
                && !provider.cookie_source_scopes_session_only()
                && !provider.cookies_only_enrich_usage()
                && !provider_uses_oauth_without_cookies(id, usage)
                && !manual_cookie_saved()
        }
        _ => false,
    }
}

/// `browser_choice_applies`'s `manual_cookie_saved` for the saved cookies.
pub fn manual_cookie_saved(id: ProviderId) -> bool {
    ManualCookies::load()
        .get(id.cli_name())
        .is_some_and(|cookie| !cookie.trim().is_empty())
}

/// Whether a selected token account's saved session is inactive for `id` under
/// the current settings. A provider that owns its credential lane (Command
/// Code) uses the saved session only under the `manual` cookie source with a
/// non-API usage source. Elsewhere every account resolves to the same ambient
/// credential, so per-account listings must not fetch those rows.
pub fn token_account_session_is_passive(id: ProviderId, settings: &Settings) -> bool {
    if !instantiate_provider(id).owns_credential_lane_routing() {
        return false;
    }
    let usage_source = SourceMode::parse(settings.usage_source(id)).unwrap_or_default();
    !(settings.cookie_source(id) == "manual" && usage_source != SourceMode::OAuth)
}

/// Unscoped first-browser cookie read shared by both call sites above.
/// Gemini never reaches this path: it owns browser cookie resolution
/// (`owns_browser_cookie_resolution`), so `defer_provider_browser_cookie_lookup`
/// suppresses this lookup and its web source reads cookies through
/// `CookieRequestScope` inside the provider instead.
fn browser_cookie_header(id: ProviderId, settings: &Settings) -> Option<String> {
    #[cfg(test)]
    if let Some(header) = test_browser_cookie::current() {
        return Some(header);
    }
    provider_cookie_domain(id, settings).and_then(|domain| {
        crate::browser::choice::sync_scoped(settings.browser_id(id).to_string(), || {
            crate::browser::cookies::get_cookie_header(domain)
                .ok()
                .filter(|h| !h.is_empty())
        })
    })
}

fn provider_uses_oauth_without_cookies(id: ProviderId, usage_source: SourceMode) -> bool {
    match id {
        ProviderId::Claude => usage_source != SourceMode::Cli,
        ProviderId::Grok => matches!(usage_source, SourceMode::Auto | SourceMode::OAuth),
        _ => false,
    }
}

/// Keep Grok Auto/OAuth/Cli on the switched login instead of rewriting a
/// leftover manual cookie as Web. Auto remains Auto even when its manual
/// cookie is empty; the provider uses that context to skip browser refresh.
fn grok_source_mode_for_manual_cookie(
    id: ProviderId,
    usage_source: SourceMode,
) -> Option<SourceMode> {
    if id != ProviderId::Grok {
        return None;
    }
    match usage_source {
        SourceMode::Cli => Some(SourceMode::Cli),
        SourceMode::Auto => Some(SourceMode::Auto),
        SourceMode::OAuth => Some(SourceMode::OAuth),
        _ => None,
    }
}

pub fn provider_cookie_domain(id: ProviderId, settings: &Settings) -> Option<&'static str> {
    id.region_cookie_domain(Some(settings.api_region(id)))
        .or_else(|| id.cookie_domain())
}

/// Test-only stand-in for the browser cookie store, so tests can make the
/// shell's up-front browser lookup return a known (for example stale) header.
#[cfg(test)]
pub(crate) mod test_browser_cookie {
    use std::cell::RefCell;

    thread_local! {
        static HEADER: RefCell<Option<String>> = const { RefCell::new(None) };
    }

    pub(super) fn current() -> Option<String> {
        HEADER.with(|header| header.borrow().clone())
    }

    /// Serves `header` as this thread's browser session until dropped.
    pub(crate) struct Guard;

    pub(crate) fn set(header: &str) -> Guard {
        HEADER.with(|slot| *slot.borrow_mut() = Some(header.to_string()));
        Guard
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            HEADER.with(|slot| *slot.borrow_mut() = None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picker_applies(id: ProviderId, settings: &Settings) -> bool {
        browser_choice_applies(id, settings, || false)
    }

    #[test]
    fn empty_manual_source_offers_the_browser_it_falls_back_to() {
        let _browser = test_browser_cookie::set("session=browser");
        for id in [ProviderId::Perplexity, ProviderId::Alibaba] {
            // Never chosen and explicitly saved Manual fetch the same way.
            let mut saved = Settings::default();
            saved.set_cookie_source(id, "manual");
            for settings in [Settings::default(), saved] {
                let ctx = build_fetch_context(
                    id,
                    &settings,
                    &ManualCookies::default(),
                    &ApiKeys::default(),
                    None,
                );
                assert!(!ctx.manual_cookie_missing, "{id:?}");
                assert_eq!(ctx.source_mode, SourceMode::Web, "{id:?}");
                assert!(browser_choice_applies(id, &settings, || false), "{id:?}");
                assert!(!browser_choice_applies(id, &settings, || true), "{id:?}");
            }
        }
    }

    #[test]
    fn browser_choice_applies_for_automatic_and_opt_in_web_providers() {
        let settings = Settings::default();
        assert!(picker_applies(ProviderId::Perplexity, &settings));

        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Perplexity, "auto");
        assert!(picker_applies(ProviderId::Perplexity, &settings));

        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Gemini, "web");
        settings.set_cookie_source(ProviderId::Gemini, "auto");
        assert!(picker_applies(ProviderId::Gemini, &settings));

        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Zed, "web");
        settings.set_cookie_source(ProviderId::Zed, "auto");
        assert!(picker_applies(ProviderId::Zed, &settings));

        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Manus, "auto");
        assert!(picker_applies(ProviderId::Manus, &settings));

        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Venice, "web");
        assert!(picker_applies(ProviderId::Venice, &settings));
    }

    #[test]
    fn browser_choice_applies_rejects_manual_off_and_non_importing_providers() {
        let mut settings = Settings::default();
        settings.set_cookie_source(ProviderId::Perplexity, "off");
        assert!(!picker_applies(ProviderId::Perplexity, &settings));

        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Gemini, "web");
        assert!(!picker_applies(ProviderId::Gemini, &settings));

        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Gemini, "auto");
        settings.set_cookie_source(ProviderId::Gemini, "auto");
        assert!(!picker_applies(ProviderId::Gemini, &settings));

        let settings = Settings::default();
        assert!(!picker_applies(ProviderId::Manus, &settings));
        assert!(!picker_applies(ProviderId::Venice, &settings));
        assert!(!picker_applies(ProviderId::Claude, &settings));

        for id in [
            ProviderId::Codex,
            ProviderId::Antigravity,
            ProviderId::Kiro,
            ProviderId::Augment,
            ProviderId::KimiK2,
            ProviderId::Lumo,
        ] {
            let mut settings = Settings::default();
            settings.set_cookie_source(id, "auto");
            assert!(!picker_applies(id, &settings), "{id:?}");
        }
    }

    #[test]
    fn claude_auto_without_a_pasted_cookie_stays_auto_and_reads_no_browser() {
        use SourceMode::{Auto, Cli, OAuth, Web};
        // (cookie source, pasted cookie, usage source, fetched source, no browser)
        let cases = [
            ("manual", None, "auto", Auto, true),
            ("manual", Some("  "), "auto", Auto, true),
            ("manual", None, "oauth", OAuth, false),
            ("manual", None, "web", OAuth, false),
            ("manual", None, "cli", Cli, false),
            ("manual", Some("sessionKey=pasted"), "auto", Web, false),
            ("off", None, "auto", OAuth, false),
            ("auto", None, "auto", Auto, false),
        ];
        for (cookie_source, pasted, usage_source, expected, no_browser) in cases {
            let mut settings = Settings::default();
            settings.set_cookie_source(ProviderId::Claude, cookie_source);
            settings.set_usage_source(ProviderId::Claude, usage_source);
            let mut cookies = ManualCookies::default();
            if let Some(pasted) = pasted {
                cookies.set("claude", pasted);
            }
            let keys = ApiKeys::default();
            let ctx = build_fetch_context(ProviderId::Claude, &settings, &cookies, &keys, None);
            let case = format!("{cookie_source} {pasted:?} {usage_source}");
            assert_eq!(ctx.source_mode, expected, "{case}");
            assert_eq!(ctx.manual_cookie_header.as_deref(), pasted, "{case}");
            assert_eq!(ctx.manual_cookie_missing, no_browser, "{case}");
        }
    }

    #[test]
    fn the_context_says_whether_the_cookie_source_is_automatic() {
        let id = ProviderId::T3Chat;
        let curl = "curl 'https://t3.chat/api' -H 'accept: x'";
        let mut cookies = ManualCookies::default();
        cookies.set(id.cli_name(), curl);
        for (cookie_source, automatic, header) in [
            ("manual", false, Some(curl)),
            ("off", false, None),
            ("something-else", false, Some(curl)),
            ("auto", true, Some(curl)),
            ("browser", true, Some(curl)),
            ("web", true, Some(curl)),
        ] {
            let mut settings = Settings::default();
            settings.set_cookie_source(id, cookie_source);
            let mut ctx = build_fetch_context(id, &settings, &cookies, &ApiKeys::default(), None);
            assert_eq!(ctx.automatic_cookie_source, automatic, "{cookie_source}");
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                header,
                "{cookie_source}"
            );

            close_unknown_account_lanes(&mut ctx);
            assert!(!ctx.automatic_cookie_source, "{cookie_source}");
        }
    }

    #[test]
    fn mistral_cookies_off_in_auto_uses_the_key_lane_without_a_browser() {
        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Mistral, "auto");
        settings.set_cookie_source(ProviderId::Mistral, "off");
        let ctx = build_fetch_context(
            ProviderId::Mistral,
            &settings,
            &ManualCookies::default(),
            &ApiKeys::default(),
            None,
        );
        assert_eq!(ctx.source_mode, SourceMode::Auto);
        assert!(ctx.manual_cookie_missing);
        assert!(ctx.manual_cookie_header.is_none());
    }

    #[test]
    fn the_key_lane_opens_only_after_the_accounts_are_known() {
        let id = ProviderId::Mistral;
        let build = |settings: &Settings| {
            build_fetch_context(
                id,
                settings,
                &ManualCookies::default(),
                &ApiKeys::default(),
                None,
            )
        };
        let mut settings = Settings::default();
        let mut ctx = build(&settings);
        assert!(!ctx.key_lane_allowed);
        admit_key_lane(id, &settings, true, &mut ctx);
        assert!(ctx.key_lane_allowed);

        admit_key_lane(id, &settings, false, &mut ctx);
        assert!(!ctx.key_lane_allowed);
        assert!(ctx.manual_cookie_missing && ctx.token_account_isolated);

        // Automatic ignores saved cookie accounts, so the store does not matter.
        settings.set_cookie_source(id, "auto");
        let mut ctx = build(&settings);
        admit_key_lane(id, &settings, false, &mut ctx);
        assert!(ctx.key_lane_allowed && !ctx.manual_cookie_missing);
    }

    #[test]
    fn mistral_selected_cookie_account_is_used_under_auto_and_manual() {
        let account = TokenAccount::new("Work", "ory_session_synthetic=abc");
        for cookie_source in ["auto", "manual"] {
            let mut settings = Settings::default();
            settings.set_cookie_source(ProviderId::Mistral, cookie_source);
            let ctx = build_fetch_context(
                ProviderId::Mistral,
                &settings,
                &ManualCookies::default(),
                &ApiKeys::default(),
                Some(&account),
            );
            assert_eq!(ctx.source_mode, SourceMode::Auto, "{cookie_source}");
            assert_eq!(
                ctx.manual_cookie_header.as_deref(),
                Some("ory_session_synthetic=abc"),
                "{cookie_source}"
            );
            assert!(ctx.token_account_kind.is_some());
        }
    }

    #[test]
    fn mistral_empty_manual_in_auto_keeps_browser_sessions() {
        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Mistral, "auto");
        settings.set_cookie_source(ProviderId::Mistral, "manual");
        let ctx = build_fetch_context(
            ProviderId::Mistral,
            &settings,
            &ManualCookies::default(),
            &ApiKeys::default(),
            None,
        );
        assert_eq!(ctx.source_mode, SourceMode::Auto);
        assert!(!ctx.manual_cookie_missing);
        assert!(ctx.manual_cookie_header.is_none());
    }

    #[test]
    fn mistral_api_source_stays_on_oauth_lane() {
        let mut settings = Settings::default();
        settings.set_usage_source(ProviderId::Mistral, "oauth");
        let mut cookies = ManualCookies::default();
        cookies.set(ProviderId::Mistral.cli_name(), "ory_session_synthetic=abc");
        let ctx = build_fetch_context(
            ProviderId::Mistral,
            &settings,
            &cookies,
            &ApiKeys::default(),
            None,
        );
        assert_eq!(ctx.source_mode, SourceMode::OAuth);
    }
}
