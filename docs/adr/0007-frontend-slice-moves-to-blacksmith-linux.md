# ADR 0007: Frontend slice moves to Blacksmith Linux

Date: 2026-12-17
Status: Accepted. Amends ADR 0005 (which CircleCI nodes run which slice).

## Context

CircleCI Windows ran `pr-check` on four nodes, one of them the
`ci-frontend` slice: guard script tests, pnpm install, notices, Oxlint,
anti-slop checks, `tsc` and Vite build, and Vitest. None of it needs Windows,
and that node took 140 to 226 s of Windows compute on every PR (`.github/CI.md`).
Blacksmith Linux minutes are cheaper and faster than CircleCI Windows, but the
allowance is limited and shared with `linear-cli`, and it ran out once before
(ADR 0005).

## Decision

- `.github/workflows/frontend-check.yml` runs `scripts/local-check.ps1 -Slice
  ci-frontend` under pwsh on `blacksmith-2vcpu-ubuntu-2404`, the cheapest
  Blacksmith Linux runner. The status is "Frontend check".
- CircleCI `pr-check` drops to three nodes: `ci-rust-checks`, `ci-tests-a`
  and `ci-tests-b`. Its pnpm cache steps go.
- To protect the allowance, the paid job runs only on PRs to `main` whose diff
  touches a frontend input (`.github/scripts/frontend-check-scope.mjs`, decided
  on a free `ubuntu-latest` job, failing open). It skips merge-queue runs and
  runs fork PRs on `ubuntu-latest`. A skipped job reports success.
- The Actions variable `FRONTEND_CHECK_RUNNER` overrides the runner. Setting it
  to `ubuntu-latest` moves every run to GitHub's free runner when the
  Blacksmith allowance is out.
- `local-check.ps1` frontend steps use forward-slash paths so the slice runs on
  Linux and Windows alike. `-Slice ci` still runs every step.

## Consequences

- Each PR that changes the frontend costs a few Blacksmith Linux minutes and
  saves one CircleCI Windows node; Rust-only and docs-only PRs cost no Blacksmith
  minutes.
- Branch protection must require "Frontend check" next to
  `ci/circleci: pr-check`, added after this change merges.
- The scope list can miss a new outside file the frontend reads. The scope test
  scans frontend sources for `rust/` and `src-tauri/` reads to catch that.
- The frontend runs on Linux, not WebView2's Windows host. It never covered
  native behaviour; the CUA loop in `AGENTS.md` still does.
- Node 2 now runs `ci-tests-b` and first restores the old frontend node's
  near-empty target cache. Its stamp is missing, so the refresh path rebuilds and
  saves a full cache once.
