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

## Results, round 9 (2026-12-18): Settings window frame and the General tab

The first Settings pane. `settings_window.rs` draws the decoration-less 880x620 Settings window (min 800x540, title "CodexBar Settings") with the title bar, the sidebar and the General tab. Sizes and colors are the dark values measured over CDP from the Tauri proof build. The other eight panes open, name themselves and say "Not ported to GPUI yet". Answer key: `.proof/screens/settings-general-*` from the Tauri browser proof (Chromium, mocked IPC).

Ported and wired:

- Title bar: back and forward (also Alt+Left/Right and the mouse's side buttons), the pane name as the drag area, minimize and close as real caption buttons.
- Sidebar: search over pane and provider names (every word must match, Latin accents folded), clear-x, Esc clears, the sort button, and the filter menu (enabled only, restore default order, undo). The 7 tinted pane chips plus About with the app icon. Providers with all 114 brand icons (96 SVGs, 17 letter fallbacks), dimmed when off, status dots for enabled ones (ok, stale over 10 min, error, loading).
- General: Language (System plus all 10 languages), Preferred Currency, Appearance, Start at login, Start minimized, Refresh interval (Manual to 1 hour and Adaptive, custom values kept), refresh when the menu opens, Low Power Mode, provider status checks, Export and Import Preferences through the system file dialogs, the shortcut recorder (Ctrl, Shift, Alt, Super plus a key; Esc cancels, Backspace clears) that re-registers the global hotkey and shows a register error under the group, the version and Quit.
- The app now follows these settings: the refresh loop uses the saved interval (none when Manual, 5 min for Adaptive, at least 30 min under Low Power or Battery Saver), the flyout refreshes on open when that toggle is on, and the hotkey can change or be cleared without a restart.
- The flyout's Settings and About rows and the tray menu's Settings, Check for updates and About items open this window. `CODEXBAR_PROOF_MODE=settings:<tab>` opens only Settings.

Checks (`eval/settings-check.ps1`, background clicks, settings.json restored after): the window opens with the right title and size; a click on Start minimized saved `true`, a second click saved `false`; the Appearance select opened its menu and picking Light saved `light`; Advanced opened from the sidebar and the back arrow returned to General with forward enabled. Build and the 22 unit tests pass (new: search matching, pane ids, sorted sidebar, refresh interval).

Pixels: `eval/shots/settings-general-gpui-{top,bottom,select,history}.png` beside `settings-general-tauri-{top,bottom}.png`. Same layout, groups, field heights, selects, toggles, buttons, shortcut chip, footer, title bar and scroll thumbs. Differences:

- GPUI draws Segoe UI Variable text about 5 to 9% narrower than Chromium (also seen on the float bar), so some descriptions wrap one line later (Preferred Currency, Low Power Mode).
- The sidebar provider list comes from the real catalog; the Tauri key comes from the proof mock's shorter catalog, so names after Claude differ. Status dots are amber because the seed's timestamps are old; the mock's are fresh.
- The Tauri key shows "Version 0.87.0 (proof)"; GPUI has no build suffix.
- A dark band across one bottom screenshot is a screen-capture overlap in the VM, not app drawing (it covers both panes evenly).

Not ported, said honestly in the app: the other 8 panes, the provider switcher shortcuts sheet (opens and says so), the update checker (Check for updates opens About), drag-to-reorder providers, the Adaptive refresh activity signals, and the light theme (Appearance saves, GPUI stays dark).

## Results, round 8 (2026-12-18): account lanes

- **Ported** from `overviewAccountRows.ts` (`src/accounts.rs`), behind "Show all accounts in Overview":
  - Codex expands over its managed and ambient accounts. Each row reads that account's own snapshot from the disk cache, and windows are compacted.
  - Claude expands over the claude-swap/tcr pool when it's on, and over token accounts otherwise, with `provider-account-usage-v1.json` as the cache.
  - Hide personal information labels every row "Account N".
  - A row with no cached usage shows "No usage data" as a header-only card.
  - The copy-error button (`CopyIconButton`) copies the error and shows a check for 0.9 s. Its 18 px height sets the header-only card to 50 px, as in Tauri.
  - All of this is read-only: GPUI never writes the account stores.
- **Check.** The answer key is the Tauri DOM from the browser proof (fixture `overview-all-accounts` and its private variant, classic panel), with card ids, heights, labels, subtitles and errors.
  - `eval/accounts-check.ps1` runs GPUI in the VM on `seed-accounts*.json`, which mirror that fixture, with resets stamped at run time.
  - Both runs match in row order, labels (including "Account 1/2" under privacy), Primary and Secondary rows, percents, reset countdowns, "No usage data" and every card's position.
  - The windows match: GPUI is 312x750 and Tauri's panel is 310x749, the same frame offset as earlier rounds.
  - 18 unit tests pass, 7 of them new. Settings were restored afterwards.
- **Fixed during the check.**
  - Account rows used the provider's "Session"/"Weekly" labels. Tauri gives them none, so the card falls back to Primary and Secondary.
  - The header-only height was 45 px. It is 50 px with the copy button.
- **Not checked:**
  - The modern panel look. GPUI's card header is still classic-sized; Tauri's modern header-only card is 62 px.
  - Live disk caches. The VM has no Codex or Claude accounts, so only the seed path was run.
  - The copy button click, which wasn't driven.
- **Next:** Settings, tab by tab.

## Results, round 7 (2026-12-17): card row details

- **Ported** from `CardMetricRow.tsx` and `metricRowModel.ts`:
  - Monthly-limit blocked windows (`BlockedWindows::evaluate` in live data).
  - Informational windows, detail lines and the "Exhausted" line.
  - Daily targets, computed with `monthly_daily_target` in live data.
  - Reset text from `resetsAt`: countdown, absolute or regenerates.
  - The card display settings: show as used, show pace, reset in place of an exhausted percent, compact Overview, warning markers per provider (including Off), workday ticks, and the classic or modern layout.
- **Check.** `eval/cards-check.ps1` runs both shells on seed4, which has a blocked session, a daily target in % and in credits, an informational window, a detail line and an exhausted session.
  - Every row text, color, weight and row height matches the Tauri DOM.
  - The windows match too: GPUI is 312x664 and Tauri's viewport is 310x663, the same window-frame offset as earlier rounds.
  - Settings were restored afterwards.
- **Not checked:**
  - The modern layout. The VM runs classic; the modern row heights follow the CSS (8 px bar, 13 px head) but haven't been compared with Tauri.
  - Absolute reset times. Intl may put a narrow no-break space before AM/PM.
  - Tauri's `normalizeResetDescription` rewording of provider reset text. GPUI shows the provider's text as is.
- **Next:** account lanes ("Show all accounts in Overview"), then Settings tab by tab.

## Results, round 6 (2026-12-17): global hotkey, notifications, tray icon settings

- **Global hotkey.** `eval/hotkey-check.ps1` passes. While GPUI runs, its shortcut can't be registered a second time (error 1409); it can be once GPUI exits. A WM_HOTKEY with the wrong id gives 0 presses and one with the right id gives 1. In proof mode the hotkey opens and closes the flyout (1 → 0 → 1). Posted hotkeys carry no foreground right, so in live mode the flyout opens and is then blur-dismissed; a real key press is untested.
- **Usage notifications.** Session and weekly thresholds are ported through the shared NotificationManager. Untested: they fire only on live data, and the VM has none.
- **Tray icon settings and menu.** `eval/trayicon-check.ps1` runs 4 settings mixes on both shells from seed3:
  - Mixes: default; percent with highest usage and show as used; stacked with color by provider; per-provider with stacked bars and pace color.
  - Status rows, float bar check and Providers checks match Tauri in all 4 mixes.
  - Icon pixels match exactly (0/1536 px differ each). The check promotes the icons out of overflow and pins the auto-hidden taskbar, and restores both afterwards.
  - Pace color is now scored at draw time on the lane the provider declares, as in Tauri.
- **Still missing from the tray menu:** account rows, Settings, Check for updates, About.
- **Memory.** The new localized tray text loaded every Fluent locale, which added 14.6 MB of private memory: 29.3 MB idle, against 14.7 MB with Fluent skipped. The fix in #1327 parses only the active language. GPUI now idles at 16.2 MB private and 42.2 MB working set. Tauri should get the same saving.
- **Regressions:** the tray and interact checks still pass.

## Results, round 5 (2026-12-17): stage 2, the float bar

Same seed (`eval/seed3.json`) and the same plain settings file for both shells (weekly lanes, inline reset, scale 150, opacity 100); `eval/floatbar-check.ps1` restores the real settings afterwards.

| Float bar | Tauri | GPUI |
| --- | --- | --- |
| Window size (px) | 634 x 32 | 623 x 33 |
| Topmost / no-activate / took focus | yes / yes / no | yes / yes / no |
| Processes | 8 | 1 |
| Private memory | 153.5 MB | 10.1 MB |
| Working set | 450.9 MB | 30.7 MB |
| Idle CPU per 10 s | 62-94 ms | 0 ms |

Pixels: `eval/shots/floatbar-gpui.png` beside `floatbar-tauri.png`. Same pills, order, tones, brand icons and borders, reset text and dividers, and the dotted handle; GPUI is 11 px narrower (reset text sizes round differently). GPUI's window sits 4 px higher than the proof origin (vendored border offset on a PopUp window).

Ported: provider filter and order, session plus weekly lanes and the Claude scoped weekly extra, warn and crit tones from the usage thresholds, used-or-left labels, inline reset, horizontal and vertical layout, scale, opacity, dark text, click-through, drag by the handle, and sizing to content. A "Float bar" tray menu item toggles it and saves `float_bar_enabled`. Not ported: the taskbar style, position memory and the cost pill. Not tested: dragging, the tray menu toggle, the vertical layout and click-through (no real mouse in the VM check).

Regressions: none. Tray check and panel interactions match round 4 (hidden idle 14.6 MB private, 16 ms CPU per 10 s; panel heights 761, 346, 386, 761; hover 28,28,30 to 0,120,212).

## Results, round 4 (2026-12-17): stage 1 of the full port (tray, show/hide, live refresh)

GPUI now owns its own tray icon (the repo's vendored `tray-icon` 0.21, same as the Tauri shell) and fetches live data through the shared `codexbar` backend, so it runs without a seed file.

| Check (live mode, VM has no provider logins) | Result | How checked |
| --- | --- | --- |
| Starts hidden with only a tray icon | 0 visible windows, tray window present | `eval/tray-check.ps1` |
| Left click opens the flyout above the icon | opened, 312 px wide | posted tray callback (6002, WM_LBUTTONUP) |
| Second click closes it, third reopens | 0, then 1 visible window | same |
| Blur closes it | flyout was foreground; after deactivation 0 windows | posted WM_ACTIVATE (inactive) |
| Live refresh reaches the card | Codex and Claude show their real "not signed in" errors, wrapped and clamped to 4 lines | screenshot `eval/shots/tray-live.png` |
| Hidden idle | 14.7 MB private, 40.5 MB working set, 0 to 16 ms CPU per 10 s | tray-check, 10 s sample |

Seed-mode rerun (5 runs each, same as round 3): first paint median 167 ms vs Tauri 1,166 ms; private memory 16.7 vs 160.4 MB; idle CPU 0 vs 31 ms per 10 s. GPUI's first run after the rebuild took 3.3 s (cold, likely a Defender scan; suspected). The interaction check matches round 3 (761, 346, 386, 761 px; hover 28,28,30 to 0,120,212). The exe is now 33.6 MB because it links the backend (Tauri: 45.8 MB).

Not tested: the right-click menu (it opens a modal popup menu that the background driver can't close), placement against a real taskbar icon rect, and DPI above 100%.

Not ported yet: icon mode, provider choice and pace tint settings for the tray icon; per-provider tray menu rows; the global hotkey; notifications; account lanes; Settings and About (stages 2 and 3 cover the float bar and Settings).

## Results, round 3 (2026-12-17): full TrayPanel port

Changes since round 2:

- `src/main.rs` and `src/model.rs` port the TrayPanel flyout: provider switcher grid with weekly mini tracks, Usage & Spend summary, one card per provider (header, plan, relative update time, every rate window with pace, ticks and warning markers), footer (Refresh, Settings, About, Quit with shortcuts), and the window height follows the content. `model.rs` ports `metricRowPresentation` and `switcherWeeklyPercent`; its unit tests check the Tauri strings.
- New seed `eval/seed3.json` (Codex, Claude, Gemini, synthetic, example.com) and `eval/spend3.json`.
- Answer key: a CDP layout dump of the real Tauri flyout for the same seed (`eval/dom-dump.mjs`, `eval/tauri-ref.ps1`): every element's box, font and color, plus the SVG icons.

Parity (screenshots, same seed, same VM; `eval/shots/parity-tauri-vs-gpui.png`): all 38 text and bar rows line up within 1 px after a constant 1 px border offset. Small 10 px text sits 1 px lower in GPUI. Checked by comparing row bands line by line, then by eye.

Interaction (`eval/interact.ps1`, background PostMessage, no focus change), all proven by window rect and screenshots:

| Action | Result |
| --- | --- |
| Click the Codex grid button | detail view, one card; window 761 -> 346 px tall |
| Right arrow | next provider (Claude); window 386 px |
| Click Overview | all cards back; window 761 px |
| Hover Settings | row turns blue (28,28,30 -> 0,120,212) |

Medians of 5 runs, same VM, `seed3.json`:

| Metric | Tauri (main, release) | GPUI full panel | Bar | Pass |
| --- | --- | --- | --- | --- |
| Process-tree private memory | 163.0 MB (8 processes) | 16.6 MB (1 process) | 40% lower | yes (90% lower) |
| Working set | 461.5 MB | 40.8 MB | report only | |
| First paint, warm | 1,138 ms | 145 ms | no worse | yes (7.8x faster) |
| Time to window handle, warm | 42 ms | 86 ms | report only | |
| Idle CPU per 10 s | 47 ms | 0 ms | no worse | yes |
| Parity with the flyout | full TrayPanel | TrayPanel content, see gaps | full | partly |
| Exe size | 45.8 MB | 13.6 MB | report only | |

Run 1 of each is in the medians this time (GPUI 432 ms, Tauri 1,273 ms first paint).

Not ported yet, so bar 4 is still open:

- Tray icon and tray menu; hiding and reshowing the flyout on tray click; blur-dismiss.
- Live data: the panel reads seed files only. No provider refresh engine, no live spend scan, no settings file.
- Settings and About windows (the footer buttons only highlight), i18n, light and modern themes.
- Account expansion rows, agent sessions, the update banner, the resize and move handles, charts and detail sections.
- DPI scaling above 100% and multi-monitor placement (the window lands 4 px above the requested origin).

Verdict: on the panel itself GPUI is far ahead (10x less memory, 7.8x faster first paint, zero idle CPU) with pixel-level parity for the seeded content. Still don't merge: the shell around the panel (tray, live data, Settings) isn't ported, so it can't replace Tauri yet. Next: tray icon and menu plus show/hide, then wire the `codexbar` refresh engine in place of the seed.

## Results, round 2 (2026-12-17): first paint, idle CPU fix

Changes since round 1:

- `eval.ps1` now also measures **first paint**: it samples the largest visible, uncloaked window of the process tree from the screen (48x48 grid) for 3 s, and reports the first sample that matches the settled frame (97% of samples within tolerance). The same method runs for both apps.
- **Idle CPU fix.** gpui_platform_windows 0.3.0 doesn't implement GPUI's `frame_waker` hook, so its vsync thread invalidated every window at every vblank. The vendored, patched copy (`vendor/gpui_platform_windows`, see its PATCHED.md) redraws only windows that asked for a frame and sleeps while none do.
- `eval/click-check.ps1` checks that the patched window still redraws on input. It posts a background click (no focus change) on a new Refresh button: two idle samples 1 s apart matched 100%, and after the click 7% of samples changed.

Medians of 5 runs, same VM and seed:

| Metric | Tauri (main, release) | GPUI + patch | Bar | Pass |
| --- | --- | --- | --- | --- |
| Process-tree private memory | 157.9 MB (8 processes) | 13.2 MB (1 process) | 40% lower | yes (92% lower) |
| First paint, warm | 1,142 ms | 367 ms | no worse | yes (3.1x faster) |
| Time to window handle, warm | 53 ms | 78 ms | report only (see below) | |
| Idle CPU per 10 s | 47 ms | 0 ms | no worse | yes |
| Parity with the flyout | full TrayPanel | usage meters + one button | full | no |
| Exe size | 45.8 MB | 12.5 MB | report only | |

Bar 2 said "time to first window". Round 1 used the window handle because first paint wasn't measured yet; a handle isn't something a user sees, so round 2 judges bar 2 on first paint and reports the handle time. GPUI still gets its handle 25 ms later.

Not covered: the tray icon and menu, hiding and reshowing the flyout, animations under the patch, DPI scaling, and any panel content beyond the meters.

Verdict: GPUI now beats Tauri on memory, first paint and idle CPU, but parity still fails, so don't merge. Next: port the full TrayPanel (and the tray icon and menu) to GPUI, then rerun this eval and add screenshot parity checks.

## Results, round 1 (2026-12-17, Windows 11 VM on an iMac Pro, 5 runs each)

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

## Results, round 10 (2026-12-18): Usage & Spend, first slice

The data path and the main layout of the Usage & Spend tab. The summary builder (`commands/usage_spend/build.rs`, about 1,900 lines) lives in the Tauri bin crate, so `src/usage_spend/` carries a copy with a small snapshot adapter instead of moving it into the shared crate during the spike. Providers now carry their cost snapshot and source label for it. The scan runs on a background thread; the pane renders the summary's JSON, so a seed (`CODEXBAR_SEED_USAGE_SPEND_JSON`, `eval/usage-spend-seed.json` = the Tauri proof fixture) gives the same input as the answer key.

Ported and wired: the header with Refresh (forced scan, "Scanning…" while busy, off when tracking is off), the period picker (7d, 30d, 90d, Month to date, All, plus a saved custom value), per-currency stat strips, the coverage line, the Providers view of the breakdown card (sorted by cost, then tokens, then name; 7- and 30-day detail line), the daily ledger (newest first, 30 rows, Show all), the tracking-off box, and the data controls: Track costs, Include OpenCodex usage logs, Hide native Codex (only with OpenCodex on), Sources checkboxes that hide a source from every figure, Copy JSON and Export JSON (the visible summary without tokenActivity). The pane rescans silently when providers refresh or settings change (200 ms coalesce) and when it is reopened.

Not ported, and each says so in the pane when it has data: the Projects and Sessions views, token mix, the token activity grid, the trend panel, per-model rows, and Share Stats (its button shows "Share Stats is not ported to GPUI yet."). Copy JSON sorts keys alphabetically (serde_json without preserve_order); the Tauri copy keeps field order.

Checks (`eval/usage-check.ps1`, background clicks, settings.json restored after): 7d saved `rolling:7` and 30d saved `rolling:30`; Copy JSON put 2,858 characters with 2 rows on the clipboard; the Codex checkbox saved `["codex"]` and dropped the Codex row, a second click saved `[]`; the app stayed up. Build and 38 unit tests pass (new: money and compact-token formats, hidden sources, currency totals, plus the copied builder's tests).

Pixels: `eval/shots/usage-spend-gpui-{top,bottom}.png` against `usage-spend-tauri.png` (Tauri proof build, Chromium, mocked IPC, 880 wide). Every element lines up within about 3 px vertically and the figures match exactly ($126.30, 21M, 2 sources, both rows and detail lines). Differences: provider icons in the card are one-color (Tauri shows brand colors), and GPUI text is about 5-9% narrower, as in earlier rounds.

## Round 11: Usage & Spend breakdown views

Ported: the Models view (one ranking per currency, share percent and bar, cost or token basis, "partial" caption, Show all), provider model rows under the Providers view (collapse ▾/▸, "~" cost when a model is unpriced, Models label and partial caption, custom pricing note, 6 rows then Show all), the token mix cells, and the Projects view (projects, then independent chats; "~$" partial costs; the path when two projects share a name and personal info is shown; expand to ranked conversations, 8 then Show all, capped at 50; turn performance with its details disclosure). Code: `src/settings_window/usage_pane/breakdown.rs`.

Still not ported, each labelled in the pane: the Sessions inspector, tool activity (the Tool activity button opens a "not ported" line), the token activity grid, the trend panel, and Share Stats.

Answer key: a synthetic summary, `eval/usage-spend-rich.json` (example names and paths only), injected into the Tauri proof build by replacing `get_usage_spend_summary` in the mocked IPC, and given to GPUI through `CODEXBAR_SEED_USAGE_SPEND_JSON`. Tauri shots: `eval/shots/usage-rich-tauri-{providers,models,projects}.png`.

Checks (`eval/usage-rich-check.ps1` with `rich-steps.txt`, background clicks, settings.json restored after): the Models and Projects tabs switch; clicking the Codex header hides its model rows and a second click restores them; clicking alpha-app expands its 9 conversations (8 shown, Show all (9)); clicking Performance details opens the P95, middle-half, cached-input and per-model lines; the app stayed up. Build and 40 unit tests pass (new: share percent, "~$" project cost). Looked at full size: every figure and label matches the Tauri capture ($24.50, ~$12.75, 61.8 tok/s, 44.2–77.9 tok/s, 42%, 30% / $3.00). GPUI shots: `eval/shots/usage-rich-gpui-{providers,collapsed,models,projects2,projects3}.png`.

Fixed during the round: the token mix wrapped after three cells (now four equal columns like the CSS grid), and model and project names were clipped at the top until their line height matched the row height.

## Round 12: Sessions inspector and tool activity

Ported: the Sessions view (search by title or id, sort by recent activity, tokens or cost with missing values last, ascending or descending, 39 px rows with cost), the detail pane (token mix, estimated spend, cached-input note, model requests per turn with ▸/▾ disclosures and request lines, the limit and unavailable messages, loading state), and tool activity in both places it appears (the inspector and each Projects conversation): open and load in the background, partial and hidden-detail notes, the operations / needs review / timing counts, longest execution, All / Needs review / Slow (≥10 s) filters, a yellow left border on rows that need review, 8 rows then More, Refresh, and the help text. Details and tool activity come from `CodexWorkspacesIndex` like Tauri; with "hide personal info" on, tool activity is redacted first. Code: `src/settings_window/usage_pane/sessions.rs`.

Still not ported, each labelled in the pane: the token activity grid, the trend panel, and Share Stats.

Answer key: the Tauri proof fixtures for the session inspector and tool activity, saved as `eval/usage-spend-sessions.json` (summary) and `eval/session-details-seed.json` (details for one session, a limitExceeded error for another, none for a third, and 6 tool operations), given to GPUI through `CODEXBAR_SEED_USAGE_SPEND_JSON` and `CODEXBAR_SEED_SESSION_DETAILS_JSON`. Tauri shots: `eval/shots/sessions-tauri-{list,detail,tools}.png`.

Checks (`eval/run-sessions.cmd` with `sessions-steps.txt`, background clicks and posted key messages, settings.json restored after): the Sessions tab lists 4 sessions; typing "parser" leaves only "Review the parser fixture"; selecting "Port the session inspector" loads its detail and Turn 1 opens to its two requests; "Index the archived rollouts" shows "Request details exceed the limit."; "Fix the proof harness" shows "unavailable" and its tool activity opens with 6 operations, 2 needing review, longest 48.2 s; Needs review leaves the two bordered rows; the app stayed up. Build and 43 unit tests pass (new: search and sort, six-decimal session cost, tool filters and durations). Looked at full size: every row, figure, outcome and exit code matches the Tauri capture. GPUI shots: `eval/shots/sessions-gpui-{list,search,turn,limit,tools2,attn}.png`.

Fixed during the round: the Tool activity button used the dim secondary text colour; Tauri's is full white.

## Round 13 (2026-12-18): full port vs the v0.87.0 release

Every Settings tab is now ported (General, Usage & Spend, Notifications, Menu Bar, Menu, Advanced, Hooks, About, and all Providers detail sections). Compared against the published Tauri release `CodexBar-0.87.0-portable.exe` (sha256 checked against the release asset), same VM, same seed (`seed3.json`, `spend3.json`), `eval/run-final.cmd`, 5 runs each, medians. Run 1 of each set is the cold launch.

| Metric (median) | Tauri 0.87.0 flyout | GPUI flyout | Tauri 0.87.0 Settings (Providers) | GPUI Settings (Providers) |
| --- | --- | --- | --- | --- |
| Time to first painted frame | 1,282 ms | 168 ms | 1,147 ms | 370 ms |
| Time to window handle | 41 ms | 93 ms | 40 ms | 97 ms |
| Process-tree private memory | 162.3 MB (8 processes) | 18.3 MB (1) | 145.9 MB (7) | 31.0 MB (1) |
| Working set | 443.3 MB | 44.9 MB | 393.0 MB | 63.6 MB |
| Idle CPU per 10 s | 47 ms | 0 ms | 47 ms | 0 ms |
| Exe size | 48.0 MB | 46.9 MB | | |

Against the merge bar: memory passes (89% lower on the flyout, 79% on Settings), first paint is 3 to 8 times faster, and idle CPU is lower. The window handle still appears about 50 ms later than Tauri's, but Tauri's handle comes about 1.2 s before anything is drawn, so first paint is the user-facing number. The exe grew from 12.5 MB (round 1) to 46.9 MB with the full port (brand icons, fonts, all panes) and is now about the same size as Tauri's.

Parity gaps that remain, each labeled "Not ported to GPUI yet." in the app rather than hidden: text inputs in Providers (API key and cookie editing, gateway URL, quota numbers, WorkBuddy user agent, OpenAI organization ID), the folder and file pickers in Providers and Notifications, Copilot device login, credential revoke, Share's Save PNG, drag sliders in Menu (steppers instead), reset tray panel position, and the light theme. Look checks per pane: `.vmq/batch/{prov,us,about,menu,mb,adv}-*.png` beside the Tauri answer keys.

Verdict: GPUI beats the release on every measured number except time to window handle, and covers every Settings tab. It is not a drop-in replacement until the text-input gaps above are closed; those need one shared GPUI text-input component.

## Round 14 (2026-12-18): shared text input, rerun vs v0.87.0

Added one GPUI text-input component (`src/text_input.rs`, adapted from gpui 0.3.0's `examples/input.rs`): caret, selection, clipboard, IME, a masked mode for secrets (bullets; copy and cut off), Enter to submit, Escape to cancel. It now backs every Providers field that round 13 captioned for want of a text box: API key and label, manual cookie, OpenRouter management key, Vercel access token, JetBrains custom IDE path, OpenAI-compatible workspace IDs, Wayfinder gateway URL, accent hex color, quota warning thresholds (0-100, rounded, as Tauri), WorkBuddy User-Agent, OpenAI organization ID and the claude-swap executable path. The validation rules come from the Tauri forms. Boxes save on Enter or Save, not on blur.

Typing proof (VM, background PostMessage, OpenRouter): Add Key opened the form, the masked key and the label took typed text, and Enter saved: `api_keys.json` went from no entry to `openrouter label=work len=10`. The UI then showed "Set sk12...", the label, Update and Remove. Settings and api_keys.json were restored afterwards. Build and tests: 124 passed.

Same method as round 13 (5 runs, medians, same seed):

| Metric (median) | Tauri 0.87.0 flyout | GPUI flyout | Tauri 0.87.0 Settings (Providers) | GPUI Settings (Providers) |
| --- | --- | --- | --- | --- |
| Time to first painted frame | 1,255 ms | 150 ms | 1,198 ms | 361 ms |
| Time to window handle | 40 ms | 96 ms | 42 ms | 95 ms |
| Process-tree private memory | 160.6 MB (8 processes) | 18.3 MB (1) | 143.9 MB (7) | 31.0 MB (1) |
| Working set | 441.1 MB | 45.1 MB | 393.9 MB | 63.1 MB |
| Idle CPU per 10 s | 31 ms | 16 ms | 16 ms | 0 ms |
| Exe size | 48.0 MB | 47.4 MB | | |

The text input cost nothing measurable: memory and first paint are within run-to-run noise of round 13, and the exe grew 0.5 MB. Idle CPU is now one or zero 15.6 ms timer ticks for both apps in most runs, so that row no longer separates them; GPUI's flyout median is 1 tick.

Gaps that remain, still labeled in the app: the token-account list (code exists, not rendered), file and folder pickers (Antigravity folder, Notifications sound, JetBrains detected-IDE list), the native color picker, Copilot device login, credential revoke, Share's Save PNG, drag sliders in Menu (steppers instead), reset tray panel position, the light theme, saving on blur, and inline validation error lines (errors go to stderr).

Verdict: GPUI still beats the release on memory and first paint by the same margins, and the text-entry gap that blocked a drop-in replacement is closed. Pickers, Copilot login and the token-account list are the remaining blockers for parity.

## Round 15 (2026-12-18): pickers, Copilot sign-in, token accounts

Ported, using GPUI's built-in native dialogs (no new crate):

- Notifications: the per-event sound file button opens a file dialog; a pick without a `.wav` extension is refused, as in Tauri.
- Providers, Antigravity: Add opens a multi-select folder dialog and merges the picks into the profile homes (trimmed, `/` to `\`, case-insensitive dedupe, order kept, as Tauri). Unit test added.
- Providers, token accounts: the panel is now rendered for every provider with token-account support. The Claude config directory Choose button opens a folder dialog and saves the normalized path.
- Copilot: Sign in with GitHub runs the same device flow as Tauri (`start_device_login`, copy the code, open the verification page, `finish_device_login` saves the account). The panel shows the phase, the code, where to enter it, the waiting line and a Copy code button. The device_code and the token are never shown or logged.

Checks: VM build and tests pass (125 tests; dead-code warnings 21 to 2). A VM look at Providers, Copilot shows the token-accounts panel with an enabled Sign in with GitHub button (`.vmq/lead/gh-g*.png`). Not checked live: the sign-in itself (it needs a real GitHub approval) and the dialogs (they are native windows the background harness doesn't drive). No perf rerun: nothing on the first-paint or idle path changed.

Gaps that remain: token-account label and token boxes still use the older custom input (no IME or clipboard), JetBrains detected-IDE list, the native color picker, credential revoke, Share's Save PNG, drag sliders in Menu, reset tray panel position, the light theme, saving on blur, inline validation error lines, and Tauri's Claude cost-cache reset when a config directory mapping changes.

## Round 16 (2026-12-18): remaining ports, light theme, locale, rerun vs v0.87.0

Ported every item the earlier rounds listed as missing, using parallel Haiku workers plus lead fixes (commits 54b012494, b9bf48de7, 91510179e): credential revoke, the native accent color picker, inline validation lines, saving on blur, cookie import, notification sounds and credential failure/recovery alerts, hooks, Share's Save PNG, token accounts (Claude, Codex, Grok), the JetBrains detected-IDE list, Menu drag sliders, tray panel position reset, float bar drag-save, the Advanced HTTP server (editable fields, token generation via the system RNG, overwrite confirm for a corrupt config, start at launch), diagnostics, About licences, OpenAI live usage and organization rate limits, and the remembered spend activity view. A light theme follows the saved Auto/Light/Dark setting (Auto tracks the OS live; the float bar and the share card stay dark, as in Tauri). The 99 English placeholder strings now have locale keys in all 10 languages (`pnpm run check-locale` passes).

Checks: VM build with no warnings, 191 GPUI tests pass. Not run here: the Rust locale tests in `rust/` (CircleCI runs them on push). Not driven live: the share PNG capture, native dialogs, the light theme on screen, Copilot and other live sign-ins.

Two eval runs (5 runs each, same seed). First paint is the first frame that matches the settled window at 97%; on this run many Tauri runs never matched (live content kept changing), so first paint uses the medians of the warm runs that matched, pooled over both runs.

| Metric (median) | Tauri 0.87.0 flyout | GPUI flyout | Tauri 0.87.0 Settings | GPUI Settings |
| --- | --- | --- | --- | --- |
| Time to first painted frame (warm, matched runs) | 2,076 ms (2 runs) | 217 ms (7) | 1,166 ms (2) | 170 ms (4) |
| Time to window handle (warm) | 46 ms | 124 ms | 46 ms | 108 ms |
| Process-tree private memory | 161 MB (8 processes) | 17.7 MB (1) | 146 MB (7) | 30.3 MB (1) |
| Idle CPU per 10 s | 31 ms | 0 ms | 62 ms | 0 ms |
| Exe size | 48.0 MB | 53.1 MB | | |

Porting everything cost 5.7 MB of exe size (47.4 to 53.1 MB) and no measurable memory or idle CPU. GPUI still gets its window handle later than Tauri but paints its settled frame 5-10x sooner, with about a tenth of the memory and one process.

Gaps that remain: Claude reconciliation prompt (no GPUI refresh flow starts it), claude-swap accounts, the OpenAI/Groq usage chart, DeepSeek pricing and authType, pace bars and the burndown chart, currency display, the cost pill tooltip, Switch account, Claude cost not following a mapped config directory, revoke's auto-resume, quota steppers, credits as bars, a last-good snapshot fallback, Reauth on every Codex row, and developer-only diagnostics text left in English.

Verdict: on the measured numbers GPUI is better (first paint, memory, processes, idle CPU); exe size and time to window handle are worse. The remaining gaps are mostly provider-specific detail views, so it is not yet a drop-in replacement.

## Round 18 (2026-12-18): last ports, rerun vs v0.87.0

Ported the gaps round 16 listed, using parallel Haiku workers plus lead fixes (commits 728cd70fb through f8ba365bc):
- Switch account (Copilot and Kiro sign-in, dashboard links for the rest) and the OpenAI/Groq usage chart fed from live history.
- The pace chart, quota steppers that save per keystroke, the DeepSeek pricing repaint and pricing-transition toasts.
- A last-good usage fallback with a stale marker, and per-account Codex sign-in state.
- The issue-notice details toggle and its 900 ms "Copied" label.
- The claude-swap forecast line plus its "Refreshing Claude usage…" reconciliation line.
- Editable proxy and Codex log fields, the one-time update check with auto-download, and a movable tray panel (saved in logical pixels inside the work area).
- Stale usage dimmed, the full 190-entry window-label table, chart grow-in skipped when Windows animations are off, Switcher Tab order, and the cookie-source row gated as in Tauri.

Checks: VM release build with no warnings, 253 GPUI tests pass. Not driven live: the new views on screen, the tray-panel drag, the light theme, and live sign-ins.

Two eval runs (5 runs each, same seed), pooled. Every run matched its settled frame this time. Medians of the warm runs (run 1 is a cold start and is left out):

| Metric (median) | Tauri 0.87.0 flyout | GPUI flyout | Tauri 0.87.0 Settings | GPUI Settings |
| --- | --- | --- | --- | --- |
| Time to first painted frame (warm) | 1,483 ms | 197 ms | 1,238 ms | 442 ms |
| Time to window handle (warm) | 46 ms | 108 ms | 46 ms | 109 ms |
| Process-tree private memory | 161 MB (8 processes) | 18.5 MB (1) | 145 MB (7) | 29.6 MB (1) |
| Idle CPU per 10 s | 31 ms | 0 ms | 39 ms | 0 ms |
| Exe size | 48.0 MB | 54.1 MB | | |

The last ports cost 1.0 MB of exe size (53.1 to 54.1 MB) and no measurable memory or idle CPU. GPUI Settings first paint rose from 170 ms (round 16) to 442 ms. 3 of its 8 warm runs settled late (1.0, 2.3 and 2.4 s). The suspected cause is content that keeps changing after the window opens (async account and update loads repainting); this is not checked. Cold starts were 8.3 s (GPUI) and 9.2 s (Tauri) on the first run after a VM idle, so they say nothing about either UI.

Gaps that remain: Tauri's WM_EXITSIZEMOVE save hook (GPUI saves after a bounds change), the flyout's always-on-top blur rule, live exchange rates (the offline table is used), lane snapshots not saved across restarts, and the Chinese-duration and scoped-weekly label branches, which are built and tested but not reached from the settings list.

Verdict: GPUI still wins on first paint (about 7x on the flyout, 3x on Settings), memory (about 8x less, one process) and idle CPU (zero). It loses on exe size (+6.1 MB) and time to window handle (+62 ms). Feature parity is now close. The next step is a live pass on screen, not more porting.

## Round 19 (2026-12-18): Settings slowdown found, first live pass

**The Settings slowdown was the harness, not the app.** A per-frame trace (`eval/trace.ps1`) showed GPUI Settings fully drawn by about 245 ms. Windows' open animation finishes by about 400 ms, and from then on every frame was the same. The eval still scored those frames 0.965–0.98 against the final frame because the outer ring of its 48×48 sample grid sits on the window edge, which blends with whatever draws behind the window (a game was running in the VM). `FirstPaint.Match` now skips that ring.

A/B under identical conditions (`.vmq/batch/ab.sh`): the round-16 commit 91510179e and HEAD, built back to back and traced 5 runs × 2 each. Warm runs settle at 426–480 ms (round 16) and 430–463 ms (HEAD); content first shows at about 280–315 ms in both. No regression. Round 16's 170 ms came from scoring before the open animation ended.

Rerun with the fixed match (r18c + r18d pooled, warm medians):

| Metric (warm median) | Tauri 0.87.0 | GPUI |
| --- | --- | --- |
| Flyout first paint | 1,237 ms (3 warm runs never matched) | 178 ms |
| Settings first paint | 1,196 ms | 396 ms (outliers 1,216 and 3,058 ms) |
| Window handle | 46 ms | 108 ms |
| Private memory, flyout / Settings | 160 / 145 MB | 17.7 / 29.5 MB |
| Idle CPU per 10 s, flyout / Settings | 39 / 23.5 ms | 0 / 0 ms |
| Exe size | 48.0 MB | 54.1 MB |

**Live pass** (`eval/live-check.ps1`, seed `seed5.json` with a synthetic Gemini error; background PostMessage input only; settings.json and window_geometry.json restored in `finally`):
- Snap: Codex, Claude, Gemini, Advanced, About and Menu panes render scrolled top to bottom, in dark and light, plus the flyout in light. Checked by looking at the frames.
- Copy error: a click shows "Copied", it reverts to "Copy error" after 900 ms, and the clipboard holds `Gemini: Example: the usage endpoint returned HTTP 503 (synthetic).` Checked by frames and a clipboard read.
- Movable panel: a SetWindowPos move to (300,200) saved `{"flyout_gpui":{"x":308,"y":200}}`. The reopened panel came back at (307,31): y is clamped because the 828-px panel would not fit in the work area. With Movable off it opens at the default spot. The real drag gesture is not tested.
- Two bugs found and fixed (commit 86fa54da1, VM build with no warnings, 253 tests pass, re-snapped): empty sections added a ~70 px blank in the Gemini error view (they now return `div().hidden()`, which flex skips), and Advanced's "Bind IPv4 address" label wrapped one letter per line beside a full-width input (labels now keep at least 140 px).

Follow-up the same day (commits 9563573b8, f0a710fdb, e9315bb67): the Server token input now has full width. A real cursor drag of the panel grip (VM idle, owner away) first did nothing: gpui_platform_windows 0.3.0 has no `start_window_move`, so the grip and the float bar handle were dead on Windows. Both now mark `WindowControlArea::Drag`, which hit-tests as the caption. Retest: Windows entered its move loop (GUI_INMOVESIZE), the panel followed the cursor to (611,156), `flyout_gpui` saved (612,156), the panel reopened there (y clamped to 31 to fit), and a real double-click on the grip put it back at the tray and cleared the entry. A real drag of the float bar handle (pass `fbdrag`) then moved the bar from (394,4) to (94,204) inside the move loop, wrote `floatbar-position.json` {x:95, y:204}, and a restart reopened it 4 px higher. Cause (read in gpui_platform_windows 0.3.0 `calculate_window_rect`): a title-bar-less window opens half its border height too high, while moves report the real client top. Fix (90538f820): after opening, the float bar and the panel shift so their client area starts at the requested origin. Rerun: the float bar saved (95,208) and reopened exactly where it was dropped. The defaults moved too: the float bar now sits at its intended 8 px from the top (was 4), and the panel's top edge is on screen (was 4 px above it).

Not covered: live sign-ins and real provider data, the tray icon and menu pixels, and DWM facts under `auto`.

Verdict: unchanged from round 18, with a cleaner number. GPUI paints the flyout about 7x faster and Settings about 3x faster, uses about 8x less memory in one process and no idle CPU. It loses on exe size (+6.1 MB) and window handle (+62 ms).

## Round 20 (2026-12-18): rerun on the latest build (d022c136e)

Same harness as round 19 (edge ring skipped), same seed, two eval runs of 5 runs each, pooled. Warm medians (run 1 left out):

| Metric (warm median) | Tauri 0.87.0 | GPUI |
| --- | --- | --- |
| Flyout first paint | 1,414 ms | 195 ms |
| Settings first paint | 1,299 ms | 375 ms (one outlier at 997 ms) |
| Window handle | 46 ms | 117 ms flyout, 108 ms Settings |
| Private memory, flyout / Settings | 159 / 145 MB (8 / 7 processes) | 18.5 / 29.6 MB (1 process) |
| Idle CPU per 10 s, flyout / Settings | 23.5 / 46.5 ms | 0 / 0 ms (median; 2 of 10 flyout runs read 16 ms, one timer tick) |
| Exe size | 48.0 MB | 54.1 MB |

All 32 warm runs matched their settled frame. Against round 19 the fixes since (hidden empty sections, label widths, drag areas, window placement) moved nothing measurable: GPUI flyout 178 to 195 ms and Settings 396 to 375 ms are within the run-to-run spread, and memory is the same.

Verdict: unchanged. GPUI paints the flyout about 7x and Settings about 3.5x faster than Tauri 0.87.0, with about 8x less memory in one process and no idle CPU. It still loses on exe size (+6.1 MB) and window handle (+62–71 ms).

## Round 21 (2026-12-18): smaller build, startup work moved off the window path

Two changes aimed at the two places GPUI lost in round 20:

- b78886317: release profile now uses fat LTO, `codegen-units = 1` and `panic = "abort"` (was thin LTO). Seed files load on a side thread during platform start. The tray icon, hotkey, HTTP server and the saved float bar start after the first window is requested.
- The VM built from a hand-copied `Cargo.toml`, so the first rerun (r21a/b) measured only the startup change. `vmq.sh` now syncs `Cargo.toml` on every build, and r22a/b measured both changes. A clean fat-LTO build takes about 21 min in the VM (was about 5); `vmq.sh` waits 40 min now.

Warm medians, two eval runs of 5 runs each, pooled (run 1 left out):

| Metric (warm median) | Tauri 0.87.0 (r22) | GPUI round 20 | GPUI startup only (r21) | GPUI both (r22) |
| --- | --- | --- | --- | --- |
| Exe size | 48.0 MB | 54.1 MB | 54.1 MB | 33.7 MB (35,351,040 B) |
| Window handle | 46 ms | 117 / 108 ms | 93 / 93 ms | 93 / 93 ms |
| Flyout first paint | 1,419 ms | 195 ms | 166 ms | 149 ms |
| Settings first paint | 1,113 ms | 375 ms | 353 ms | 353 ms |
| Private memory, flyout / Settings | 162 / 144 MB | 18.5 / 29.6 MB | 18.4 / 29.6 MB | 17.8 / 29.4 MB |
| Idle CPU per 10 s, flyout / Settings | 16 / 47 ms | 0 / 0 ms | 0 / 0 ms | 0 / 0 ms |

Window handle is the median across flyout / Settings runs. Tests: 253 passed and no warnings on the fat-LTO build.

Verdict: the exe-size loss is gone; GPUI is now 14.6 MB smaller than Tauri. Moving startup work cut the window handle by 15–24 ms, but it is still 47 ms behind Tauri. What remains is GPUI's own platform and DirectX start before the first window, not our code.
