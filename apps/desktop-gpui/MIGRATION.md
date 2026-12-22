# Migration plan: Tauri + WebView2 to GPUI

Status: draft plan, 2026-12-18. The owner called the eval for GPUI after round 21 (EVAL.md). This plan takes the spike in `apps/desktop-gpui` (PR #1314, 59 commits, 142 behind `main`) to the shipped desktop app, and then removes `apps/desktop-tauri`.

## What we keep

- The shared backend stays as it is: `codexbar-base`, the provider group crates, `codexbar-providers` and `codexbar` (rust/app). GPUI calls the same `instantiate_provider` / `fetch_usage` path; there is still only one provider factory.
- Same settings file, keys, DPAPI wrapping, locale files (10 languages) and binary names: the installer still ships `codexbar.exe` (desktop) and `codexbar-cli.exe`. Users upgrading in place see the same settings and position.
- Inno Setup and the portable zip. Only the step that builds the desktop exe changes.

## Gates that need the owner's yes (AGENTS.md "Ask first")

1. Adding `gpui`, `gpui_platform`, `tray-icon` and `global-hotkey` to the root workspace and `Cargo.lock`. The spike keeps its own workspace and lockfile today, so nothing on `main` depends on them yet.
2. Raising CI's pinned Rust (`scripts/circleci-pinned-rust.txt`, now 1.98.0). GPUI 0.3.0 doesn't build on 1.98; the VM builds with 1.100.1.
3. The release that ships GPUI as the default, and later the PR that deletes `apps/desktop-tauri`.
4. Optional: an upstream PR to zed-industries/gpui with our `frame_waker` patch (outside repo).

## Stages

Each stage is one PR to `main` and ends in a checked state. Labels: easy (the plan's test is enough), normal (a different-maker model plans the tests and judges), hard (other makers also review the diff).

### Stage 0: shared changes first (easy)
The spike edits files outside `apps/desktop-gpui`: locale keys in `rust/src/locale*` and the TypeScript key groups, plus `rust/src/settings*`. Move them to one small PR on `main`, with the Rust locale tests and `pnpm run check-locale`. Tauri ignores the new keys, so the risk is low.

### Stage 1: rebase the spike onto main (normal)
- Rebase over the 142 commits, including the provider-group split (#1347, #1351). Point `codexbar = { path = ... }` at `rust/app`.
- Join the root workspace (gate 1), drop the spike's own `[workspace]` and move `[patch.crates-io]` to the root. `vendor/tray-icon` is already shared.
- Done when: release build and the 253 spike tests pass in the VM; clippy `-D warnings` is clean on all manifests.

### Stage 2: CI (normal)
- Bump the Rust pin (gate 2), fix any new lints across the workspace, and add `codexbar-desktop-gpui` tests and clippy to the `ci-rust-checks` and `ci-tests-*` slices in `scripts/local-check.ps1`.
- Release profile: GPUI now uses the root profile (fat LTO, one codegen unit, `panic = "unwind"`). The spike's round 21 `panic = "abort"` is dropped: the panic hook in `rust/src/logging.rs` and tokio's JoinError need unwinding.
- Done when: CircleCI is green on the PR with GPUI in the gate.

### Stage 3: close the real gaps (normal, hard where marked)
From the code's own "Not ported" notes, plus what the Tauri shell has and GPUI doesn't:
- **Single instance (hard).** Missing. A second launch must hand off to the first process and show its flyout, like `tauri-plugin-single-instance`. A named mutex plus a message to the running window.
- **Adaptive refresh signals.** `coding_activity.rs` (agent process names, Codex rollout mtimes) isn't ported. Move it into the shared crate so both shells use it during the overlap.
- **Last-good snapshot fallback** on a failed refresh (`notify.rs`), and lane snapshots kept across restarts (`live.rs`).
- **Synchronous saves.** Several panes save on the UI thread, which is why they have no busy state. Move DPAPI saves to the background executor and add the busy state back (`usage_source.rs`, `openai_extras.rs`, `region.rs`).
- Smaller: live exchange rates (`cost.rs`), the WM_EXITSIZEMOVE position save (GPUI saves after a debounce now), the flyout's always-on-top blur rule, the Claude reconcile event, `tracing` in place of `eprintln!` (`settings_window.rs:488`).
- **Answer key (normal, done 2026-12-19).** [PARITY.md](PARITY.md) maps all 143 Tauri commands to GPUI code: 83 ported, 42 partial, 11 gaps, 7 not needed at first; on 2026-12-20 one PARTIAL row is left (`get_provider_detail`). Any GAP or PARTIAL row is open work. This list is the parity promise the reviews check.

### Stage 4: proof without a webview (normal)
`pnpm proof:check`, Vitest and the frontend CI job test the React UI, so they retire with it. Replace them with:
- GPUI view tests (`TestAppContext`) for pane state, run in `cargo test`. They run headless on the CircleCI Windows image (`ci-tests-a`, 365 tests on 2026-12-21).
- The GPUI proof mode, which already has `CODEXBAR_PROOF_MODE`, seeds, `CODEXBAR_PROOF_WINDOW_ORIGIN` and the tray menu dump, plus the eval's `live-check.ps1` passes (snap, move, click, drag, fbdrag) as the CUA loop in the VM.
- Update `docs/WINDOWS_PROOF.md` and the AGENTS.md proof sections. Done 2026-12-21: "GPUI shell proof" in WINDOWS_PROOF.md; the Tauri sections are labelled and stay until stage 6.

### Stage 5: packaging (normal)
- Decided 2026-12-21: stage 5 adds GPUI next to Tauri instead of replacing it, so it feeds stage 6.1 directly. Tauri stays `codexbar.exe` and the WebView2 steps stay until stage 6.2.
- Done (13b3eb877): `windows-release-build.ps1` builds `-p codexbar-desktop-gpui --profile release-gpui` and copies it to `codexbar-gpui.exe`. `verify-windows-executables.ps1 -GpuiExe` checks that it exists, is a GUI-subsystem exe, has a static CRT and isn't a copy of the desktop or CLI exe. The installer ships it with a "CodexBar GPUI preview" Start-menu entry, and `windows-smoke-install.ps1` checks it is installed.
- Pilot (Windows 11 VM, `-WarmCacheOnly`, 2026-12-21, proven): the build and verify passed (`EXIT ok 0`). `codexbar-gpui.exe` is 33.9 MB, and its build took 12m 47s next to 11m 36s for the CLI.
- Done: `build.rs` embeds the app icon and a version block (0.87.0, read from `rust/app/Cargo.toml`) through `embed-resource` (owner-approved 2026-12-21); llvm-readobj shows ICON, VERSIONINFO and gpui's MANIFEST in the xwin debug exe, and `verify-windows-executables.ps1` fails a GPUI exe with no version block.
- Upgrade over a Tauri-only install (Windows 11 VM, 1d387b956, 2026-12-22, proven by logs): the public v0.87.0 Setup, then the new one silently over the running app. The old app closed and `codexbar.exe` came back; seeded settings, stored positions and the flyout's on-screen position were unchanged, also after a GPUI run, and the uninstall removed both exes and kept the settings. Found: GPUI doesn't use the positions Tauri saved (flyout and float bar opened at their defaults), so stage 6.2 has to import them.
- Installer smoke and portable zip (Windows 11 VM, 686875499, 2026-12-22, proven by logs): the release build with `-SmokeInstall` installed per user, verified `codexbar-gpui.exe` and the "CodexBar GPUI preview" Start Menu shortcut, and uninstalled cleanly (`[smoke] ok`). `CodexBar-<version>-portable.zip` (32.3 MB, `codexbar.exe` and `codexbar-gpui.exe`, hash-checked against its `.sha256`) is a local asset, not published. The run hung at the silent install until the app was stopped by hand: Windows PowerShell 5.1 `Start-Process -Wait` waits for every child, and a silent install starts `codexbar.exe`. The smoke script now waits on the Setup process only; the rerun at 4dc3385fe passed unattended in 15.7 min (build, install, uninstall and Velopack pack, BelowNormal priority, warm GPUI and CLI caches).
- Velopack trial (owner asked 2026-12-21; vpk 1.2.161 on the Windows 11 VM; proven by logs): `vpk pack` of the GPUI exe takes 4-5 s and makes a 22.6 MB Setup.exe (Inno's Tauri Setup is 34 MB), a 15.3 MB portable zip and a 0.06 MB delta between two builds of the same exe. Silent Setup installs per user under `%LOCALAPPDATA%\CodexBarGpui` with no admin prompt, adds Start-menu and Desktop shortcuts and an uninstall entry. Running a newer Setup over an install with the app open upgrades it (0.88.0 to 0.88.1; Setup closes the app first). `Update.exe --uninstall --silent` leaves no files, shortcuts or registry entry. Install takes 36 s and uninstall 62 s only because the exe doesn't handle Velopack's `--veloapp-install`/uninstall hooks, so Setup waits out a 30 s timeout each time; the `velopack` crate (owner-approved 2026-12-21, pinned to vpk's 1.2.161) now answers the hooks from the first line of `main`. Rerun with it: install 9.7 s, upgrade over a running app 10.7 s, uninstall 0.6 s plus about 16 s of background cleanup, all leaving nothing behind; each hook still takes 5-6 s, the cold start of the exe. That rerun packed a Mac cargo-xwin release exe (52.9 MB, so a 29.6 MB Setup); the release script's 33.9 MB exe gave 22.6 MB. In-app updates through the crate are not wired yet. Upgrade from the released Inno install (VM, 2026-12-21, CodexBar-0.87.0-Setup.exe checksum-checked): the Velopack Setup installs next to it in 3.6 s while the Tauri app runs, and leaves Inno's folder, uninstall entry and shortcut alone. Both apps then run at once with two tray icons, so the Velopack build now retires the Inno install from its after-install hook (`src/inno_retire.rs`, owner 2026-12-21): it reads the per-user `WinCodexBar_is1` uninstall entry, ends processes running from that folder, and runs its `unins*.exe /VERYSILENT` with a 20 s cap. VM check with the released 0.87.0 Inno install and its Tauri app running: Velopack Setup exit 0 in 10.8 s (hook 6.1 s), the Tauri app stopped, the Inno folder, uninstall entry and shortcut gone, the GPUI app started, and the marker provider stayed enabled. The Inno install's `codexbar-cli.exe` goes with it, so `scripts/velopack-pack.ps1` (run by default from `windows-release-build.ps1` unless `-SkipVelopack` is passed) packs the CLI as `current\codexbar-cli.exe` next to the app, with a Start-menu shortcut only, like Inno's default. VM check: after the switch the packaged CLI ran and still showed the marker provider enabled; Setup was 41.4 MB from Mac cargo-xwin release builds of both exes. An all-users Inno install (HKLM) is left alone, since removing it needs admin. Settings are shared: a provider enabled through the Inno CLI stayed enabled after the GPUI run and after both uninstalls (checked with `codexbar config providers`), and neither uninstaller deletes `%APPDATA%\CodexBar`. Neither installer adds a Run entry. Velopack adds a Desktop shortcut by default while Inno leaves it unticked; pack with `--shortcuts StartMenuRoot` to match. Packing needs the .NET SDK and `vpk` on the release machine; `install-release-prerequisites.ps1` installs the pinned vpk. Full release-script run on the VM (2026-12-21, ref 6e95a83c9, warm cache): prerequisites 6 s, build 31.7 min (Tauri, CLI and GPUI release builds run one after another), giving the Inno assets plus `velopack-0.87.0` (36.4 MB Setup, 28.8 MB full nupkg, 28.8 MB portable zip, RELEASES, releases.win.json, assets.win.json); its Setup installed in 8.3 s, the packaged CLI printed `codexbar 0.87.0`, and uninstall removed the folder and uninstall entry in 4.4 s. Hosted releases still pass `-SkipVelopack`. Since 5148e7852 the GPUI and CLI Cargo builds start beside the Tauri build, GPUI in its own `cargo-target-gpui` dir: the same VM run (10 vCPU, BelowNormal priority, cold GPUI target dir) took 17.5 min instead of 32.2, with GPUI done in 14.6 min while Tauri set the pace, and produced the same Velopack asset sizes. In the Parallels VM, point Desktop at a local folder first: "Shared shortcuts" makes it `\\Mac\Home\Desktop`, and Setup's shortcut scan there crashed Parallels 17 three times.
- Done when: `windows-smoke-install.ps1` passes with both exes, and an upgrade over a Tauri-only install keeps settings and position.

### Stage 6: ship side by side, then switch (hard)
1. One release ships both: Tauri stays `codexbar.exe`, and GPUI ships as `codexbar-gpui.exe` in the portable zip and as an opt-in Start-menu entry. Both read the same settings, so each launch also checks the single-instance mutex across both.
   - Branch `release/gpui-preview` (2026-12-22) carries this step to main; stage 6.2 stays on `spike/gpui`. Held back for 6.2: the import of Tauri's window positions and its marker, the `codexbar-legacy.exe` rules, and the installer and release-script switch. The preview never registers itself for start at login: the Run value stays on `codexbar.exe`.
   - The portable zip has both exes but isn't a release asset, so only Setup delivers the preview.
   - Preview release build (Windows 11 VM, 77e6a60ff, 2026-12-22, proven by logs): `windows-release-build.ps1 -SkipVelopack` and `release-pipeline.tests.ps1` passed. Setup is 50.1 MB (47.8 MiB), and the build wrote `codexbar_desktop_gpui.pdb`, the name the symbol upload expects. The upload itself hasn't run.
   - Preview upgrade (same VM and build, proven by logs): over a running public v0.87.0, Tauri stayed `codexbar.exe` and settings, positions and the Run value were unchanged. The preview shortcut handed off to a running Tauri app; with Tauri quit it opened its own flyout, also with start minimized on, and wrote no import marker. A stage 6.2 Setup (0e13c6f82) over the running preview removed it and took over Tauri's positions, and uninstall left only the settings. Not run: 6.2 after the preview saved its own positions, a real in-app update, uninstall with the preview running.
   - Seen in all 4 preview launches there: GPUI logs `handling move for window ... RefCell already borrowed` once at startup. The flyout still drew at its place. Cause not looked into.
   - Both apps share one instance lock, so quit CodexBar before starting the preview; otherwise the preview entry only opens the running app's flyout.
   - Error report question (2026-12-22): the GPUI flyout shows Tauri's one-time "Send error reports?" card under the same conditions (`src/error_report_prompt.rs`), and an answer in either app counts for both. Checked with view tests, Mac snapshots in four languages, and a scripted run on Windows 11 (2026-12-22, a debug build of 70af6586c): both answers save, the card stays away after a restart, and an open Settings window shows the answer. Not run on Windows: mouse and keyboard input, a failed save, a real Sentry event.
   - Panel height (2026-12-23): the GPUI flyout follows "Keep panel height when switching tabs" (`tray_panel_keep_height`, off by default) as Tauri does: it grows for a taller tab, never shrinks while open, and starts over on the next opening. The switch is in Settings > Menu. Checked with view tests and a scripted run on Windows 11 at 200% scale (a debug build of e62ed313e). Not run on Windows: mouse and keyboard input, other scales, a flyout moved away from the tray.
   - Cross-shell single instance: done 2026-12-22. GPUI claims `tauri-plugin-single-instance`'s own mutex and window (`com.codexbar.desktop-sim`, `-sic`, `-siw`) and speaks its `WM_COPYDATA` format, so either app hands off to the other with no Tauri change. Proven on the Windows 11 VM (release Tauri exe, xwin debug GPUI exe): the second launch exits 0 in both orders and for GPUI twice, and 16 near-simultaneous starts 0-450 ms apart each left one app (Tauri won up to 180 ms, GPUI from 210 ms).
   - Flyout hand-off proven on the VM with the release exes (1d387b956): GPUI launched with no args opens the running Tauri app's flyout, and `codexbar.exe menubar` opens the running GPUI app's flyout. Not run: an elevated first app.
   - Eval and proof runs of the two apps must run one at a time in a session, because the second one now exits.
2. The next release makes GPUI `codexbar.exe` (gate 3). Keep the Tauri exe one more release as `codexbar-legacy.exe`; that is the rollback.
   - Built on the branch 2026-12-22, not released: `codexbar.exe` and `codexbar-desktop.exe` are the GPUI exe, `codexbar-legacy.exe` is Tauri, and Setup deletes `codexbar-gpui.exe` and its preview shortcut. The six released asset names are unchanged.
   - GPUI gained what the switch needs: the PowerToys status pipe, the flyout on a plain or `menubar` launch, an update check at launch, and a one-time import of Tauri's flyout and float bar positions that leaves Tauri's entries alone. The pipe sends `pace`, reserve and `monthlyLimitBlock` as null.
   - Rollback: quit CodexBar, then start "CodexBar (previous version)". Never attach a second `*-Setup.exe` to a release: released updaters take the first one.
   - Proven on the VM: the related unit tests. Proven by logs on the VM (0e13c6f82, 2026-12-22): the release build and `release-pipeline.tests.ps1`; then the new Setup over the running public v0.87.0 app. GPUI came back as `codexbar.exe`, the flyout and float bar stayed where they were, settings and the Run value were unchanged, and the status pipe answered. A launch from the Run value opened GPUI, `codexbar-legacy.exe` handed off to a running GPUI, the rollback opened at the same positions and kept its own Run value (also after a CLI run), and going back to GPUI worked. Start minimized stayed quiet, Setup removed a running preview exe, and the uninstall kept the settings. Not run: an in-app update from v0.87.0, a real Windows sign-in, 150% scale, an elevated first app.
   - Gap from merging main on 2026-12-22: GPUI had no opt-in error reporting. Closed the same day in abb2216bc (the Settings switch, `error_reporting::init` at launch, and the PDB upload for the GPUI exe). Not run: a real opt-in event and the symbol upload.
   - Gap from merging main on 2026-12-22 (#1395): GPUI had no "Keep panel height when switching tabs" (`tray_panel_keep_height`), neither the switch in Settings > Menu nor the flyout behaviour. Off by default. Closed 2026-12-23 by #1402.
3. Then delete `apps/desktop-tauri`, pnpm, the frontend CI workflow (ADR 0007) and the TypeScript locale key groups. Update AGENTS.md, ARCHITECTURE, BUILDING and CONFIGURATION in the same PR, plus a new ADR. That release must also rewrite a start-at-login Run value that points at `codexbar-legacy.exe`.

## Risks

- GPUI is pre-1.0 and its Windows backend is less used. We already hit `start_window_move` as a no-op and a 4 px title-bar offset, and we carry a vendored patch. Pin the version and bump on purpose.
- Screen readers (VM UIA read, release d60d667, 2026-12-20, proven): every Settings pane exposes 136 to 163 named elements with 0 unnamed controls; the flyout exposes 7 with 1 unnamed (the grid-overview tab); the float bar exposes 0. GPUI 0.3 exposes only elements that set `.id()` and `.role()`, named by `.aria_label()`; switches show as UIA Button with the Toggle pattern, as WinUI's ToggleSwitch does. Per-pane view tests (`view_tests/a11y*.rs`) fail on a new unlabeled control. Still to do before stage 6: names for the icon-only controls (grid overview, search clear, panel-move grip, float-bar drag handle, the menu slider, two usage-chart cells), which need locale keys; keyboard focus order (UIA reports 1 to 8 focusable elements per pane); and the first UIA read after opening Settings is empty until the next frame.
- No usable GPU (code read, looked): `gpui_renderer_d3d11` walks every DXGI adapter and takes the first that makes a D3D11 device at feature level 10.1 or better; DXGI lists the software Basic Render Driver (WARP, 11.1) last, so RDP and GPU-less machines should fall back to it. Not run on such a machine.
- Untested: IME in the older token-account boxes (needs typing, so a manual check by the owner) and mixed-DPI multi-monitor setups (the VM has one monitor).
- Release build time goes up about 4x with fat LTO; check it fits the CircleCI release budget.

## Pilot results (2026-12-19)

- Gates 1 and 2 are done: #1353 pins CI Rust to 1.100.1, and stage 0 merged as #1354.
- Stage 1 and the GPUI part of stage 2 are on the spike: GPUI is a workspace member, and `ci-tests-a` tests it. CircleCI is green on bd2b601 (255 GPUI tests, workspace clippy).
- Feature unification is a new risk: gpui pulls in schemars with serde_json `preserve_order`, so in any build that includes GPUI, `serde_json::Map` keeps insertion order instead of sorting. Synthetic's quota parser relied on sorted keys (fixed in #1355). The provider crates' tests pass with the feature on; `codexbar-base` and `codexbar` are tested only without it.
- Single instance (replaced 2026-12-22 by the cross-shell version, stage 6): named mutex plus a reopen event (`src/single_instance.rs`). On Windows 11 (release exe, e0e83511d), a second launch exits in 45 ms with code 0 and the first keeps running. The reopen path (showing the flyout) wasn't run, so the test window couldn't take focus.
- Exe size (`+crt-static`, xwin build of e0e83511d, sizes as Windows shows them): 51.3 MB at the release profile's opt-level 3 with `panic = "unwind"`, 34.7 MB with `abort`, 36.8 MB at opt-level "s" and 33.2 MB at "z" (both unwinding). Tauri 0.87.0 is 48.0 MB. Warm flyout first paint on the Windows 11 VM (3 runs each, FC Online running beside it): about 186 ms at 3, 180 at "s", 191 at "z". Settings first paint didn't settle in most runs, so it wasn't measured. GPUI release builds use `--profile release-gpui` (root `Cargo.toml`: release plus opt-level "z").
- Release builds on the Mac need real shader objects: set `GPUI_SHADERS_DIR` to fxc-built `.cso` files for gpui_renderer_d3d11 0.3.0. A debug build's OUT_DIR holds empty placeholders, and an exe built with them never opens a window ("built without compiled shaders").
- A fresh Windows install without the VC++ runtime can't start a dynamic-CRT build (0xC0000135), so test exes need `+crt-static` the way release builds do.
- The Mac compile loop works for GPUI: `cargo xwin clippy --target x86_64-pc-windows-msvc -p codexbar-desktop-gpui` in about 1-2 min warm. `eval/vmq.sh` assumed the spike's own workspace; use `scripts/vm.sh` instead.

## Pilot

Build stages 0 and 1 and the single-instance piece first, then replan with what they show. Workers are Haiku 5.5 (owner's pick for GPUI work), with VM builds through `scripts/vm.sh`.

## Mac snapshots

`--snap <view> <out.png>` renders the real flyout (`Panel`) or Settings (`SettingsView`) headless through gpui's test-support path, then writes a PNG. It needs the `snap` feature and Xcode's Metal toolchain, so set `DEVELOPER_DIR` to the full Xcode app:

```sh
export DEVELOPER_DIR=/Users/truong/Applications/Xcode-26.4.app/Contents/Developer
cargo +1.100.1 build -p codexbar-desktop-gpui --features snap
CODEXBAR_SEED_USAGE_JSON=apps/desktop-gpui/eval/seed3.json \
  target/debug/codexbar-desktop-gpui --snap flyout snap-flyout.png
```

Views: `flyout` (PANEL_W wide, content height) or `settings:<tab>` with `<tab>` one of `general`, `providers`, `notifications`, `menuBar`, `menu`, `usageSpend`, `advanced`, `hooks`, `about` (WIN_W x WIN_H). Without `CODEXBAR_SEED_USAGE_JSON` the snapshot shows the app's empty state.
