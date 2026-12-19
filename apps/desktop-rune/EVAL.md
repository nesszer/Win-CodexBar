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

Read with care: these runtime numbers are from the flyout-and-tray pilot. The full-app port below has not been measured on Windows (see the next section). Both beat Tauri by about 10x on memory and first paint.

## Full app (2026-12-19)

Rune now carries the whole app, like GPUI: the flyout, tray, every Settings pane (General, Usage & Spend, Notifications, Menu Bar, Menu, Advanced, Hooks, About, and the per-provider pages with usage, cost, pace chart, credentials, token and Codex accounts, and the usage charts) and the float bar. 130 unit tests pass.

Windows eval, `eval/run-eval-full.cmd` on the VM "Windows 11 (1)" (FC Online running and idle in the foreground, VM CPU 14-20%), seed3 plus spend3, 3 runs per row. Run 1 of each flyout row was a cold first launch after the copy (Rune 8.9 s, GPUI 6.4 s, Tauri 13.6 s to first paint) and is left out. The Settings rows ran after that, so all 3 runs count. The table shows medians. Raw rows: `eval/results-2026-12-19.txt`.

| | Rune | GPUI | Tauri 0.87.0 |
| --- | --- | --- | --- |
| Flyout first paint | 137 ms | 237 ms | 1,833 ms |
| Flyout private memory | 43.3 MB | 20.9 MB | 186 MB |
| Flyout working set | 102 MB | 77.5 MB | 508 MB |
| Settings (General) first paint | 382 ms (2 valid runs: 203, 561) | 447 ms | 1,315 ms |
| Settings private memory | 43.7 MB | 35.2 MB | 151.5 MB |
| Settings working set | 78.6 MB | 113 MB | 451 MB |
| Processes | 1 | 1 | 7-8 |
| Idle CPU per 10 s | 0 ms | 0-16 ms | 16-47 ms |
| Exe | 77.5 MiB (release) | 33.6 MiB (`release-gpui`, opt-level z) | 48 MiB (portable) |
| Source lines (no tests) | 20.8k | 38.7k | 50.6k UI + 51.8k shell |

Reading it:
- Rune paints first on both surfaces: 1.7x faster than GPUI on the flyout and 1.2x on Settings, and 3-13x faster than Tauri.
- Rune's flyout memory tripled from the pilot (14.8 to 43 MB private). Profiled cause: the shared `rust/src/locale.rs` `static_loader!` parsed all ten FTL files on first use (about 15 MB). GPUI's branch had already replaced it with per-language lazy bundles; see the re-eval below.
- The exe sizes are not like for like: GPUI builds with opt-level z, Rune with the default release profile (see the re-eval for `release-small`). Both link the C runtime statically (`+crt-static`) because the VM has no VC++ runtime.
- Rune Settings run 3 never matched its settled frame (first paint -1), which suggests the pane changed after it first settled; not investigated.
- Not covered: the float bar, tray clicks, blur-hide and live refresh. There are no Windows screenshots of the Rune Settings window yet; it was checked only through the paint timing above and the Mac `--snap` renders.

### Re-eval: same locale loader, size profile (2026-12-19)

The GPUI branch's per-language locale loader (commits `edacc3242`, `cef15f6b8`, cherry-picked) now runs on both branches, so the shared crate no longer differs. Rune was rebuilt twice: `release` (opt-level 3, thin LTO) and `release-small` (opt-level z, fat LTO, one codegen unit, as GPUI's `release-gpui`). `eval/run-eval-small.cmd` on the same VM in the same state (FC Online idle in the foreground, CPU 14%), with GPUI rerun as the same-session control. Flyout medians leave out run 1 (cold after the copy: Rune 9.6 s and 5.0 s, GPUI 0.56 s); Settings medians use all 3 runs. Raw rows: `eval/results-2026-12-19-small.txt`.

| | Rune release | Rune release-small | GPUI |
| --- | --- | --- | --- |
| Flyout first paint | 113 ms | 139 ms | 191 ms |
| Flyout private memory | 28.6 MB | 28.6 MB | 20.9 MB |
| Flyout working set | 84 MB | 73 MB | 80 MB |
| Settings first paint | 469 ms | 172 ms | 1,125 ms (821-3,111) |
| Settings private memory | 28.8 MB | 28.3 MB | 35.2 MB |
| Settings working set | 101 MB | 71 MB | 114 MB |
| Exe | 77.5 MiB | 47 MiB | 33.6 MiB |

- The locale fix cut Rune's private memory by about 15 MB on both surfaces (43 to 28.6 MB), as the profile predicted.
- With the same shared crate, GPUI still uses about 8 MB less on the flyout, and Rune uses about 7 MB less on Settings (Rune keeps one process and one renderer for every window; GPUI's Settings window adds more).
- `release-small` cuts the exe by 39% (77.5 to 47 MiB) and the working set by 10-30 MB, at no measured paint cost; GPUI's exe stays 13 MiB smaller.
- Settings paint varies a lot between sessions on this shared VM (GPUI: 447 ms earlier today, 821-3,111 ms here), so compare paints only within one table.

Full-app gaps (from the worker reports):

- Shell: no global hotkey, no OS notifications, tray "Check for updates" disabled, flyout tabs are letter chips, float bar has no provider icons.
- Settings frame: sidebar not restyled to Tauri's; no file dialog for export.
- Providers: connection and quota warnings missing; Claude, Claude swap and Grok accounts not ported; no folder chooser or Copilot device login; some validation messages lack locale keys; the disabled Save button looks enabled.
- Advanced: proxy URL, user and password fields and the HTTP server section left out.
- Usage & Spend: no session turn list or tool activity; activity mode is not saved.
- About: no tagline or app icon.

## Parity (flyout, seed3)

`eval/shots/flyout-rune-windows.png` (real Windows pixels, GDI capture) beside the Tauri key `eval/answer-key/parity-tauri-vs-gpui.png` (left half). Same sections, rows, labels, percents, reset text, bars with pace markers and footer. Gaps:

- Spacing is looser: the Rune flyout is about 12% taller than Tauri's.
- Provider tabs are letter chips (CO, CL, GE), not the brand SVGs. The footer has no icons. The email sits under the name, not right-aligned beside it.
- "1 day ago" vs the key's "4 hours ago" is the clock moving on the seed timestamps, not a bug.
- `content_height()` overestimates slightly, and the height is capped to the display, not the work area (Rune's `Display` has no work area).

## What runs

- Flyout: tab bar with selection, Usage & Spend, provider cards, bars with pace markers, scrolling body, footer actions.
- Shell: Rune `Tray` with the shared `render_bar_icon_rgba` icon and a 5-item menu, borderless always-on-top skip-taskbar flyout anchored to the tray, blur-hide, proof mode and `CODEXBAR_PROOF_WINDOW_ORIGIN`, live refresh every 5 min through the shared backend when not seeded.
- Since 2026-12-19: Settings (every pane) and the float bar; see Full app.
- Not ported: hotkey, notifications, light theme. Not proven on Windows: the tray click, blur-hide, live refresh, Settings and the float bar (only the pilot's proof-mode flyout ran in the VM).

## Rune notes

- Headless `--snap` renders on the Mac with no display: workers iterate there with no VM.
- Rune needs Rust 1.99.1 (CI pins 1.98), the same CI bump GPUI needs.
- Default minimum window size is 420x400: set `AppSpec::min_size`.
- `AppHandle` can't resize a window, `poll` doesn't run while no window is open, and `setup` runs on headless entry points, so the tray needs a manual headless guard.
- The default Windows build is a console app: add `windows_subsystem = "windows"`.
- rune-kit's BarChart and LineChart need its `chart` feature (on since 2026-12-19).
- Work that takes seconds (the local spend scan) must run off the UI thread and post back with `AppHandle::update`; on the UI thread it froze Settings for minutes.

## Windows UI checks (2026-12-20, VM, background only)

Exes: Rune release-small at 6478d5120, GPUI at 7887cee99, Tauri 0.87.0 portable. Tray clicks are posted to each app's tray message window (no real input). Settings and float bar are launched in proof mode with seed3/spend3; tray runs are in live mode, so the blur-hide stays on. Captures: PrintWindow. Contact sheets: `eval/shots/settings-sheet.jpg` (Rune, GPUI, Tauri per row) and `eval/shots/tray-sheet.jpg`.

| Check | Rune | GPUI | Tauri |
| --- | --- | --- | --- |
| Tray click opens the flyout (topmost, tool window) | PASS | PASS | not run |
| Flyout hides when focus moves away | PASS | Not proven: no background method could take focus from it | not run |
| Second click reopens, third closes | PASS | PASS | not run |
| Float bar topmost | PASS (after fix 6478d5120) | PASS | not covered: 0.87 has no float-bar proof mode |
| Float bar hidden from the taskbar (tool window) | FAIL: tool=False | PASS | not covered |
| Settings: all 9 panes open with content | PASS | PASS | PASS |
| Settings follows the system theme (VM is light) | FAIL: draws dark | PASS | PASS |
| Settings matches the Tauri layout | Partial: no search box or sidebar provider icons; no token heatmap on Usage & Spend; no usage bars on the Providers pane; no logo on About | Close match | (reference) |
| Live flyout with no signed-in providers | Shows "CO CL" tabs and an empty body, with no error text; the fonts are larger than the others | Shows each provider's sign-in error | not run |
| Float bar size at 200% DPI | Small: it looks unscaled | Scaled | not covered |

Fixed during the run: the Rune proof float bar opened as a plain window and skipped the app's window options (6478d5120).

## Strict eval v2 (2026-12-20, spec in `eval/EVAL-SPEC-v2.md`, raw data in `eval/bench/`)

The VM was free (FC Online closed, the GPUI session paused). Builds: Rune release-small 6478d5120, GPUI release-gpui a2046e7ba, Tauri 0.87.0. All runs are seeded with 3 providers. Tauri 0.87 only takes the seed in proof mode, so its latency row comes from `-ProofMode popOut` (the same tray toggle); its soak ran unseeded.

| Metric (median of 10 launches / 30 opens) | Rune | GPUI | Tauri | Bar |
| --- | --- | --- | --- | --- |
| Cold start to tray | 62 ms | 223 ms | 518 ms | < 1,500 |
| Flyout painted, first open after launch | 118 ms | 117 ms | 54 ms | < 200 |
| Flyout painted, warm open | 74 ms | 121 ms | 51 ms | < 200 |
| Flyout painted, p90 | 121 ms | 134 ms | 58 ms | < 400 |
| Private memory after open/close | 29 MB | 19.7 MB | 172.8 MB (8 processes) | < 60 |
| Idle CPU (10 min) | 0.00% | 0.04% | 0.27% | < 0.5% |
| CPU while used (10 min) | 0.07% | 0.16% | 0.30% | |
| Private memory, start to end of use | 90.1 to 28.4 MB | 30.1 to 20.5 MB | 154 to 154.2 MB | growth < 10 |
| Settings parity vs Tauri (106 items, Haiku vision, 9 panes) | 67% (71) | 95% (101) | 100% | >= 90% |
| UI source lines (non-blank) | 19,447 | 39,180 | 94,519 (TS 46,832 + Rust shell 47,687) | |

Every check passed except two. Rune fails parity at 67%: the Providers pane is missing its usage bars, Usage & Spend is missing the token heatmap and totals, Advanced is missing the log paths and HTTP server rows, and the sidebar has no search or provider icons. Tauri fails memory at about 160 MB. GPUI's missing items are the Codex logo and the 30-day cost on Providers, "Warning at % used" (Rune lacks it too) and the HTTP server toggle.

Notes:
- Tauri's flyout is fastest to paint, because it keeps a hidden, pre-built webview window.
- GPUI's cold start (about 220 ms) is slower than Rune's (about 60 ms); both are well under the bar.
- The GPUI a2046e7 float bar no longer shows the white top line.
