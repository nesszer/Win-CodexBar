# GPUI spike eval

The spike merges only if GPUI beats the current Tauri + WebView2 shell on this eval. The bar was written before the first measurement.

## Setup

- Same Windows 11 VM, same seed (`eval/seed.json`, a copy of the bridge fixture `usage_snapshot_full.json`).
- Tauri: release build of `main` (`pnpm run tauri:build`), launched with `CODEXBAR_PROOF_MODE=popOut` and `CODEXBAR_SEED_USAGE_JSON`.
- GPUI: `cargo +stable build --release` of this crate, launched with `CODEXBAR_SEED_USAGE_JSON`.
- `eval/eval.ps1` runs each shell 5 times: time until the process has a visible window, then after 5 s the whole process tree's private and working-set memory (Tauri includes its WebView2 children), then CPU time used over the next 10 s idle.

## Merge bar (medians)

1. Process-tree private memory at least 40% lower than Tauri.
2. Time to first window no worse than Tauri.
3. Idle CPU no worse than Tauri.
4. Parity: the GPUI panel shows everything the Tauri flyout shows for the same seed (side-by-side screenshots). The spike draws only the usage meters today, so the PR stays a draft until a full TrayPanel port passes this.

Reported, not gating: exe size, cold and incremental build time, and the cost of bumping CI's pinned Rust (GPUI 0.3.0 doesn't build on 1.98).

## Results

Pending.
