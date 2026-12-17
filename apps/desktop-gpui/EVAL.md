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

## Results (2026-12-17, Windows 11 VM on an iMac Pro, 5 runs each)

| Metric (median) | Tauri (main, release) | GPUI spike | Bar | Pass |
| --- | --- | --- | --- | --- |
| Process-tree private memory | 157 MB (8 processes) | 13.2 MB (1 process) | 40% lower | yes (92% lower) |
| Working set | 454 MB | 34.8 MB | report only | |
| Time to first window handle, warm | 50 ms | 84 ms | no worse | no |
| Idle CPU per 10 s | 47 ms | 78 ms | no worse | no |
| Parity with the flyout | full TrayPanel | usage meters only | full | no |
| Exe size | 45.8 MB | 12.5 MB | report only | |
| Release build, cold | 30 m 38 s (fat LTO) | 3 m 49 s (thin LTO) | report only | |

The first launch of each was much slower (Tauri 5.8 s, GPUI 4.4 s) and is left out of the medians. The window-handle metric is not time to first paint: Tauri's handle can exist before WebView2 has drawn anything, so this metric may flatter Tauri (suspected, not checked). Idle CPU numbers are small and noisy (GPUI 62 to 109 ms, Tauri 16 to 94 ms).

Verdict: not better yet. Memory is a large win; startup and idle CPU fail the bar as written, and parity is far off. Do not merge.

Next steps that could change the verdict: measure time to first painted frame for both (DWM or a screenshot poll), find why the GPUI window idles above zero CPU, then port the full TrayPanel and rerun.
