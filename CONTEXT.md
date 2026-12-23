# Shared CI budget glossary

This glossary defines the CI budget terms that Win-CodexBar shares with its sister repo, `linear-cli`. Use it to reason about CI spend across both projects.

Trigger rules, caches, fork PRs and the release workflow are in [`.github/CI.md`](.github/CI.md). The budget modes are defined here and in [ADR 0002](docs/adr/0002-ci-budget-modes.md), because `.github/CI.md` does not cover them.

## Win-CodexBar compute roles

- **CircleCI Windows** runs the hosted PR and `main` check (`pr-check`). It builds no releases.
- **GitHub Actions Windows** (`windows-latest`) builds, signs and drafts tagged releases in `.github/workflows/release.yml`.
- **Blacksmith Linux** runs the frontend slice (`-Slice ci-frontend`) in `.github/workflows/frontend-check.yml` on PRs whose changes reach the frontend.
- **Blacksmith Windows** runs `.github/workflows/pr-check.yml` by manual dispatch only, as a reserve or second opinion.
- **GitHub-hosted Ubuntu** (`ubuntu-latest`) runs the interaction guard for authors who are not owners, members or collaborators. It also runs `.github/workflows/virustotal.yml` when a release is published or by manual dispatch for a tag: it reads the `VT_API_KEY` secret and appends VirusTotal report links to the release notes.

The CircleCI Rust slices and the Blacksmith Linux frontend slice together cover `scripts/local-check.ps1 -Slice ci`, which the Blacksmith Windows reserve runs whole.

## Blacksmith pool

Win-CodexBar shares its Blacksmith allowance with `linear-cli`. Win-CodexBar spends it on two things: the frontend check on the cheapest Linux runner, only for PRs that change frontend inputs and never for merge-queue or fork runs, and the manual Windows reserve. Don't run the Windows reserve beside a healthy CircleCI run. When the allowance runs out, set the Actions variable `FRONTEND_CHECK_RUNNER` to `ubuntu-latest` (see `.github/CI.md`).

The original split between the repos was about **60% Win-CodexBar, 30% linear-cli and 10% buffer**. That split is budget history. It is not a reason to run duplicate checks.

## CI budget mode

`CI_BUDGET_MODE` is the emergency stop for hosted checks. It takes `normal`, `thin` or `off`. Unset or empty means `normal`.

| Mode | CircleCI PR check | Frontend check | Interaction guard | Blacksmith reserve | Release |
| --- | --- | --- | --- | --- | --- |
| `normal` | runs when in scope | runs when frontend inputs change | runs when needed | manual only | GitHub Actions on a canonical `vX.Y.Z` tag |
| `thin` | runs when in scope | runs when frontend inputs change | runs when needed | manual only | GitHub Actions on a canonical `vX.Y.Z` tag |
| `off` | skips | skips | skips | skips | GitHub Actions on a canonical `vX.Y.Z` tag |

The release workflow triggers on any `v*.*.*` tag, then fails at once unless the tag is canonical `vX.Y.Z` (no leading zeros, no suffix). Only canonical tags produce a draft release.

`thin` behaves like `normal`. The code checks only for `off`, and the PR check is a single job with nothing to trim. The value exists for parity with `linear-cli`.

Porting micro PRs that target a `port/upstream-*` branch save compute in a different way: CircleCI skips them. See `docs/PORTING.md`.

A PR whose diff is docs-only or frontend-only also skips the Windows check: the gate halts all three nodes green with the reason, and the frontend check on Linux still covers the frontend. "Frontend-only" means docs paths plus the `apps/desktop-tauri` files the Windows slices never read; a never-skip list (`src/types/generated/`, the currency catalog the Rust tests read, and every `include_str!`/`include_bytes!` target computed at CI time) forces the full checks. 34 of 339 merges in the 90 days to 2026-12-17 qualified. `.github/CI.md` lists the exact paths. The never-skip list also includes `apps/desktop-tauri/vite.config.ts` and `apps/desktop-tauri/package.json`, which the release-pipeline helper tests read.

Set the variable in each CI service's settings, not in source code:

- CircleCI: Project Settings > Environment Variables > `CI_BUDGET_MODE`. The `pr-check` gate reads it.
- GitHub Actions: Settings > Secrets and variables > Actions > Variables. `pr-check.yml`, `frontend-check.yml` and `interaction-guard.yml` read it.

`release.yml` doesn't read `CI_BUDGET_MODE`, so budget mode never stops a tagged release.

## Local check slice

The hosted Windows check runs this command from the repo root:

```powershell
.\scripts\local-check.ps1 -Slice ci
```

It runs these steps in order. `-Slice ci-rust-checks` runs steps 1 to 4 and 16,
`-Slice ci-frontend` runs steps 5 to 15, `-Slice ci-tests-a` runs steps 17
and 18 on `codexbar-provider-kit`, `codexbar-providers` and the
`codexbar-providers-<group>` crates under `rust/provider-groups/` and
`codexbar-desktop-gpui`, and
`-Slice ci-tests-b` runs steps 17 to 19 on the other three crates (see
`.github/CI.md`). On CircleCI the three Rust slices run on
three parallel nodes (`ci-rust-checks`, `ci-tests-a` and `ci-tests-b` on nodes 0,
1 and 2) and report one `ci/circleci: pr-check` status. `ci-frontend` runs on a
Blacksmith Linux runner and reports "Frontend check".

1. `scripts/circleci-pr.tests.ps1` (CI gate tests)
2. `scripts/release-pipeline.tests.ps1` (release-pipeline helper tests)
3. `cargo fmt --all --check`
4. `scripts/gh-safe.tests.sh` (GitHub write-safety tests, run with Git Bash)
5. `node --test .github/scripts/interaction-guard.test.mjs`
6. `node --test .github/scripts/frontend-check-scope.test.mjs`
7. `pnpm --dir apps/desktop-tauri install --frozen-lockfile`
8. `pnpm --dir apps/desktop-tauri run notices:check` (third-party notices are current)
9. `pnpm --dir apps/desktop-tauri run lint` (`bun lint`)
10. `node scripts/check-toolchain-contract.mjs`
11. `node --test scripts/check-toolchain-contract.test.mjs`
12. `pnpm --dir apps/desktop-tauri run check:anti-slop`
13. `pnpm --dir apps/desktop-tauri run test:anti-slop`
14. `pnpm --dir apps/desktop-tauri run build`
15. `pnpm --dir apps/desktop-tauri test`
16. `cargo clippy --workspace --all-targets -- -D warnings`
17. `cargo test --workspace --no-run --timings` (builds the test binaries; writes the cargo timing report; the test slices pass their own `-p` list instead of `--workspace`)
18. `cargo test --workspace` (likewise per slice)
19. Generated bridge types match the committed files and have no orphans

The fast checks run first, so a format or frontend mistake fails in about a
minute. Clippy and the test build run after them; clippy compiles the whole
workspace, and each test slice builds only its own crates. Each step's elapsed seconds print at the end of a run. With
`CI_TIMINGS_DIR` set, they are also written to `step-timings-<slice>.txt`, and
CircleCI copies that folder to the `ci-timings` artifact.

On CircleCI, Rust uses rustup's `minimal` profile with `rustfmt` and `clippy`. The
job also sets `CARGO_PROFILE_DEV_DEBUG=0` and `rust-lld` as the MSVC linker. Both
apply to the CircleCI job only. The job restores the mtimes of unchanged source
files from a hash manifest saved with the target cache, so a crate whose inputs
didn't change isn't rebuilt (`.github/CI.md`). It also enables incremental compilation for
workspace crates (`CARGO_PROFILE_DEV_INCREMENTAL=true`), runs Rust tests with 8
threads on the 4 vCPUs (`RUST_TEST_THREADS=8`, because most tests wait rather than
compute). Its `pr-check-target-v6` key puts a scope checksum right after the
node index: the gate step writes `main` for a non-PR `main` push and
`branch:<name>` for every other branch, so through the stock config `main` never
restores a `v6` cache a PR branch saved (`.github/CI.md` lists the limits) and each branch reuses its own saves (at most one per node per week for the
same Rust pin, lockfile, manifests and build scripts; the gate step lists the
build scripts next to each tracked `Cargo.toml` in `.circleci-cache-buildrs`).
The key then carries the ISO week from `.circleci-cache-week` and an epoch from
`.circleci-cache-epoch`, which a slow `main` push — or a
proven-tree-skipped push whose restored cache stamp is stale — sets to a unique
per-build value to refresh a stale cache. A PR branch saves its target cache
only when that node's compile step (clippy on node 0, the test build on nodes 1
and 2) ran past the 90 s refresh limit; a fast branch build halts before the
target save on those nodes.

Toolchains are not cached on CircleCI. Rust is installed fresh on every run, and
rustup checks components against the release manifest from static.rust-lang.org.
No CircleCI node needs Node now; `-Slice ci` and `ci-frontend` still provision it when run. If the CircleCI image already reports the exact pin,
the image's own Node is used. Otherwise, the official zip is downloaded and checked
against the SHA-256 pinned in `scripts/circleci-pinned-node.sha256`. Any pipeline can write a CircleCI cache, so
an executable toolchain is never restored from one. The build caches stay; their
trust boundary is described in `.github/CI.md`. Setup timings are written to `setup-timings-<slice>.txt` in the
`ci-timings` artifact (see `.github/CI.md`).

A push to `main` or `master`, or a merge-queue push (`gh-readonly-queue/...`),
skips the full checks when HEAD has the same tree as a
parent that is the head of a PR into `main` and whose every `ci/circleci: pr-check`
job finished green, with at least one of those jobs having run every node's
local-check slice. On a `main` skip, the nodes that refresh the target cache
still run a cache-age check instead of halting (see `.github/CI.md`); `master`
and merge-queue pushes halt. A PR run halted
by `CI_BUDGET_MODE` or a diff gate
reports green but doesn't count, so a docs-only or frontend-only merge runs the full checks on
`main`. The skip fails open, and a merge-queue push whose merge tree matches no
proven parent still runs the full checks.

The slice doesn't build the installer or release assets, and it doesn't prove UI behavior.

For tray, settings, float bar and other UI changes, CI is not enough. Rebuild on Windows and prove the change in the real window with CUA, or attach equivalent manual proof. `AGENTS.md` and `docs/WINDOWS_PROOF.md` describe the proof.
