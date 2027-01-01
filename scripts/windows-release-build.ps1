#Requires -Version 5.1
<#
.SYNOPSIS
    Build Windows release artifacts with persistent caches.

.DESCRIPTION
    Creates or updates a clean managed checkout for the requested Git ref, builds
    the Tauri desktop release binary with pnpm and Cargo caches outside the
    source tree, packages the Inno Setup installer, and emits the same release
    assets used by GitHub Releases. Separately packs the GPUI preview with
    Velopack into assets\velopack-<version>.

    This is intended for the Windows build server path. It preserves expensive
    build caches between releases without reusing a dirty source checkout.

.PARAMETER Ref
    Git ref to build. Use a tag such as v0.27.4 for release artifacts.

.PARAMETER RepoUrl
    Git repository URL used when the managed checkout does not exist.

.PARAMETER WorkRoot
    Root directory for the managed source checkout, cache, and output assets.

.PARAMETER RefreshInstallerDependencies
    Re-download WebView2 and VC++ bootstrapper files instead of reusing the
    signed cached copies.

.PARAMETER WarmCacheOnly
    Build the desktop binary and stop before installer packaging. Use this to
    warm the Windows Cargo and pnpm caches after a large port.
.PARAMETER SmokeInstall
    After packaging, run scripts/windows-smoke-install.ps1 against the generated
    installer and uninstall it again.

.PARAMETER SkipVelopack
    Skip only the GPUI Velopack packaging. The Inno Setup installer, portable
    executable, CLI ZIP and sidecars are still built.

.PARAMETER BuildPart
    Build only one program (Tauri, Gpui or Cli) and store it in PartsDir, or
    package three stored programs (Package). All, the default, builds and
    packages everything here.

.PARAMETER PartsDir
    Folder for the stored programs, outside WorkRoot. Needed with every
    BuildPart except All.


.EXAMPLE
    .\scripts\windows-release-build.ps1 -Ref v0.27.4

#>

param(
    [string]$Ref = "HEAD",
    [string]$RepoUrl = "https://github.com/nesszer/Win-CodexBar.git",
    [string]$WorkRoot = "C:\code\Win-CodexBar-release",
    [switch]$RefreshInstallerDependencies,
    [switch]$WarmCacheOnly,
    [switch]$SmokeInstall,
    [switch]$SkipVelopack,
    [ValidateSet("All", "Tauri", "Gpui", "Cli", "Package")]
    [string]$BuildPart = "All",
    [string]$PartsDir = ""
)

Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"
$env:CARGO_TERM_COLOR = "never"
$env:CARGO_TERM_PROGRESS_WHEN = "never"
$env:NO_COLOR = "1"
trap {
    Write-Host $_
    [Environment]::Exit(1)
}

. (Join-Path $PSScriptRoot 'release-pipeline-common.ps1')

if (($BuildPart -eq "All") -ne [string]::IsNullOrWhiteSpace($PartsDir)) {
    throw "-BuildPart Tauri, Gpui, Cli or Package needs -PartsDir, and -PartsDir needs one of them."
}
if ($BuildPart -ne "All") {
    if ($WarmCacheOnly) { throw "-WarmCacheOnly works only without -BuildPart." }
    if ($SmokeInstall -and $BuildPart -ne "Package") { throw "-SmokeInstall needs a run that packages the installer." }
    $PartsDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($PartsDir)
    # Builds clean folders inside WorkRoot, which would delete parts saved there. Those folders can be links too.
    foreach ($folder in @($WorkRoot, (Join-Path $WorkRoot "source"), (Join-Path $WorkRoot "cache"), (Join-Path $WorkRoot "assets"))) {
        if (Test-PathInside $PartsDir $folder) {
            throw "The parts folder must be outside the work folder ${WorkRoot}: $PartsDir"
        }
    }
}
$buildTauri = $BuildPart -in @("All", "Tauri")
$buildGpui = $BuildPart -in @("All", "Gpui")
$buildCli = $BuildPart -in @("All", "Cli")
$SourceDir = Join-Path $WorkRoot "source"
$CacheDir = Join-Path $WorkRoot "cache"
$PnpmStoreDir = Join-Path $CacheDir "pnpm-store"
$InstallerDepsDir = Join-Path $CacheDir "installer-deps"
$AssetsDir = Join-Path $WorkRoot "assets"
$DesktopCargoTargetDir = Join-Path $CacheDir "cargo-target"
$CliCargoTargetDir = Join-Path $CacheDir "cargo-target-cli"
$GpuiCargoTargetDir = Join-Path $CacheDir "cargo-target-gpui"

function Add-PathIfPresent {
    param([AllowNull()][string]$Path)

    if ([string]::IsNullOrWhiteSpace($Path) -or -not (Test-Path -LiteralPath $Path -PathType Container)) {
        return
    }
    if (@($env:Path -split ';') -notcontains $Path) {
        $env:Path = "$Path;$env:Path"
    }
}

$UserCargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
Add-PathIfPresent $UserCargoBin
# Only fall back to the standard install folders when no Node is on PATH.
# Prepending them unconditionally shadowed the Node 24 that
# install-release-prerequisites.ps1 (or actions/setup-node) validated with the
# runner image's own Node (v22/v26 on windows-latest).
if (-not (Get-Command node -ErrorAction SilentlyContinue)) {
    foreach ($nodeRoot in @($env:ProgramFiles, ${env:ProgramFiles(x86)}, $env:LOCALAPPDATA)) {
        if (-not [string]::IsNullOrWhiteSpace($nodeRoot)) {
            Add-PathIfPresent (Join-Path $nodeRoot 'nodejs')
        }
    }
}
# install-release-prerequisites.ps1 also accepts a per-user Node here. Use it
# only when no other Node is on PATH, and append it, so it can't shadow the
# Node that the prerequisite check validated.
if ($env:LOCALAPPDATA -and -not (Get-Command node -ErrorAction SilentlyContinue)) {
    $userNodeDir = Join-Path $env:LOCALAPPDATA 'Programs\nodejs'
    if (Test-Path -LiteralPath $userNodeDir -PathType Container) {
        $env:Path = "$env:Path;$userNodeDir"
    }
}
if ($env:APPDATA) { Add-PathIfPresent (Join-Path $env:APPDATA 'npm') }
if ($env:LOCALAPPDATA) { Add-PathIfPresent (Join-Path $env:LOCALAPPDATA 'pnpm') }
if ($env:LOCALAPPDATA) { Add-PathIfPresent (Join-Path $env:LOCALAPPDATA 'CodexBar\release-toolchain\pnpm') }

function Require-Command {
    param([string]$Name)

    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if (-not $command) {
        throw "Missing required command: $Name"
    }
    return $command
}

function Invoke-Native {
    param(
        [string]$FilePath,
        [string[]]$ArgumentList
    )

    $previousErrorActionPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        & $FilePath @ArgumentList 2>&1 | ForEach-Object { Write-Host $_ }
        $nativeExitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorActionPreference
    }
    if ($nativeExitCode -ne 0) {
        throw "$FilePath exited with code $nativeExitCode"
    }
}

function Start-LoggedCargoBuild {
    param([string]$Name, [string]$CargoPath, [string[]]$ArgumentList,
          [string]$TargetDir, [string]$WorkingDirectory, [string]$LogDir)
    # PS 5.1 Start-Process joins arguments with spaces and does not quote them.
    foreach ($arg in $ArgumentList) { if ($arg -match '\s') { throw "Cargo argument has a space: $arg" } }
    $log = Join-Path $LogDir "$Name-build.log"
    $errLog = Join-Path $LogDir "$Name-build.err.log"
    $previousTargetDir = $env:CARGO_TARGET_DIR
    try {
        $env:CARGO_TARGET_DIR = $TargetDir
        $process = Start-Process -FilePath $CargoPath -ArgumentList $ArgumentList `
            -WorkingDirectory $WorkingDirectory -NoNewWindow -PassThru `
            -RedirectStandardOutput $log -RedirectStandardError $errLog
    } finally {
        $env:CARGO_TARGET_DIR = $previousTargetDir
    }
    $null = $process.Handle  # keeps ExitCode readable after the process exits
    Write-Host "Started $Name build (PID $($process.Id)), target $TargetDir. Logs: $log and $errLog"
    return [pscustomobject]@{ Name = $Name; Process = $process; Log = $log; ErrLog = $errLog }
}

function Assert-LoggedCargoBuild {
    param($Build)
    $Build.Process.WaitForExit()
    $Build.Process.Refresh()
    $code = $Build.Process.ExitCode
    $minutes = '?'
    try { $minutes = [math]::Round(($Build.Process.ExitTime - $Build.Process.StartTime).TotalMinutes, 1) } catch { }
    Write-Host "$($Build.Name) build finished in $minutes min (exit code $code)"
    if ($null -eq $code -or $code -ne 0) {
        Write-Host "$($Build.Name) build failed. Last 200 stdout lines:"
        if (Test-Path $Build.Log) { Get-Content $Build.Log -Tail 200 }
        Write-Host "Last 200 stderr lines:"
        if (Test-Path $Build.ErrLog) { Get-Content $Build.ErrLog -Tail 200 }
        throw "$($Build.Name) build exited with code $code"
    }
}

function Get-AppVersion {
    param([string]$CargoTomlPath)

    $line = Get-Content $CargoTomlPath | Where-Object { $_ -match '^version = "([^"]+)"' } | Select-Object -First 1
    if (-not $line -or $line -notmatch '^version = "([^"]+)"') {
        throw "Failed to determine app version from $CargoTomlPath"
    }
    return $Matches[1]
}

function Assert-MicrosoftSignature {
    param([string]$Path)

    if (-not (Test-Path $Path)) {
        throw "Missing installer dependency: $Path"
    }

    $signature = Get-AuthenticodeSignature -FilePath $Path
    if ($signature.Status -ne "Valid") {
        throw "$Path signature is not valid. Status: $($signature.Status)"
    }

    $subject = $signature.SignerCertificate.Subject
    if ($subject -notlike "*Microsoft Corporation*") {
        throw "$Path signer is unexpected: $subject"
    }
}

function Get-InnoSetupCompiler {
    $candidates = @(
        (Join-Path ${env:ProgramFiles(x86)} "Inno Setup 6\ISCC.exe"),
        (Join-Path $env:ProgramFiles "Inno Setup 6\ISCC.exe"),
        (Join-Path $env:LOCALAPPDATA "Programs\Inno Setup 6\ISCC.exe")
    )

    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path $candidate)) {
            return $candidate
        }
    }

    $command = Get-Command "ISCC.exe" -ErrorAction SilentlyContinue
    if ($command) {
        return $command.Source
    }

    throw "Inno Setup compiler not found. Run scripts\install-release-prerequisites.ps1, which installs the pinned version."
}

function Invoke-DownloadWithRetry {
    param(
        [string]$Uri,
        [string]$OutFile,
        [int]$Attempts = 3
    )

    for ($attempt = 1; $attempt -le $Attempts; $attempt++) {
        try {
            Write-Host "Downloading $Uri (attempt $attempt/$Attempts)"
            Invoke-WebRequest -Uri $Uri -OutFile $OutFile
            return
        } catch {
            if ($attempt -eq $Attempts) {
                throw
            }
            Write-Host "Download failed: $($_.Exception.Message)"
            Start-Sleep -Seconds (5 * $attempt)
        }
    }
}

function Get-ObjdumpImportsWebView2Loader {
    param([string]$ExePath)

    $objdump = Get-Command objdump -ErrorAction SilentlyContinue
    if (-not $objdump) {
        return $false
    }

    $output = & $objdump.Source -p $ExePath
    return [bool]($output | Select-String -Pattern "DLL Name: WebView2Loader.dll" -Quiet)
}

$buildVelopack = -not ($WarmCacheOnly -or $SkipVelopack)
if ($buildVelopack) {
    $vpk = Get-GlobalVpkPath
    if (-not $vpk -or -not (Test-Path -LiteralPath $vpk -PathType Leaf)) {
        throw "vpk missing. With .NET SDK 8 or newer, run: dotnet tool install -g vpk --version $ReleaseVpkVersion"
    }
    # Resolve dotnet.exe as an Application; the global tool listing needs it.
    $dotnet = Get-Command dotnet -CommandType Application -ErrorAction SilentlyContinue
    if (-not $dotnet) {
        throw "dotnet.exe not found. With .NET SDK 8 or newer, run scripts\install-release-prerequisites.ps1."
    }
    $installedVpkVersion = Get-GlobalVpkVersion $dotnet.Source
    if ($installedVpkVersion -ne $ReleaseVpkVersion) {
        $foundVpkVersion = if ($installedVpkVersion) { $installedVpkVersion } else { 'none' }
        throw "vpk $foundVpkVersion is installed; expected $ReleaseVpkVersion. Run: dotnet tool update -g vpk --version $ReleaseVpkVersion --allow-downgrade"
    }
}
$git = Require-Command "git"
$rustupBinCandidates = @()
if ($env:CARGO_HOME) {
    $rustupBinCandidates += Join-Path $env:CARGO_HOME 'bin'
}
if ($env:USERPROFILE) {
    $rustupBinCandidates += Join-Path $env:USERPROFILE '.cargo\bin'
}
foreach ($rustupBinDir in $rustupBinCandidates) {
    if ((Test-Path -LiteralPath $rustupBinDir -PathType Container) -and (@($env:Path -split ';') -notcontains $rustupBinDir)) {
        $env:Path = "$rustupBinDir;$env:Path"
    }
}
$rustup = Get-Command rustup -ErrorAction SilentlyContinue
if (-not $rustup) {
    throw 'rustup is required for Windows release builds.'
}
$previousErrorActionPreference = $ErrorActionPreference
try {
    $ErrorActionPreference = 'Continue'
    & $rustup.Source set auto-self-update disable 2>&1 | ForEach-Object { Write-Host $_ }
    $rustupExitCode = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $previousErrorActionPreference
}
if ($rustupExitCode -ne 0) {
    Write-Host "Warning: rustup auto-self-update disable failed with exit code $rustupExitCode"
}
$toolchain = 'stable-x86_64-pc-windows-msvc'
$target = if ($env:CARGO_BUILD_TARGET) { $env:CARGO_BUILD_TARGET } else { 'x86_64-pc-windows-msvc' }
Invoke-Native $rustup.Source @('toolchain', 'install', $toolchain, '--profile', 'default')
$previousErrorActionPreference = $ErrorActionPreference
try {
    $ErrorActionPreference = 'Continue'
    & $rustup.Source target add $target --toolchain $toolchain 2>&1 | ForEach-Object { Write-Host $_ }
    $rustupExitCode = $LASTEXITCODE
} finally {
    $ErrorActionPreference = $previousErrorActionPreference
}
if ($rustupExitCode -ne 0) {
    throw "$($rustup.Source) target add $target --toolchain $toolchain exited with code $rustupExitCode"
}
$env:RUSTUP_TOOLCHAIN = $toolchain
$rustupBinDir = Split-Path -Parent $rustup.Source
foreach ($proxy in @('cargo', 'rustc', 'rustfmt', 'clippy-driver', 'rls', 'rust-analyzer')) {
    $proxyPath = Join-Path $rustupBinDir "$proxy.exe"
    if (-not (Test-Path -LiteralPath $proxyPath)) {
        Copy-Item -LiteralPath $rustup.Source -Destination $proxyPath -Force
        Write-Host "Created rustup proxy: $proxyPath"
    }
}
$env:Path = "$rustupBinDir;$env:Path"
$cargo = Get-Command cargo -ErrorAction Stop
$rustcCmd = Get-Command rustc -ErrorAction Stop
$pnpm = Require-Command "pnpm"
# Check the Sentry PDB upload target before the long build, not after it.
$sentryTarget = if ($env:SENTRY_AUTH_TOKEN) { Get-SentryDebugFilesTarget -Org $env:SENTRY_ORG -Project $env:SENTRY_DESKTOP_PROJECT } else { $null }
# Same floor as install-release-prerequisites.ps1 ($nodeFallbackVersion).
$minimumNodeVersion = 'v24.22.1'
$node = Require-Command "node"
$nodeVersion = ((& $node.Source --version) | Out-String).Trim()
Assert-NodeMajor $nodeVersion 24 | Out-Null
Assert-NodeVersionAtLeast $nodeVersion $minimumNodeVersion
Write-Host "Node command: $($node.Source) ($nodeVersion)"
Write-Host "Rustup command: $($rustup.Source)"
Write-Host "Cargo command: $($cargo.Source)"
Write-Host "Rustc command: $($rustcCmd.Source)"

New-Item -ItemType Directory -Force $WorkRoot, $CacheDir, $DesktopCargoTargetDir, $CliCargoTargetDir, $GpuiCargoTargetDir, $PnpmStoreDir, $InstallerDepsDir, $AssetsDir | Out-Null

if (-not (Test-Path (Join-Path $SourceDir ".git"))) {
    if (Test-Path $SourceDir) {
        throw "$SourceDir exists but is not a Git checkout. Move it aside or choose another WorkRoot."
    }
    Invoke-Native $git.Source @("clone", "--quiet", $RepoUrl, $SourceDir)
}

Push-Location $SourceDir
try {
    Invoke-Native $git.Source @("fetch", "--quiet", "--tags", "--prune", "origin")
    Invoke-Native $git.Source @("-c", "advice.detachedHead=false", "checkout", "--quiet", "--force", $Ref)
    Invoke-Native $git.Source @("reset", "--quiet", "--hard", "HEAD")
    Invoke-Native $git.Source @("clean", "-ffdq", "-e", "apps/desktop-tauri/node_modules/")

    $commit = (& $git.Source rev-parse HEAD).Trim()
    $version = Get-AppVersion -CargoTomlPath (Join-Path $SourceDir "rust\app\Cargo.toml")

    $env:APP_VERSION = $version
    $env:CARGO_TARGET_DIR = $DesktopCargoTargetDir
    # Link the C runtime statically into the desktop and CLI binaries so they
    # start without the Visual C++ Redistributable (#761). With an explicit
    # --target, RUSTFLAGS does not reach build scripts or proc macros.
    $crtStaticFlag = "-C target-feature=+crt-static"
    if ("$env:RUSTFLAGS" -notmatch [regex]::Escape($crtStaticFlag)) {
        $env:RUSTFLAGS = ("$env:RUSTFLAGS $crtStaticFlag").Trim()
    }
    # `tauri build` sets STATIC_VCRUNTIME=true, and tauri-build then links the
    # VC runtime statically but the UCRT dynamically (/DEFAULTLIB:ucrt.lib),
    # which leaves api-ms-win-crt-* imports in the desktop exe. Turn that off
    # so +crt-static links both statically.
    $env:STATIC_VCRUNTIME = "false"
    if (-not $env:CARGO_BUILD_TARGET -and [System.Runtime.InteropServices.RuntimeInformation]::IsOSPlatform(
        [System.Runtime.InteropServices.OSPlatform]::Windows
    )) {
        $env:CARGO_BUILD_TARGET = "x86_64-pc-windows-msvc"
    }
    if ($env:CARGO_BUILD_TARGET -and $rustup) {
        $installedRustTargets = @(& $rustup.Source target list --installed --toolchain $toolchain)
        Write-Host "Rust installed targets ($toolchain): $($installedRustTargets -join ', ')"
    }
    $env:PNPM_HOME = if ($env:PNPM_HOME) { $env:PNPM_HOME } else { Join-Path $CacheDir "pnpm-home" }

    Write-Host "Building Win-CodexBar $version from $commit"
    Write-Host "Source: $SourceDir"
    Write-Host "Cargo target cache: $DesktopCargoTargetDir"
    Write-Host "GPUI Cargo target cache: $GpuiCargoTargetDir"
    Write-Host "pnpm store cache: $PnpmStoreDir"

    # Corepack picks the pnpm version from the package.json above the working
    # directory. The source root has none, so a run from there gets Corepack's
    # last-known-good pnpm instead of the pinned one. Run pnpm from the app
    # folder, where packageManager pins it, and stop if another version answers.
    $desktopAppDir = Join-Path $SourceDir "apps\desktop-tauri"
    $packageManager = [string](Get-Content -Raw -LiteralPath (Join-Path $desktopAppDir "package.json") | ConvertFrom-Json).packageManager
    if (-not ($packageManager -match '^pnpm@(\d+\.\d+\.\d+)$')) {
        throw "Unexpected packageManager '$packageManager'; expected an exact pnpm pin."
    }
    $expectedPnpm = $Matches[1]
    # Without CI, pnpm asks before it rebuilds node_modules, and a hidden or
    # redirected run waits for an answer that never comes.
    if (-not $env:CI) {
        $env:CI = "true"
    }
    if ($buildTauri -or $buildGpui) {
        Push-Location -LiteralPath $desktopAppDir
        try {
            $activePnpm = ((& $pnpm.Source --version) | Out-String).Trim()
            if ($activePnpm -ne $expectedPnpm) {
                throw "pnpm $activePnpm answers in apps\desktop-tauri; packageManager pins $expectedPnpm. Run scripts\install-release-prerequisites.ps1 or put a Corepack pnpm shim first on PATH."
            }
            Write-Host "pnpm $activePnpm (pinned by packageManager)"
            Invoke-Native $pnpm.Source @(
                "install",
                "--frozen-lockfile",
                "--store-dir", $PnpmStoreDir
            )
        } finally {
            Pop-Location
        }
    }

    if ($BuildPart -eq "All") {
        Write-Host "Starting GPUI and CLI builds alongside the Tauri build"
    }
    $gpuiBuild = $null
    $cliBuild = $null
    if ($buildGpui) {
        $gpuiBuild = Start-LoggedCargoBuild -Name "gpui" -CargoPath $cargo.Source `
            -ArgumentList @("build", "-p", "codexbar-desktop-gpui", "--profile", "release-gpui") `
            -TargetDir $GpuiCargoTargetDir -WorkingDirectory $SourceDir -LogDir $AssetsDir
    }
    if ($buildCli) {
        $cliBuild = Start-LoggedCargoBuild -Name "cli" -CargoPath $cargo.Source `
            -ArgumentList @("build", "--manifest-path", "rust\app\Cargo.toml", "--release", "--bin", "codexbar") `
            -TargetDir $CliCargoTargetDir -WorkingDirectory $SourceDir -LogDir $AssetsDir
    }
    if ($buildTauri) {
        $tauriBuildLog = Join-Path $AssetsDir "tauri-build.log"
        $tauriBuildErrLog = Join-Path $AssetsDir "tauri-build.err.log"
        Write-Host "Running Tauri build. Logs: $tauriBuildLog and $tauriBuildErrLog"
        $tauriBuildArgs = @(
            "exec",
            "tauri",
            "build",
            "--ci",
            "--no-bundle"
        )
        if ($env:CARGO_BUILD_TARGET) {
            $tauriBuildArgs += @("--target", $env:CARGO_BUILD_TARGET)
        }
        $tauriBuildArgs += @("--", "--quiet")
        $quotedArgs = $tauriBuildArgs | ForEach-Object {
            if ($_ -match '[\s"]') {
                '"' + ($_ -replace '"', '\"') + '"'
            } else {
                $_
            }
        }
        $commandLine = "pnpm " + ($quotedArgs -join " ")
        $process = Start-Process -FilePath "cmd.exe" `
            -ArgumentList @("/d", "/s", "/c", $commandLine) `
            -WorkingDirectory $desktopAppDir `
            -NoNewWindow `
            -PassThru `
            -RedirectStandardOutput $tauriBuildLog `
            -RedirectStandardError $tauriBuildErrLog
    }
    $runningBuilds = [ordered]@{}
    if ($buildTauri) { $runningBuilds["tauri"] = $process }
    if ($buildGpui) { $runningBuilds["gpui"] = $gpuiBuild.Process }
    if ($buildCli) { $runningBuilds["cli"] = $cliBuild.Process }
    while (@($runningBuilds.Values | Where-Object { -not $_.HasExited }).Count -gt 0) {
        Start-Sleep -Seconds 30
        $running = @($runningBuilds.Keys | Where-Object { -not $runningBuilds[$_].HasExited })
        Write-Host "Builds still running: $($running -join ', ')"
    }
    $releaseBinDir = if ($env:CARGO_BUILD_TARGET) {
        Join-Path $DesktopCargoTargetDir "$($env:CARGO_BUILD_TARGET)\release"
    } else {
        Join-Path $DesktopCargoTargetDir "release"
    }
    $sourceExe = Join-Path $releaseBinDir "codexbar-desktop-tauri.exe"
    $desktopExe = Join-Path $releaseBinDir "codexbar.exe"
    $legacyDesktopExe = Join-Path $releaseBinDir "codexbar-desktop.exe"
    $tauriExe = Join-Path $releaseBinDir "codexbar-legacy.exe"
    $releaseExe = Join-Path $releaseBinDir "codexbar-cli.exe"
    if ($buildTauri) {
        $process.WaitForExit()
        $process.Refresh()
        if ($null -eq $process.ExitCode) {
            if (Test-Path $sourceExe) {
                Write-Host "Warning: Tauri build did not report an exit code, but produced $sourceExe."
            } else {
                Write-Host "Tauri build did not report an exit code. Last 200 stdout lines:"
                if (Test-Path $tauriBuildLog) {
                    Get-Content $tauriBuildLog -Tail 200
                }
                Write-Host "Last 200 stderr lines:"
                if (Test-Path $tauriBuildErrLog) {
                    Get-Content $tauriBuildErrLog -Tail 200
                }
                throw "pnpm tauri build completed without a reliable exit code"
            }
        }
        $tauriExitCode = if ($null -eq $process.ExitCode) { 0 } else { $process.ExitCode }
        if ($tauriExitCode -ne 0) {
            Write-Host "Tauri build failed with exit code $tauriExitCode. Last 200 stdout lines:"
            if (Test-Path $tauriBuildLog) {
                Get-Content $tauriBuildLog -Tail 200
            }
            Write-Host "Last 200 stderr lines:"
            if (Test-Path $tauriBuildErrLog) {
                Get-Content $tauriBuildErrLog -Tail 200
            }
            throw "pnpm tauri build exited with code $tauriExitCode"
        }

        # The webview source maps are uploaded to Sentry, never embedded in the shipped exe.
        Assert-NoWebviewSourceMaps -DistDir (Join-Path $desktopAppDir "dist")

        # Release builds keep debug info in a separate PDB. The token-gated step uploads
        # this build's desktop exe and its PDB to Sentry by name: the persisted target dir
        # also holds copies from earlier builds (codexbar.exe, codexbar-desktop.exe).
        if ($env:SENTRY_AUTH_TOKEN) {
            $sourcePdb = Join-Path $releaseBinDir "codexbar_desktop_tauri.pdb"
            if (-not (Test-Path $sourcePdb)) {
                throw "Missing $sourcePdb; the release build must keep debug info for Sentry."
            }
            $symbolFiles = @(Get-Item -LiteralPath $sourceExe, $sourcePdb)
            Write-Host "Uploading $($symbolFiles.Count) debug files to Sentry project $sentryTarget"
            Push-Location -LiteralPath $desktopAppDir
            try {
                Invoke-Native $pnpm.Source (@(
                    "exec", "sentry-cli", "debug-files", "upload",
                    $sentryTarget,
                    "--wait"
                ) + @($symbolFiles.FullName))
            } finally {
                Pop-Location
            }
        } else {
            Write-Host "SENTRY_AUTH_TOKEN is not set; skipping the Sentry PDB upload."
        }
        if (-not (Test-Path $sourceExe)) {
            throw "Missing expected Tauri binary: $sourceExe"
        }

        Copy-Item $sourceExe $tauriExe -Force
        if (Get-ObjdumpImportsWebView2Loader -ExePath $tauriExe) {
            throw "codexbar-legacy.exe imports WebView2Loader.dll, but release builds are expected to statically link the loader."
        }
    }

    if ($buildGpui) {
        Assert-LoggedCargoBuild $gpuiBuild
        $gpuiBinDir = if ($env:CARGO_BUILD_TARGET) {
            Join-Path $GpuiCargoTargetDir "$($env:CARGO_BUILD_TARGET)\release-gpui"
        } else {
            Join-Path $GpuiCargoTargetDir "release-gpui"
        }
        $sourceGpuiExe = Join-Path $gpuiBinDir "codexbar-desktop-gpui.exe"
        if (-not (Test-Path $sourceGpuiExe)) {
            throw "Missing expected GPUI binary: $sourceGpuiExe"
        }
        if ($BuildPart -eq "All") {
            Copy-Item $sourceGpuiExe $desktopExe -Force
            Copy-Item $sourceGpuiExe $legacyDesktopExe -Force
        }

        if ($env:SENTRY_AUTH_TOKEN) {
            $gpuiPdb = Join-Path $gpuiBinDir "codexbar_desktop_gpui.pdb"
            if (-not (Test-Path $gpuiPdb)) {
                throw "Missing $gpuiPdb; the release build must keep debug info for Sentry."
            }
            $gpuiSymbolFiles = @(Get-Item -LiteralPath $sourceGpuiExe, $gpuiPdb)
            Write-Host "Uploading $($gpuiSymbolFiles.Count) debug files to Sentry project $sentryTarget"
            Push-Location -LiteralPath $desktopAppDir
            try {
                Invoke-Native $pnpm.Source (@(
                    "exec", "sentry-cli", "debug-files", "upload",
                    $sentryTarget,
                    "--wait"
                ) + @($gpuiSymbolFiles.FullName))
            } finally {
                Pop-Location
            }
        }
    }

    if ($buildCli) {
        Write-Host "CLI Cargo target cache: $CliCargoTargetDir"
        Assert-LoggedCargoBuild $cliBuild

        $cliBinDir = if ($env:CARGO_BUILD_TARGET) {
            Join-Path $CliCargoTargetDir "$($env:CARGO_BUILD_TARGET)\release"
        } else {
            Join-Path $CliCargoTargetDir "release"
        }
        $sourceCliExe = Join-Path $cliBinDir "codexbar.exe"
        if (-not (Test-Path $sourceCliExe)) {
            throw "Missing expected CLI binary: $sourceCliExe"
        }
        if ($BuildPart -eq "All") {
            Copy-Item $sourceCliExe $releaseExe -Force
        }
    }

    if ($BuildPart -eq "Package") {
        Import-ReleaseParts -PartsDir $PartsDir -Commit $commit -BinDir $releaseBinDir -LogDir $AssetsDir
    } elseif ($BuildPart -ne "All") {
        $builtExe = switch ($BuildPart) { "Tauri" { $tauriExe } "Gpui" { $sourceGpuiExe } "Cli" { $sourceCliExe } }
        Save-ReleasePart -Part $BuildPart -ExePath $builtExe -Commit $commit -LogDir $AssetsDir -PartsDir $PartsDir
        return
    }
    $verifyExecutablesScript = Join-Path $SourceDir "scripts\verify-windows-executables.ps1"
    if (-not (Test-Path $verifyExecutablesScript)) {
        throw "Executable verification script not found: $verifyExecutablesScript"
    }
    & $verifyExecutablesScript `
        -DesktopExe $desktopExe `
        -CliExe $releaseExe `
        -LegacyDesktopExe $legacyDesktopExe `
        -TauriExe $tauriExe `
        -CheckCliStdout

    if ($WarmCacheOnly) {
        $warmExe = Join-Path $AssetsDir "CodexBar-$version-warm.exe"
        Copy-Item $desktopExe $warmExe -Force
        Write-Host ""
        Write-Host "Warm build artifact: $warmExe"
        Write-Host "Warm cache completed. Skipping installer packaging because -WarmCacheOnly was supplied."
        return
    }

    $webView2BootstrapperPath = Join-Path $InstallerDepsDir "MicrosoftEdgeWebview2Setup.exe"

    if ($RefreshInstallerDependencies -or -not (Test-Path $webView2BootstrapperPath)) {
        Invoke-DownloadWithRetry -Uri "https://go.microsoft.com/fwlink/p/?LinkId=2124703" -OutFile $webView2BootstrapperPath
    }

    Assert-MicrosoftSignature -Path $webView2BootstrapperPath

    $iscc = Get-InnoSetupCompiler

    $installerOut = Join-Path $CacheDir "installer"
    New-Item -ItemType Directory -Force $installerOut | Out-Null

    Push-Location "rust\installer"
    try {
        Invoke-Native $iscc @(
            "/Qp",
            "/DAppVersion=$version",
            "/DTargetBinDir=$releaseBinDir",
            "/DWebView2BootstrapperPath=$webView2BootstrapperPath",
            "/DOutputDir=$installerOut",
            "/DOutputBaseFilename=CodexBar-$version-Setup",
            "codexbar.iss"
        )
    } finally {
        Pop-Location
    }

    $installer = Join-Path $installerOut "CodexBar-$version-Setup.exe"
    $portableExe = Join-Path $AssetsDir "CodexBar-$version-portable.exe"
    $installerAsset = Join-Path $AssetsDir "CodexBar-$version-Setup.exe"
    $cliZip = Join-Path $AssetsDir "CodexBarCLI-v$version-windows-x64.zip"

    foreach ($path in @($desktopExe, $tauriExe, $releaseExe, $installer)) {
        if (-not (Test-Path $path)) {
            throw "Missing expected asset: $path"
        }
    }

    Copy-Item $desktopExe $portableExe -Force
    Copy-Item $installer $installerAsset -Force
    Compress-Archive -Path $releaseExe -DestinationPath $cliZip -Force

    $zipVerifyDir = Join-Path ([IO.Path]::GetTempPath()) ("codexbar-cli-zip-verify-" + [guid]::NewGuid().ToString('N'))
    Expand-Archive -LiteralPath $cliZip -DestinationPath $zipVerifyDir -Force
    $extractedCli = Join-Path $zipVerifyDir "codexbar-cli.exe"
    if (-not (Test-Path -LiteralPath $extractedCli -PathType Leaf)) { throw "CLI zip missing codexbar-cli.exe entry: $cliZip" }
    if ((Get-FileHash -LiteralPath $extractedCli -Algorithm SHA256).Hash -cne (Get-FileHash -LiteralPath $releaseExe -Algorithm SHA256).Hash) { throw "CLI zip entry hash mismatch: $cliZip" }

    $portableZip = Join-Path $AssetsDir "CodexBar-$version-portable.zip"
    Compress-Archive -Path $desktopExe, $tauriExe -DestinationPath $portableZip -Force
    $portableVerifyDir = Join-Path ([IO.Path]::GetTempPath()) ("codexbar-portable-zip-verify-" + [guid]::NewGuid().ToString('N'))
    try {
        Expand-Archive -LiteralPath $portableZip -DestinationPath $portableVerifyDir -Force
        foreach ($exe in @($desktopExe, $tauriExe)) {
            $entry = Join-Path $portableVerifyDir (Split-Path $exe -Leaf)
            if (-not (Test-Path -LiteralPath $entry -PathType Leaf)) { throw "Portable zip missing $(Split-Path $exe -Leaf): $portableZip" }
            if ((Get-FileHash -LiteralPath $entry -Algorithm SHA256).Hash -cne (Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash) { throw "Portable zip entry hash mismatch: $entry" }
        }
    } finally {
        if (Test-Path -LiteralPath $portableVerifyDir) { Remove-Item -LiteralPath $portableVerifyDir -Recurse -Force }
    }

    foreach ($asset in @($installerAsset, $portableExe, $portableZip, $cliZip)) {
        $fileName = Split-Path $asset -Leaf
        $hash = (Get-FileHash -Algorithm SHA256 $asset).Hash.ToLower()
        "$hash  $fileName" | Set-Content -Encoding ascii "$asset.sha256"
    }

    if ($SmokeInstall) {
        $smokeScript = Join-Path $SourceDir "scripts\windows-smoke-install.ps1"
        if (-not (Test-Path $smokeScript)) {
            throw "Smoke install script not found: $smokeScript"
        }
        & $smokeScript -InstallerPath $installerAsset -ExpectedVersion $version
        if ($LASTEXITCODE -ne 0) {
            throw "Smoke install failed with exit code $LASTEXITCODE"
        }
    }

    if ($buildVelopack) {
        $velopackOut = Join-Path $AssetsDir "velopack-$version"
        $packer = Join-Path $SourceDir 'scripts\velopack-pack.ps1'
        # vpk refuses to repack a version already in its output folder.
        if (Test-Path -LiteralPath $velopackOut) {
            Remove-Item -LiteralPath $velopackOut -Recurse -Force
        }
        Write-Host "Packaging GPUI with Velopack: $velopackOut"
        & $packer -GpuiExe $desktopExe -CliExe $releaseExe -Version $version `
            -OutDir $velopackOut -Vpk $vpk
    }

    Write-Host ""
    Write-Host "Release assets:"
    Get-ChildItem $AssetsDir -Filter "CodexBar*" |
        Sort-Object Name |
        Select-Object Name, Length, LastWriteTime |
        Format-Table -AutoSize
} finally {
    Pop-Location
}
