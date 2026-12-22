#Requires -Version 5.1
<##
.SYNOPSIS
    Provision the pinned toolchain and run the canonical check slice on the
    CircleCI Windows executor.

.DESCRIPTION
    Owns the provisioning that used to live inline in .circleci/config.yml:

    - Rust: pinned by -RustVersion (the config passes the same version the
      target cache key is keyed on). If rustup is
      absent it is installed from static.rust-lang.org with the adjacent
      official .sha256 file verified (Get-FileHash) before execution. Never
      `curl | iex`.
    - Node: exact version pinned by -NodeVersion (in major -NodeMajor). When the
      image's Node is not that exact version, the official nodejs.org zip is
      downloaded and its SHA-256 is checked against the pinned entry in
      scripts\circleci-pinned-node.sha256 before extraction. The checksum never
      comes from the network. The zip extracts into a fresh directory under
      %TEMP%, so the image's own Node is not replaced.
    - Bun: the exact version in .bun-version; when the image's Bun differs, the
      official Windows zip is downloaded and checked against
      scripts\circleci-pinned-bun.sha256 before extraction.
    - pnpm: the exact packageManager pin from apps/desktop-tauri/package.json
      is activated by corepack and asserted.
    - Checks: delegates everything else to scripts\local-check.ps1 -Slice <slice>,
      the single source of truth for fmt/clippy/test/frontend lint and
      guard steps.

    Pure checksum logic lives in scripts\circleci-pr-common.ps1 and is
    exercised by scripts\circleci-pr.tests.ps1 without network access.
#>
[CmdletBinding()]
param(
    # Pinned Rust version installed and asserted (single source of truth:
    # .circleci/config.yml passes the same value its cache keys use).
    [Parameter(Mandatory)][string]$RustVersion,

    # Exact Node version to install if the image does not already provide it.
    [Parameter(Mandatory)][string]$NodeVersion,

    # Major of -NodeVersion; must agree with it.
    [Parameter(Mandatory)][ValidateRange(1, 99)][int]$NodeMajor,

    # CI slice this node runs. Empty derives it from CIRCLE_NODE_INDEX and
    # CIRCLE_NODE_TOTAL (see Get-CiSliceForNode in circleci-pr-common.ps1).
    [ValidateSet('ci', 'ci-rust-checks', 'ci-frontend', 'ci-tests-a', 'ci-tests-b')][string]$Slice = '',

    # Repository root; defaults to the checkout this script lives in.
    [AllowEmptyString()][string]$RepoRoot = ''
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}

. (Join-Path $PSScriptRoot 'circleci-pr-common.ps1')

if ([string]::IsNullOrWhiteSpace($Slice)) {
    $Slice = Get-CiSliceForNode -NodeIndex ([string]$env:CIRCLE_NODE_INDEX) -NodeTotal ([string]$env:CIRCLE_NODE_TOTAL)
}
$nodeIndexLabel = if ([string]::IsNullOrWhiteSpace($env:CIRCLE_NODE_INDEX)) { '0' } else { $env:CIRCLE_NODE_INDEX }
$nodeTotalLabel = if ([string]::IsNullOrWhiteSpace($env:CIRCLE_NODE_TOTAL)) { '1' } else { $env:CIRCLE_NODE_TOTAL }

Push-Location $RepoRoot
try {
    # --- Rust ---------------------------------------------------------------
    $rustStopwatch = [System.Diagnostics.Stopwatch]::StartNew()
    if (-not (Get-Command rustup -ErrorAction SilentlyContinue)) {
        Write-Host 'rustup is unavailable on the image; installing via verified rustup-init.exe (winget is not on the hosted image).'
        $rustupInit = Join-Path $env:TEMP 'rustup-init.exe'
        $rustupUrl = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
        & curl.exe -sSfL -o $rustupInit $rustupUrl
        if ($LASTEXITCODE -ne 0) { throw "downloading rustup-init.exe exited with code $LASTEXITCODE" }
        # Official checksum published adjacent to the binary.
        $rustupShaFile = Join-Path $env:TEMP 'rustup-init.exe.sha256'
        & curl.exe -sSfL -o $rustupShaFile "$rustupUrl.sha256"
        if ($LASTEXITCODE -ne 0) { throw "downloading rustup-init.exe.sha256 exited with code $LASTEXITCODE" }
        $expectedRustupSha = Get-ExpectedSha256 -ChecksumText (Get-Content -Raw -LiteralPath $rustupShaFile) -FileName 'rustup-init.exe'
        Assert-FileSha256 -Path $rustupInit -ExpectedSha256 $expectedRustupSha
        Write-Host "[ok] rustup-init.exe SHA-256 verified ($expectedRustupSha)"
        & $rustupInit -y --default-toolchain none --profile minimal
        if ($LASTEXITCODE -ne 0) { throw "rustup-init exited with code $LASTEXITCODE" }
        $env:Path = "$(Join-Path $env:USERPROFILE '.cargo\bin');$env:Path"
    }
    & rustup toolchain install $RustVersion --profile minimal -c rustfmt -c clippy -t x86_64-pc-windows-msvc
    if ($LASTEXITCODE -ne 0) { throw "rustup toolchain install exited with code $LASTEXITCODE" }
    & rustup default $RustVersion
    if ($LASTEXITCODE -ne 0) { throw "rustup default exited with code $LASTEXITCODE" }
    $activeRust = ((& rustc --version) -join ' ').Trim()
    if ($activeRust -notmatch [regex]::Escape($RustVersion)) { throw "rustc reports '$activeRust'; expected pinned $RustVersion." }
    Write-Host "[ok] rustup default $RustVersion (rustc $activeRust)"
    # The job sets the MSVC linker to rust-lld.exe, which ships in the rustc
    # sysroot but is not on PATH. Pin its absolute path so cargo and build
    # scripts never depend on rustc's linker PATH lookup.
    if ($env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER -eq 'rust-lld.exe') {
        $sysroot = ((& rustc --print sysroot) -join '').Trim()
        $rustLld = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-msvc\bin\rust-lld.exe'
        if (-not (Test-Path -LiteralPath $rustLld -PathType Leaf)) { throw "rust-lld.exe is missing from the $RustVersion sysroot ($rustLld)." }
        $env:CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_LINKER = $rustLld
        Write-Host "[ok] MSVC linker $rustLld"
    }

    $rustSetupSeconds = [math]::Round($rustStopwatch.Elapsed.TotalSeconds, 1)

    # --- Node and pnpm -----------------------------------------------------
    # Only ci and ci-frontend need Node and pnpm. The test slices compile the Tauri
    # crate without dist (generate_context! uses devUrl in debug).
    if ($Slice -in @('ci', 'ci-frontend')) {
        $nodeStopwatch = [System.Diagnostics.Stopwatch]::StartNew()
        # --- Node ---------------------------------------------------------------
        # The image's own Node may occupy C:\Program Files\nodejs, so probe with
        # that prefix first and keep it on PATH for every branch below.
        $env:Path = "C:\Program Files\nodejs;$env:Path"
        # NOTE: these locals are case-insensitively distinct from the $NodeVersion
        # parameter; never reuse $nodeVersion here or it clobbers the pinned
        # version before the zip URL is built (dist/vv<image>/... -> 404).
        $nodeDir = ''
        $imageNodeVersion = $null
        if (Get-Command node -ErrorAction SilentlyContinue) { $imageNodeVersion = (& node --version).Trim() }
        # Keep the image version available when the hosted image already provides
        # the required major and no download is needed.
        $installedNodeVersion = $imageNodeVersion
        if (-not $NodeVersion.StartsWith("$NodeMajor.")) { throw "-NodeVersion $NodeVersion is not in major $NodeMajor." }
        # An older patch of the same major can still carry a fixed CVE, so only the exact pin is accepted.
        # The image's Node is used only when it is the exact pin. Otherwise the official
        # zip is fetched and checked against the SHA-256 pinned in this repo.
        if ($imageNodeVersion -ne "v$NodeVersion") {
            $found = if ($imageNodeVersion) { $imageNodeVersion } else { 'none' }
            Write-Host "Node $NodeVersion is required (image has $found); installing the official zip (winget is not on the hosted image)."
            $zipName = "node-v$NodeVersion-win-x64.zip"
            # The expected digest comes from the checksum file in this repo, never from the network.
            # The file must name this exact zip, so a Node bump without a new pinned hash fails here.
            $pinnedShaFile = Join-Path $PSScriptRoot 'circleci-pinned-node.sha256'
            $pinnedShaText = Get-Content -Raw -LiteralPath $pinnedShaFile
            if ($pinnedShaText -notmatch ('(?m)^[0-9a-fA-F]{64}\s+\*?' + [regex]::Escape($zipName) + '\s*$')) {
                throw "scripts\circleci-pinned-node.sha256 has no entry for $zipName; add its line from the official SHASUMS256.txt when bumping Node."
            }
            $expectedNodeSha = Get-ExpectedSha256 -ChecksumText $pinnedShaText -FileName $zipName
            $zipPath = Join-Path $env:TEMP $zipName
            & curl.exe -sSfL -o $zipPath "https://nodejs.org/dist/v$NodeVersion/$zipName"
            if ($LASTEXITCODE -ne 0) { throw "downloading Node zip exited with code $LASTEXITCODE" }
            Assert-FileSha256 -Path $zipPath -ExpectedSha256 $expectedNodeSha
            Write-Host "[ok] $zipName SHA-256 verified ($expectedNodeSha)"
            # A fresh, uniquely named extraction root; the image's own Node is never overwritten.
            $nodeRoot = Join-Path $env:TEMP ('wcb-node-' + [guid]::NewGuid().ToString('N'))
            New-Item -ItemType Directory -Force -Path $nodeRoot | Out-Null
            # Windows' own bsdtar: a PATH tar such as Git's GNU tar cannot read C:\ paths.
            $tarExe = Join-Path $env:SystemRoot 'System32\tar.exe'
            if (Test-Path -LiteralPath $tarExe -PathType Leaf) {
                & $tarExe -xf $zipPath -C $nodeRoot
                if ($LASTEXITCODE -ne 0) { throw "tar.exe extracting $zipName exited with code $LASTEXITCODE" }
            } else {
                Expand-Archive -LiteralPath $zipPath -DestinationPath $nodeRoot -Force
            }
            $nodeDir = Join-Path $nodeRoot "node-v$NodeVersion-win-x64"
            $nodeExe = Join-Path $nodeDir 'node.exe'
            if (-not (Test-Path -LiteralPath $nodeExe -PathType Leaf)) { throw 'node.exe is missing from the extracted Node zip.' }
            if (-not (Test-Path -LiteralPath (Join-Path $nodeDir 'corepack.cmd') -PathType Leaf)) { throw 'corepack.cmd is missing from the extracted Node zip.' }
            $installedNodeVersion = (& $nodeExe --version).Trim()
            if ($installedNodeVersion -ne "v$NodeVersion") { throw "Node $installedNodeVersion is installed; required $NodeVersion." }
        }
        $env:Path = "$(if ($nodeDir) { "$nodeDir;" })$env:Path"
        Write-Host "[ok] Node $installedNodeVersion"

        # --- pnpm ---------------------------------------------------------------
        $pnpmShimDir = Join-Path $env:LOCALAPPDATA 'CodexBar\ci-toolchain\pnpm'
        New-Item -ItemType Directory -Force -Path $pnpmShimDir | Out-Null
        & corepack enable --install-directory $pnpmShimDir
        if ($LASTEXITCODE -ne 0) { throw "corepack enable exited with code $LASTEXITCODE" }
        # packageManager in apps/desktop-tauri/package.json is the source of
        # truth for the pnpm version (no hardcoded drift).
        $packageManager = [string]((Get-Content -Raw -LiteralPath (Join-Path $RepoRoot 'apps\desktop-tauri\package.json') | ConvertFrom-Json).packageManager)
        if ($packageManager -notmatch '^pnpm@(.+)$') { throw "packageManager '$packageManager' does not match ^pnpm@<version>." }
        $expectedPnpm = $Matches[1]
        & corepack prepare $packageManager --activate
        if ($LASTEXITCODE -ne 0) { throw "corepack prepare $packageManager --activate exited with code $LASTEXITCODE" }
        $env:Path = "$pnpmShimDir;$env:Path"
        $pnpmVersion = (& pnpm --version).Trim()
        if ($pnpmVersion -ne $expectedPnpm) { throw "pnpm $pnpmVersion is active; expected exact $expectedPnpm (packageManager $packageManager)." }
        Write-Host "[ok] pnpm $pnpmVersion"

        # --- Bun ---
        $bunVersion = (Get-Content -Raw -LiteralPath (Join-Path $RepoRoot '.bun-version')).Trim()
        if ($bunVersion -notmatch '^\d+\.\d+\.\d+$') { throw ".bun-version '$bunVersion' is not an exact semver version." }
        $imageBunVersion = $null
        if (Get-Command bun -ErrorAction SilentlyContinue) { $imageBunVersion = ((& bun --version) -join '').Trim() }
        if ($imageBunVersion -ne $bunVersion) {
            $bunZipName = 'bun-windows-x64.zip'
            $bunShaText = Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'circleci-pinned-bun.sha256')
            $expectedBunSha = Get-ExpectedSha256 -ChecksumText $bunShaText -FileName "bun-v$bunVersion/$bunZipName"
            $bunZipPath = Join-Path $env:TEMP $bunZipName
            & curl.exe -sSfL -o $bunZipPath "https://github.com/oven-sh/bun/releases/download/bun-v$bunVersion/$bunZipName"
            if ($LASTEXITCODE -ne 0) { throw "downloading Bun zip exited with code $LASTEXITCODE" }
            Assert-FileSha256 -Path $bunZipPath -ExpectedSha256 $expectedBunSha
            Write-Host "[ok] $bunZipName SHA-256 verified ($expectedBunSha)"
            $bunRoot = Join-Path $env:TEMP ('wcb-bun-' + [guid]::NewGuid().ToString('N'))
            Expand-Archive -LiteralPath $bunZipPath -DestinationPath $bunRoot -Force
            $bunDir = Join-Path $bunRoot 'bun-windows-x64'
            if (-not (Test-Path -LiteralPath (Join-Path $bunDir 'bun.exe') -PathType Leaf)) { throw 'bun.exe is missing from the extracted Bun zip.' }
            $env:Path = "$bunDir;$env:Path"
        }
        $activeBun = ((& bun --version) -join '').Trim()
        if ($activeBun -ne $bunVersion) { throw "Bun $activeBun is active; expected pinned $bunVersion." }
        Write-Host "[ok] Bun $activeBun"

        $nodeSetupSeconds = [math]::Round($nodeStopwatch.Elapsed.TotalSeconds, 1)
    }

    # --- Checks -------------------------------------------------------------
    # Delegate this node's slice to local-check.ps1 (fmt/clippy/test, frontend
    # lint/test/build, guard steps). local-check.ps1 resolves commands through
    # PATH, so this in-process call inherits the provisioned toolchain.
    # Step timings and the cargo timing report go to ~/ci-timings (uploaded as
    # a CircleCI artifact).
    $env:CI_TIMINGS_DIR = Join-Path $env:USERPROFILE 'ci-timings'
    New-Item -ItemType Directory -Force -Path $env:CI_TIMINGS_DIR | Out-Null
    Write-Host "[ok] node $nodeIndexLabel/$nodeTotalLabel runs slice $Slice"
    # Setup seconds go next to the step timings in the ci-timings artifact. Diagnostics
    # only: a write failure warns and never fails the job.
    $setupLines = New-Object System.Collections.Generic.List[string]
    $setupLines.Add((Format-SetupTimingLine -Name 'Rust toolchain provisioning' -Seconds $rustSetupSeconds))
    if ($Slice -in @('ci', 'ci-frontend')) {
        $setupLines.Add((Format-SetupTimingLine -Name 'Node and pnpm provisioning' -Seconds $nodeSetupSeconds))
    }
    $setupLines | ForEach-Object { Write-Host $_ }
    try {
        Set-Content -LiteralPath (Join-Path $env:CI_TIMINGS_DIR "setup-timings-$Slice.txt") -Value $setupLines.ToArray() -Encoding UTF8
    } catch {
        Write-Warning "Could not write setup timings to $($env:CI_TIMINGS_DIR): $($_.Exception.Message)"
    }
    & powershell.exe -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $RepoRoot 'scripts\local-check.ps1') -Slice $Slice
    if ($LASTEXITCODE -ne 0) { throw "local-check.ps1 -Slice $Slice failed with exit code $LASTEXITCODE" }
} finally {
    Pop-Location
}
