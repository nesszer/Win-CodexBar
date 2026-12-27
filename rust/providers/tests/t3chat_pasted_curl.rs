//! What a T3 Chat refresh does with a pasted cURL that has no usable cookie:
//! stop at the pasted text, or go on to the browser login.

use codexbar_base::browser::choice;
use codexbar_base::core::{FetchContext, ProviderError, ProviderId, TokenAccount};
use codexbar_base::settings::{ApiKeys, ManualCookies, Settings};
use codexbar_providers::providers::{build_fetch_context, instantiate_provider};

const CURL_WITHOUT_COOKIES: &str = "curl 'https://t3.chat/api?x=1' -H 'accept: x'";

/// The error of one refresh. No browser matches the choice, so NoCookies means
/// the browser login was tried. The runtime has no I/O, so a cookie that is
/// wrongly accepted can't be sent.
fn refresh_error(ctx: &FetchContext) -> ProviderError {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let provider = instantiate_provider(ProviderId::T3Chat);
    runtime
        .block_on(choice::scoped(
            "no-such-browser".to_string(),
            provider.fetch_usage(ctx),
        ))
        .expect_err("a refresh without cookies can't succeed")
}

fn context(cookie_source: &str, saved: Option<&str>, account: Option<&str>) -> FetchContext {
    let mut settings = Settings::default();
    settings.set_cookie_source(ProviderId::T3Chat, cookie_source);
    let mut cookies = ManualCookies::default();
    if let Some(saved) = saved {
        cookies.set(ProviderId::T3Chat.cli_name(), saved);
    }
    let account = account.map(|token| TokenAccount::new("work", token));
    build_fetch_context(
        ProviderId::T3Chat,
        &settings,
        &cookies,
        &ApiKeys::default(),
        account.as_ref(),
    )
}

fn assert_stops_at_the_pasted_curl(ctx: &FetchContext, case: &str) {
    let error = refresh_error(ctx);
    let text = error.to_string();
    assert!(text.contains("cURL has no cookies"), "{case}: {error:?}");
    assert!(!text.contains("a=b"), "the error shows a cookie: {case}");
}

#[test]
fn automatic_goes_on_to_the_browser_login() {
    for curl in [
        CURL_WITHOUT_COOKIES,
        "curl 'https://t3.chat/api' -b cookies.txt",
    ] {
        let error = refresh_error(&context("auto", Some(curl), None));
        assert!(
            matches!(error, ProviderError::NoCookies),
            "{curl}: {error:?}"
        );
    }
}

#[test]
fn manual_and_unknown_sources_stop_at_the_pasted_curl() {
    for source in ["manual", "something-else"] {
        let ctx = context(source, Some(CURL_WITHOUT_COOKIES), None);
        assert_stops_at_the_pasted_curl(&ctx, source);
    }
    let ctx = context("manual", Some("curl\thttps://t3.chat/api"), None);
    assert_stops_at_the_pasted_curl(&ctx, "tab after curl");
    let ctx = FetchContext {
        manual_cookie_header: Some(CURL_WITHOUT_COOKIES.to_string()),
        ..FetchContext::default()
    };
    assert_stops_at_the_pasted_curl(&ctx, "no source");
}

#[test]
fn a_saved_account_never_uses_the_browser_login() {
    for source in ["manual", "auto", "browser"] {
        let ctx = context(source, None, Some(CURL_WITHOUT_COOKIES));
        assert_stops_at_the_pasted_curl(&ctx, source);

        let error = refresh_error(&context(source, None, Some("not a cookie")));
        assert!(
            matches!(error, ProviderError::AuthRequired),
            "{source}: {error:?}"
        );
    }
}

#[test]
fn cookies_outside_the_first_commands_options_are_not_used() {
    for rest in [
        r#" --data-raw "text -H 'Cookie: a=b'""#,
        " -b # -b 'c=d'",
        " \\\n# -b 'c=d'\n -b 'a=b'",
        "; curl 'https://t3.chat/api' -H 'Cookie: a=b'",
        " | curl 'https://t3.chat/api' -H 'Cookie: a=b'",
        " -b 'a=b",
        " -b cookies.txt",
    ] {
        let curl = format!("curl 'https://t3.chat/api'{rest}");
        assert_stops_at_the_pasted_curl(&context("manual", Some(&curl), None), &curl);
    }
}

#[test]
fn the_value_of_another_option_is_not_read_as_an_option() {
    for option in ["--data-raw", "-d", "-X", "-A", "-o", "-c", "-u"] {
        for value in ["-b 'a=b'", "'-ba=b'", "--cookie=a=b", "'-HCookie: a=b'"] {
            let curl = format!("curl 'https://t3.chat/api' {option} {value}");
            assert_stops_at_the_pasted_curl(&context("manual", Some(&curl), None), &curl);
        }
    }
}
