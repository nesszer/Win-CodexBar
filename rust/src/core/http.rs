//! HTTP helpers shared by provider fetchers.

use reqwest::Url;

use super::http_proxy::apply_app_proxy;

/// Build a client for requests that may carry cookies, OAuth tokens, API keys,
/// or other provider credentials.
///
/// Credentialed provider requests should not automatically follow redirects to
/// a different origin. Reqwest strips some sensitive headers during redirects,
/// but an explicit same-origin policy keeps the invariant local and testable.
///
/// When Settings → Advanced HTTP proxy is enabled, the global proxy is applied
/// here so provider refreshes pick it up on the next `instantiate_provider`.
pub fn credentialed_http_client_builder() -> reqwest::ClientBuilder {
    let builder =
        reqwest::Client::builder().redirect(reqwest::redirect::Policy::custom(|attempt| {
            let previous = attempt.previous();
            let Some(last_url) = previous.last() else {
                return attempt.follow();
            };

            if is_same_origin(last_url, attempt.url()) {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }));
    apply_app_proxy(builder)
}

pub(crate) fn is_same_origin(from: &Url, to: &Url) -> bool {
    from.scheme() == to.scheme()
        && from.host_str() == to.host_str()
        && from.port_or_known_default() == to.port_or_known_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(input: &str) -> Url {
        Url::parse(input).unwrap()
    }

    #[test]
    fn same_origin_redirect_allows_path_changes() {
        assert!(is_same_origin(
            &url("https://example.com/a"),
            &url("https://example.com/b?x=1"),
        ));
    }

    #[test]
    fn same_origin_redirect_rejects_host_changes() {
        assert!(!is_same_origin(
            &url("https://example.com/a"),
            &url("https://evil.example/b"),
        ));
    }

    #[test]
    fn same_origin_redirect_rejects_scheme_changes() {
        assert!(!is_same_origin(
            &url("https://example.com/a"),
            &url("http://example.com/b"),
        ));
    }

    /// Manual trust proof for #1081: GETs each URL in `CODEXBAR_TLS_PROOF_URLS`
    /// (space-separated) with the app's credentialed builder and with
    /// `reqwest::Client::new()`, and fails on any TLS or transport error. Run it
    /// against a local HTTPS server whose root sits only in the Windows store.
    #[tokio::test]
    #[ignore = "manual: needs CODEXBAR_TLS_PROOF_URLS and a test root in the Windows store"]
    async fn tls_trust_proof_against_live_urls() {
        let urls = std::env::var("CODEXBAR_TLS_PROOF_URLS")
            .expect("set CODEXBAR_TLS_PROOF_URLS to space-separated https URLs");
        let mut failures = Vec::new();
        for url in urls.split_whitespace() {
            let clients = [
                ("credentialed", credentialed_http_client_builder().build()),
                ("default", reqwest::Client::builder().build()),
            ];
            for (name, client) in clients {
                let client = client.expect("client builds");
                let result = client
                    .get(url)
                    .header("User-Agent", "codexbar-tls-proof")
                    .send()
                    .await;
                match result {
                    Ok(response) => println!("{name} {url}: HTTP {}", response.status()),
                    Err(error) => {
                        let mut chain = error.to_string();
                        let mut source = std::error::Error::source(&error);
                        while let Some(cause) = source {
                            chain.push_str(&format!(" <- {cause}"));
                            source = cause.source();
                        }
                        println!("{name} {url}: ERROR {chain}");
                        failures.push(format!("{name} {url}"));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "requests failed: {failures:?}");
    }
}
