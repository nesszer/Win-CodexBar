# Strict 3-way eval, v2 (frozen 2026-12-20 before any run)

## Builds
- Rune: `release-small` at 6478d5120 (opt-level z, fat LTO, 1 codegen unit, strip, +crt-static).
- GPUI: `release-gpui` at a2046e7ba (the same profile settings, +crt-static).
- Tauri: the shipped 0.87.0 portable release.
- All three use the same seed data (`eval/answer-key/seed3.json` and `spend3.json`) and the same VM, with nothing else running (FC Online closed, the GPUI session paused).

## Metrics and how each is measured (`bench.ps1`, background only)
1. **Cold start:** launch until the tray message window exists, 10 launches.
2. **Flyout open:** a tray click (PostMessage) until the window is shown, and until it is painted (at least 8 distinct colors on a 20x20 pixel grid of PrintWindow). 3 clicks per launch, 30 in all.
3. **Flyout close:** a click until the window is hidden.
4. **Memory:** private bytes summed over the whole process tree (WebView2 children included), after each open/close cycle and through the soak.
5. **Soak, 20 min per app:** 10 min idle, then 10 min of use (open and close every 30 s). Sampled every 15 s for private MB, working set, CPU seconds, handles and process count.
6. **Parity:** each Settings pane and the seeded flyout are compared with Tauri's by Haiku vision workers, which list every control in Tauri's shot and mark it present, missing or different in each port. Score = present / total.
7. **Code size:** non-blank UI source lines.

## Pass bars, fixed now
- Open painted: median under 200 ms, p90 under 400 ms.
- Cold start to tray: median under 1,500 ms.
- Idle CPU: under 0.5% of one core.
- Memory: idle private memory under 60 MB, and under 10 MB of growth over the 10-minute use phase.
- Parity: at least 90%. Below 80%, speed wins don't count.

## Not covered
Click-every-control (Rune and GPUI expose no accessibility or DOM tree to script against), real-input blur, and GPU usage.
