# Win-CodexBar CI and release delivery

## Responsibilities

CircleCI is the primary hosted Windows validation system. Its
pr-check workflow runs the canonical scripts/local-check.ps1 -Slice ci contract
for pull requests and protected branch pushes. CircleCI does not build or
publish release tags.

GitHub Actions is the sole canonical release producer. The tag workflow in
.github/workflows/release.yml runs on a GitHub-hosted Windows runner, because
SignPath's GitHub trusted-build integration verifies that the build and the
uploaded signing artifact came from GitHub Actions.

The manual .github/workflows/signpath-test.yml workflow exercises the same
three-file signing bundle with the fixed test-signing policy. It retains the
verified result as a workflow artifact and never creates or modifies a GitHub
Release.

## Production release flow

A maintainer creates a protected canonical tag such as v0.60.4 on main. The
tag workflow then performs this sequence:

1. Check out the exact tag and freeze its full 40-character commit SHA.
2. Run scripts/release-preflight.ps1 to validate the canonical repository,
   tag/SHA identity, main ancestry, and every committed version file.
3. Fail immediately if the required SignPath credentials are absent.
4. Build fresh unsigned artifacts with the existing Windows release builder.
5. Create a signing input containing exactly these top-level files:
   - CodexBar-X.Y.Z-Setup.exe
   - CodexBar-X.Y.Z-portable.exe
   - CodexBarCLI-vX.Y.Z-windows-x64.zip
6. Upload that directory as a GitHub Actions artifact and submit it to the
   pinned codexbar-installer configuration and release-signing policy.
7. Wait for SignPath to finish. Denial, timeout, approval failure, origin
   verification failure, missing output, or any malformed output fails the job.
8. Verify Authenticode on both top-level executables and on codexbar-cli.exe
   inside the returned CLI ZIP.
9. Build a new final bundle only from the verified SignPath files, compute all
   three SHA-256 sidecars after signing, and regenerate release-manifest.json.
10. Validate the exact six publishable assets, hashes, byte counts, and sidecars.
11. Run scripts/publish-github-release.ps1, which creates or updates a draft
    release without replacing divergent assets. A maintainer publishes the
    draft manually after review.

The unsigned build tree, SignPath output, and final bundle are separate. There
is no unsigned fallback after a signing failure.

The final public asset set is:

- CodexBar-X.Y.Z-Setup.exe and its .sha256 sidecar
- CodexBar-X.Y.Z-portable.exe and its .sha256 sidecar
- CodexBarCLI-vX.Y.Z-windows-x64.zip and its .sha256 sidecar

release-manifest.json is retained for verification but is not a publishable
release asset.

## SignPath onboarding boundary

The repository wiring can be reviewed before production signing is enabled.
Do not create a production tag until the SignPath project has a valid
release-signing policy, an issued production certificate, the GitHub.com
trusted build system linked to the project, the SignPath GitHub App installed
with repository access, and the repository secrets configured.

The production policy is intentionally fail-closed. v0.60.3 remains the
immutable unsigned release created before this cutover. The first signed
production release is the next normal version, such as v0.60.4.

After the manual test-signing run, inspect the origin value reported by
SignPath before narrowing the policy's allowed branch names. Do not guess the
branch value from the tag name.

## Unsigned interim releases

Until SignPath production signing works, the tag workflow stops at its signing
configuration check and publishes nothing. v0.70.0 and v0.85.0 shipped unsigned
through this manual path instead:

1. Merge the release pull request (version files plus the changelog entry) and
   note the full merge commit SHA on main. Wait for main's CircleCI to pass.
2. Build from that exact commit with the manual workflow
   `.github/workflows/unsigned-release-build.yml`. Only GitHub Actions can read
   the Sentry upload token, so this is the build with symbolicated error reports:

   ~~~powershell
   gh workflow run unsigned-release-build.yml --repo nesszer/Win-CodexBar --ref main -f tag=vX.Y.Z -f sha=<full-40-character-sha>
   ~~~

   The workflow checks the tag and the commit first. It refuses a commit that
   isn't on main, and a commit from before the split release build. Then it
   builds the Tauri desktop, GPUI desktop and CLI programs at the same time on
   separate runners. One last job checks that each program's commit and SHA-256
   match what its build recorded, then packages the six files and their
   manifest. It publishes nothing. The six assets, the manifest and the logs
   are kept for 14 days as the artifact `codexbar-unsigned-vX.Y.Z`. The three
   `codexbar-unsigned-part-*` artifacts are intermediate files and are never
   released. Dependencies are not cached between runs, because a poisoned cache
   in a release build is worse than a slow build. Download the final artifact
   with `gh run download <run-id> -n codexbar-unsigned-vX.Y.Z -D <folder>`,
   recompute each hash and compare it with its sidecar. For a trial build, add
   `-f error_reporting=false`: it leaves Sentry out, its artifact name ends in
   `-trial`, and it may use the last release's tag, since `main` keeps that
   version until the next bump. Never release a trial build.

   The local release builder makes the same files without error reporting,
   unless the Sentry variables are set. It needs
   Node 24 and the pnpm version pinned by `packageManager` in
   `apps/desktop-tauri/package.json`; `install-release-prerequisites.ps1`
   sets both up, and `-AssertOnly` only checks them. The builder runs pnpm
   from the app folder, stops if another pnpm version answers there, and sets
   `CI=true` so pnpm never waits for a prompt.

   ~~~powershell
   .\scripts\windows-release-build.ps1 -Ref <full-40-character-sha>
   ~~~

   It writes the installer, the portable exe, the portable zip
   (`CodexBar-<version>-portable.zip`, not uploaded yet) and the CLI zip, each
   with a `.sha256` sidecar, to `<WorkRoot>\assets`. Recompute each hash and compare
   it with its sidecar before uploading. Add `-SmokeInstall` only on a
   disposable Windows VM: it stops CodexBar, installs over an existing install
   and then uninstalls it.
3. Check the tag first. `gh release create` reuses an existing `vX.Y.Z` tag and
   ignores `--target` then. If the tag exists, it must point to the build SHA;
   if it points elsewhere, stop and resolve that before going on. Then create
   the tag and a draft release on that commit, with the six assets.
   Use the title `Win-CodexBar X.Y.Z` and the changelog entry as the body (see
   NOTES_TEMPLATE.md):

   ~~~powershell
   gh release create vX.Y.Z --repo nesszer/Win-CodexBar --target <sha> --draft --title "Win-CodexBar X.Y.Z" --notes-file notes.md <six asset paths>
   ~~~

4. Download the draft's assets, compare their hashes with the sidecars, then
   publish the draft. Keep the unsigned-artifacts footer in the notes.
   Publishing starts `.github/workflows/virustotal.yml`, which rewrites
   everything after the `<!-- virustotal -->` marker in the release notes, so
   keep that section last.
5. The tag push also starts `.github/workflows/release.yml`. While the SignPath
   credentials (`SIGNPATH_API_TOKEN`, `SIGNPATH_RELEASE_CERT_THUMBPRINT`) are
   missing, it fails at "Verify SignPath production configuration", before it
   builds or uploads anything; that failure is expected. A failure at any other
   step means the credentials exist but signing is not ready: read that run
   before publishing, and check that it left no draft or assets behind.

## Local checks

Run the dependency-free release checks:

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\release-pipeline.tests.ps1
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\install-release-prerequisites.ps1 -AssertOnly
~~~

The build and preflight helpers accept explicit tag and SHA values:

~~~powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\release-preflight.ps1 -Tag vX.Y.Z -Sha <full-40-character-sha>
powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\circleci-release-build.ps1 -Tag vX.Y.Z -Sha <full-40-character-sha>
~~~

The second script retains its historical filename for compatibility; the
release workflow passes all identity values explicitly and does not depend on
CircleCI environment variables.

## Administrator setup

Configure SIGNPATH_API_TOKEN as the only SignPath GitHub Actions repository
secret. The workflow pins the reviewed organization ID, project slug,
release-signing/test-signing policies, and codexbar-installer configuration in
source. After SignPath issues the certificates, set the nonsecret Actions
variable SIGNPATH_RELEASE_CERT_THUMBPRINT; production verification requires
it and compares all three signed executables against it.
- GITHUB_TOKEN is provided by GitHub Actions

The workflow pins release-signing, test-signing, and codexbar-installer in
reviewed source. The policy slug is not selected by a mutable secret.

Keep CircleCI credentials and release contexts disabled for tag publication.
CircleCI only needs its existing validation configuration and CI budget
settings. Protect main and the canonical vX.Y.Z tag namespace so only
authorized maintainers can create release tags.
