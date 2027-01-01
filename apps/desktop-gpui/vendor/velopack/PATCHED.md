# Patched velopack 1.2.161

Upstream velopack 1.2.161 requires `zip = "8.6"`, which pulls in `zip` versions with open security advisories. The dependency alerts require `zip >= 9.0.5`, and there is no newer stable velopack release yet.

This copy keeps version 1.2.161 and raises the `zip` requirement to `9.10` (resolves to 9.10.1, MSRV 1.89, supported by our Rust toolchain). The crate's `tests/` directory and `Cargo.lock` are omitted.

Every change is marked "CodexBar patch":
- `Cargo.toml`: `[dependencies.zip]` version bumped from `8.6` to `9.10` (keeping `features = ["deflate"]` and `default-features = false`).
- `Cargo.toml`: removed the `[[test]]` blocks for the omitted `tests/` directory.
- `Cargo.toml`: added an empty `[workspace]` table so `cargo test --manifest-path` can build and test the vendored crate on its own.
- `src/bundle.rs`: `ZipFile::name()` now returns `Result<Cow<str>, ZipError>` in zip 9, so `find_zip_file`, `get_file_names` and `extract_stubs_to_dir` handle the result.

Remove `apps/desktop-gpui/vendor/velopack` and the root `Cargo.toml` `[patch.crates-io]` line for `velopack` once a stable velopack release requires `zip >= 9.0.5` (or later).
