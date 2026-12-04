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
    [ValidateSet("ci")]
    [string]$Slice = ""
)

Set-StrictMode -Version 3.0
$ErrorActionPreference = "Continue"

$RepoRoot = Split-Path -Parent $PSScriptRoot

function Invoke-Step {
    param(
        [string]$Name,
        [string]$FilePath,
        [string[]]$ArgumentList
    )

    Write-Host ""
    Write-Host "==> $Name" -ForegroundColor Cyan
    & $FilePath @ArgumentList
    if ($LASTEXITCODE -ne 0) {
        throw "$Name failed with exit code $LASTEXITCODE"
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
    $generatedDir = "apps/desktop-tauri/src/types/generated"
    Write-Host ""
    Write-Host "==> Generated bridge types are committed" -ForegroundColor Cyan
    $drift = & git status --porcelain --untracked-files=all -- $generatedDir
    if ($LASTEXITCODE -ne 0) {
        throw "git status failed with exit code $LASTEXITCODE"
    }
    if ($drift) {
        $drift | ForEach-Object { Write-Host $_ }
        throw "Generated bridge types in $generatedDir are stale: run cargo test -p codexbar-desktop-tauri export_bindings and commit the result"
    }
    Assert-NoOrphanGeneratedBindings -GeneratedDir $generatedDir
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

# Hosted pr-check slice (-Slice ci): CircleCI and .github/workflows/pr-check.yml
# both run exactly this. The fast checks (fmt, write-safety and guard script tests, frontend
# lint/type check/tests) run first so a mistake there fails in about a minute;
# the workspace-wide Rust clippy and tests, which compile everything, run last.
if ($Slice -eq 'ci') {
    Push-Location $RepoRoot
    try {
        Invoke-Step "CircleCI helper tests" "powershell.exe" @("-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts\circleci-pr.tests.ps1")
        Invoke-Step "Rust format check" "cargo" @("fmt", "--all", "--check")
        Invoke-Step "GitHub write-safety tests" (Resolve-GitBash) @("scripts/gh-safe.tests.sh")
        Invoke-Step "Interaction guard script tests" "node" @("--test", ".github/scripts/interaction-guard.test.mjs")
        Invoke-Step "Frontend install" "pnpm" @("--dir", "apps\desktop-tauri", "install", "--frozen-lockfile")
        Invoke-Step "Third-party notices freshness" "pnpm" @("--dir", "apps\desktop-tauri", "run", "notices:check")
        Invoke-Step "Frontend Oxlint" "pnpm" @("--dir", "apps\desktop-tauri", "run", "lint")
        Invoke-Step "Anti-slop tooling type check" "pnpm" @("--dir", "apps\desktop-tauri", "run", "check:anti-slop")
        Invoke-Step "Anti-slop rule tests" "pnpm" @("--dir", "apps\desktop-tauri", "run", "test:anti-slop")
        Invoke-Step "Frontend type check / build" "pnpm" @("--dir", "apps\desktop-tauri", "run", "build")
        Invoke-Step "Frontend tests" "pnpm" @("--dir", "apps\desktop-tauri", "test")
        Invoke-Step "Rust clippy (workspace)" "cargo" @("clippy", "--workspace", "--all-targets", "--", "-D", "warnings")
        Invoke-Step "Rust tests (workspace)" "cargo" @("test", "--workspace")
        Assert-GeneratedBindingsClean
    } finally {
        Pop-Location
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
