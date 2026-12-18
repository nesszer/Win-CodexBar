# Rune spike eval

Rune (github.com/anomalyco/rune, dev rev 9abba7e) against the shipped Tauri + WebView2 app and the GPUI spike (branch spike/gpui, PR #1314). Same bar as the GPUI eval: this merges only if it beats Tauri and earns its place next to GPUI.

## Setup

- Same Windows 11 Parallels VM, seed `eval/answer-key/seed3.json` plus `spend3.json`, launched with `CODEXBAR_PROOF_MODE=popOut` (Tauri, Rune) or plain (GPUI).
- `eval/eval.ps1` (copied from the GPUI spike, unchanged): time to a window handle, time to first paint (first screen sample matching the settled frame), process-tree private and working-set memory after 5 s, CPU over the next 10 s idle.
- Tauri: the shipped `CodexBar-0.87.0-portable.exe` (SHA-256 checked against the release). GPUI: its current release exe on the VM (built 2026-12-18 20:52). Rune: `eval/xwin-check.sh build --release`, cross-compiled on the Mac with cargo-xwin and copied to the VM.

## Results (2026-12-18, medians)

| | Rune | GPUI | Tauri 0.87.0 |
| --- | --- | --- | --- |
| Runs counted | 7 | 4 | 4 |
| Window handle | 31 ms | 101 ms | 46 ms |
| First paint | 98 ms | 150 ms | 1,459 ms |
| Private memory (process tree) | 14.8 MB | 18.3 MB | 161 MB |
| Working set (process tree) | 49.5 MB | 43.6 MB | 441 MB |
| Processes | 1 | 1 | 8 |
| Idle CPU per 10 s | 0 ms | 0 ms | 63 ms |
| Exe size | 63 MB | 54 MB | 48 MB (portable) |
| Cold Mac build (debug, Windows target) | 6m41s | n/a (VM only) | n/a |
| Release build | 3 min on the Mac (xwin) | about 4 min on the VM | about 30 min (fat LTO) |

Raw rows: `eval/results-2026-12-18.txt`. Run 3 of the three-way batch lost its process in every shell (procs 0) and is left out. The first Rune batch ran with a 420x400 window and a console child (conhost), both since fixed; the table uses the rerun.

Read with care: the GPUI spike ports nearly the whole app (Settings, float bar, accounts, 37k lines), and Rune ports only the flyout and tray. Rune's memory and paint lead over GPUI is not an apples-to-apples result until both carry the same features. Both beat Tauri by about 10x on memory and first paint.

## Parity (flyout, seed3)

`eval/shots/flyout-rune-windows.png` (real Windows pixels, GDI capture) beside the Tauri key `eval/answer-key/parity-tauri-vs-gpui.png` (left half). Same sections, rows, labels, percents, reset text, bars with pace markers and footer. Gaps:

- Spacing is looser: the Rune flyout is about 12% taller than Tauri's.
- Provider tabs are letter chips (CO, CL, GE), not the brand SVGs. The footer has no icons. The email sits under the name, not right-aligned beside it.
- "1 day ago" vs the key's "4 hours ago" is the clock moving on the seed timestamps, not a bug.
- `content_height()` overestimates slightly, and the height is capped to the display, not the work area (Rune's `Display` has no work area).

## What runs

- Flyout: tab bar with selection, Usage & Spend, provider cards, bars with pace markers, scrolling body, footer actions.
- Shell: Rune `Tray` with the shared `render_bar_icon_rgba` icon and a 5-item menu, borderless always-on-top skip-taskbar flyout anchored to the tray, blur-hide, proof mode and `CODEXBAR_PROOF_WINDOW_ORIGIN`, live refresh every 5 min through the shared backend when not seeded.
- Not ported: Settings, float bar, account lanes, detail views, hotkey, notifications, light theme. Not proven on Windows: the tray click, blur-hide and live refresh (only the proof-mode flyout ran in the VM).

## Rune notes

- Headless `--snap` renders on the Mac with no display: workers iterate there with no VM.
- Rune needs Rust 1.99.1 (CI pins 1.98), the same CI bump GPUI needs.
- Default minimum window size is 420x400: set `AppSpec::min_size`.
- `AppHandle` can't resize a window, `poll` doesn't run while no window is open, and `setup` runs on headless entry points, so the tray needs a manual headless guard.
- The default Windows build is a console app: add `windows_subsystem = "windows"`.
