//! Mock-server and example-binary helpers shared by tests.

use std::path::PathBuf;

#[cfg(any(test, feature = "test-support"))]
use mockito::{Matcher, Mock, ServerGuard};

/// A mock answering `method path` with `status` and `body`.
#[cfg(any(test, feature = "test-support"))]
pub async fn mock_response(
    server: &mut ServerGuard,
    method: &str,
    path: impl Into<Matcher>,
    status: usize,
    body: impl AsRef<[u8]>,
) -> Mock {
    server
        .mock(method, path)
        .with_status(status)
        .with_body(body)
        .create_async()
        .await
}

/// [`mock_response`] that expects exactly `hits` requests.
#[cfg(any(test, feature = "test-support"))]
pub async fn mock_response_expect(
    server: &mut ServerGuard,
    method: &str,
    path: impl Into<Matcher>,
    status: usize,
    body: impl AsRef<[u8]>,
    hits: usize,
) -> Mock {
    server
        .mock(method, path)
        .with_status(status)
        .with_body(body)
        .expect(hits)
        .create_async()
        .await
}

/// A mock answering `method path` with `status` and an empty body.
#[cfg(any(test, feature = "test-support"))]
pub async fn mock_status(
    server: &mut ServerGuard,
    method: &str,
    path: impl Into<Matcher>,
    status: usize,
) -> Mock {
    server
        .mock(method, path)
        .with_status(status)
        .create_async()
        .await
}

/// [`mock_status`] that expects exactly `hits` requests.
#[cfg(any(test, feature = "test-support"))]
pub async fn mock_status_expect(
    server: &mut ServerGuard,
    method: &str,
    path: impl Into<Matcher>,
    status: usize,
    hits: usize,
) -> Mock {
    server
        .mock(method, path)
        .with_status(status)
        .expect(hits)
        .create_async()
        .await
}

/// Path to a cargo example program, `examples/<name>`, for tests that run it.
///
/// `cargo test` builds examples into `target/<profile>/examples`. The test
/// binary sits in `target/<profile>/deps`, but with a separate build dir it
/// sits under `target/<profile>/build/...` instead. Walk up from the test
/// binary and return the first `examples/<name>` that exists.
pub fn fake_example(name: &str) -> PathBuf {
    let exe = std::env::current_exe().expect("test binary path");
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let mut searched = Vec::new();
    for dir in exe.ancestors().skip(1) {
        let candidate = dir.join("examples").join(&file);
        if candidate.is_file() {
            return candidate;
        }
        searched.push(candidate);
    }
    let searched: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
    panic!(
        "{file} is missing; cargo test builds the example first. Looked in: {}",
        searched.join(", ")
    );
}
