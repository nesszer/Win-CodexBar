# Proving UI changes on Windows

Unit tests and `scripts/local-check.ps1` don't prove tray, Settings, float bar, theme or WebView2 behavior. For a change to any of these, rebuild the app on Windows, drive the real window, and attach the proof to the PR. This page shows how. The rule itself is in [AGENTS.md](../AGENTS.md#ui-validation-with-cua-trycuacua).

## The proof loop

This loop applies to the Tauri shell (`apps/desktop-tauri`). That shell retires at GPUI migration stage 6 (`apps/desktop-gpui/MIGRATION.md`). For the GPUI shell, see [GPUI shell proof](#gpui-shell-proof).

1. **Rebuild.** Build a desktop binary that includes the change:

   ```powershell
   pnpm --dir apps/desktop-tauri run tauri:build:debug
   ```

   Or run `.\scripts\dev.ps1`. A binary built before the change proves nothing.
2. **Close CodexBar.** The app uses the single-instance plugin, so a new launch can hand off to an old process that is still running.
3. **Launch in proof mode.** Set `CODEXBAR_PROOF_MODE` before you start the new binary. See [Proof mode](#proof-mode).
4. **Drive the window in the background.** Use CDP for webview controls and cua-driver for native checks. See [Drive the app](#drive-the-app).
5. **Check what you can see**, not only exit codes. For example: pixels, the window list, a toggle's checked state, the persisted setting, the theme under `auto`, or whether the float bar window exists.
6. **Attach the proof** to the PR: CDP assertions and CUA screenshots. List what the proof doesn't cover, such as tray icon or tray menu pixels. If CUA can't run, say why and attach equivalent manual proof, as the PR template asks.

## Proof mode

The variables and tab list in this section apply to the Tauri shell. The GPUI shell's proof variables are under [GPUI shell proof](#gpui-shell-proof).

`CODEXBAR_PROOF_MODE` opens one surface at startup and keeps it open for automation. In proof mode the app:

- doesn't close the surface when it loses focus;
- shows each surface without activating it, so it never takes focus from the app you are using.

| Value | What opens |
| --- | --- |
| `trayPanel` | The tray panel on the `main` window, at a fixed position above the taskbar |
| `popOut` | The tray panel flyout window, the same window a tray left-click opens |
| `hidden` | Nothing |
| `settings` | Settings on the General pane |
| `settings:<tab>` | Settings on one pane, for example `settings:menuBar` |
| `settings:providers:<cli_name>` | Settings on one provider, for example `settings:providers:codex` |

The tab ids are `general`, `providers`, `notifications`, `menuBar`, `menu`, `usageSpend`, `advanced`, `hooks` and `about`. They are case-sensitive. The provider part must be the exact `cli_name`.

The app logs a warning and starts normally when the value is wrong. That includes an unknown surface, an unknown tab, a payload on `trayPanel`, `hidden` or `popOut` (for example `popOut:codex`), and `floatbar`, which is not a proof surface.

```powershell
$env:CODEXBAR_PROOF_MODE = 'settings:menu'
```

### Seed usage data

`CODEXBAR_SEED_USAGE_JSON` points at a JSON file with synthetic usage. The app loads it into the provider cache before the first window reads it, so a proof run doesn't need real accounts.

```powershell
$env:CODEXBAR_SEED_USAGE_JSON = 'C:\proof\seed.json'
```

The file holds one of two shapes:

- **One Codex snapshot.** A single JSON object in the bridge `ProviderUsageSnapshot` shape. Its `providerId` must be `codex`. This works with or without proof mode.
- **A list of snapshots.** A non-empty JSON array of snapshots. This works only when `CODEXBAR_PROOF_MODE` holds a valid value. Each `providerId` must be an exact bridge id (the `cli_name`), and each provider may appear once. The array is all or nothing: one bad entry rejects the whole file.

The app fills fields that the file leaves out:

- `errorState` as `ready`, or `unknown` when the snapshot has an `error`;
- `remainingPercent` from `usedPercent`;
- `formattedUsed` from `used`;
- `updatedAt` from the current time;
- the pace for any window that has `resetsAt` but no `pace`, with the same math and work-days setting as a live refresh.

In proof mode, a file the app can't read or parse stops the app with exit code 2 and an error naming the file. Without proof mode, the app logs a warning and starts without the seed.

Seeded data is pinned per provider. A normal refresh skips every seeded provider and fetches only the enabled providers that have no seed, so seeding `codex` alone with `codex` and `claude` enabled keeps the Codex seed and refreshes Claude. A forced refresh, such as **Refresh All**, fetches live data for every provider and drops their pins.

The tray icon and tooltip show the seeded data from launch, even when every enabled provider is seeded and the startup refresh is skipped.

`CODEXBAR_SEED_CLAUDE_ACCOUNTS_JSON` works the same way for the saved Claude account list. It takes effect only in proof mode. A file the app can't parse logs a warning, and the app uses the real account list.

### Place proof windows

`CODEXBAR_PROOF_WINDOW_ORIGIN` sets where proof windows open, as `<x>,<y>` in physical pixels on the virtual desktop. Negative values are fine for monitors left of or above the primary one.

```powershell
$env:CODEXBAR_PROOF_WINDOW_ORIGIN = '-3600,-1188'
```

When it is set in proof mode:

- the tray panel flyout, Settings, the float bar and the `trayPanel` proof surface open with their top-left corner at that point, instead of next to the tray or centered on the primary monitor;
- the window goes on the monitor whose bounds contain the point and is moved, if needed, so it stays at least 8 px inside that monitor's work area;
- the flyout stays there when its content resizes;
- the float bar treats the point as its placement, so it isn't moved back, and the app doesn't save it as your float bar position.

The app ignores the variable outside proof mode. It logs a warning and uses normal placement when the value isn't two whole numbers separated by a comma, or when no monitor contains the point.

### Read and activate the tray menu

A right-click on the tray icon takes focus, so a proof run can't open the tray menu the normal way. Two proof-only hooks cover it.

`CODEXBAR_PROOF_TRAY_MENU_DUMP` names an absolute path. In proof mode the app writes the live tray context menu there as JSON after startup and after every menu rebuild (provider toggles, status updates after a refresh, the float bar toggle, Stay Awake). Each write replaces the file in one step, so a reader sees a whole document. Outside proof mode, or when the variable is unset, nothing is written.

```powershell
$env:CODEXBAR_PROOF_TRAY_MENU_DUMP = 'C:\proof\tray-menu.json'
```

The document holds `generation` (1 for the first write in a process, then +1 per write), `timestamp` (UTC, RFC 3339) and `items`. Each node has `id`, `text`, `kind`, `enabled`, `checked` and `children`:

- `kind` is `item`, `check`, `submenu`, `separator` or `icon`.
- `checked` is `true` or `false` for `check` rows and `null` otherwise.
- `id` is `null` for separators.
- `text` is the label as built, so Hide Personal Info masking shows here as it does on screen.

```json
{
  "generation": 2,
  "timestamp": "2026-05-01T12:00:00.123456789+00:00",
  "items": [
    { "id": "status_claude", "text": "Claude 60% session", "kind": "item", "enabled": false, "checked": null, "children": [] },
    { "id": null, "text": "", "kind": "separator", "enabled": true, "checked": null, "children": [] },
    { "id": "refresh", "text": "Refresh all", "kind": "item", "enabled": true, "checked": null, "children": [] },
    { "id": "toggle_float_bar", "text": "Show Float Bar", "kind": "check", "enabled": true, "checked": false, "children": [] },
    { "id": "providers", "text": "Providers", "kind": "submenu", "enabled": true, "checked": null, "children": [
      { "id": "toggle_provider:codex", "text": "Codex", "kind": "check", "enabled": true, "checked": true, "children": [] }
    ] }
  ]
}
```

`proof_activate_tray_item` runs the handler a native click on a row would run. Call it through the Tauri bridge from a CDP session attached to a CodexBar page target (found by URL, never the first target):

```js
await window.__TAURI_INTERNALS__.invoke('proof_activate_tray_item', { id: 'toggle_float_bar' });
```

- It fails with an error unless proof mode is active and `id` is an enabled row of the menu now on the tray that maps to a menu action. Status rows (`status_*`), disabled rows, unknown ids and rows the current menu doesn't show (such as `toggle_provider:<id>` for a provider missing from the menu) are refused. The error doesn't echo the id.
- The check and the handler run on the main thread, after any menu install queued before the call. Nothing on screen opens or takes focus unless the action itself opens a window.
- Some actions write to the running profile. A provider toggle saves `settings.json`, and Quit exits the app. Give proof runs their own settings file (see [Keep proof settings separate](#keep-proof-settings-separate)).
- Rows that change a setting show the new state once the menu is rebuilt. The call returns when the handler's synchronous part is done, and some rebuilds and all account actions run after that, so the dump can still show the old state right after the call. Poll for a higher `generation` before you read the state.

### Report a fixed system theme

`CODEXBAR_PROOF_SYSTEM_THEME` makes the app report a fixed Windows app theme to `get_system_theme`. Under the `auto` theme, the Settings window and the tray panel then follow that value, so both directions can be proven without changing the real OS setting.

```powershell
$env:CODEXBAR_PROOF_SYSTEM_THEME = 'light'   # or 'dark'
```

It takes effect only in proof mode and accepts `light` or `dark`, case-insensitive. Outside proof mode the app logs a warning and reads the OS setting. An unset or blank value, or any other value, is ignored, and the app reads the OS setting. The override changes only what the app reports. It does not change the Windows setting, so the DWM caption, scrollbars and `<select>` popups keep their pinned dark theme.

### Keep proof settings separate

Setting `APPDATA` doesn't move the app's files: Windows resolves the Roaming folder itself, so a proof run that changes a setting writes the signed-in user's real `settings.json`. In proof mode the app honors `CODEXBAR_CONFIG` instead, the same variable the CLI reads:

```powershell
$proofHome = Join-Path $env:TEMP 'codexbar-proof'
New-Item -ItemType Directory -Force $proofHome | Out-Null
$env:CODEXBAR_CONFIG = Join-Path $proofHome 'settings.json'
```

- It moves `settings.json`, `api_keys.json`, `manual_cookies.json` and `token-accounts.json` into the folder of the named file. A missing file starts from defaults.
- The app then skips the start-at-login registry sync and the startup migrations that keep marker files in the normal folder. Toggling **Start at login** in Settings still writes the real Run key.
- Other files stay at their normal paths: logs, `hooks.json`, quota history, saved account stores and the `%LOCALAPPDATA%\CodexBar` caches.
- Outside proof mode the desktop app logs a warning and ignores the variable.

## Drive the app

The CDP part of this section applies to the Tauri shell, which runs in WebView2. The GPUI shell has no webview; its checks are under [GPUI shell proof](#gpui-shell-proof).

Drive the app without taking the user's focus or keyboard. Don't use cua-driver's `bring_to_front`, foreground mode, `hotkey` or `type_text`.

The one exception is the global-shortcut checks in the [checklist](#checklist) (`runtime.shortcut-capture-records` and `runtime.shortcut-toggles-panel`). They test a system-wide key binding, so they need a real key press on a Windows desktop. Run them by hand, and note in the PR that they were a manual check. Don't use `hotkey` or `type_text` for them.

### CDP for webview controls

Set a remote debugging port before you launch the app. Use one port for each app you run in parallel.

```powershell
$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=<port>'
```

Read `http://127.0.0.1:<port>/json/list` and attach to the window's own page target. Pick the target by URL:

| Window | Label | Page URL |
| --- | --- | --- |
| Hidden main window (and `trayPanel` proof) | `main` | `http://tauri.localhost/` |
| Tray panel flyout | `flyout` | `http://tauri.localhost/index.html?window=flyout` |
| Settings | `settings` | `http://tauri.localhost/index.html?window=settings&tab=<tab>` |
| Float bar | `floatbar` | `http://tauri.localhost/index.html?window=floatbar&orientation=<orientation>` |

Don't attach to the first target in the list by default. Tools that do that, or that open `about:blank` (for example browser-use), see a blank page.

Click with `Input.dispatchMouseEvent`. It doesn't move the cursor or take focus. Check the DOM state, and check the saved value through the app bridge command `get_settings_snapshot`.

### cua-driver for native checks

[cua-driver](https://github.com/trycua/cua) from trycua/cua does background computer use on Windows: window lists, UI Automation, clicks and real screenshots. See the [docs](https://cua.ai/docs), the [install guide](https://cua.ai/docs/how-to-guides/driver/install) and the [CLI reference](https://cua.ai/docs/reference/cua-driver/cli-reference). Install it in PowerShell:

```powershell
irm https://cua.ai/driver/install.ps1 | iex
```

Then follow the steps the installer prints. The binary is usually `%LOCALAPPDATA%\Programs\Cua\cua-driver\bin\cua-driver.exe`.

- `cua-driver serve` runs a long-lived daemon. `cua-driver call <tool> '<json>'` runs one tool, for example `list_windows`, `get_window_state` or `click`.
- In cua-driver 0.31 and later, actions take an `element_token` from `get_window_state`. `element_index` and `snapshot_id` are rejected.
- A pixel click needs a screenshot from the same session first.
- Pass the same `session` label on the state read and on every action that uses its tokens, or keep one `serve` connection. Separate one-shot `call`s without a session retire the snapshot, and its tokens go stale.

Use CUA in every proof for what CDP can't see:

- `verify_state` (with `timeout_ms` and `stable_samples`) for window existence and bounds;
- real-pixel screenshots through `get_window_state` with `--screenshot-out-file`;
- native facts, such as a dark DWM frame under theme `auto`, the float bar being topmost and layered, and the window frame.

Every native window stays DWM dark under every theme preference, including `light`, because each one is pinned Dark to prevent the theme flip. Only the page's `data-theme` turns light. So a light Settings run that reports `dwm_dark: true` is expected. It is a bug only if dark native chrome shows up in the screenshot.

The tray panel flyout also follows its resolved theme natively. The shell sets it before each show (`reveal_tray_panel_window` on the first open, and again when the hidden panel is shown) and on live changes (`set_tray_panel_theme`): a light panel has the grey hairline border (`#8A8B8E`) and the `#DEDEE2` window fill, a dark one the Windows default border and the `#1C1C1E` fill, the same as the Settings window. Both keep the round corners.

CDP screenshots are not proof.

## What to check after an install

Install the build, start **CodexBar**, and walk through this list.

1. **Tray icon.** The icon appears in the notification area. On first run you may need to turn it on under taskbar settings.
2. **Left-click the tray icon.** The tray panel flyout opens near the tray, on the monitor that holds the taskbar.
3. **Right-click the tray icon.** The native menu opens. From top to bottom it has the account submenus (Codex, Claude Code and Grok), the provider status rows, **Refresh All**, **Pop Out Dashboard**, **Show Float Bar**, **Providers**, **Settings...**, **Check for Updates**, **About CodexBar** and **Quit**.
4. **Settings.** Settings opens from the tray menu and from the gear in the tray panel. Every sidebar pane opens.
5. **Theme.** In General, switch the theme between Automatic, Light and Dark. The open windows repaint. Automatic follows the Windows color mode, in Settings and in the tray panel (both looks); the panel picks up a Windows change at once when it opens again, and within about 30 seconds while it stays open.
6. **Global shortcut.** In General > Keyboard, record a shortcut, for example `Ctrl+Shift+K`. The shortcut opens and closes the tray panel from any app.
7. **Provider order.** Reorder providers in Settings, then restart the app. The tray panel and Settings keep the new order.
8. **Reset countdown.** A card shows "Resets in" with a time. The text updates within a minute; the timer ticks every 30 seconds.
9. **Updates.** In About, click **Check for Updates**. When an update exists, a banner appears at the top of the tray panel with buttons to download, view the release and dismiss.

## Build and release checks

Run these from the repo root. [BUILDING.md](./BUILDING.md) explains each one.

```powershell
.\scripts\local-check.ps1 -Slice ci
pnpm --dir apps/desktop-tauri run tauri:build
.\scripts\windows-release-build.ps1 -Ref vX.Y.Z -SmokeInstall
.\scripts\release-doctor.ps1 -Version X.Y.Z
```

`tauri:build` makes no installer. The release builder makes the Inno Setup installer, the portable binary and the CLI zip.

## GPUI shell proof

The GPUI shell is `apps/desktop-gpui`: crate `codexbar-desktop-gpui`, built exe `codexbar-desktop-gpui.exe` (installed as `codexbar.exe`). It has no webview, so CDP and `pnpm proof:check` don't apply to it. The Tauri shell is installed as `codexbar-legacy.exe` and stays in the repo until migration stage 6 (`apps/desktop-gpui/MIGRATION.md`). The GPUI proof has five parts.

### 1. View tests

Run `cargo test -p codexbar-desktop-gpui`. The tests in `apps/desktop-gpui/src/view_tests.rs` render views on GPUI's test context (`TestAppContext`). They open no real window, and CircleCI's `ci-tests-a` slice runs them on its Windows image.

- `a11y`, `a11y_a`, `a11y_b`, `a11y_c`, `a11y_d`: accessibility tree checks on GPUI's test platform. The tree is read back as JSON. Every clickable Usage & Spend control has an accessible name, except the icon-only ids listed in `a11y_b.rs`.
- `focus`, `keyboard`: Tab and Shift-Tab through Settings controls; every clickable control is also a Tab stop.
- `panes_a`, `panes_b`: open each Settings pane. These only read settings and never call `SettingsView::update` or `Settings::save`.
- `settings_changes`: changes settings through `SettingsView::update`. Each test holds `save_lock()`.
- `spend_keys`: Usage & Spend keyboard checks on synthetic data.

Rules for new view tests:

- Start from `test_cx()`. It points settings at a temp file, not the real `%APPDATA%\CodexBar`.
- A test that changes settings holds `save_lock()`.
- Load usage data through `set_spend_summary_for_test` (test-only). Don't read real usage logs or depend on a real sign-in. CI runners have none: a check for the Codex "Refresh usage" button passed on a dev machine and failed on CircleCI, because that button sits on each signed-in account row.
- Don't open the Claude provider detail in a test. Its 30-day chart scans the real `~/.claude` logs, which takes minutes on a dev machine.

### 2. Proof mode env vars

Read in `apps/desktop-gpui/src/main.rs` unless noted.

- `CODEXBAR_PROOF_MODE`: a blank value doesn't count; any non-blank value does. `settings:<tab>` opens Settings on that pane. `settings:providers:<id>` also selects that provider. `settings-warm:<tab>` opens that pane from the warm window. `floatbar` selects the float bar proof. Proof runs skip the warm flyout and don't bind the HTTP port. Seed runs and proof runs both turn off blur-dismiss.
- Settings tab ids (`apps/desktop-gpui/src/settings_window.rs`, `Pane::from_id`): `usageSpend`, `notifications`, `menuBar`, `menu`, `advanced`, `hooks`, `about`, `providers`. Any other id opens General.
- `CODEXBAR_CONFIG`: a settings file path. Applied only in proof mode.
- `CODEXBAR_SEED_USAGE_JSON`: a usage seed file. The app shows it instead of live data and opens the flyout at launch.
- `CODEXBAR_SEED_ACCOUNTS_JSON`, `CODEXBAR_SEED_SPEND_JSON`: seed files for accounts and spend.
- `CODEXBAR_PROOF_WINDOW_ORIGIN=<x>,<y>`: physical pixels. The flyout opens at that point. Without it, the panel centers on the tray icon.
- `CODEXBAR_PROOF_TRAY_MENU_DUMP=<abs path>`: writes the live tray menu as JSON (`apps/desktop-gpui/src/tray.rs`, proof only).
- `CODEXBAR_NO_WARM_FLYOUT`: turns off the warm flyout (A/B only).
- `CODEXBAR_PAINT_TRACE`: `1` prints launch timing to stderr. Any other value is a file path that timing lines are appended to.

### 3. Native checks

`scripts/gpui-live-check.ps1` checks the GPUI exe on a Windows desktop. Run it in PowerShell from the repo root:

```powershell
.\scripts\gpui-live-check.ps1 -Exe <abs path>\codexbar-desktop-gpui.exe -Out <folder> -Pass snap
```

- `-Exe` (required) is the built GPUI exe. `-Out` is the screenshot folder (default: a temp folder). `-Seed` sets `CODEXBAR_SEED_USAGE_JSON` to a synthetic usage file.
- `-Pass`: `snap`, `move`, `click` (needs `LIVE_COPY_X`, `LIVE_COPY_Y`, optional `LIVE_COPY_SCROLL`), `floatbar`, `drag` and `fbdrag` (need `DRAG_GRIP_Y`; `fbdrag` needs `DRAG_FORCE=1`). Check each pass's header in the script for what it asserts.
- The other passes don't move the mouse or send keys (see the script for the details).
- Isolation: the script points `CODEXBAR_CONFIG` at a temp `settings.json`. It copies the real `%APPDATA%\CodexBar` settings and geometry files to `.live.bak` first and restores them in `finally` (#1312). Start at login is never changed.
- Output: one `PASS <check>` or `FAIL <check>: <why>` line per check. The exit code is 1 if any check fails. Clipboard content is never printed.

UI Automation reads the GPUI windows through AccessKit. The tree fills lazily: the first `FindAll` on a fresh window can return 0 controls. Query once, wait about 3 s, then query again.

The #1312 rule applies to every GPUI proof run that changes settings or geometry, not only this script: copy the real files aside and restore them in a `finally` block after the app exits.

### 4. Eval scripts

`apps/desktop-gpui/eval/` holds comparison and check scripts. Most compare the GPUI exe with the Tauri exe on the same seed. Each script's header comment says what it measures and its inputs.

- `accounts-check.ps1`: Overview "Show all accounts" on and off, from `seed-accounts*.json`. The answer key is the Tauri DOM. Restores settings (#1312).
- `cards-check.ps1`: card details on `seed4.json`, read only. Restores settings (#1312).
- `eval.ps1`: one shell per run. Measures time to window handle, time to first paint, process-tree memory and idle CPU. `-Label gpui|tauri -Exe -Seed [-Runs 5]`.
- `floatbar-check.ps1`: float bar rect, extended styles, focus, pixels, memory and CPU for both shells. Restores settings in `finally` (#1312).
- `hotkey-check.ps1`: GPUI global hotkey, in the background. `RegisterHotKey` for Ctrl+Shift+U fails with error 1409 while the app runs. The check sends `WM_HOTKEY` to the global-hotkey window.
- `live-check.ps1`: live check of the GPUI views with background screenshots and settings read back. Restores `settings.json` and `window_geometry.json` in `finally` (#1312).
- `settings-check.ps1`: Settings > General screenshots and background clicks. Restores settings (#1312). Start at login is not clicked.
- `trace.ps1`: first-paint trace per run, with PNG output. `-Exe -Seed -Out -Tag [-Runs 3]`.
- `trayicon-check.ps1`: tray icon check for both shells on the same seed. Reads the live menu through `CODEXBAR_PROOF_TRAY_MENU_DUMP` and diffs a pixel crop of GPUI against Tauri. Restores settings (#1312).
- `tray-check.ps1`: live-mode tray check for GPUI, no seed. Left click opens the flyout, a second click hides it, and focus loss hides it. Samples memory and CPU.

Also in the folder, without a summary here: `click-check.ps1`, `interact.ps1`, `usage-check.ps1`, `usage-rich-check.ps1`, `gpui-ref.ps1`, `tauri-ref.ps1`.

### 5. Build the exe

`apps/desktop-gpui/vm-build.cmd` builds in the Windows VM. It:

1. Mirrors the repo from the Mac share `\\Mac\Home\Downloads\gpui-spike-xfer` to `%USERPROFILE%\wcb-gpui`.
2. Sets `CARGO_TARGET_DIR=%USERPROFILE%\cargo-target\gpui-spike`.
3. Runs `cargo +stable build --release` (log: `build.log`), then `cargo +stable test --release` (log: `test.log`).
4. Copies both logs back to the share and prints the BUILD and TEST exit codes.

The exe is then `%CARGO_TARGET_DIR%\release\codexbar-desktop-gpui.exe`, the input to the passes above.

From a Mac, cross-compiling with `cargo xwin` is faster than a VM build. GPUI 0.3.0 needs Rust 1.100.1 or newer:

```bash
CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS="-C target-feature=+crt-static" \
  cargo +1.100.1 xwin build --target x86_64-pc-windows-msvc -p codexbar-desktop-gpui --profile release-gpui
```

Copy the exe to the VM share and run it there.

## Windows VM on a Mac (Parallels)

On a Mac with a Parallels Windows VM, `scripts/vm.sh` runs the Windows-only checks in the VM. You still edit and commit on the Mac. The VM is a real Windows desktop, so it can run `local-check -Slice ci`, debug builds, the tray, DPAPI and WebView2 paths, and the CUA loop. The VM needs Parallels Desktop Pro or Business, because those editions include `prlctl`.

```bash
scripts/vm.sh doctor        # host, VM and guest toolchain; prints a fix for each issue (--json too)
scripts/vm.sh setup         # Git, VS Build Tools (C++), pinned Node, pnpm and Bun, Rust in the user profile; rerun-safe
scripts/vm.sh setup-cua     # one time: cua-driver for the signed-in guest user
git push -u origin HEAD     # the guest fetches from origin
scripts/vm.sh sync          # check out the current branch in C:\dev\Win-CodexBar
scripts/vm.sh check         # .\scripts\local-check.ps1 -Slice ci in the guest
scripts/vm.sh build         # fresh debug desktop exe for the proof loop
scripts/vm.sh run 'cargo test -p codexbar-providers providers::claude'
```

- `setup` reads the pins from `scripts/circleci-pinned-rust.txt`, `scripts/circleci-pinned-node.txt` and `.bun-version` (zip SHA-256 checked for both) and `packageManager`. It refuses a Git or VS installer without a valid Authenticode signature and a rustup-init whose SHA-256 doesn't match the published one. It turns on Developer Mode so tests can create symlinks, and adds Defender exclusions for `C:\dev\cargo-target` and `C:\dev\Win-CodexBar` only.
- Folder rights: `setup` first runs `scripts/vm/guest-lock.ps1`. It gives `C:\dev`, `C:\dev\sys` (installer downloads) and `C:\dev\tools` (Node and Bun, on the machine PATH) a fresh protected rights list: SYSTEM and Administrators full, Users read and run, owner Administrators. It then reads the list back and checks it. Nothing already in `sys` or `tools` is trusted: both are moved aside, deleted without following links (`rd /s`), and rebuilt empty on every run, so Node and Bun are reinstalled from their hash-checked zips each time. The signed-in user writes only the checkout, `C:\dev\cargo-target` and `C:\dev\tmp`. Scripts that run as SYSTEM travel through an `HKLM\SOFTWARE\WinCodexBarVM` registry key that only admins can write, and must match the Mac copy's SHA-256. The Git, VS, Node and Bun downloads that SYSTEM installs are saved into the locked `C:\dev\sys` and signature- or hash-checked. `push-file` copies as the signed-in user. Rust installs per user under `%USERPROFILE%\.cargo`.
- Build commands run as the signed-in guest user at BelowNormal priority. They refuse while the FC Online window (class `FIFAKC`) is open; set `WCB_VM_IGNORE_GAME=1` to skip that check. Set `WCB_VM` when the VM isn't named `Windows 11`.
- Cargo output goes to `C:\dev\cargo-target`. The VM disk file on the Mac grows with it, so `doctor` warns when the Mac has less than 60 GiB free.
- A `prlctl exec` command line of about 4k characters or more hangs without an error. `vm.sh` sends longer guest scripts as a pushed file instead.

## Known limits

- On Linux hosts, the Tauri work-area helper returns the whole monitor, because it doesn't exclude panels. On Windows, `SystemParametersInfoW(SPI_GETWORKAREA)` gives the correct work area.
- DPAPI cookie import, the single-instance lock and the installer-based update work only on Windows.
- On a multi-user Windows server, the tray icon may not appear after install. The host policy `HKLM\SYSTEM\CurrentControlSet\Control\Terminal Server\fSingleSessionPerUser` can cause this. Setting it to `0` on the host fixes it. The installer doesn't change it, and this repo must not ship a registry change for it.
- `pnpm test` runs unit tests in jsdom. It doesn't drive a real window.

## Checklist

```
[ ] build.local-check-ci          .\scripts\local-check.ps1 -Slice ci
[ ] build.tauri-build             pnpm --dir apps/desktop-tauri run tauri:build
[ ] release.cached-build          .\scripts\windows-release-build.ps1 -Ref <tag> -SmokeInstall
[ ] release.doctor                .\scripts\release-doctor.ps1 -Version <version>

[ ] runtime.tray-icon-visible
[ ] runtime.tray-left-click-opens-panel
[ ] runtime.tray-context-menu
[ ] runtime.settings-opens
[ ] runtime.settings-all-panes
[ ] runtime.theme-light
[ ] runtime.theme-dark
[ ] runtime.theme-auto-tracks-os
[ ] runtime.shortcut-capture-records
[ ] runtime.shortcut-toggles-panel
[ ] runtime.provider-reorder
[ ] runtime.provider-order-persists
[ ] runtime.reset-countdown-ticks
[ ] runtime.update-banner-flow
[ ] runtime.single-instance
```

---

## 5. Mocked-IPC proof build

This section applies to the Tauri shell only.

`apps/desktop-tauri/proof.html` runs the real React surfaces in any browser.
The Tauri bridge is replaced by `mockIPC` / `mockWindows` from
`@tauri-apps/api/mocks`. Commands are answered by synthetic fixtures in
`src/proof/fixtures/` (typed against `types/bridge.ts`). The desktop bundle
(`index.html` → `src/main.tsx`) never imports `src/proof`.

```powershell
cd apps/desktop-tauri
pnpm run dev:proof      # http://127.0.0.1:1420/proof.html
pnpm run build:proof    # static output in dist-proof/
```

URL parameters:

| Param | Values | Default |
| --- | --- | --- |
| `window` | `main`, `settings`, `flyout`, `floatbar` | `main` |
| `tab` | any settings tab id, or `providers:<id>` | `general` |
| `fixture` | `default`, `two-codex-accounts`, `errors`, `empty`, `claude-plan-hidden`, `kpi-long-titles`, `codex-conversations`, `codex-conversations-private` | `default` |
| `theme` | `dark`, `light`, `auto` (overrides the fixture) | fixture value |
| `system` | `dark`, `light`: the Windows app theme that `get_system_theme` reports, which Settings and the tray panel follow under `auto` | `dark` |

Example: `proof.html?window=settings&tab=providers:codex&fixture=two-codex-accounts`.

`codex-conversations` adds three synthetic Codex conversations to the Usage &
Spend contract, for the Codex card's Conversations list (scenario
`tray-codex-conversations`). `codex-conversations-private` serves the same
data with Hide personal information on, so every title is the masked
`Session <id>` label (scenario `tray-codex-conversations-private`).

A scenario may also set the fixture field `localeOverrides`, a map that
replaces single English locale keys for that fixture only. It stands in for a
long translation, so layout checks such as KPI-title wrapping run without
shipping another locale (scenario `tray-kpi-long-titles`).

Every command the frontend invokes either has a fixture handler or is listed
in `INERT_ACTIONS` (`src/proof/router.ts`): user actions such as sign-ins,
credential writes, and OS side effects that return `null`.
`src/proof/coverage.test.ts` fails when a new `invoke("...")` has neither, so
the mocks cannot drift silently. An unknown command still returns `null` and
logs `[proof-mock] unhandled command: <name>` once. Window, webview, dialog,
and event plugin calls are inert.

### Automated check: `pnpm proof:check`

`scripts/proof-check.mjs` runs the scenarios in `scripts/proof-scenarios.json`
in Chrome, Edge, or Chromium over CDP and prints `PASS` / `FAIL` per scenario.
It uses Node built-ins only.

```powershell
cd apps/desktop-tauri
pnpm proof:check                        # starts the proof server, headless browser
pnpm proof:check -- --headed            # visible window, pauses on each screenshot
pnpm proof:check -- --only tray         # scenarios whose name contains "tray"
pnpm proof:check -- --url <base>        # an already-served proof build (dev or dist-proof/)
pnpm proof:check -- --cdp <ws-url>      # attach to a running browser on this host
pnpm proof:check -- --cdp <ws-url> --url <base>  # remote browser; <base> must be reachable from it
```

Without `--url`, the runner serves the proof build on `127.0.0.1`, which a
browser on another host cannot reach.

With `--cdp`, the runner drives whatever browser it is given, and its isolated
`.proof/browser-profile/` applies only to browsers it launches itself. Point
`--cdp` at a browser started with its own empty `--user-data-dir`, never one
with real logins. CDP has no authentication, so keep a remote browser's
debugging port bound to loopback and reach it through an SSH tunnel or an
authenticated bridge, not an open port.

Screenshots go to `apps/desktop-tauri/.proof/screens/` (git-ignored). The
browser runs on its own profile in `.proof/browser-profile/`, never a user
profile. Exit code `0` means every scenario passed, `1` means one failed, and
`2` means setup failed.

A scenario names the URL query and the window size, then runs its steps in
order. Every scenario also fails on a console error or warning, an uncaught
exception, or an unhandled backend command.

| Step | Checks |
| --- | --- |
| `expectText` / `expectNoText` | page text (string or list), polled up to 8 s |
| `expectSelector` | an element exists |
| `expectInView` | the first match of `selector` lies inside the box of its closest `container` ancestor, such as a scroll container; prints both boxes |
| `expectNoOverflow` | a selector's matches fit their boxes horizontally, so no text is clipped (wrapped text passes, `nowrap` + ellipsis fails) |
| `expectTheme` | `<html data-theme>` |
| `expectStyle` | `{ selector, property, value }`: the first match's computed style, polled |
| `click` | `{ selector, label, near? }`: a real mouse click on the element whose aria-label or text equals `label`; `near` picks the match closest to that text |
| `expectCall` | `{ cmd, args? }`: the frontend invoked that backend command (args are a subset match) |
| `screenshot` | saves `<name>.png`; `"clip": "panel"` crops a tray panel to the height it committed for its window |

Add or extend a scenario for the UI a PR changes.

Screenshots from this build are labelled **"Chromium (Linux), mocked IPC"**
(or the browser actually used). They support layout, copy, rendered data, and
provider-siloing review; they do not replace the CUA proof for tray, theme,
float-bar, DWM, or WebView2 behaviour (see AGENTS.md).

## Off-machine proof (Cloudflare)

Every Cloudflare runtime (Workers, Containers, Sandbox, Browser Rendering) runs Linux. None of them can run the Tauri shell, WebView2, the tray or DWM. Off-machine evidence supplements the CUA loop. It never replaces CUA for tray, theme, float-bar or window-chrome changes.

- **What it can prove:** React surface layout, copy and i18n, rendered data, provider siloing, the DOM and accessibility tree, and console errors (Browser Rendering's headless Chromium against a static frontend build). It can also prove tray icon pixels from `codexbar::tray::{render_bar_icon_rgba, render_percent_icon_rgba}`, exported without a desktop.
- **Frontend adapter:** the [browser proof](#5-mocked-ipc-proof-build) build. `pnpm build:proof` writes a static `dist-proof/`. `pnpm proof:check -- --url <base>` or `--cdp <ws-url>` runs the same scenarios against a hosted copy or a remote browser. The mock stays out of the production bundle (`src/proof/isolation.test.ts`).
- **Fixtures only.** Never upload real settings, cookies, tokens, account emails or provider responses.
- **Labeling.** Mark these screenshots in PRs as "Chromium (Linux), mocked IPC". Fonts, scrollbars and DPI differ from WebView2.
- **Windows-only checks away from the dev machine.** Use a Windows host (a CircleCI `windows` orb or a disposable Windows VM) and run the same rebuild, proof mode, then CDP and CUA loop. Cloudflare may front that host with a `cloudflared` tunnel behind Cloudflare Access and store its artifacts, but the proof itself must come from Windows.
- **Account safety.** The Cloudflare account is shared with unrelated projects, and no Win-CodexBar resources exist on it yet. Read-only `list` and `get` calls are fine. Don't reuse, redeploy or bind into another project's Workers, Browser Rendering bindings or containers. Creating, deploying or editing any Cloudflare resource needs explicit approval from the user in the current turn. Never delete Cloudflare resources. Keep Cloudflare tokens out of the repo, logs and PR text.
