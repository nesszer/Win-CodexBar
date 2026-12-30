use super::{
    CatalogFetch, ModelIdMatch, ModelsDevCache, ModelsDevCatalog, ModelsDevPricingTarget,
    counting_fetch, fetch_catalog_from, pricing_snapshot_at, refresh_exact_pricing_targets_with,
    refresh_unknown_models_at, save_catalog_json_for_tests,
};
use std::collections::HashSet;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::tempdir;

fn now() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(2_000_000_000)
}

/// A plausible catalog (OpenAI and Anthropic are priceable) plus one
/// OpenAI model under `fixture_key` priced at `fixture_input` per million.
fn catalog(fixture_key: &str, fixture_input: f64) -> String {
    format!(
        r#"{{
            "openai": {{"models": {{
                "gpt-base": {{"id": "gpt-base", "cost": {{"input": 1, "output": 2}}}},
                "{fixture_key}": {{"id": "{fixture_key}", "cost": {{"input": {fixture_input}, "output": 8}}}}
            }}}},
            "anthropic": {{"models": {{
                "claude-base": {{"id": "claude-base", "cost": {{"input": 3, "output": 15}}}}
            }}}}
        }}"#
    )
}

fn fixture_input_rate(root: &Path, model_id: &str) -> Option<f64> {
    pricing_snapshot_at(now(), Some(root))
        .lookup_exact("openai", model_id)
        .map(|pricing| pricing.input_cost_per_token)
}

fn targets(model_id: &str) -> Vec<ModelsDevPricingTarget> {
    vec![ModelsDevPricingTarget {
        provider_id: "openai".to_string(),
        model_id: model_id.to_string(),
    }]
}

fn downloaded_fetch(
    json: &str,
    entity_tag: Option<&str>,
    seen: Arc<Mutex<Vec<Option<String>>>>,
) -> impl FnOnce(Option<String>) -> std::future::Ready<Option<CatalogFetch>> + Clone + Send + 'static
{
    let json = json.to_string();
    let entity_tag = entity_tag.map(str::to_string);
    move |known_tag| {
        seen.lock().unwrap().push(known_tag);
        let catalog = ModelsDevCatalog::decode(&json).expect("fixture catalog decodes");
        std::future::ready(Some(CatalogFetch::Downloaded {
            catalog,
            entity_tag: entity_tag.clone(),
        }))
    }
}

fn unchanged_fetch(
    seen: Arc<Mutex<Vec<Option<String>>>>,
) -> impl FnOnce(Option<String>) -> std::future::Ready<Option<CatalogFetch>> + Clone + Send + 'static
{
    move |known_tag| {
        seen.lock().unwrap().push(known_tag);
        std::future::ready(Some(CatalogFetch::Unchanged))
    }
}

#[tokio::test]
async fn exact_miss_outside_the_attempt_window_refreshes_once() {
    let root = tempdir().unwrap();
    let before = now() - Duration::from_secs(901);
    assert!(save_catalog_json_for_tests(
        &catalog("gpt-other", 1.0),
        before,
        root.path()
    ));
    let calls = Arc::new(AtomicUsize::new(0));
    let response = Some(catalog("gpt-fixture", 2.0));

    let fetch = counting_fetch(response.clone(), Arc::clone(&calls));
    refresh_exact_pricing_targets_with(&targets("gpt-fixture"), now(), Some(root.path()), fetch)
        .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(2e-6));
    // The replaced catalog keeps the earlier priceable model.
    assert_eq!(fixture_input_rate(root.path(), "gpt-other"), Some(1e-6));

    let fetch = counting_fetch(response, Arc::clone(&calls));
    refresh_exact_pricing_targets_with(&targets("gpt-fixture"), now(), Some(root.path()), fetch)
        .await;
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_catalog_fetched_within_fifteen_minutes_is_not_refetched() {
    let root = tempdir().unwrap();
    let recent = now() - Duration::from_secs(60);
    assert!(save_catalog_json_for_tests(
        &catalog("gpt-other", 1.0),
        recent,
        root.path()
    ));
    let calls = Arc::new(AtomicUsize::new(0));

    let fetch = counting_fetch(Some(catalog("gpt-fixture", 2.0)), Arc::clone(&calls));
    refresh_exact_pricing_targets_with(&targets("gpt-fixture"), now(), Some(root.path()), fetch)
        .await;

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), None);
}

#[tokio::test]
async fn a_dated_alias_satisfies_only_a_fuzzy_refresh() {
    let root = tempdir().unwrap();
    let before = now() - Duration::from_secs(901);
    let cached = catalog("gpt-fixture-20260101", 1.0);
    let calls = Arc::new(AtomicUsize::new(0));
    let models = HashSet::from(["gpt-fixture".to_string()]);

    assert!(save_catalog_json_for_tests(&cached, before, root.path()));
    let fetch = counting_fetch(Some(catalog("gpt-fixture", 2.0)), Arc::clone(&calls));
    assert!(
        refresh_unknown_models_at(
            "openai",
            &models,
            ModelIdMatch::Fuzzy,
            now(),
            Some(root.path()),
            fetch,
        )
        .await
    );
    assert_eq!(calls.load(Ordering::SeqCst), 0);

    let fetch = counting_fetch(Some(catalog("gpt-fixture", 2.0)), Arc::clone(&calls));
    assert!(
        refresh_unknown_models_at(
            "openai",
            &models,
            ModelIdMatch::Exact,
            now(),
            Some(root.path()),
            fetch,
        )
        .await
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(2e-6));
}

#[tokio::test]
async fn a_stale_catalog_is_replaced_before_exact_lookups() {
    let root = tempdir().unwrap();
    let stale = now() - Duration::from_secs(90_000);
    assert!(save_catalog_json_for_tests(
        &catalog("gpt-fixture", 1.0),
        stale,
        root.path()
    ));
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), None);
    let calls = Arc::new(AtomicUsize::new(0));

    let fetch = counting_fetch(Some(catalog("gpt-fixture", 2.0)), Arc::clone(&calls));
    refresh_exact_pricing_targets_with(&targets("gpt-fixture"), now(), Some(root.path()), fetch)
        .await;

    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(2e-6));
}

#[tokio::test]
async fn failed_or_implausible_refreshes_keep_the_previous_cache() {
    for response in [None, Some(r#"{"openai": {"models": {}}}"#.to_string())] {
        let root = tempdir().unwrap();
        let stale = now() - Duration::from_secs(90_000);
        assert!(save_catalog_json_for_tests(
            &catalog("gpt-other", 1.0),
            stale,
            root.path()
        ));
        let cache_path = ModelsDevCache::cache_path(Some(root.path()));
        let before = std::fs::read(&cache_path).unwrap();
        let calls = Arc::new(AtomicUsize::new(0));

        let fetch = counting_fetch(response.clone(), Arc::clone(&calls));
        refresh_exact_pricing_targets_with(
            &targets("gpt-fixture"),
            now(),
            Some(root.path()),
            fetch,
        )
        .await;

        assert_eq!(calls.load(Ordering::SeqCst), 1, "{response:?}");
        assert_eq!(std::fs::read(&cache_path).unwrap(), before, "{response:?}");
    }
}

#[tokio::test]
async fn no_targets_never_fetch() {
    let root = tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let fetch = counting_fetch(Some(catalog("gpt-fixture", 2.0)), Arc::clone(&calls));

    refresh_exact_pricing_targets_with(&[], now(), Some(root.path()), fetch).await;

    assert_eq!(calls.load(Ordering::SeqCst), 0);
    assert!(!ModelsDevCache::cache_path(Some(root.path())).exists());
}

#[tokio::test]
async fn a_304_keeps_the_catalog_and_resets_its_age() {
    let root = tempdir().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));

    refresh_exact_pricing_targets_with(
        &targets("gpt-fixture"),
        now(),
        Some(root.path()),
        downloaded_fetch(
            &catalog("gpt-fixture", 2.0),
            Some("\"first\""),
            Arc::clone(&seen),
        ),
    )
    .await;
    assert_eq!(seen.lock().unwrap().as_slice(), &[None]);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(2e-6));

    let later = now() + Duration::from_secs(25 * 60 * 60);
    assert!(ModelsDevCache::load(later, Some(root.path())).is_stale);
    refresh_exact_pricing_targets_with(
        &targets("gpt-fixture"),
        later,
        Some(root.path()),
        unchanged_fetch(Arc::clone(&seen)),
    )
    .await;

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[1].as_deref(), Some("\"first\""));
    drop(seen);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(2e-6));
    assert!(!ModelsDevCache::load(later, Some(root.path())).is_stale);
}

#[tokio::test]
async fn a_200_replaces_the_catalog_and_the_next_fetch_sends_the_new_tag() {
    let root = tempdir().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));

    refresh_exact_pricing_targets_with(
        &targets("gpt-fixture"),
        now(),
        Some(root.path()),
        downloaded_fetch(
            &catalog("gpt-fixture", 2.0),
            Some("\"first\""),
            Arc::clone(&seen),
        ),
    )
    .await;
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(2e-6));

    let second = now() + Duration::from_secs(25 * 60 * 60);
    refresh_exact_pricing_targets_with(
        &targets("gpt-fixture"),
        second,
        Some(root.path()),
        downloaded_fetch(
            &catalog("gpt-fixture", 3.0),
            Some("\"second\""),
            Arc::clone(&seen),
        ),
    )
    .await;
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(3e-6));

    let third = second + Duration::from_secs(25 * 60 * 60);
    refresh_exact_pricing_targets_with(
        &targets("gpt-fixture"),
        third,
        Some(root.path()),
        unchanged_fetch(Arc::clone(&seen)),
    )
    .await;

    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert_eq!(seen[1].as_deref(), Some("\"first\""));
    assert_eq!(seen[2].as_deref(), Some("\"second\""));
    drop(seen);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(3e-6));
    assert!(!ModelsDevCache::load(third, Some(root.path())).is_stale);
}

#[tokio::test]
async fn an_old_cache_without_entity_tag_still_loads_and_fetches_unconditionally() {
    let root = tempdir().unwrap();
    let stale = now() - Duration::from_secs(90_000);
    let fetched_ms = stale.duration_since(UNIX_EPOCH).unwrap().as_millis();
    let cache_path = ModelsDevCache::cache_path(Some(root.path()));
    std::fs::create_dir_all(cache_path.parent().unwrap()).unwrap();
    std::fs::write(
        &cache_path,
        format!(
            r#"{{"version":1,"fetched_at_unix_ms":{fetched_ms},"catalog":{{"providers":{{"openai":{{"id":"openai","models":{{"gpt-fixture":{{"id":"gpt-fixture","cost":{{"input":1.0,"output":2.0}}}}}}}},"anthropic":{{"id":"anthropic","models":{{"claude-base":{{"id":"claude-base","cost":{{"input":3.0,"output":15.0}}}}}}}}}}}}}}"#
        ),
    )
    .unwrap();

    let load = ModelsDevCache::load(now(), Some(root.path()));
    assert!(load.is_stale);
    assert_eq!(load.artifact.as_ref().unwrap().entity_tag, None);

    let seen = Arc::new(Mutex::new(Vec::new()));
    refresh_exact_pricing_targets_with(
        &targets("gpt-fixture"),
        now(),
        Some(root.path()),
        unchanged_fetch(Arc::clone(&seen)),
    )
    .await;

    let seen = seen.lock().unwrap();
    assert_eq!(seen.as_slice(), &[None]);
    drop(seen);
    assert_eq!(fixture_input_rate(root.path(), "gpt-fixture"), Some(1e-6));
}

#[tokio::test]
async fn fetch_catalog_from_sends_if_none_match_and_reads_the_response_etag() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = listener.local_addr().unwrap();
    let body = catalog("gpt-fixture", 2.0);
    let requests = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&requests);
    let server = std::thread::spawn(move || {
        let replies = [
            "HTTP/1.1 304 Not Modified\r\nETag: \"known\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string(),
            format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nETag: \"fresh\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            ),
        ];
        for reply in replies {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut buffer = [0u8; 1024];
            loop {
                let read = stream.read(&mut buffer).unwrap();
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
                if request.windows(4).any(|window| window == b"\r\n\r\n") {
                    break;
                }
            }
            recorded
                .lock()
                .unwrap()
                .push(String::from_utf8_lossy(&request).into_owned());
            stream.write_all(reply.as_bytes()).unwrap();
            stream.flush().unwrap();
        }
    });

    let url = format!("http://{address}/api.json");
    let not_modified = fetch_catalog_from(&url, Some("\"known\"".to_string())).await;
    assert!(
        matches!(not_modified, Some(CatalogFetch::Unchanged)),
        "304 with a known tag is Unchanged"
    );

    let downloaded = fetch_catalog_from(&url, Some("\"known\"".to_string())).await;
    let Some(CatalogFetch::Downloaded {
        catalog,
        entity_tag,
    }) = downloaded
    else {
        panic!("200 should download a catalog");
    };
    assert_eq!(entity_tag.as_deref(), Some("\"fresh\""));
    assert_eq!(
        catalog
            .lookup_exact("openai", "gpt-fixture")
            .map(|pricing| pricing.input_cost_per_token),
        Some(2e-6)
    );

    server.join().unwrap();
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests.iter() {
        let lower = request.to_ascii_lowercase();
        assert!(
            lower.contains("if-none-match: \"known\""),
            "request headers: {request}"
        );
    }
}
