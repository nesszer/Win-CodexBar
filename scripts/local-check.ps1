#Requires -Version 5.1
param(
    [switch]$Rust,
    [switch]$Tauri,
    [switch]$Frontend,
    [switch]$Format,
    [switch]$Clippy,
    [switch]$ReleaseDoctor,
    [switch]$All,
    [string]$Version = "",
    [ValidateSet("ci", "ci-rust-checks", "ci-frontend", "ci-tests-a", "ci-tests-b")]
    [string]$Slice = ""
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = "Continue"

$RepoRoot = Split-Path -Parent $PSScriptRoot

# Timed steps of a -Slice run: name and seconds, printed and optionally written at the end.
$script:StepTimings = New-Object System.Collections.Generic.List[object]

function Invoke-Step {
    param(
        [string]$Name,
        [string]$FilePath,
        [string[]]$ArgumentList
    )

    Write-Host ""
    Write-Host "==> $Name" -ForegroundColor Cyan
    $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        & $FilePath @ArgumentList
        if ($LASTEXITCODE -ne 0) {
            throw "$Name failed with exit code $LASTEXITCODE"
        }
    } finally {
        Add-StepTiming -Name $Name -Stopwatch $stopwatch
    }
}

# Records one timed step. Called from finally blocks so a failing step is timed too.
function Add-StepTiming {
    param(
        [string]$Name,
        [System.Diagnostics.Stopwatch]$Stopwatch
    )
    $Stopwatch.Stop()
    $script:StepTimings.Add([pscustomobject]@{
        Name = $Name
        Seconds = [math]::Round($Stopwatch.Elapsed.TotalSeconds, 1)
    })
}

# Runs one block as a timed step (the two parts of the bindings check use it).
function Invoke-TimedBlock {
    param(
        [string]$Name,
        [scriptblock]$Block
    )
    $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    try {
        & $Block
    } finally {
        Add-StepTiming -Name $Name -Stopwatch $stopwatch
    }
}

# Prints the step timing table of a -Slice run. With CI_TIMINGS_DIR set, also writes
# step-timings-<slice>.txt and cargo's timing report there. Unset means no files.
function Write-StepTimings {
    param([Parameter(Mandatory = $true)][string]$Slice)

    if ($script:StepTimings.Count -eq 0) { return }
    $rowFormat = "{0,-48} {1,10}"
    $lines = New-Object System.Collections.Generic.List[string]
    $lines.Add(($rowFormat -f "step", "seconds"))
    $total = 0.0
    foreach ($timing in $script:StepTimings) {
        $total += $timing.Seconds
        $lines.Add(($rowFormat -f $timing.Name, $timing.Seconds.ToString('0.0', [System.Globalization.CultureInfo]::InvariantCulture)))
    }
    $lines.Add(($rowFormat -f "total", $total.ToString('0.0', [System.Globalization.CultureInfo]::InvariantCulture)))
    Write-Host ""
    Write-Host "==> Step timings ($Slice)" -ForegroundColor Cyan
    $lines | ForEach-Object { Write-Host $_ }

    if ([string]::IsNullOrWhiteSpace($env:CI_TIMINGS_DIR)) { return }
    # Timing files are diagnostics only: a write failure must not hide the step result.
    try {
        $timingsDir = $env:CI_TIMINGS_DIR
        New-Item -ItemType Directory -Force -Path $timingsDir | Out-Null
        $lines | Set-Content -LiteralPath (Join-Path $timingsDir "step-timings-$Slice.txt") -Encoding UTF8
        $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
        if (-not [IO.Path]::IsPathRooted($targetDir)) { $targetDir = Join-Path $RepoRoot $targetDir }
        $cargoTiming = Join-Path $targetDir "cargo-timings\cargo-timing.html"
        if (Test-Path -LiteralPath $cargoTiming -PathType Leaf) {
            Copy-Item -LiteralPath $cargoTiming -Destination $timingsDir -Force
        }
    } catch {
        Write-Warning "Could not write step timings to $($env:CI_TIMINGS_DIR): $($_.Exception.Message)"
    }
}

# Diagnostics only; never set it in CircleCI's config. CI job 2857 measured
# about 20 extra minutes per test node in this mode, suspected to be full
# rebuilds because cargo fingerprints RUSTC_BOOTSTRAP. The timed run relies on
# the earlier --no-run step to build examples such as fake_grok_acp.
# CBX_TEST_REPORT_TIME=1 only: the "Rust tests (workspace)" step with libtest's
# JSON reporter and per-test times. The -Z flags reach libtest only: unit, lib,
# bin and integration targets run under '--lib --bins --tests' and doctests
# stay in their own step (rustdoc would reject the -Z flags). cargo's stdout
# lands whole in test-times-<slice>.jsonl under CI_TIMINGS_DIR (the repo target
# dir when that is unset); the slowest-first table prints and is written to
# test-times-<slice>.txt beside it. A non-zero exit still fails the step, after
# the table prints.
function Invoke-TestReportTimeStep {
    param(
        [Parameter(Mandatory)][string]$Slice,
        [Parameter(Mandatory)][string[]]$TestPackages
    )

    # Pure helpers for the jsonl-to-table parse; dot-sourcing inside the
    # function keeps its Set-StrictMode Latest out of the rest of the script.
    . (Join-Path $PSScriptRoot 'circleci-pr-common.ps1')

    Write-Host ""
    Write-Host "==> Rust tests (workspace)" -ForegroundColor Cyan
    $stopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    try {
        $timingsDir = $env:CI_TIMINGS_DIR
        if ([string]::IsNullOrWhiteSpace($timingsDir)) {
            $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { 'target' }
            if (-not [IO.Path]::IsPathRooted($targetDir)) { $targetDir = Join-Path $RepoRoot $targetDir }
            $timingsDir = $targetDir
        }
        $jsonlPath = Join-Path $timingsDir "test-times-$Slice.jsonl"
        $txtPath = Join-Path $timingsDir "test-times-$Slice.txt"

        $cargoArgs = @('test') + $TestPackages + @('--lib', '--bins', '--tests', '--', '-Z', 'unstable-options', '--report-time', '--format', 'json')

        $previousBootstrap = $env:RUSTC_BOOTSTRAP
        $env:RUSTC_BOOTSTRAP = '1'
        try {
            # stdout is collected whole, then filtered: no pipe into
            # Select-String while cargo runs. stderr still streams live.
            $testStdout = @(& cargo @cargoArgs)
            $testExitCode = $LASTEXITCODE
        } finally {
            # Assigning $null deletes the process env var, matching "was unset".
            $env:RUSTC_BOOTSTRAP = $previousBootstrap
        }
        $testStdout = @($testStdout | Where-Object { $null -ne $_ } | ForEach-Object { [string]$_ })

        # Diagnostics only: a write failure warns and never hides the test result.
        try {
            New-Item -ItemType Directory -Force -Path $timingsDir | Out-Null
            [IO.File]::WriteAllText($jsonlPath, (($testStdout -join "`n") + "`n"), $utf8NoBom)
        } catch {
            Write-Warning "Could not write test times to ${jsonlPath}: $($_.Exception.Message)"
        }

        $rows = @(Get-TestTimeRows -Lines $testStdout)
        $table = @(Format-TestTimeTable -Rows $rows)
        $table | ForEach-Object { Write-Host $_ }
        try {
            [IO.File]::WriteAllText($txtPath, (($table -join "`n") + "`n"), $utf8NoBom)
        } catch {
            Write-Warning "Could not write test times to ${txtPath}: $($_.Exception.Message)"
        }
        # Non-JSON stdout lines (for example failure details libtest prints
        # outside the events) still reach the console.
        $testStdout | Where-Object { $_ -notmatch '^\s*\{' } | ForEach-Object { Write-Host $_ }

        if ($testExitCode -ne 0) {
            throw "Rust tests (workspace) failed with exit code $testExitCode"
        }
    } finally {
        Add-StepTiming -Name "Rust tests (workspace)" -Stopwatch $stopwatch
    }
}

# Git Bash, found from Git's own install. A bare `bash` can be missing from PATH
# or resolve to the WSL launcher in System32 on Windows.
function Resolve-GitBash {
    $execPath = (& git --exec-path).Trim()
    if ($LASTEXITCODE -ne 0 -or -not $execPath) {
        throw "git --exec-path failed; Git for Windows is required for the shell tests"
    }
    # <git root>\mingw64\libexec\git-core -> <git root>\bin\bash.exe
    $gitRoot = Split-Path -Parent (Split-Path -Parent (Split-Path -Parent $execPath))
    $bash = Join-Path $gitRoot "bin\bash.exe"
    if (-not (Test-Path -LiteralPath $bash -PathType Leaf)) {
        throw "Git Bash not found at $bash"
    }
    return $bash
}

# `cargo test -p codexbar-desktop-tauri` re-exports the ts-rs bridge types; any change or new
# file under the generated dir means the committed TS has drifted from Rust.
function Assert-GeneratedBindingsClean {
    param([Parameter(Mandatory = $true)][string[]]$TestPackages)
    $generatedDir = "apps/desktop-tauri/src/types/generated"
    Write-Host ""
    Write-Host "==> Generated bridge types are committed" -ForegroundColor Cyan
    Invoke-TimedBlock -Name "Generated bridge types are committed" -Block {
        $drift = & git status --porcelain --untracked-files=all -- $generatedDir
        if ($LASTEXITCODE -ne 0) {
            throw "git status failed with exit code $LASTEXITCODE"
        }
        if ($drift) {
            $drift | ForEach-Object { Write-Host $_ }
            throw "Generated bridge types in $generatedDir are stale: run cargo test -p codexbar-desktop-tauri export_bindings and commit the result"
        }
    }
    Invoke-TimedBlock -Name "Generated bridge types have no orphans" -Block {
        Assert-NoOrphanGeneratedBindings -GeneratedDir $generatedDir -TestPackages $TestPackages
    }
}

# A type renamed or removed in Rust leaves its old .ts file behind. The git
# status check above can't see it, because the file is tracked and unchanged.
# ts-rs writes every export under TS_RS_EXPORT_DIR, so export once more into a
# fresh scratch base and fail on any committed .ts that this run did not write.
# bridge_names.rs writes bridgeNames.ts to a fixed path, so it is listed as produced.
function Assert-NoOrphanGeneratedBindings {
    param(
        [Parameter(Mandatory = $true)][string]$GeneratedDir,
        # The slice's own package list, so the re-export reuses the test run's
        # feature set instead of building the Tauri crate's alone.
        [Parameter(Mandatory = $true)][string[]]$TestPackages
    )
    Write-Host "==> Generated bridge types have no orphans" -ForegroundColor Cyan
    # The scratch export lives in the Cargo target dir, which is disposable build output.
    $targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { "target" }
    # Absolute, because cargo runs the export tests from the crate folder and
    # would resolve a relative TS_RS_EXPORT_DIR (CI sets CARGO_TARGET_DIR=target) there.
    if (-not [IO.Path]::IsPathRooted($targetDir)) { $targetDir = Join-Path $RepoRoot $targetDir }
    $scratch = Join-Path $targetDir ("bindings-orphan-check\" + [guid]::NewGuid().ToString("N"))
    # export_to paths are relative to the base: <base>\..\..\src\types\generated
    $base = Join-Path $scratch "a\b"
    $exported = Join-Path $scratch "src\types\generated"
    New-Item -ItemType Directory -Force -Path $base | Out-Null
    $previousExportDir = $env:TS_RS_EXPORT_DIR
    try {
        $env:TS_RS_EXPORT_DIR = $base
        & cargo test @TestPackages export_bindings
        if ($LASTEXITCODE -ne 0) {
            throw "export_bindings re-export for the orphan check failed with exit code $LASTEXITCODE"
        }
    } finally {
        $env:TS_RS_EXPORT_DIR = $previousExportDir
    }
    $produced = @{ "bridgeNames.ts" = $true }
    $written = @(Get-ChildItem -LiteralPath $exported -Filter "*.ts" -File -ErrorAction SilentlyContinue)
    if ($written.Count -eq 0) {
        throw "export_bindings wrote no .ts files to $exported; the orphan check cannot run"
    }
    $written | ForEach-Object { $produced[$_.Name] = $true }
    $orphans = @(Get-ChildItem -LiteralPath $GeneratedDir -Filter "*.ts" -File |
        Where-Object { -not $produced.ContainsKey($_.Name) } |
        ForEach-Object { "$GeneratedDir/$($_.Name)" })
    if ($orphans.Count -gt 0) {
        $orphans | ForEach-Object { Write-Host "orphan: $_" }
        throw "Generated bridge types in $GeneratedDir have no Rust type that exports them (listed above). Remove the stale file in the same commit that renames or removes the Rust type."
    }
}

function Invoke-WorktreeStorageAudit {
    $auditScript = Join-Path $PSScriptRoot "worktree-storage.ps1"
    Write-Host ""
    Write-Host "==> Worktree storage audit (read-only)" -ForegroundColor Cyan
    & powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File $auditScript -RepoRoot $RepoRoot
    if ($LASTEXITCODE -ne 0) {
        Write-Warning "Worktree storage audit could not complete; continuing with the requested local checks."
    }
}

# Hosted pr-check slices. CircleCI runs three of them on three parallel nodes
# (see .circleci/config.yml): node 0 runs ci-rust-checks, node 1 runs
# ci-tests-a and node 2 runs ci-tests-b. ci-frontend runs on Linux in
# .github/workflows/frontend-check.yml. -Slice ci runs every step
# once; Blacksmith, fork validation and local runs use it. The fast checks run first, so a mistake there fails in about a
# minute; clippy, the Rust test build and tests come last.
if ($Slice -ne '') {
    Push-Location $RepoRoot
    try {
        if ($Slice -in @('ci', 'ci-rust-checks')) {
            Invoke-Step "CircleCI helper tests" "powershell.exe" @("-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts\circleci-pr.tests.ps1")
            Invoke-Step "Release pipeline helper tests" "powershell.exe" @("-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts\release-pipeline.tests.ps1")
            Invoke-Step "Rust format check" "cargo" @("fmt", "--all", "--check")
            Invoke-Step "GitHub write-safety tests" (Resolve-GitBash) @("scripts/gh-safe.tests.sh")
        }
        if ($Slice -in @('ci', 'ci-frontend')) {
            # FRONTEND_TEST_SHARD (for example 2/2) splits Vitest across parallel
            # frontend-check jobs. Only -Slice ci-frontend reads it, so -Slice ci
            # always runs everything. Shard 1 (or no shard) runs every frontend
            # step; the other shards run only the install and their part of the tests.
            $testShard = ''
            if ($Slice -eq 'ci-frontend') { $testShard = [string]$env:FRONTEND_TEST_SHARD }
            $fullFrontend = $true
            if ($testShard -ne '') {
                if ($testShard -notmatch '^([1-9]\d*)/([1-9]\d*)$' -or [int]$Matches[1] -gt [int]$Matches[2]) { throw "FRONTEND_TEST_SHARD '$testShard' must look like 1/2." }
                $shardIndex = [int]$Matches[1]
                $testShard = "$shardIndex/$([int]$Matches[2])"
                $fullFrontend = ($shardIndex -eq 1)
            }
            $testArgs = @("--dir", "apps/desktop-tauri", "test")
            if ($testShard -ne '') { $testArgs += "--shard=$testShard" }
            # Forward slashes: GitHub's Linux frontend-check job runs this slice under pwsh.
            if ($fullFrontend) {
                Invoke-Step "Interaction guard script tests" "node" @("--test", ".github/scripts/interaction-guard.test.mjs")
                Invoke-Step "Frontend check scope tests" "node" @("--test", ".github/scripts/frontend-check-scope.test.mjs")
            }
            Invoke-Step "Frontend install" "pnpm" @("--dir", "apps/desktop-tauri", "install", "--frozen-lockfile")
            if ($fullFrontend) {
                Invoke-Step "Third-party notices freshness" "pnpm" @("--dir", "apps/desktop-tauri", "run", "notices:check")
                Invoke-Step "Frontend Oxlint" "pnpm" @("--dir", "apps/desktop-tauri", "run", "lint")
                Invoke-Step "Toolchain contract" "node" @("scripts/check-toolchain-contract.mjs")
                Invoke-Step "Toolchain contract tests" "node" @("--test", "scripts/check-toolchain-contract.test.mjs")
                Invoke-Step "Anti-slop tooling type check" "pnpm" @("--dir", "apps/desktop-tauri", "run", "check:anti-slop")
                Invoke-Step "Anti-slop rule tests" "pnpm" @("--dir", "apps/desktop-tauri", "run", "test:anti-slop")
                Invoke-Step "Frontend type check / build" "pnpm" @("--dir", "apps/desktop-tauri", "run", "build")
            }
            Invoke-Step "Frontend tests" "pnpm" $testArgs
        }
        # Clippy belongs to ci-rust-checks but runs after the frontend steps, so
        # -Slice ci keeps its order: fast checks first, workspace compiles last.
        if ($Slice -in @('ci', 'ci-rust-checks')) {
            Invoke-Step "Rust clippy (workspace)" "cargo" @("clippy", "--workspace", "--all-targets", "--", "-D", "warnings")
        }
        # The two test slices split the workspace by crate, so each node builds
        # only its own test binaries: ci-tests-a builds and runs the provider
        # kit, the provider group crates, the codexbar-providers facade and the
        # GPUI desktop app, and
        # ci-tests-b the other three crates. Until 2026-12-18 both nodes built every test binary
        # and split the run by test path; job 2907 spent about 7 minutes per node
        # on that duplicated cold build. The two package lists must cover every
        # workspace member; circleci-pr.tests.ps1 checks that against Cargo.toml.
        if ($Slice -in @('ci', 'ci-tests-a', 'ci-tests-b')) {
            $testPackages = @(switch ($Slice) {
                'ci-tests-a' { @("-p", "codexbar-provider-kit", "-p", "codexbar-providers", "-p", "codexbar-providers-antigravity", "-p", "codexbar-providers-claude", "-p", "codexbar-providers-g01", "-p", "codexbar-providers-g02", "-p", "codexbar-providers-g03", "-p", "codexbar-providers-g04", "-p", "codexbar-providers-g05", "-p", "codexbar-providers-g06", "-p", "codexbar-providers-g07", "-p", "codexbar-desktop-gpui") }
                'ci-tests-b' { @("-p", "codexbar-base", "-p", "codexbar", "-p", "codexbar-desktop-tauri") }
                default { @("--workspace") }
            })
            Invoke-Step "Rust test build (workspace)" "cargo" (@("test") + $testPackages + @("--no-run", "--timings"))
            if ($env:CBX_TEST_REPORT_TIME -eq '1') {
                # Off by default; on, the timed run records per-test exec_time and
                # doctests run apart so rustdoc never sees the -Z libtest flags.
                Invoke-TestReportTimeStep -Slice $Slice -TestPackages $testPackages
                Invoke-Step "Rust tests (workspace, doctests)" "cargo" (@("test") + $testPackages + @("--doc"))
            } else {
                Invoke-Step "Rust tests (workspace)" "cargo" (@("test") + $testPackages)
            }
            # Every ts-rs export test lives in codexbar-desktop-tauri, so only the
            # slices that test that crate rewrite and check the generated bindings.
            if ($Slice -ne 'ci-tests-a') {
                Assert-GeneratedBindingsClean -TestPackages $testPackages
            }
        }
    } finally {
        Pop-Location
        Write-StepTimings -Slice $Slice
    }
    Write-Host ""
    Write-Host "Local checks passed." -ForegroundColor Green
    return
}

if (-not ($Rust -or $Tauri -or $Frontend -or $Format -or $Clippy -or $ReleaseDoctor -or $All)) {
    $Rust = $true
    $Tauri = $true
    $Frontend = $true
}

Push-Location $RepoRoot
try {
    . (Join-Path $PSScriptRoot "worktree-env.ps1") -RepoRoot $RepoRoot
    Invoke-WorktreeStorageAudit
    Invoke-Step "GitHub write-safety tests" (Resolve-GitBash) @("scripts/gh-safe.tests.sh")
    if ($All -or $Format) {
        Invoke-Step "Rust format" "cargo" @("fmt", "--all", "--check")
    }
    if ($All -or $Clippy) {
        Invoke-Step "Shared Rust clippy" "cargo" @("clippy", "--manifest-path", "rust\Cargo.toml", "--all-targets", "--", "-D", "warnings")
        Invoke-Step "Provider kit Rust clippy" "cargo" @("clippy", "--manifest-path", "rust\provider-kit\Cargo.toml", "--all-targets", "--", "-D", "warnings")
        foreach ($groupDir in Get-ChildItem -LiteralPath (Join-Path $RepoRoot "rust\provider-groups") -Directory | Sort-Object Name) {
            $groupManifest = Join-Path $groupDir.FullName "Cargo.toml"
            if (Test-Path -LiteralPath $groupManifest) {
                Invoke-Step "Provider group $($groupDir.Name) Rust clippy" "cargo" @("clippy", "--manifest-path", $groupManifest, "--all-targets", "--", "-D", "warnings")
            }
        }
        Invoke-Step "Providers Rust clippy" "cargo" @("clippy", "--manifest-path", "rust\providers\Cargo.toml", "--all-targets", "--", "-D", "warnings")
        Invoke-Step "App Rust clippy" "cargo" @("clippy", "--manifest-path", "rust\app\Cargo.toml", "--all-targets", "--", "-D", "warnings")
        Invoke-Step "Tauri Rust clippy" "cargo" @("clippy", "--manifest-path", "apps\desktop-tauri\src-tauri\Cargo.toml", "--all-targets", "--", "-D", "warnings")
    }
    if ($All -or $Rust) {
        Invoke-Step "Shared Rust tests" "cargo" @("test", "--manifest-path", "rust\Cargo.toml")
        Invoke-Step "Provider kit Rust tests" "cargo" @("test", "--manifest-path", "rust\provider-kit\Cargo.toml")
        foreach ($groupDir in Get-ChildItem -LiteralPath (Join-Path $RepoRoot "rust\provider-groups") -Directory | Sort-Object Name) {
            $groupManifest = Join-Path $groupDir.FullName "Cargo.toml"
            if (Test-Path -LiteralPath $groupManifest) {
                Invoke-Step "Provider group $($groupDir.Name) Rust tests" "cargo" @("test", "--manifest-path", $groupManifest)
            }
        }
        Invoke-Step "Providers Rust tests" "cargo" @("test", "--manifest-path", "rust\providers\Cargo.toml")
        Invoke-Step "App Rust tests" "cargo" @("test", "--manifest-path", "rust\app\Cargo.toml")
    }
    if ($All -or $Tauri) {
        Invoke-Step "Tauri Rust tests" "cargo" @("test", "--manifest-path", "apps\desktop-tauri\src-tauri\Cargo.toml")
    }
    if ($All -or $Frontend) {
        Invoke-Step "Frontend Oxlint" "pnpm" @("--dir", "apps\desktop-tauri", "run", "lint")
        Invoke-Step "Frontend tests" "pnpm" @("--dir", "apps\desktop-tauri", "test")
        Invoke-Step "Frontend build" "pnpm" @("--dir", "apps\desktop-tauri", "run", "build")
    }
    if ($All -or $ReleaseDoctor) {
        $args = @("-File", "scripts\release-doctor.ps1")
        if ($Version) {
            $args += @("-Version", $Version)
        }
        Invoke-Step "Release doctor" "powershell.exe" $args
    }
} finally {
    Pop-Location
}

Write-Host ""
Write-Host "Local checks passed." -ForegroundColor Green
