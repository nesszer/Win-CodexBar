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
    [string]$Slice = "",
    [switch]$SkipFrontendShare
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

# `cargo test --workspace` re-exports the ts-rs bridge types; any change or new
# file under the generated dir means the committed TS has drifted from Rust.
function Assert-GeneratedBindingsClean {
    param([switch]$SkipOrphanCheck)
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
    if ($SkipOrphanCheck) { return }
    Invoke-TimedBlock -Name "Generated bridge types have no orphans" -Block {
        Assert-NoOrphanGeneratedBindings -GeneratedDir $generatedDir
    }
}

# A type renamed or removed in Rust leaves its old .ts file behind. The git
# status check above can't see it, because the file is tracked and unchanged.
# ts-rs writes every export under TS_RS_EXPORT_DIR, so export once more into a
# fresh scratch base and fail on any committed .ts that this run did not write.
# bridge_names.rs writes bridgeNames.ts to a fixed path, so it is listed as produced.
function Assert-NoOrphanGeneratedBindings {
    param([Parameter(Mandatory = $true)][string]$GeneratedDir)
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
        & cargo test --workspace export_bindings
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

# Hosted pr-check slices. CircleCI runs them on four parallel nodes (see
# .circleci/config.yml): node 0 runs ci-rust-checks, node 1 runs ci-tests-a,
# node 2 runs ci-frontend and node 3 runs ci-tests-b. -Slice ci runs every step
# once; Blacksmith, fork validation and local runs use it. The fast checks run first, so a mistake there fails in about a
# minute; clippy, the Rust test build and tests come last.
#
# Vitest is split across nodes 0 and 2: node 0 also runs the files under
# $frontendShareDir, node 2 runs the rest with --exclude, and -Slice ci runs
# all of them. Node 0 skips its share on a main refresh-check run
# (-SkipFrontendShare), where node 2 halts before its frontend steps anyway.
# An empty share match must fail the step, so neither share command allows it.
$frontendShareDir = 'src/surfaces/settings/providers'
if ($Slice -ne '') {
    Push-Location $RepoRoot
    try {
        if ($Slice -in @('ci', 'ci-rust-checks')) {
            Invoke-Step "CircleCI helper tests" "powershell.exe" @("-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts\circleci-pr.tests.ps1")
            Invoke-Step "Rust format check" "cargo" @("fmt", "--all", "--check")
            Invoke-Step "GitHub write-safety tests" (Resolve-GitBash) @("scripts/gh-safe.tests.sh")
        }
        if ($Slice -in @('ci', 'ci-frontend')) {
            Invoke-Step "Interaction guard script tests" "node" @("--test", ".github/scripts/interaction-guard.test.mjs")
            Invoke-Step "Frontend install" "pnpm" @("--dir", "apps\desktop-tauri", "install", "--frozen-lockfile")
            Invoke-Step "Third-party notices freshness" "pnpm" @("--dir", "apps\desktop-tauri", "run", "notices:check")
            Invoke-Step "Frontend Oxlint" "pnpm" @("--dir", "apps\desktop-tauri", "run", "lint")
            Invoke-Step "Anti-slop tooling type check" "pnpm" @("--dir", "apps\desktop-tauri", "run", "check:anti-slop")
            Invoke-Step "Anti-slop rule tests" "pnpm" @("--dir", "apps\desktop-tauri", "run", "test:anti-slop")
            Invoke-Step "Frontend type check / build" "pnpm" @("--dir", "apps\desktop-tauri", "run", "build")
            if ($Slice -eq 'ci') {
                Invoke-Step "Frontend tests" "pnpm" @("--dir", "apps\desktop-tauri", "test")
            } else {
                Invoke-Step "Frontend tests" "pnpm" @("--dir", "apps\desktop-tauri", "exec", "vitest", "run", "--exclude", "$frontendShareDir/**")
            }
        }
        # Node 0 also runs the settings-providers Vitest share so node 2 sheds
        # part of its load. -SkipFrontendShare is set only on a main refresh-check run,
        # where node 2 halts before its frontend steps anyway.
        if ($Slice -eq 'ci-rust-checks' -and -not $SkipFrontendShare) {
            Invoke-Step "Frontend install" "pnpm" @("--dir", "apps\desktop-tauri", "install", "--frozen-lockfile")
            Invoke-Step "Frontend tests (settings share)" "pnpm" @("--dir", "apps\desktop-tauri", "exec", "vitest", "run", "$frontendShareDir/")
        }
        # Clippy belongs to ci-rust-checks but runs after the frontend steps, so
        # -Slice ci keeps its order: fast checks first, workspace compiles last.
        if ($Slice -in @('ci', 'ci-rust-checks')) {
            Invoke-Step "Rust clippy (workspace)" "cargo" @("clippy", "--workspace", "--all-targets", "--", "-D", "warnings")
        }
        # The two test slices build the same test binaries and split the run by
        # test path. libtest runs a test that contains any filter and skips a
        # test that contains any --skip, so the halves are complementary: every
        # test runs exactly once across the two nodes. ci-tests-b keeps most of
        # the process-spawning tests, which share the CPU badly, so ci-tests-a
        # takes more of the test count (warm job 2475: 29 s against 59 s of lib
        # tests with providers:: alone).
        if ($Slice -in @('ci', 'ci-tests-a', 'ci-tests-b')) {
            $testSplit = @("providers::", "cli::", "commands::")
            $testFilter = @(switch ($Slice) {
                'ci-tests-a' { @("--") + $testSplit }
                'ci-tests-b' { @("--") + @($testSplit | ForEach-Object { "--skip", $_ }) }
                default { @() }
            })
            Invoke-Step "Rust test build (workspace)" "cargo" @("test", "--workspace", "--no-run", "--timings")
            Invoke-Step "Rust tests (workspace)" "cargo" (@("test", "--workspace") + $testFilter)
            # Each half rewrites only its own export_bindings files, so both check
            # for drift. The orphan check reruns every export, so one node is enough.
            Assert-GeneratedBindingsClean -SkipOrphanCheck:($Slice -eq 'ci-tests-a')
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
        Invoke-Step "Tauri Rust clippy" "cargo" @("clippy", "--manifest-path", "apps\desktop-tauri\src-tauri\Cargo.toml", "--all-targets", "--", "-D", "warnings")
    }
    if ($All -or $Rust) {
        Invoke-Step "Shared Rust tests" "cargo" @("test", "--manifest-path", "rust\Cargo.toml")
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
