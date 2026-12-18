#!/usr/bin/env bash
# Windows-target cargo check of the Rune spike from a Mac (cargo-xwin, Rust 1.99.1), no VM.
# Usage: eval/xwin-check.sh [check|clippy|build] ; run from apps/desktop-rune.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
sysroot="$(rustup run 1.99.1 rustc --print sysroot)"
export PATH="$(ls -d "$sysroot"/lib/rustlib/*/bin | head -n 1):$PATH"
export CARGO_TARGET_DIR="${RUNE_XWIN_TARGET_DIR:-$PWD/target/xwin}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
exec nice -n 10 cargo +1.99.1 xwin "${1:-check}" --target x86_64-pc-windows-msvc
