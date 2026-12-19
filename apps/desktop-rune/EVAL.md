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
- Rune's flyout memory tripled from the pilot (14.8 to 43 MB private), and GPUI now uses less on both surfaces. The full app's startup state is the suspected cause; it is not profiled.
- The exe sizes are not like for like: GPUI builds with opt-level z, Rune with the default release profile. Both link the C runtime statically (`+crt-static`) because the VM has no VC++ runtime.
- Rune Settings run 3 never matched its settled frame (first paint -1), which suggests the pane changed after it first settled; not investigated.
- Not covered: the float bar, tray clicks, blur-hide and live refresh. There are no Windows screenshots of the Rune Settings window yet; it was checked only through the paint timing above and the Mac `--snap` renders.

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
