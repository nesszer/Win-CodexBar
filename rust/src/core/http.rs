//! HTTP helpers shared by provider fetchers.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Url;

use super::http_proxy::apply_app_proxy;

/// How long loaded OS roots are reused before the store is read again.
const NATIVE_ROOTS_TTL: Duration = Duration::from_secs(10 * 60);

/// OS trusted root certificates, reloaded at most every `NATIVE_ROOTS_TTL`.
///
/// Reqwest's built-in native-roots support re-reads the OS certificate store
/// on every client build, which costs tens of milliseconds per provider.
/// Reusing the parsed certs keeps client construction cheap. Roots added to or
/// removed from the OS store reach newly built clients within the TTL.
fn native_root_certificates() -> Arc<Vec<reqwest::Certificate>> {
    static CACHE: Mutex<Option<(Instant, Arc<Vec<reqwest::Certificate>>)>> = Mutex::new(None);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cached_roots(
        &mut cache,
        Instant::now(),
        NATIVE_ROOTS_TTL,
        load_native_roots,
    )
}

/// Returns the cached roots while younger than `ttl`, else reloads them.
///
/// `load` returns `None` when the OS store read failed and gave no usable
/// roots. Then the previous roots stay in use and keep their old timestamp, so
/// the next build retries the read. A clean read is stored even when empty, so
/// removed roots stop being trusted.
fn cached_roots(
    cache: &mut Option<(Instant, Arc<Vec<reqwest::Certificate>>)>,
    now: Instant,
    ttl: Duration,
    load: impl FnOnce() -> Option<Vec<reqwest::Certificate>>,
) -> Arc<Vec<reqwest::Certificate>> {
    if let Some((loaded_at, certs)) = cache.as_ref()
        && now.saturating_duration_since(*loaded_at) < ttl
    {
        return Arc::clone(certs);
    }
    match load() {
        Some(certs) => {
            let certs = Arc::new(certs);
            *cache = Some((now, Arc::clone(&certs)));
            certs
        }
        None => cache
            .as_ref()
            .map(|(_, certs)| Arc::clone(certs))
            .unwrap_or_default(),
    }
}

/// Reads the OS store. `None` when the read reported errors and no
/// certificate was usable.
fn load_native_roots() -> Option<Vec<reqwest::Certificate>> {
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
    if certs.is_empty() && !result.errors.is_empty() {
        return None;
    }
    Some(certs)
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
    for cert in native_root_certificates().iter() {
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
    fn native_root_certificates_builder_builds() {
        assert!(credentialed_http_client_builder().build().is_ok());
    }

    #[test]
    fn cached_roots_reuse_within_ttl_and_reload_after() {
        let ttl = Duration::from_secs(600);
        let start = Instant::now();
        let mut cache = None;
        let mut loads = 0;
        let mut load = || {
            loads += 1;
            Some(Vec::new())
        };
        let first = cached_roots(&mut cache, start, ttl, &mut load);
        let within = cached_roots(
            &mut cache,
            start + ttl - Duration::from_secs(1),
            ttl,
            &mut load,
        );
        assert!(Arc::ptr_eq(&first, &within));
        let after = cached_roots(&mut cache, start + ttl, ttl, &mut load);
        assert!(!Arc::ptr_eq(&first, &after));
        assert_eq!(loads, 2);
    }

    #[test]
    fn failed_reload_keeps_previous_roots_and_retries() {
        let ttl = Duration::from_secs(600);
        let start = Instant::now();
        let mut cache = None;
        let first = cached_roots(&mut cache, start, ttl, || Some(Vec::new()));
        let expired = start + ttl;
        let failed = cached_roots(&mut cache, expired, ttl, || None);
        assert!(Arc::ptr_eq(&first, &failed));
        let mut retried = false;
        let next = cached_roots(&mut cache, expired, ttl, || {
            retried = true;
            Some(Vec::new())
        });
        assert!(retried, "a failed reload must not refresh the timestamp");
        assert!(!Arc::ptr_eq(&first, &next));
    }

    #[test]
    fn failed_first_load_is_not_cached() {
        let ttl = Duration::from_secs(600);
        let now = Instant::now();
        let mut cache = None;
        assert!(cached_roots(&mut cache, now, ttl, || None).is_empty());
        assert!(cache.is_none());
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
