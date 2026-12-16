//! HTTP helpers shared by provider fetchers.

use std::sync::OnceLock;

use reqwest::Url;

use super::http_proxy::apply_app_proxy;

/// OS trusted root certificates, parsed once per process.
///
/// Reqwest's built-in native-roots support re-reads the OS certificate store
/// on every client build, which costs tens of milliseconds per provider.
/// Loading once here and reusing the parsed certs keeps client construction
/// cheap; roots added to the OS store later are seen after a restart.
fn native_root_certificates() -> &'static [reqwest::Certificate] {
    static CERTS: OnceLock<Vec<reqwest::Certificate>> = OnceLock::new();
    CERTS
        .get_or_init(|| {
            let result = rustls_native_certs::load_native_certs();
            if !result.errors.is_empty() {
                tracing::warn!(
                    error_count = result.errors.len(),
                    "errors while loading native root certificates"
                );
            }
            let loaded = result.certs.len();
            let certs = usable_roots(result.certs.iter().map(|cert| cert.as_ref()));
            let skipped = loaded - certs.len();
            if skipped > 0 {
                tracing::warn!(skipped, "skipped unusable native root certificates");
            }
            certs
        })
        .as_slice()
}

/// The subset of DER certificates reqwest can install as TLS roots.
///
/// `Certificate::from_der` does not validate the bytes under rustls, and
/// `ClientBuilder::build` propagates `RootCertStore::add` failures, so one
/// unusable OS root would break every credentialed client build. Probing
/// each cert with a built-in-roots-free build drops the bad ones instead.
fn usable_roots<T: AsRef<[u8]>>(ders: impl IntoIterator<Item = T>) -> Vec<reqwest::Certificate> {
    ders.into_iter()
        .filter_map(|der| {
            let cert = reqwest::Certificate::from_der(der.as_ref()).ok()?;
            let usable = reqwest::Client::builder()
                .tls_built_in_root_certs(false)
                .add_root_certificate(cert.clone())
                .build()
                .is_ok();
            usable.then_some(cert)
        })
        .collect()
}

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
    let mut builder = reqwest::Client::builder()
        .tls_built_in_native_certs(false)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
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
    for cert in native_root_certificates() {
        builder = builder.add_root_certificate(cert.clone());
    }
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

    #[test]
    fn native_root_certificates_load_once_and_builder_builds() {
        let first = native_root_certificates();
        let second = native_root_certificates();
        assert_eq!(first.as_ptr(), second.as_ptr());
        assert!(credentialed_http_client_builder().build().is_ok());
    }

    #[test]
    fn usable_roots_drops_certificates_reqwest_rejects() {
        let garbage: &[u8] = b"this is not a certificate";
        assert!(usable_roots([garbage]).is_empty());
        let native = rustls_native_certs::load_native_certs();
        let native_ders: Vec<&[u8]> = native.certs.iter().map(|cert| cert.as_ref()).collect();
        let expected_usable = usable_roots(native_ders.iter().copied()).len();
        let mut ders = vec![garbage];
        ders.extend(native_ders);
        let roots = usable_roots(ders);
        assert_eq!(roots.len(), expected_usable);
        let mut builder = reqwest::Client::builder().tls_built_in_native_certs(false);
        for cert in &roots {
            builder = builder.add_root_certificate(cert.clone());
        }
        assert!(builder.build().is_ok());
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
