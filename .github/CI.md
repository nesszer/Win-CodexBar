# CI — Win-CodexBar

Win-CodexBar separates continuous validation from release signing.

- CircleCI Windows is the primary PR and protected-branch validation path.
  Its pr-check job runs scripts/local-check.ps1 -Slice ci.
- GitHub Actions Windows is the sole canonical tag-release producer. Its
  release workflow builds, signs through SignPath, verifies the signed files,
  and creates a draft GitHub Release.
- Blacksmith Linux runs the frontend slice on PRs in
  .github/workflows/frontend-check.yml (status "Frontend check"), only when
  frontend inputs changed. See "Frontend check (Blacksmith Linux)" below.
- There is no hosted Windows fallback since 2026-12-18, when the manual
  Blacksmith Windows workflow was deleted.
- There is no interaction guard since 2026-12-19, when interaction-guard.yml
  and its script were deleted. If spam from new accounts appears, use
  GitHub's built-in interaction limits (Settings > Moderation > Interaction
  limits).
- virustotal.yml runs on GitHub-hosted ubuntu-latest when a release is
  published, or by manual dispatch for a tag. It reads the VT_API_KEY secret
  and appends VirusTotal report links to the release notes.

## CircleCI validation

.circleci/config.yml contains the pr-check workflow only. Canonical release
tags are ignored by that workflow so CircleCI cannot create a competing
release build or publisher. The validation job has no GitHub release-write
credential.

The pr-check job runs on three parallel nodes. All nodes run the same job, so
GitHub still shows one status, `ci/circleci: pr-check`:

- Node 0 runs `-Slice ci-rust-checks`: the CircleCI and release-pipeline helper
  tests, format and write-safety tests, then `cargo clippy --workspace`.
- Node 1 runs `-Slice ci-tests-a`: `cargo test --no-run --timings`, then
  `cargo test`, both for `-p codexbar-provider-kit`, `-p codexbar-providers`
  every `codexbar-providers-<group>` crate under `rust/provider-groups/` and
  `-p codexbar-desktop-gpui`.
- Node 2 runs `-Slice ci-tests-b`: the same two steps for `-p codexbar-base
  -p codexbar -p codexbar-desktop-tauri`, then the generated bridge types
  drift and orphan checks (every ts-rs export test lives in the Tauri crate).
  The two package lists live in `local-check.ps1`, and
  `circleci-pr.tests.ps1` checks that together they name every workspace
  member once. Until 2026-12-18 both nodes built every test binary and split
  the run by test path; job 2907, the last run with that layout (after the
  crate split, before this node split), spent about 7 minutes per node on
  that duplicated cold build, with the providers test binary
  alone at about 6 minutes.
- `-Slice ci-frontend` (the frontend check scope tests, then the frontend
  install, notices, lint, anti-slop checks, build and tests) no longer runs on
  CircleCI. It moved to Linux on 2026-12-17 (ADR 0007); until then it was
  node 2 and the test-b slice was node 3, which the history below refers to.
- `-Slice ci` runs every step once, in the order below: the fast checks,
  then the frontend, then clippy and the Rust tests. Fork validation and
  local runs use it.

The test nodes set the run time, because each test build has to finish before
its tests. Measured on PRs without Rust changes (2026-12-10), the warm
four-node runs took 240 s (job 2475) and 288 s (job 2476) against 305 s and
342 s for three-node runs (jobs 2470 and 2459). Node time summed over the
nodes, which is what credits follow, went from 679 to 735 s to 809 to 890 s,
or about 10 to 30% more. These are two runs each. The test build alone took
59 to 120 s between warm runs of the same tree, so it, not the test split, now
decides most of the run time. Earlier history, from 2026-12-09: two-node runs
took 326 to 545 s and three-node runs 305 to 397 s.
The test nodes run the Rust tests with `RUST_TEST_THREADS=8`. Most tests wait on
processes, sockets or timeouts, so the lib tests take about 70 s with 8 threads
instead of 84 s with 4. The 16-thread run was faster, but it slowed one
timeout-bound PTY test too much. `Get-CiSliceForNode` throws on any split other
than three nodes, so a parallelism change can't silently drop a slice.

`scripts/run-circleci-pr-check.ps1` picks the slice from `CIRCLE_NODE_INDEX`
and `CIRCLE_NODE_TOTAL`. The hosted PR check delegates to
`scripts/local-check.ps1 -Slice ci` (on CircleCI, one slice per node):

~~~powershell
powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File scripts\circleci-pr.tests.ps1
powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File scripts\release-pipeline.tests.ps1
cargo fmt --all --check
# Git Bash from Git's own install; a bare `bash` may be missing or start WSL.
$gitBash = Join-Path (Split-Path (Split-Path (Split-Path (git --exec-path).Trim()))) 'bin\bash.exe'
if (-not (Test-Path -LiteralPath $gitBash -PathType Leaf)) { throw "Git Bash not found at $gitBash" }
& $gitBash scripts/gh-safe.tests.sh
node --test .github/scripts/frontend-check-scope.test.mjs
pnpm --dir apps/desktop-tauri install --frozen-lockfile
pnpm --dir apps/desktop-tauri run notices:check
pnpm --dir apps/desktop-tauri run lint
node scripts/check-toolchain-contract.mjs
node --test scripts/check-toolchain-contract.test.mjs
pnpm --dir apps/desktop-tauri run check:anti-slop
pnpm --dir apps/desktop-tauri run test:anti-slop
pnpm --dir apps/desktop-tauri run build
pnpm --dir apps/desktop-tauri test
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-run --timings
cargo test --workspace
~~~

Fast checks run first, so a frontend or format mistake fails in about a
minute. Caches save only after a green run: keys are immutable, so a run that
fails before the Rust compile must not claim the key with an empty `target`.
Each node has its own cache keys (the node index is part of the key). Parallel
nodes that share one immutable key would race: the first finisher keeps a cache
that lacks the other node's files.

Toolchains are not cached on CircleCI. Rust is installed fresh on every run:
rustup fetches the pinned Rust version over HTTPS from static.rust-lang.org and
checks each component against that release's manifest, which comes from the
same host. No CircleCI node needs Node or Bun now; `-Slice ci` and `ci-frontend`
still provision them when run. If the CircleCI image already
reports the exact pinned version, that image Node is used as part of the trusted
base image, with no download. Otherwise, the official zip is downloaded fresh
and checked against the SHA-256 pinned in `scripts/circleci-pinned-node.sha256`
before it is extracted. Bun works the same way, with its version in `.bun-version`
and its SHA-256 in `scripts/circleci-pinned-bun.sha256`. Any pipeline can write a
CircleCI cache, so an executable toolchain is never restored from one. Setup
seconds are written to
`setup-timings-<slice>.txt` in the `ci-timings` artifact.

The build caches (`pr-check-target-v6` and `pr-check-cargo-v2`) still
restore code that later runs execute: build-script and proc-macro binaries and
crate sources. They are kept on
purpose (decided 2026-12-09) because of where the trust boundary sits:
- Only people with push access can start a pipeline that writes them. Fork PRs
  never run on CircleCI.
- The job holds no secrets, and nothing it builds ships.

The worst a planted cache can do is fake a green `pr-check`. If either is
suspect, bump both key prefixes together (for example `pr-check-target-v6` to
`-v7` and `pr-check-cargo-v2` to `-v3`). A restored target cache runs build
scripts and proc macros, and those can write into the Cargo registry that the
same job saves later, so bumping only one prefix is not enough. The bump only
protects runs whose config has the new prefixes: the old caches stay in place,
and a run on a commit without the bump still restores them. Cancel runs that
started before the bump, and merge `main` into open branches before trusting
their next green check.

The target cache also keeps incremental state for workspace crates
(`CARGO_PROFILE_DEV_INCREMENTAL=true`; dependencies stay non-incremental). Its
key is `pr-check-target-v6-<node>-<scope>-<rust>-<lock>-<manifests>-<build scripts>-<week>-<epoch>`.
The gate step writes `.circleci-cache-scope`. It holds `main` on a non-PR
`main` push and `branch:<name>` on every other branch, `master` included
because it is unprotected. The step also always writes `main` to
`.circleci-cache-scope-main`.

The gate step also writes `.circleci-cache-buildrs`: the build scripts next to
each tracked `Cargo.toml`, either an explicit `build =` line or a sibling
`build.rs`. Adding or removing a build script changes a crate's build hash
without touching `Cargo.lock` or a manifest (#1255, jobs 2599/2600), so keys
1-3 and the save key checksum it and such a change misses the stale cache.
Keys 4-5 leave it out so a build-script change still restores `main`'s
dependencies.

Restores try these keys in order:
1. The branch's own scope for the same node, Rust pin, lockfile, manifests,
   build scripts and ISO week (from `.circleci-cache-week`).
2. The `main` scope with the same week.
3. The newest `main`-scope state for the same manifests and build scripts,
   then lockfile, then Rust pin.

`v6` replaced `v5` on 2026-12-11. Branch caches saved before #1255 still had
`rust/build.rs`, and the build script is part of `codexbar`'s build hash. So a
branch that merged #1255 matched its old weekly key (same lockfile and
manifests), but found only `codexbar` outputs with the wrong hash. It rebuilt
the library cold, 158–233 s plus 257–385 s for the library tests (jobs 2599 and
2600), and couldn't replace the immutable key until the week rolled over. The
`v5`/`v4` fallbacks were removed on 2026-12-13, once `main`'s `v6` caches
existed on every node.

A branch saves at most once per week per node, Rust pin, lockfile,
manifests and build scripts: a change to any of those, or a new week, misses key 1 and allows
one more save. Unique epochs are for `main` only, so `master` follows the same
rule.
There is no older-week fallback in the branch's own scope, so a branch's first
push of a new week restores from `main`.

The scope checksum sits right after the node index, so through the stock
config `main` never restores a `v6` cache that a PR branch saved, and PR
branches save only into their own scope. This is not a hard boundary: CircleCI
runs the branch's own `.circleci/config.yml` and gate scripts, so a pusher who
edits them can still write any key, as before.

A branch also prefers its own save from this week, even after it merges a
much newer `main`, so its first restore after that merge can be stale.

The saved key also ends with an epoch from `.circleci-cache-epoch`. It is
`base` except on a `main` push whose Rust compile step ran past its limit
(clippy over 90 s on node 0, the test build over 90 s on node 1) or that the
proven-tree gate sent to a cache-age check. Such a push saves its state under
a unique epoch — the UTC time to the minute plus the CircleCI build number — so
every slow `main` run saves. Before 2026-12-10 the epoch was the UTC date and
6-hour block: the first save in a block took the immutable key, so later slow
builds in that block (jobs 2509 and 2510) could not save. Later runs restore the
newest key under the week prefix. That restore key ends in a dash: CircleCI
prefers an exact match over a newer prefix match, and job 2438 kept restoring an
older exact week key until the dash made key 1 a pure prefix. Every save also
writes `target/.circleci-cache-stamp` with the UTC build time, which the
cache-age check reads. The gate reads GitHub statuses for
`CBX_GITHUB_REPO`, set in the config: until 2026-12-10 it built the repo from
`CIRCLE_PROJECT_USERNAME`/`REPONAME`, which name the CircleCI org, so every
lookup got a 404 and every merge ran the full checks. Without the epoch, every
run restored the first save of the week; on 2026-12-09 node 1's test build grew
from 160 s to 450 s within a day as `main` moved on. A refresh costs about 290 s
and 2.1 GiB of upload on node 1, and 30 s and 1.1 GiB on node 0 (job 2436). PR
branches never add an epoch. The test build limit was 220 s until 2026-12-10. A
fresh build then took 55-61 s and an aged week cache 108-186 s, so the limit
never fired; it is now 90 s.

A PR branch saves its target cache only when that node's compile step (clippy
on node 0, the test build on nodes 1 and 2) ran past the same 90 s limit; the
provision step writes the decision to `.circleci-target-save`. A fast branch
build halts before the target save, after the artifacts upload, so a small PR
skips the 1.3 GiB, 45-67 s target saves on the two test nodes and the 0.7 GiB one
on node 0. The registry save still runs before
the halt; their lockfile keys usually exist already, so they upload nothing.

Before the save, `Remove-StaleIncrementalSessions` deletes every incremental
session except the newest of each crate. rustc loads only the newest, and each
build leaves the previous one behind, which almost doubled the cache. On node 1
the target fell from 7.7 GB to 5.2 GB, the upload from 2.2 GiB to 1.3 GiB and
the restore from 52 s to 35 s; an incremental rebuild of `codexbar` from the
pruned state took 56 s, as before (jobs 2450 and 2451). The saving reaches a run
only after the next save, so a week's cache saved before this change stays full
size until the week or epoch changes.

A fresh checkout gives every source file a new mtime, and cargo decides
freshness by mtime, so without help every workspace crate rebuilds on every job
even when no Rust changed. The provision step therefore keeps
`target/.circleci-source-manifest`: the SHA-256 and exact mtime (in ticks) of
every git-tracked file under `rust/`, `apps/desktop-tauri/src-tauri/`, `vendor/`,
`.cargo/` and the root `Cargo.*` files.
- **Restore.** The step reads and deletes the restored manifest before cargo
  runs. For each file in the checkout's own list (never the manifest's paths)
  whose current hash matches, it sets the saved mtime back.
- **Changed files still rebuild.** A changed or unlisted file keeps the
  checkout time, so cargo still rebuilds what depends on it.
- **Added or removed files rebuild everything.** If a regular file was added or
  removed since the save, nothing is restored. A macro that scans a folder at
  compile time never lists the folder in cargo's dep-info, so a new file there
  would otherwise go unnoticed. `static_loader!` over `rust/src/locale` is one
  such macro.
- **Save.** After the slice passes, the step writes a new manifest (temp file,
  then rename) just before the save. If writing fails, the cache goes out with
  no manifest and the next job rebuilds everything.
- **What it's safe on.** Each restored file gets back exactly the content and
  mtime it had when the saved build was up to date, so cargo makes the same
  freshness decision it would have made then. The file list affects only
  speed, never safety. The guarantee covers inputs cargo tracks: source files,
  `include_str!`/`include_bytes!` files and build-script triggers. The
  2026-12-11 audit found no other compile-time file reads in `codexbar`. The
  desktop crate's `generate_context!` still rebuilds every job, so check it
  before making that crate fresh.
- **Recovery.** A planted manifest is part of a planted target cache, and the
  prefix bump above covers it. A new key has no manifest, so every crate
  rebuilds.

Measured on #1255:
- **No Rust change** (job 2559, against job 2540 before this change): clippy
  went from 40–55 s to 9.5 s and the test build from 53–87 s to 20–21 s.
- **Remaining rebuild:** only the desktop test binary still rebuilds, about
  18 s. Its build script watches directories, and those still get fresh times.
- **Changes still rebuild:** a fixture-only change (job 2560) and one break
  per Rust node (job 2562) rebuilt `codexbar` and failed as expected.
- **Cost:** the restore takes 1–9 s and the manifest write under 1 s per node.
- **Wall time:** the job takes about as long as before (233 s in job 2540; 221
  and 268 s in jobs 2559 and 2564). Node 2 (`ci-frontend`, 140–226 s) is the
  longest node, so the gain is compute on the Rust nodes, not a faster check.

Folders under `rust/`, `apps/desktop-tauri/src-tauri/`, `vendor/` and
`.cargo/` get the newest mtime among their tracked contents after the file
restore, but only when the file set matches. Every tracked file in those folders
is in the manifest. Folders above the two single frontend files below are left
alone, because they hold files the manifest doesn't list. A build script that watches a
folder (`rerun-if-changed=src` in the desktop crate) compares that folder's
newest mtime, folders included, against its last run. A changed file inside
still makes every folder above it fresh.

The manifest also lists the frontend files the desktop crate embeds with
`include_str!` (`apps/desktop-tauri/src/styles/tray-panel.css`,
`apps/desktop-tauri/src/styles/tokens-and-forms.css`,
`apps/desktop-tauri/src/surfaces/tray-card-dark.css` and
`apps/desktop-tauri/src/lib/trayScale.ts`). They are listed one by one, so other
frontend files can come and go without breaking the file-set match.
`scripts/circleci-pr.tests.ps1` fails when a crate embeds a file that the
manifest doesn't list. Probes on #1257 rebuilt the desktop crate for a
`tauri.conf.json` change and a capability change. An icon change rebuilt
nothing, because `generate_context!` embeds the bundle icons without telling
cargo, so the desktop `build.rs` now watches `rust/icons`.

Before the save, `Remove-StaleWorkspaceOutputs` deletes older generations of the
workspace crates' outputs. The `codexbar` hash changes whenever `Cargo.lock` or
other inputs change, and nothing removed the old `.rlib`, test `.exe` and
incremental folders, so the cache grew from 1.3 GiB to 3.3 GiB in a day (job
2572: `incremental` 7.66 GiB, `deps` 3.53 GiB on node 1). It acts only when
this job rebuilt the `codexbar` library, because then every current workspace
output was rewritten after the job started, and it deletes only workspace
outputs older than that. The library is identified by its
`.fingerprint/codexbar-<hash>/lib-codexbar` entry, which no other unit writes.
Output names can't identify it: in clippy's check mode the lib test, binary and
binary test outputs are also named `libcodexbar-<hash>.rmeta`, so a test-only
change would otherwise prune the current library on node 0. Deleting a build output can only cost a rebuild.

`rust/build.rs` was removed with it: it embedded a `GIT_COMMIT` that nothing has read
since the old native UI went, and it rebuilt `codexbar` on every commit.

CI builds use `CARGO_PROFILE_DEV_DEBUG=0` (no PDB files, faster MSVC links) and
`CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER=rust-lld.exe`. Both are set only in
the CircleCI job; release builds are not affected. A backtrace captured in a CI
test run has no symbols. The Rust toolchain installs with rustup's `minimal`
profile plus `rustfmt` and `clippy`.

Each node writes `step-timings-<slice>.txt` (seconds per step) and, when cargo
produced one, `cargo-timing.html` to `~/ci-timings`. CircleCI stores that folder
as the job artifact `ci-timings`, including when a step fails.

PR diff gates: after the budget and scope gates, a PR pipeline diffs its base
against HEAD (`--no-renames`) and halts all three nodes green when every
changed file is docs-only (`docs/**`, `**/*.md`) or — the frontend-only gate —
frontend-only: docs paths plus `apps/desktop-tauri/src/**`, the frontend
`package.json` and `pnpm-lock.yaml`, `vite.config.*` (both except the
never-skip files below), `vitest.config.*`,
`eslint.config.*`, `tsconfig*.json`, `proof.html`, `index.html`, and the
`apps/desktop-tauri` `scripts/`, `tools/` and `public/` folders. Anything else,
including `src-tauri/`, `oxlint.config.ts`, `pnpm-workspace.yaml`, `.npmrc` and
build output, runs the checks. A never-skip list overrides the frontend
folders: `src/types/generated/` (the committed bridge-types step rewrites it),
`src/lib/currencyCatalog.generated.ts` (a Rust test reads it) and every file a
Rust crate embeds through `include_str!`/`include_bytes!`, computed at CI time
— today `src/lib/trayScale.ts`, `src/styles/tray-panel.css`,
`src/styles/tokens-and-forms.css` and `src/surfaces/tray-card-dark.css` under
`apps/desktop-tauri`, plus `apps/desktop-tauri/vite.config.ts` and
`apps/desktop-tauri/package.json`, which the release-pipeline helper tests
read. The frontend itself is still checked on Linux by
`frontend-check.yml`, so a skipped PR keeps its frontend coverage. 34 of 339
merges in the 90 days to 2026-12-17 were frontend-only, and each waited about
10 minutes for a Rust gate its diff can't change. The halt reports success
with the reason, like every gate halt; `main`, `master` and merge-queue pushes
never take either diff skip, and an unknown base or any scan error fails open
to the full checks.

Main-push skip: a push to `main` or `master`, or a merge-queue push
(`gh-readonly-queue/...`), skips the full checks when HEAD has the same git
tree as one of its parents, that parent is the head of a PR into `main` or
`master`, and every CircleCI job that reported `ci/circleci: pr-check` on it
finished green. A branch-push pipeline halts green under the same status
name, so one green job is not enough: a PR job still running or failed blocks the
skip. A green status is not proof on its own, because every gate halt (budget-off,
docs-only, frontend-only, proven tree, scope) also reports green — and so does a cache-age
check that found the target cache fresh. At least one of those jobs must
have run every node's slice: the gate follows the status link to the CircleCI job
(public v2 and v1.1 reads in the project pinned by `CBX_CIRCLECI_PROJECT`) and
needs that job to be pr-check in the workflow and at the commit the status names,
finished green (`success` or `fixed`), with one green action per node on the step named "Provision pinned toolchain, run this node's
local-check slice, prepare the target cache". `scripts/circleci-pr.tests.ps1`
fails if `config.yml` renames that step. Jobs from a branch whose `config.yml` used
an older step name don't count. The skip runs after the budget and scope gates and
fails open: any git, API or rate-limit error runs the full checks, and the log says
why. Merge-queue pushes (`gh-readonly-queue/...`) take the same skip when the
queue merge's tree equals a parent's: 87 of 186 merges to `main` from
2026-12-03 to 2026-12-17 (merge tree equal to the PR head tree)
rebuilt an already-passed tree at 7-21 minutes and three Windows nodes each;
every other queue push past the budget gate runs the full checks. PR builds never take this skip.
Cost: merging a docs-only or frontend-only PR (which halted at a diff gate)
runs the full checks on its `main` push. Limit: the gate guards against PR runs that halted
before the checks, not against a reviewed tree whose scripts behave differently on
PR runs; the gate and the project pin are part of that same tree.

On a proven-tree skip of a `main` push, the nodes whose slice refreshes the target cache
(`ci-rust-checks`, `ci-tests-a`, `ci-tests-b`) do not halt: the gate writes
`.circleci-refresh-check` holding this job's `CIRCLE_WORKFLOW_JOB_ID`, and the
slice step honors it only on a non-PR `main` build whose job id
matches, so a marker committed to the tree never skips a slice. It then reads the restored
`target/.circleci-cache-stamp`. A stamp from the same UTC date and 6-hour block
as now means the cache is fresh, so the node halts and no save runs; a missing
or stale stamp runs the slice as normal and saves under a unique epoch
(`-RefreshCheck`). Unsplit runs halt as before. A refresh-check job counts
as proof for a later skip only when every node ran its slice.

CircleCI's GitHub App trigger and auto-cancel settings live outside the
repository. Keep PR, default-branch, and budget rules there; do not add a
second tag trigger. Merge-queue builds (`gh-readonly-queue/...` pushes) need
the "Pushes to merge queues" trigger turned on there; the scope gate runs
them as full checks, never as docs-only or frontend-only skips, and the proven-tree gate above
can still halt one whose merge tree already passed.

## Fork pull requests

CircleCI GitHub App pipelines never fire for pull requests from forks, and
this project does not trigger hosted CircleCI runs any other way (no API
token). Validate a fork PR locally instead:

1. Read the whole diff first, including build.rs, Cargo and package
   manifests, scripts and tests. Building and testing a fork runs its code.
2. Run the check in a disposable, credential-free Windows environment, such
   as Windows Sandbox or a throwaway VM. It must have no GitHub, CircleCI,
   SignPath or provider logins, and no access to your profile. A worktree on
   your own machine is not isolation.
3. In that environment, fetch the head (`git fetch origin pull/<number>/head`),
   check it out (`git checkout --detach FETCH_HEAD`), and run the commands
   listed under "CircleCI validation" above one by one. Take the list from
   main's copy of scripts/local-check.ps1, and don't run either copy of that
   script; the fork can change its own.
4. Post the result on the PR. The PR has no `ci/circleci: pr-check`, so a
   maintainer merges it with an admin override.

## Code review

CodeRabbit automatically reviews every non-draft PR into `main` with the
settings in .coderabbit.yaml. PRs into other bases, such as micro PRs into
`port/upstream-*`, get no automatic review; comment `@coderabbitai review`
once the PR is ready if it needs one. It uses AGENTS.md as its guidelines and runs blocking
pre-merge checks for provider data siloing, secret handling and new
dependencies. It approves a PR once its comments are resolved; maintainers
still merge. It does not build or test anything, and it does not replace UI
proof on a fresh Windows build.

OSS reviews are rate limited per author per repository: about 4 per
rolling hour for this project's main author. Every PR open, push,
ready-for-review and `@coderabbitai review` spends one; a push during a
running review spends one and discards the earlier result. So drafts are
skipped, a title containing WIP is skipped, and incremental reviews pause
after 2 reviewed commits (one push can hold both); after that, comment
`@coderabbitai review` for the final pass. Keep a PR in draft until the
local check is green, push each round of fixes once, and don't push while
the `CodeRabbit` check is pending. Comment `@coderabbitai rate limit` to see when the next review
is free; it spends a chat message, not a review.

A green `CodeRabbit` check doesn't mean the PR was reviewed: skipped and
rate-limited reviews also end green or neutral. Unless an Opus
fallback review (below) covers the head commit, before merging confirm a
review by `coderabbitai[bot]` exists on the head commit, it was submitted
after the latest "Review limit reached" comment was last updated (that
comment is edited in place), and no review thread is unresolved. A
re-review that finds nothing new posts only a "Review finished" comment, not
a review; that comment counts as the head-commit review when it is newer
than the last push and the latest limit comment. To close an outdated
thread CodeRabbit left open, reply `@coderabbitai resolve` in that thread; a
top-level `@coderabbitai resolve` closes every CodeRabbit thread, so use it
only once each finding is fixed or answered.

When CodeRabbit reports "Review limit reached", don't wait for the reset. Have
a fresh Opus agent, not the one that wrote the change, review the PR instead:

1. Give it the full diff against `main`, AGENTS.md, and the path instructions
   and pre-merge checks in .coderabbit.yaml. It only reads; it doesn't edit.
2. It reports each finding with the file, line and failure it causes, or says
   there are none.
3. Fix or answer every finding, then post the result as a PR comment that says
   "Opus fallback review" and names the head commit it covers. After a later
   push, the same kind of review must cover the new commits.

That comment replaces the CodeRabbit review in the merge gate. A green
`ci/circleci: pr-check`, "Frontend check" when it runs, resolved threads and UI
proof are still required. If CodeRabbit requested changes on an earlier commit,
resolve those findings first; the fallback doesn't override them.

Some PRs get no review even when asked: a PR that only changes files
CodeRabbit excludes by default, such as `pnpm-lock.yaml`, ends with "No
files to review". For those, and for non-`main` PRs nobody asked to review,
the merge gate is a green `ci/circleci: pr-check` plus an explicit merge
approval from a maintainer in that PR. A posted local-check result replaces
the hosted check only where it doesn't run, as for fork PRs below.

New issues get an automatic CodeRabbit context comment; comment
`@coderabbitai plan` on an issue for an implementation plan.

## GitHub Actions release path

.github/workflows/release.yml runs only for canonical vX.Y.Z tag pushes on a
GitHub-hosted Windows runner. It:

1. freezes the tag commit SHA and runs release preflight;
2. requires the SignPath credentials before building;
3. builds the three release artifacts;
4. uploads exactly the installer, portable executable, and CLI ZIP to GitHub
   Actions for SignPath;
5. waits for release-signing to complete;
6. verifies Authenticode on both executables and the CLI inside the ZIP;
7. emits the final six assets and manifest from signed bytes; and
8. creates or updates a draft release with the hash-safe publisher.

A signing failure stops the workflow. It cannot publish unsigned assets. The
manual signpath-test.yml workflow uses test-signing, retains its final bundle
as an Actions artifact, and never publishes a release.

The manual unsigned-release-build.yml workflow builds the three programs for an
unsigned interim release from a commit on main on separate runners, then
packages the six files in one last job and keeps them as an Actions artifact. It
has read-only permissions and can't publish. Its checks are
`node --test scripts/unsigned-release-workflow.test.mjs` and, on a Windows
machine, `scripts\release-build-parts.tests.ps1`.

The production workflow requires SIGNPATH_API_TOKEN as its only SignPath
repository secret. The organization ID, project slug, release-signing and
test-signing policy names, and codexbar-installer artifact configuration are
reviewed workflow values. Set the nonsecret Actions variable
SIGNPATH_RELEASE_CERT_THUMBPRINT after the production certificate is issued;
the finalizer rejects any signed file whose thumbprint differs.

GitHub Actions must have actions: read and contents: write for the production
workflow. The test workflow has contents: read and actions: read. SignPath
origin verification also requires the GitHub.com trusted build system to be
linked to the project and the SignPath GitHub App to have repository access.

## Budget and safety boundary

CircleCI remains the recurring Windows validation cost. The tag release path is
in GitHub Actions because SignPath verifies GitHub-hosted build provenance.
There is no parallel CircleCI tag build.

Keep the existing CircleCI budget gates, cache reuse, and auto-cancel settings.
There is no hosted Windows fallback since 2026-12-18. An independent Windows
result comes from a local `-Slice ci` run on a Windows host or on the Parallels
VM (`scripts/vm.sh`).

## Frontend check (Blacksmith Linux)

`.github/workflows/frontend-check.yml` runs `scripts/local-check.ps1 -Slice
ci-frontend` under pwsh on `blacksmith-2vcpu-ubuntu-2404` (ADR 0007). Blacksmith
minutes are limited and shared with `linear-cli`, so the paid job runs only when
it can find something:

- A free `ubuntu-latest` scope job diffs the PR's merge commit against its
  first parent (`main`) with `.github/scripts/frontend-check-scope.mjs`, so a
  branch that is behind `main` is not charged for files `main` changed. The
  paid job runs only when a changed file is under `apps/desktop-tauri/` (not
  `src-tauri/`) or is one of the outside files the frontend reads (`FRONTEND_READS`: Cargo manifests and
  lockfile, NOTICE, locale files, the provider spec, bridge fixtures,
  `.bun-version`, the check's own scripts). Rust-only, docs-only and CircleCI-only PRs skip it. Any
  error fails open and runs the check. `frontend-check-scope.test.mjs` fails
  when a frontend file reads a new `rust/` or `src-tauri/` path the list
  doesn't cover.
- When both shards pass on a same-repository PR, the status job saves a marker
  named after a SHA-256 of the frontend inputs. A later push to that PR with the
  same inputs skips the shards. The key also covers `rust/src/locale.rs`,
  `apps/desktop-gpui/Cargo.toml` and the vendored crates. Fork PRs, manual runs
  and "Re-run all jobs" ignore the marker, and a cache error runs the check.
- The scope job also runs `scripts/check-toolchain-contract.mjs` and its tests on
  every PR, so a contract failure turns the status red even on a Rust-only PR.
  When a change touches `.github/scripts/` or `frontend-check.yml`, it also runs
  `frontend-check-inputs.test.mjs`, so those tests never use paid minutes.
- Merge-queue runs skip the paid job: strict branch protection already ran it
  on the PR merged with the current `main`.
- Fork PRs run on the free `ubuntu-latest` runner, never on Blacksmith.
- Vitest is split over two parallel jobs ("Frontend shard 1/2" and "2/2", set
  through `FRONTEND_TEST_SHARD`, which only `-Slice ci-frontend` reads). Shard 1 runs every frontend step and its half
  of the tests; shard 2 runs the install and the other half.
  Only shard 1 sets up Cargo and Bun, and it downloads Rust only when the
  runner image's Cargo can't read the manifests. The small "Frontend
  check" job on the free runner is the required status: it passes when both
  shards passed or were skipped, so the status never blocks a PR that doesn't
  need the check.
- `CI_BUDGET_MODE=off` skips the whole workflow, the status job included, so
  no runner starts.
- **Out of Blacksmith minutes:** set the Actions variable
  `FRONTEND_CHECK_RUNNER` to `ubuntu-latest`. Every run moves to GitHub's free
  runner with no code change; unset it to move back. Protect main and the canonical vX.Y.Z tag namespace.

v0.60.3 is an immutable unsigned release from before the SignPath cutover.
Do not replace its assets. The first signed release is the next normal version
after SignPath production onboarding is complete.

## Local checks

Release-pipeline helper tests run automatically in the `ci` and
`ci-rust-checks` slices. Use the standalone command below for a focused rerun.

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\release-pipeline.tests.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\install-release-prerequisites.ps1 -AssertOnly
~~~
