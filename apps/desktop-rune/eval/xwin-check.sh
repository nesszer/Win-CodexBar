#!/usr/bin/env bash
# Windows-target cargo check of the Rune spike from a Mac (cargo-xwin, Rust 1.99.1), no VM.
# Usage: eval/xwin-check.sh [check|clippy|build] [cargo args, e.g. --release]
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
sysroot="$(rustup run 1.99.1 rustc --print sysroot)"
export PATH="$(ls -d "$sysroot"/lib/rustlib/*/bin | head -n 1):$PATH"
export CARGO_TARGET_DIR="${RUNE_XWIN_TARGET_DIR:-$PWD/target/xwin}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-6}"
sub="${1:-check}"; shift || true
exec nice -n 10 cargo +1.99.1 xwin "$sub" --target x86_64-pc-windows-msvc "$@"
