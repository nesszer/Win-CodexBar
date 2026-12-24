use super::*;

/// Build a `FetchContext` for a provider using persisted cookies/keys and its
/// active token account. The resolution itself lives in
/// `codexbar::providers::build_fetch_context`, shared with `codexbar serve`.
pub(crate) fn build_fetch_context(
    id: ProviderId,
    settings: &Settings,
    cookies: &ManualCookies,
    api_keys: &ApiKeys,
    token_accounts: &HashMap<ProviderId, ProviderAccountData>,
) -> FetchContext {
    let active_account = token_accounts
        .get(&id)
        .and_then(|data| data.active_account());
    codexbar::providers::build_fetch_context(id, settings, cookies, api_keys, active_account)
}

#[cfg(test)]
pub(crate) use codexbar::providers::provider_cookie_domain;

#[cfg(test)]
pub(crate) fn provider_fetch_timeout(id: ProviderId, ctx: &FetchContext) -> std::time::Duration {
    codexbar::providers::instantiate_provider(id).effective_fetch_timeout(ctx)
}
