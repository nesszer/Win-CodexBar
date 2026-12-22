# Repository Guidelines

Win-CodexBar is the Windows port of CodexBar: a tray app that shows AI-provider usage and limits. This file holds the rules for working in this repo. Long reference material lives in `docs/`; the [docs index](#docs-index) says where.

## How to use this file

- Read the code before you rely on memory or on a doc. The sources of truth are `apps/desktop-tauri`, `rust/src` and `rust/app/src`. When a doc and the code disagree, the code wins; fix the doc.
- Precedence: the user's instructions in the current task come first, then this file, then other docs. Upstream macOS docs under `docs/` are historical unless the task is about upstream parity.
- Do the reversible work first (reading, editing, local builds and tests, local commits). Ask the user before anything in [Ask first](#ask-first).

## Project overview

- The product is the Tauri 2 desktop app in `apps/desktop-tauri`, not the CLI.
- The shared backend is the `rust/` crate `codexbar-base` (lib `codexbar_base`). The providers live in group crates under `rust/provider-groups/<group>/` (package `codexbar-providers-<group>`; the groups are listed in `rust/provider-groups/groups.json` and `rust/provider-groups/split.mjs` is the generator that moves providers between the facade and the groups). The `rust/providers/` facade crate `codexbar-providers` (lib `codexbar_providers`) re-exports the shared helpers in `rust/provider-kit/` (crate `codexbar-provider-kit`, lib `codexbar_provider_kit`) and every group crate, and keeps `dispatch`, `fetch_context_builder` and the providers that call them. The CLI and the `codexbar` binary are the `rust/app/` crate `codexbar`, which re-exports `codexbar_base::*` and `codexbar_providers::providers` so `codexbar::...` paths keep working.
- The root `Cargo.toml` is a workspace with members `rust`, `rust/provider-kit`, every `rust/provider-groups/<group>/` crate, `rust/providers`, `rust/app` and `apps/desktop-tauri/src-tauri`. The Tauri crate is the default member, so plain `cargo` commands from the repo root target the desktop app. Use `cd rust` only for backend-only work, `cd rust/providers` for provider work and `cd rust/app` for CLI work.
- The Tauri crate depends on `codexbar = { path = "../../../rust/app", features = ["ts"] }`.
- The frontend is React 18 and Vite in `apps/desktop-tauri/src/`. The typed invoke bridge is `src/lib/tauri.ts`; its DTOs are in `src/types/bridge.ts`.

## Architecture and data flow

[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) has the full picture. The rules that matter on every change:

- **Windows.** The hidden `main` webview routes by window label. Settings, the float bar and the tray-panel flyout are separate windows. The flyout's TrayPanel is the only dashboard layout. The old PopOut layout is retired; `SurfaceMode::PopOut` remains only as a data key.
- **Provider refresh.** `codexbar::providers::instantiate_provider` (`rust/providers/src/providers/dispatch.rs`) builds the provider, then `Provider::fetch_usage` runs from the shell's `commands/providers.rs` under a semaphore and a timeout. Results go to `AppState.provider_cache`, then to events, then to the React hook `useProviders`.
- **Settings.** `%APPDATA%\CodexBar\settings.json` is read and written by `Settings::load` / `save` through `secure_file`, which wraps it with DPAPI on Windows. The frontend sends an `updateSettings` patch; the shell saves it and the UI reloads on `codexbar:settings-updated` and the float-bar config events.
- **Tray.** `tray_bridge` and `tray_menu` own the icon and the menu. The icon pixels come from the shared `codexbar::tray::{render_bar_icon_rgba, render_percent_icon_rgba}`.
- **Float bar.** `floatbar/` owns the always-on-top window. Its builder must pin `.theme(Some(tauri::Theme::Dark))`. WebView2 resolves `prefers-color-scheme` on a process profile shared by all windows, so an unpinned float bar flips the other windows when the theme is `auto`. Call this failure the **theme flip**.
- **Proof harness.** `CODEXBAR_PROOF_MODE` (for example `settings:menu`) opens one surface and turns off blur-dismiss for automation. `CODEXBAR_SEED_USAGE_JSON=<abs-path>` seeds synthetic bridge-shaped `ProviderUsageSnapshot` data into the provider cache at launch and into the tray icon and tooltip. Seeds are pinned per provider: a normal refresh fetches only the unseeded enabled providers, and a forced refresh replaces them. A malformed seed file logs a warning and is skipped. In proof mode, `CODEXBAR_PROOF_WINDOW_ORIGIN=<x>,<y>` (physical pixels) opens the flyout, Settings and float bar at that point on the monitor that contains it. `CODEXBAR_PROOF_TRAY_MENU_DUMP=<abs-path>` writes the live tray menu as JSON. See [docs/WINDOWS_PROOF.md](docs/WINDOWS_PROOF.md#proof-mode).

## Key directories

| Path | Contents |
| --- | --- |
| `apps/desktop-tauri/src/` | React UI: surfaces, hooks, i18n, bridge types |
| `apps/desktop-tauri/src-tauri/src/` | Tauri shell: `main`, tray, floatbar, shell windows, commands, proof_harness |
| `rust/src/core/` | `ProviderId`, the `Provider` trait |
| `rust/providers/src/providers/` | The provider facade: `dispatch` (the factory), `fetch_context_builder` and the providers that call them; group crates are re-exported |
| `rust/provider-kit/src/providers/` | Shared provider helpers (`format`, `http_util`, `json`, `test_support`, cookie/API-key/URL helpers) |
| `rust/provider-groups/<group>/` | Provider group crates (`codexbar-providers-<group>`), one per group in `rust/provider-groups/groups.json`; `rust/provider-groups/split.mjs` generates and moves them |
| `rust/src/provider_config/` | Provider values and validators that settings and core read (URLs, env names, regions, ID checks); no `ProviderId` branching |
| `rust/src/settings/` | Settings model, load and save |
| `rust/src/browser/` | Windows browser detection and cookie extraction |
| `rust/src/tray/` | Shared tray-icon renderer |
| `rust/app/src/cli/` | CLI subcommands (`codexbar` binary) |
| `rust/app/src/login.rs` | `codexbar login` account sign-in flows |
| `scripts/` | `dev.ps1`, `local-check.ps1`, release, smoke and safety scripts. There is no root `Scripts/` (capital S) pipeline. |
| `docs/` | Windows port docs and ADRs. Upstream macOS docs there are read-only reference. |
| `.circleci/config.yml` | Primary hosted Windows PR and push gate |
| `.github/workflows/frontend-check.yml` | Frontend slice on Blacksmith Linux, skipped when no frontend input changed |
| `.github/workflows/pr-check.yml` | Manual Blacksmith Windows reserve |
| `.github/workflows/interaction-guard.yml` | Lightweight GitHub-hosted policy guard |
| `.github/workflows/virustotal.yml` | GitHub-hosted Ubuntu job, on release publish or manual dispatch for a tag; reads `VT_API_KEY` and appends VirusTotal report links to the release notes |

## Important files

| File | Role |
| --- | --- |
| `apps/desktop-tauri/src-tauri/src/main.rs` | Shell entry, command registration, setup |
| `apps/desktop-tauri/src/App.tsx` | Surface routing by window label |
| `apps/desktop-tauri/src/lib/tauri.ts` | Frontend invoke bridge |
| `apps/desktop-tauri/src/types/bridge.ts` | DTOs and `SettingsTabId` |
| `rust/providers/src/providers/dispatch.rs` | The only provider factory |
| `rust/src/core/provider/pace_dispatch.rs` | Per-provider pace, limit-reset and named-extra-metric dispatch (values in `provider_config/`) |
| `rust/src/core/provider/` | `ProviderId` (`id.rs`), the spec table (`spec.rs`) and the `Provider` trait (`traits.rs`) |
| `apps/desktop-tauri/src-tauri/src/commands/providers.rs` | Refresh engine |
| `apps/desktop-tauri/src-tauri/src/tray_bridge.rs` | Tray icon and menu |
| `apps/desktop-tauri/src-tauri/src/floatbar/window.rs` | Float bar window builder |
| `apps/desktop-tauri/src-tauri/src/surface_target.rs` | Proof and settings tab whitelist |
| `apps/desktop-tauri/src-tauri/tauri.conf.json` | Active Tauri config |
| `scripts/local-check.ps1` | Local CI slice |
| `.circleci/config.yml` | Primary hosted PR and push gate (`.github/workflows/pr-check.yml` is the manual Blacksmith reserve) |
| `CONTEXT.md` | CI roles and budget glossary (Blacksmith pool, `CI_BUDGET_MODE`) |

## Commands

Run from the repo root unless a line says otherwise.

```powershell
# Local CI slice; -Slice ci mirrors the hosted PR check
.\scripts\local-check.ps1
.\scripts\local-check.ps1 -Slice ci

# Rust backend and CLI
cargo test --manifest-path rust/Cargo.toml
cargo test --manifest-path rust/provider-kit/Cargo.toml
cargo test -p codexbar-providers-claude -p codexbar-providers-antigravity -p codexbar-providers-g01 -p codexbar-providers-g02 -p codexbar-providers-g03 -p codexbar-providers-g04 -p codexbar-providers-g05 -p codexbar-providers-g06 -p codexbar-providers-g07
cargo test --manifest-path rust/providers/Cargo.toml
cargo test --manifest-path rust/app/Cargo.toml
cargo clippy --manifest-path rust/Cargo.toml --all-targets -- -D warnings
cargo clippy --manifest-path rust/provider-kit/Cargo.toml --all-targets -- -D warnings
cargo clippy -p codexbar-providers-claude -p codexbar-providers-antigravity -p codexbar-providers-g01 -p codexbar-providers-g02 -p codexbar-providers-g03 -p codexbar-providers-g04 -p codexbar-providers-g05 -p codexbar-providers-g06 -p codexbar-providers-g07 --all-targets -- -D warnings
cargo clippy --manifest-path rust/providers/Cargo.toml --all-targets -- -D warnings
cargo clippy --manifest-path rust/app/Cargo.toml --all-targets -- -D warnings
cargo build -p codexbar
cargo run -p codexbar -- --help

# Tauri shell crate
cargo test --manifest-path apps/desktop-tauri/src-tauri/Cargo.toml
cargo clippy --manifest-path apps/desktop-tauri/src-tauri/Cargo.toml --all-targets -- -D warnings

# Frontend (from apps/desktop-tauri); use pnpm, not npm
# pnpm run lint also needs Bun 1.5.0 (.bun-version)
pnpm install
pnpm test
pnpm run lint
pnpm run check:anti-slop
pnpm run test:anti-slop
pnpm run check-locale
pnpm run build
pnpm run tauri:dev
pnpm run tauri:build:debug
pnpm run tauri:build

# Dev launch helpers
.\scripts\dev.ps1
.\scripts\dev.ps1 -SkipBuild
./scripts/dev.sh
```

- A raw `cargo build --release` of the Tauri crate can embed the **dev URL** instead of the built frontend. Build with `pnpm run tauri:build`, `tauri:build:debug` or `scripts/dev.ps1`.
- Cargo builds `codexbar.exe` (CLI), `codexbar-desktop-tauri.exe` (Tauri desktop) and `codexbar-desktop-gpui.exe` (GPUI desktop). Release builds rename them: the installer ships `codexbar.exe` (GPUI), `codexbar-desktop.exe` (identical GPUI copy for old pins and Run values), `codexbar-legacy.exe` (Tauri, the previous version, kept for one release) and `codexbar-cli.exe` (CLI). Setup deletes the old `codexbar-gpui.exe` and `CodexBar GPUI preview` shortcut. See [docs/BUILDING.md](docs/BUILDING.md#where-the-binaries-land).
- When Rust changed, run `cargo fmt --all` before handoff and clippy on both manifests with `-D warnings`. If you skip one, say why.

### Working from a Mac

- Edit, commit and push on the Mac. The PowerShell scripts and Windows-only code need Windows.
- Builds and tests: push the branch, open the PR as a draft, read its CircleCI result, and mark it ready once that is green. Don't use a remote Linux box (`box run`, `fco-heavy`) for this repo; clippy with `-D warnings` fails there on `cfg(windows)` code.
- Desktop proof (tray, DPAPI, WebView2, CUA): use the Parallels VM through `scripts/vm.sh`. Start with `scripts/vm.sh doctor`, push, then `sync` and `build`. See [docs/WINDOWS_PROOF.md](docs/WINDOWS_PROOF.md#windows-vm-on-a-mac-parallels).
- `pnpm proof:check` runs on the Mac.
- Before each push, run `scripts/precheck.sh` (it picks checks from the diff; `--list` shows them).

## Code conventions

- Prefer small typed structs and enums in focused modules. Keep changes local.
- Keep provider-specific logic inside the provider's own module: `rust/provider-groups/<group>/src/providers/<name>/` for grouped providers, `rust/providers/src/providers/<name>/` for the ones still in the facade. The exception is values and validators that settings or core must read: those go in `rust/src/provider_config/` (one file per provider, plus `defaults.rs` for plain constants and `endpoint_policy.rs` for the shared URL check), and the provider uses them from there, so shared modules never import `crate::providers`. Shared paths have no cross-provider branching; when shared code needs a provider-specific answer, add a typed field or a trait method with a default.
- **New provider:** (1) a `ProviderId` variant in `rust/src/core/provider/id.rs` and its metadata row (`cli_name`, `display_name`, ...) in `spec.rs` beside it, (2) a provider module that implements `Provider` in `rust/providers/src/providers/<name>/`, then `node rust/provider-groups/split.mjs propose` and `apply` to move it into a `rust/provider-groups/<group>/` crate (or leave it in the facade), (3) a match arm in `instantiate` in `providers/dispatch.rs` and in `pace_capability` in `core/provider/pace_dispatch.rs`. Both matches are exhaustive, so a missing arm doesn't compile. Never add a second factory in the shell or the CLI. See [docs/PROVIDERS.md](docs/PROVIDERS.md#add-a-provider).
- Errors: `thiserror` (`ProviderError`), and `anyhow` where it is already used. Keep user-facing messages friendly.
- Logging: `tracing` only. Never log secrets, cookies, tokens or raw API keys.
- Frontend tests sit next to the code as `*.test.ts` / `*.test.tsx`. `types/bridge.ts` must match the Rust command payloads, including the settings tab ids.
- **User-visible text** needs a locale key, including labels built in Rust (window names, tray rows). Add the key to `locale_keys!` in `rust/src/locale.rs`, to all 10 `rust/src/locale/*.ftl` files with a real translation and the same placeholders, and to `apps/desktop-tauri/src/i18n/keyGroups/`. `pnpm run check-locale` compares only the Rust and TypeScript key lists; the Rust locale tests check the translations.
- **Settings tab ids** are case-sensitive: `general`, `providers`, `notifications`, `menuBar`, `menu`, `usageSpend`, `advanced`, `hooks`, `about`. The backend whitelist in `surface_target.rs` must match the frontend `SettingsTabId` and `TAB_META`. Unknown ids fall back to General in the UI. The old ids `display`, `apiKeys` and `cookies` are not settings tabs.
- Cookie import uses **explicit browser selection** in Settings. Don't assume Chrome.
- Claude CLI output is user-configurable. Don't treat a customizable status line as the usage source of truth.
- Keep provider data siloed: never show identity, plan or email from provider A in provider B's UI.
- Secrets (manual cookies, API keys, token accounts) go through the existing redaction, `secure_file` and keyring helpers.

## Ask first

These need the user's confirmation, because they are hard to undo or affect shared systems:

- Adding a dependency or new tooling.
- Any GitHub write to upstream `steipete/CodexBar`. It is read-only by default. A write needs explicit authorization from the user in the current turn; earlier permission never carries over. Don't open issues or PRs there unless the user asks.
- Opening issues or PRs against trycua/cua. Use it as tooling only.

## GitHub write safety

- Route every GitHub mutation (comment, review, merge, close, edit, create, label, release and so on) through `scripts/gh-safe.sh`. It is the only supported mutation wrapper. It binds the repo, reads the target back, blocks repo overrides and fails closed on a mismatch.
- Always pass the explicit `--repo owner/repo`. Never rely on the current remote or on a PR or issue number alone.
- Before any mutation, read the target back from that same repo and check that the returned owner/repo or URL matches exactly. Abort on any mismatch.
- For object mutations (PR, issue, release), bind both the exact `owner/repo` and the exact number or tag. Use repo-only verification only for creates, where the object doesn't exist yet.
- `gh-safe.sh` allows three repos: `nesszer/Win-CodexBar`, `Finesssee/winget-pkgs` (the fork that receives the manifest branch) and `microsoft/winget-pkgs` (where the Winget PR opens).

## Runtime and tooling

- **pnpm** only. The exact version is pinned only by `packageManager` in `apps/desktop-tauri/package.json`, and the lockfile reflects it. Don't add npm or yarn lockfiles.
- **Node:** CircleCI pins Node 24.22.1. There is no `.nvmrc`. Use 24.22.1 locally to match CI.
- **Bun:** `.bun-version` pins Bun 1.5.0, required for `pnpm run lint` (`bun lint` with `oxlint.config.ts`). pnpm stays the package manager. Node-only: lint rule tests (`node --test`), Vitest and `scripts/*.mjs`. Formatting is unchanged; there is no formatter. `scripts/check-toolchain-contract.mjs` enforces the pins.
- **Rust:** edition 2024, stable, target `x86_64-pc-windows-msvc`. CI pins the version in `scripts/circleci-pinned-rust.txt`. There is no committed `rust-toolchain.toml`, `rustfmt.toml` or `clippy.toml`; use the defaults plus the CI flags (`clippy -- -D warnings`).
- Test tray, DPAPI and browser-cookie behavior on a native Windows host. WSL and Linux can't exercise those paths.

### Worktree storage policy

- Use Git worktrees to isolate branches that are edited at the same time. Read-only review can use an existing checkout, `git show` or `git diff` without a new worktree.
- Load `scripts/worktree-env.ps1` before local Cargo builds. It sets a process-local `CARGO_TARGET_DIR` outside every registered worktree. Set `WCB_CARGO_TARGET_ROOT` for a temporary machine-local cache root, or `WCB_CARGO_TARGET_DIR` for an explicit per-process target.
- Don't commit a shared writable `target-dir` in `.cargo/config.toml`, set a global `CARGO_TARGET_DIR`, or share one exact target directory between concurrent builds. The source worktree stays isolated; only reproducible build output moves.
- `scripts/worktree-storage.ps1` is read-only. It reports free disk, registered worktrees, worktree-local `target` and `node_modules`, and the configured external Cargo target. Its warnings are advisory. It never deletes files, cleans Cargo output, switches branches or prunes Git metadata.
- `target`, Cargo incremental output, frontend build output and reinstallable `node_modules` are disposable. Source edits, commits, branches, PR history and review evidence are not. Before you retire a worktree, check that it is clean and its commit is preserved. Removing a worktree doesn't delete its branch.
- Warning levels: under 60 GiB free, over 1 GiB for one worktree target, or over 5 GiB for all worktree targets together. Review cleanup at once under 35 GiB free, or over 5 GiB for one target or 10 GiB in total. CircleCI keeps its normal runner-local cache and skips this audit.

## Testing & QA

- Rust: prefer focused `#[cfg(test)]` unit tests next to the changed module. After a Rust change, run the tests for both manifests.
- Frontend: Vitest 3 with jsdom and Testing Library. From `apps/desktop-tauri`: `pnpm test` (`src/**/*.{test,spec}.{ts,tsx}`).
- GPUI shell (`apps/desktop-gpui`): view tests run with `cargo test -p codexbar-desktop-gpui`. A test that changes settings holds `save_lock()`; use `test_cx()` and synthetic `example.com` data, never real sign-ins or usage logs. Proof steps: [GPUI shell proof](docs/WINDOWS_PROOF.md#gpui-shell-proof).
- Parser and fetcher changes: add deterministic samples or fixtures where practical.
- In `codexbar-base` unit tests, and in tests of the `codexbar-provider-kit`, the `codexbar-providers-<group>` crates under `rust/provider-groups/`, `codexbar-providers` and `codexbar` (their dev-dependencies turn on base's `test-support` feature), `credentialed_http_client_builder()` and `apply_app_proxy()` connect direct: no saved app proxy, no OS proxy. Any other client a test builds for a mock server adds `.no_proxy()`, because reqwest's `system-proxy` feature can send loopback through the OS proxy. Release builds (the desktop app, the CLI) never enable `test-support`, so there those two functions read the saved app proxy, which applies even to loopback.
- Tests with expiry or reset dates pass in a fixed `now`. A fixed future date checked against `Utc::now()` starts failing when that date passes.
- Run the checks that fit the change. There are no coverage thresholds; don't invent any.
- **Hosted PR check.** CircleCI Windows is the primary gate. It runs `scripts/local-check.ps1 -Slice ci` split over three parallel nodes (`ci-rust-checks`, `ci-tests-a` and `ci-tests-b`, one status) for same-repository ordinary and canonical PRs and for `main`, and never for fork PRs. A `main` or merge-queue push whose tree already passed as a PR head skips; see `.github/CI.md`. Micro PRs that target `port/upstream-*` skip hosted Windows compute on purpose; a micro-named PR that targets `main` does not. The `ci-frontend` slice runs on a Blacksmith Linux runner in `.github/workflows/frontend-check.yml` (required status "Frontend check"), only when frontend inputs change; when Blacksmith minutes run out, set the Actions variable `FRONTEND_CHECK_RUNNER` to `ubuntu-latest`. `.github/workflows/pr-check.yml` is a manual Blacksmith Windows reserve only. Budget details are in `CONTEXT.md`, `.github/CI.md` and `docs/adr/`.
- **Local mirror.** `.\scripts\local-check.ps1 -Slice ci` mirrors the hosted check. The default developer slice, with no parameters, doesn't run the full installer or smoke test unless asked.
- **Fork PRs and reviews.** CircleCI never runs on fork PRs, and this project adds no CircleCI API token. Read the full diff. Then run the `-Slice ci` steps from main's copy of `scripts/local-check.ps1` against the fork head (`pull/<number>/head`) in a disposable, credential-free Windows environment (Windows Sandbox or a throwaway VM; a worktree is not isolation), and post the result (see `.github/CI.md`).
- **CodeRabbit** (`.coderabbit.yaml`) reviews non-draft PRs into `main` against these rules. Fix or answer its findings before merging. Its review budget, how to request a review, and the merge gate (including PRs it never reviews) are defined once in `.github/CI.md` (Code review); follow that section. When its free review limit is reached, don't wait: have a fresh Opus agent review the PR instead, as that section describes.

### UI validation with CUA ([trycua/cua](https://github.com/trycua/cua))

Unit tests and `local-check` don't prove tray, Settings, float bar, theme or WebView2 behavior. Changes that only touch webview content can use the [browser proof](#browser-proof-pnpm-proofcheck) instead. For every other UI, tray, Settings, float-bar or visual change, retest on a real Windows desktop build. Vitest, jsdom and `cargo test` alone are never enough for the tray icon, DWM, the WebView2 theme, float bar z-order or Settings chrome.

The steps below are for the Tauri shell. The GPUI shell (`apps/desktop-gpui`) uses its own proof in [GPUI shell proof](docs/WINDOWS_PROOF.md#gpui-shell-proof); its settings backup rule (#1312) in step 3 applies there too.

1. **Rebuild** a desktop binary that includes the change: `pnpm --dir apps/desktop-tauri run tauri:build:debug` or `.\scripts\dev.ps1`. Proof from an exe built before the change (a **stale exe**) proves nothing.
2. **Close** any running CodexBar. The single-instance plugin can hand a new launch to the old process.
3. **Launch** the new binary in proof mode, for example `$env:CODEXBAR_PROOF_MODE = 'settings:menu'`. The float bar section is on the `menu` pane. For CDP, also set `$env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=<port>'`, one port per parallel lane.
   **Protect the real settings.** Setting `APPDATA` doesn't isolate a proof run; the app still writes the signed-in user's `%APPDATA%\CodexBar` ([#1312](https://github.com/nesszer/Win-CodexBar/issues/1312)). Before a proof that changes settings, copy `settings.json` aside and restore it in a `finally` block after the app exits.
4. **Drive in the background only.** Never use `bring_to_front`, foreground mode, `hotkey` or `type_text`; they take the user's focus or keyboard. Use CDP for webview controls: attach to the window's own page target by URL, never the first target, click with `Input.dispatchMouseEvent`, and assert the DOM state and the persisted value through the bridge (`get_settings_snapshot`). Use cua-driver 0.31+ with `element_token` from `get_window_state`, and pass one `session` label on the state read and every action that uses its tokens.
5. **Prove with CUA every time:** `verify_state` for window existence and bounds, real-pixel screenshots through `get_window_state` with `--screenshot-out-file`, and native facts CDP can't see (DWM dark under `auto`, float bar topmost and layered, window frame). CDP screenshots are not proof.
6. **Attach the proof** to the PR: CDP assertions and CUA screenshots. List what isn't covered, such as tray icon or tray menu pixels. If CUA can't run, say why and attach equivalent manual proof (PR template).

**Reviewing snapshots.** When you ask Astra or Fable to review snapshots of the app, ask it to collage them into one contact sheet first. It then reads one image instead of one per snapshot, which saves a lot of context.

[docs/WINDOWS_PROOF.md](docs/WINDOWS_PROOF.md) has the cua-driver install command (driver usually at `%LOCALAPPDATA%\Programs\Cua\cua-driver\bin\cua-driver.exe`), the CDP target URLs, the cua-driver session rules and the post-install checklist.

### Browser proof (`pnpm proof:check`)

Tauri shell only. The GPUI shell has no webview and doesn't use `proof:check`.

The React surfaces also run in a plain browser over mocked IPC (`apps/desktop-tauri/proof.html`, fixtures in `src/proof/`). `pnpm proof:check`, run from `apps/desktop-tauri`, drives Chrome, Edge or Chromium over CDP through `scripts/proof-scenarios.json`. It prints PASS or FAIL for each scenario and saves screenshots. It runs on any OS, so subagents and CI can use it without a Windows desktop. Details: `docs/WINDOWS_PROOF.md` section 5.

- **Enough on its own** when the change only touches webview content: layout, copy and i18n, rendered data and states, settings pages and controls, provider siloing. Add or extend a scenario that covers the change, run `pnpm proof:check`, and attach the PASS output and screenshots, labelled "Chromium, mocked IPC".
- **Still needs the CUA loop** when the change touches the tray icon or tray menu, window chrome, frame, size or position, the DWM or WebView2 theme under `auto`, float bar always-on-top or window behavior, blur-dismiss, or real provider data, cookies or credential storage. When unsure, run both.
- **Mocks follow the bridge.** A new `invoke("...")` command needs a fixture handler or an `INERT_ACTIONS` entry in `src/proof/router.ts`. `src/proof/coverage.test.ts` fails otherwise. Fixtures stay synthetic: `example.com` identities, and no real settings, cookies, tokens or provider responses.
- **Headed runs** (`pnpm proof:check -- --headed`) use the runner's own isolated browser profile. Never attach automation to your own browser profile.

### Off-machine proof (Cloudflare)

Cloudflare runtimes are Linux, so they can't prove the Tauri shell, WebView2, the tray or DWM, and never replace the CUA loop. Before any Cloudflare work, read [docs/WINDOWS_PROOF.md](docs/WINDOWS_PROOF.md#off-machine-proof-cloudflare). Creating, deploying or editing a Cloudflare resource needs the user's explicit approval in the current turn. Never delete one, never reuse, redeploy or bind into another project's resources, and never upload real settings, cookies, tokens, emails or provider responses. Keep Cloudflare tokens out of the repo, logs and PR text.

## Commits and PRs

- Short imperative commit messages, for example `Fix Claude CLI parser` or `Improve cookie import errors`. One change per commit.
- A PR includes: a summary of behavior changes, the commands you ran (`cargo test`, `pnpm test`, `.\scripts\local-check.ps1` ...), Windows screenshots or GIFs for UI changes, and the linked issue or reference.
- `ci/circleci: pr-check` is the primary Windows gate and "Frontend check" the Linux frontend gate; `.github/workflows/pr-check.yml` is the manual Blacksmith backup. Porting micro PRs that target `port/upstream-*` use focused local evidence and skip automatic hosted Windows CI on purpose. Same-repository PRs to `main` always get the hosted gate; fork PRs never do (see Fork PRs and reviews).
- Webview-only UI PRs may attach `pnpm proof:check` output and screenshots instead (see [Browser proof](#browser-proof-pnpm-proofcheck)).
- Other UI, tray, Settings, float-bar and visual PRs need hybrid proof by default: CDP for actions and state, CUA for real pixels and native checks, after a fresh local rebuild. See [UI validation with CUA](#ui-validation-with-cua-trycuacua).
- Before a non-trivial merge, run the thermo-nuclear structure review when the project process requires it.

## Release and Winget

Updating Winget is a normal release step, after the GitHub release artifacts are stable. Follow [docs/release/winget.md](docs/release/winget.md).

## Docs index

| Need | File |
| --- | --- |
| Windows, data flow, events, pace | `docs/ARCHITECTURE.md` |
| Settings panes, keys, files, portable preferences, hooks | `docs/CONFIGURATION.md` |
| Adding a provider, windows, pace rules, provider notes | `docs/PROVIDERS.md` (over 100 KB: run `grep -n '^#' docs/PROVIDERS.md` and read only the sections you need) |
| CLI commands and flags | `docs/CLI.md` |
| Build, checks, release builds, binary names | `docs/BUILDING.md` |
| Browser cookie import | `docs/COOKIES.md` |
| Proof mode, seeding, CDP, cua-driver, Mac VM, Cloudflare proof | `docs/WINDOWS_PROOF.md` |
| Winget update | `docs/release/winget.md` |
| CI roles and budget terms | `CONTEXT.md`, `.github/CI.md`, `docs/adr/` |
| Porting from upstream | `docs/PORTING.md` |

