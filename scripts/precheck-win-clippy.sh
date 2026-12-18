#!/usr/bin/env bash
# Windows-target clippy for the codexbar crate, run from a Mac (piece 13b).
# Uses cargo-xwin and the CI-pinned Rust so lints match CircleCI's clippy node.
# Measured 2026-12-18 on an Intel iMac Pro: cold 226 s, warm after a provider
# edit 49 s, cache about 4.7 GB. The Tauri crate stays CI-only: its
# tauri-winres build step needs llvm-rc, which this setup does not provide.
# Setup once: cargo install cargo-xwin
#             rustup toolchain install <pinned> --component clippy llvm-tools
#             rustup target add x86_64-pc-windows-msvc --toolchain <pinned>
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
pinned="$(tr -d '[:space:]' < scripts/circleci-pinned-rust.txt)"

if ! command -v cargo-xwin >/dev/null 2>&1; then
  echo "precheck-win-clippy: cargo-xwin missing; run: cargo install cargo-xwin" >&2
  exit 1
fi
sysroot="$(rustup run "$pinned" rustc --print sysroot 2>/dev/null)" || {
  echo "precheck-win-clippy: Rust $pinned missing; run: rustup toolchain install $pinned --component clippy llvm-tools" >&2
  exit 1
}
llvm_bin="$(ls -d "$sysroot"/lib/rustlib/*/bin 2>/dev/null | head -n 1 || true)"
if [ -z "$llvm_bin" ] || [ ! -x "$llvm_bin/llvm-ar" ]; then
  echo "precheck-win-clippy: llvm-tools missing; run: rustup component add llvm-tools --toolchain $pinned" >&2
  exit 1
fi

export PATH="$llvm_bin:$PATH"
export CARGO_TARGET_DIR="${WCB_XWIN_TARGET_DIR:-$HOME/Library/Caches/wcb-xwin-target}"
exec cargo "+$pinned" xwin clippy --target x86_64-pc-windows-msvc -p codexbar-base -p codexbar-provider-kit -p codexbar-providers -p codexbar-providers-antigravity -p codexbar-providers-claude -p codexbar-providers-g01 -p codexbar-providers-g02 -p codexbar-providers-g03 -p codexbar-providers-g04 -p codexbar-providers-g05 -p codexbar-providers-g06 -p codexbar-providers-g07 -p codexbar --all-targets -- -D warnings
