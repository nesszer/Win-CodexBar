#Requires -Version 5.1
<##
.SYNOPSIS
    Provision and assert the Windows release toolchain.

.DESCRIPTION
    The hosted build has no credentials. Missing machine tools may be installed
    from the explicit winget package IDs below; the versions used by the build
    are then asserted before any source or artifact work starts. Use -AssertOnly
    for a no-network local check.
#>

[CmdletBinding()]
param(
    [switch]$AssertOnly,
    # Skip the .NET SDK and vpk check for builds that pass -SkipVelopack.
    [switch]$SkipVelopack,
    [string]$RepoRoot = ''
)

Set-StrictMode -Version Latest
if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot 'release-pipeline-common.ps1')

function Invoke-Native {
    param([Parameter(Mandatory)][string]$FilePath, [Parameter(Mandatory)][string[]]$Arguments)

    & $FilePath @Arguments
    if ($LASTEXITCODE -ne 0) {
        throw "$FilePath exited with code $LASTEXITCODE"
    }
}

function Get-CommandPath {
    param([Parameter(Mandatory)][string]$Name)

    $command = Get-Command $Name -ErrorAction SilentlyContinue
    if ($command) { return $command.Source }
    return $null
}

function Install-WingetPackage {
    param(
        [Parameter(Mandatory)][string]$Id,
        [switch]$Upgrade
    )

    if ($AssertOnly) {
        throw "Missing prerequisite '$Id' (AssertOnly mode does not install packages)."
    }
    $winget = Get-CommandPath 'winget'
    if (-not $winget) {
        throw "Missing '$Id' and winget is unavailable. Install the pinned package on the CircleCI Windows image."
    }
    Write-Host "Installing winget package $Id"
    $arguments = @(
        'install', '--id', $Id, '--exact', '--source', 'winget',
        '--silent', '--accept-source-agreements', '--accept-package-agreements'
    )
    if ($Upgrade) { $arguments += '--upgrade' }
    Invoke-Native $winget $arguments
}

function Require-Command {
    param([Parameter(Mandatory)][string]$Name, [Parameter(Mandatory)][string]$PackageId)

    $path = Get-CommandPath $Name
    if (-not $path) {
        Install-WingetPackage $PackageId
        $path = Get-CommandPath $Name
    }
    if (-not $path) {
        throw "Required command '$Name' is still unavailable after provisioning '$PackageId'."
    }
    Write-Host "[ok] $($Name): $path"
    return $path
}

function Get-InnoSetupCompiler {
    $candidates = @(
        (Join-Path ${env:ProgramFiles(x86)} 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:ProgramFiles 'Inno Setup 6\ISCC.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Inno Setup 6\ISCC.exe')
    )
    foreach ($candidate in $candidates) {
        if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) { return $candidate }
    }
    return (Get-CommandPath 'ISCC.exe')
}
function Refresh-PrerequisitePath {
    $machinePath = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    $userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
    $paths = @($env:Path, $machinePath, $userPath) | Where-Object {
        -not [string]::IsNullOrWhiteSpace($_)
    }
    if ($paths.Count -gt 0) {
        $env:Path = $paths -join ';'
    }
}

function Add-PrerequisitePath {
    param([Parameter(Mandatory)][string]$Path)

    if (-not (Test-Path -LiteralPath $Path -PathType Container)) {
        throw "Cannot add missing tool directory to PATH: $Path"
    }
    if (@($env:Path -split ';' | Where-Object { $_ }) -notcontains $Path) {
        $env:Path = "$Path;$env:Path"
    }
    # AssertOnly only checks this machine; it must not rewrite the saved PATH.
    if ($AssertOnly) {
        return
    }
    foreach ($scope in @('Machine', 'User')) {
        try {
            $scopePath = [Environment]::GetEnvironmentVariable('Path', $scope)
            $scopeEntries = @($scopePath -split ';' | Where-Object { $_ })
            if ($scopeEntries -notcontains $Path) {
                [Environment]::SetEnvironmentVariable('Path', "$Path;$scopePath", $scope)
            }
        } catch {
            Write-Warning "Could not persist PATH for $scope scope: $($_.Exception.Message)"
        }
    }
}

function Invoke-PrerequisiteDownload {
    param(
        [Parameter(Mandatory)][string]$Uri,
        [Parameter(Mandatory)][string]$Destination
    )

    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
    $maxAttempts = 3
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        try {
            Write-Host "Downloading $Uri (attempt $attempt/$maxAttempts)"
            Invoke-WebRequest -UseBasicParsing -Uri $Uri -OutFile $Destination
            return
        } catch {
            if ($attempt -lt $maxAttempts) {
                Write-Warning "Download failed (attempt $attempt/$maxAttempts): $($_.Exception.Message)"
                Start-Sleep -Seconds 10
            } else {
                throw
            }
        }
    }
}

function Assert-PrerequisiteDownloadHash {
    param(
        [Parameter(Mandatory)][string]$Uri,
        [Parameter(Mandatory)][string]$FilePath
    )

    $fileName = Split-Path -Leaf $FilePath
    $checksums = (Invoke-WebRequest -UseBasicParsing -Uri $Uri).Content
    $pattern = "\s$([regex]::Escape($fileName))$"
    $line = @($checksums -split "`r?`n" | Where-Object { $_ -match $pattern } | Select-Object -First 1)
    if ($line.Count -ne 1) {
        throw "No SHA-256 checksum was published for $fileName."
    }
    $expected = ($line[0] -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -LiteralPath $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        throw "SHA-256 mismatch for $fileName (actual $actual, expected $expected)."
    }
    Write-Host "[ok] SHA-256 $fileName"
}

function Install-ChocoPackageFallback {
    param([Parameter(Mandatory)][string]$Id)

    if ($AssertOnly) {
        throw "Missing prerequisite '$Id' (AssertOnly mode does not install packages)."
    }
    $choco = Get-CommandPath 'choco'
    if (-not $choco) {
        throw "choco is unavailable."
    }
    $maxAttempts = 3
    for ($attempt = 1; $attempt -le $maxAttempts; $attempt++) {
        Write-Host "Installing Chocolatey package $Id (attempt $attempt/$maxAttempts)"
        $previousErrorActionPreference = $ErrorActionPreference
        try {
            $ErrorActionPreference = 'Continue'
            & $choco install $Id --yes --no-progress 2>&1 | ForEach-Object { Write-Host $_ }
            $chocoExit = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previousErrorActionPreference
        }
        if ($chocoExit -eq 0) {
            Refresh-PrerequisitePath
            return
        }
        if ($attempt -lt $maxAttempts) {
            Write-Warning "choco install $Id exited with code $chocoExit (attempt $attempt/$maxAttempts), retrying in 10s"
            Start-Sleep -Seconds 10
        } else {
            throw "choco install $Id exited with code $chocoExit after $maxAttempts attempts."
        }
    }
}

function Install-PackageWithFallback {
    param(
        [Parameter(Mandatory)][string]$WingetId,
        [Parameter(Mandatory)][string]$ChocoId
    )

    if ($AssertOnly) {
        throw "Missing prerequisite '$WingetId' (AssertOnly mode does not install packages)."
    }
    $attempts = New-Object System.Collections.Generic.List[string]
    if (Get-CommandPath 'winget') {
        try {
            Install-WingetPackage $WingetId | Out-Null
            Refresh-PrerequisitePath
            return
        } catch {
            $attempts.Add("winget: $($_.Exception.Message)")
        }
    } else {
        $attempts.Add('winget: unavailable')
    }
    if (Get-CommandPath 'choco') {
        try {
            Install-ChocoPackageFallback $ChocoId | Out-Null
            return
        } catch {
            $attempts.Add("choco: $($_.Exception.Message)")
        }
    } else {
        $attempts.Add('choco: unavailable')
    }
    if ($WingetId -eq 'Rustlang.Rustup') {
        try {
            $rustupInit = Join-Path ([IO.Path]::GetTempPath()) 'rustup-init.exe'
            Invoke-PrerequisiteDownload 'https://win.rustup.rs/x86_64' $rustupInit
            Write-Host 'Installing rustup via official rustup-init.exe'
            $previousErrorActionPreference = $ErrorActionPreference
            try {
                $ErrorActionPreference = 'Continue'
                & $rustupInit '-y' '--default-toolchain' 'stable-x86_64-pc-windows-msvc' '--profile' 'default' '--no-modify-path' 2>&1 | ForEach-Object { Write-Host $_ }
                $rustupInitExit = $LASTEXITCODE
            } finally {
                $ErrorActionPreference = $previousErrorActionPreference
            }
            if ($rustupInitExit -ne 0) {
                throw "rustup-init.exe exited with code $rustupInitExit."
            }
            $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
            if (Test-Path -LiteralPath $cargoBin -PathType Container) {
                Add-PrerequisitePath $cargoBin
            }
            Refresh-PrerequisitePath
            return
        } catch {
            $attempts.Add("rustup-init: $($_.Exception.Message)")
        }
    }
    throw "Unable to provision '$WingetId'/'$ChocoId'. $($attempts -join '; ')"
}

function Require-PrerequisiteCommand {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][string]$WingetId,
        [Parameter(Mandatory)][string]$ChocoId
    )

    $path = Get-CommandPath $Name
    if (-not $path) {
        Install-PackageWithFallback $WingetId $ChocoId | Out-Null
        $path = Get-CommandPath $Name
    }
    if (-not $path) {
        throw "Required command '$Name' is still unavailable after provisioning '$WingetId'."
    }
    Write-Host "[ok] $($Name): $path"
    return $path
}

function Get-NodeInfoFallback {
    Refresh-PrerequisitePath
    $path = Get-CommandPath 'node'
    if (-not $path) {
        $candidates = @(
            (Join-Path $env:ProgramFiles 'nodejs\node.exe'),
            (Join-Path ${env:ProgramFiles(x86)} 'nodejs\node.exe'),
            (Join-Path $env:LOCALAPPDATA 'Programs\nodejs\node.exe')
        )
        foreach ($candidate in $candidates) {
            if ($candidate -and (Test-Path -LiteralPath $candidate -PathType Leaf)) {
                $path = $candidate
                break
            }
        }
    }
    if (-not $path) { return $null }
    $version = (& $path --version).Trim()
    $major = $null
    try {
        $major = Get-NodeMajor $version
    } catch {
        $major = $null
    }
    return [pscustomobject]@{
        Path = $path
        Version = $version
        Major = $major
    }
}

function Test-NodeInfoMeetsRequirement {
    param(
        $Info,
        [Parameter(Mandatory)][int]$RequiredMajor,
        [Parameter(Mandatory)][string]$MinimumVersion
    )

    if (-not $Info -or $Info.Major -ne $RequiredMajor) { return $false }
    return Test-NodeVersionAtLeast $Info.Version $MinimumVersion
}

function Install-NodeMsiFallback {
    param([Parameter(Mandatory)][string]$Version)

    $root = Join-Path ([IO.Path]::GetTempPath()) 'codexbar-node-bootstrap'
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    $fileName = "node-$Version-x64.msi"
    $installer = Join-Path $root $fileName
    $baseUri = "https://nodejs.org/dist/$Version"
    Invoke-PrerequisiteDownload "$baseUri/$fileName" $installer
    Assert-PrerequisiteDownloadHash "$baseUri/SHASUMS256.txt" $installer
    $msiexec = Join-Path $env:WINDIR 'System32\msiexec.exe'
    if (-not (Test-Path -LiteralPath $msiexec -PathType Leaf)) {
        throw "msiexec.exe is unavailable at $msiexec."
    }
    Write-Host "Installing Node $Version from MSI"
    & $msiexec '/i' $installer '/quiet' '/norestart'
    if (($LASTEXITCODE -ne 0) -and ($LASTEXITCODE -ne 3010)) {
        throw "msiexec.exe exited with code $LASTEXITCODE."
    }
    Refresh-PrerequisitePath
}

function Install-NodeZipFallback {
    param([Parameter(Mandatory)][string]$Version)

    $root = Join-Path $env:LOCALAPPDATA 'CodexBar\release-toolchain\node'
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    $staging = Join-Path ([IO.Path]::GetTempPath()) 'codexbar-node-bootstrap'
    New-Item -ItemType Directory -Force -Path $staging | Out-Null
    $fileName = "node-$Version-win-x64.zip"
    $archive = Join-Path $staging $fileName
    $baseUri = "https://nodejs.org/dist/$Version"
    Invoke-PrerequisiteDownload "$baseUri/$fileName" $archive
    Assert-PrerequisiteDownloadHash "$baseUri/SHASUMS256.txt" $archive
    $installRoot = Join-Path $root $Version
    Expand-Archive -LiteralPath $archive -DestinationPath $installRoot -Force
    $nodeDirectory = Join-Path $installRoot "node-$Version-win-x64"
    Add-PrerequisitePath $nodeDirectory
}

function Install-NodeWithFallback {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$WingetId,
        [Parameter(Mandatory)][int]$RequiredMajor
    )

    if ($AssertOnly) {
        throw "Node $RequiredMajor.x is required; AssertOnly mode does not install packages."
    }
    $attempts = New-Object System.Collections.Generic.List[string]
    if (Get-CommandPath 'winget') {
        try {
            Install-WingetPackage $WingetId -Upgrade | Out-Null
            $info = Get-NodeInfoFallback
            if (Test-NodeInfoMeetsRequirement $info $RequiredMajor $Version) { return }
            $found = if ($info) { $info.Version } else { 'unavailable' }
            $attempts.Add("winget: installed $found, expected $Version or newer in major $RequiredMajor")
        } catch {
            $attempts.Add("winget: $($_.Exception.Message)")
        }
    } else {
        $attempts.Add('winget: unavailable')
    }
    try {
        Install-NodeMsiFallback $Version | Out-Null
        $info = Get-NodeInfoFallback
        if (Test-NodeInfoMeetsRequirement $info $RequiredMajor $Version) { return }
        $found = if ($info) { $info.Version } else { 'unavailable' }
        $attempts.Add("MSI: installed $found, expected $Version or newer in major $RequiredMajor")
    } catch {
        $attempts.Add("MSI: $($_.Exception.Message)")
    }
    if (Get-CommandPath 'choco') {
        try {
            Install-ChocoPackageFallback 'nodejs-lts' | Out-Null
            $info = Get-NodeInfoFallback
            if (Test-NodeInfoMeetsRequirement $info $RequiredMajor $Version) { return }
            $found = if ($info) { $info.Version } else { 'unavailable' }
            $attempts.Add("choco: installed $found, expected $Version or newer in major $RequiredMajor")
        } catch {
            $attempts.Add("choco: $($_.Exception.Message)")
        }
    } else {
        $attempts.Add('choco: unavailable')
    }
    try {
        Install-NodeZipFallback $Version | Out-Null
        $info = Get-NodeInfoFallback
        if (Test-NodeInfoMeetsRequirement $info $RequiredMajor $Version) { return }
        $found = if ($info) { $info.Version } else { 'unavailable' }
        $attempts.Add("zip: installed $found, expected $Version or newer in major $RequiredMajor")
    } catch {
        $attempts.Add("zip: $($_.Exception.Message)")
    }
    throw "Unable to provision Node $Version or newer (major $RequiredMajor). $($attempts -join '; ')"
}

function Get-InnoSetupVersion {
    param([Parameter(Mandatory)][string]$CompilerPath)

    # ISCC.exe carries no usable file version, so a one-line script makes the
    # compiler report its own. This also works for a portable copy.
    $probe = Join-Path ([IO.Path]::GetTempPath()) "codexbar-inno-version-$PID.iss"
    Set-Content -LiteralPath $probe -Encoding ASCII -Value '#pragma error "inno-version=" + DecodeVer(Ver, 3)'
    $previousErrorActionPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $output = (& $CompilerPath '/Q' $probe 2>&1 | Out-String)
    } finally {
        $ErrorActionPreference = $previousErrorActionPreference
        Remove-Item -LiteralPath $probe -Force -ErrorAction SilentlyContinue
    }
    if ($output -match 'inno-version=(\d+\.\d+\.\d+)') { return $Matches[1] }
    return 'unknown'
}

# One exact release, checked by hash. winget and choco would install the newest one;
# rust/installer/codexbar.iss says why the version matters and refuses any other.
function Install-PinnedInnoSetup {
    $root = Join-Path ([IO.Path]::GetTempPath()) 'codexbar-inno-bootstrap'
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    $installer = Join-Path $root "innosetup-$innoSetupVersion.exe"
    $tag = 'is-' + $innoSetupVersion.Replace('.', '_')
    Invoke-PrerequisiteDownload "https://github.com/jrsoftware/issrc/releases/download/$tag/innosetup-$innoSetupVersion.exe" $installer
    $hash = (Get-FileHash -LiteralPath $installer -Algorithm SHA256).Hash
    if ($hash -ne $innoSetupSha256) {
        throw "Inno Setup $innoSetupVersion download has SHA-256 $hash; expected $innoSetupSha256."
    }
    Write-Host "Installing Inno Setup $innoSetupVersion"
    $setup = Start-Process -FilePath $installer -ArgumentList '/VERYSILENT', '/SUPPRESSMSGBOXES', '/NORESTART', '/SP-' -PassThru
    $setup.WaitForExit()
    if ($setup.ExitCode -ne 0) {
        throw "Inno Setup installer exited with code $($setup.ExitCode)."
    }
    Refresh-PrerequisitePath
}

$packageJsonPath = Join-Path $RepoRoot 'apps\desktop-tauri\package.json'
if (-not (Test-Path -LiteralPath $packageJsonPath -PathType Leaf)) {
    throw "Missing package metadata: $packageJsonPath"
}
$packageJson = Get-Content -Raw -LiteralPath $packageJsonPath | ConvertFrom-Json
$expectedPnpm = [string]$packageJson.packageManager -replace '^pnpm@', ''
if ($packageJson.packageManager -notmatch '^pnpm@\d+\.\d+\.\d+$') {
    throw "Unexpected packageManager '$($packageJson.packageManager)'; expected an exact pnpm semver pin."
}

Require-PrerequisiteCommand 'git' 'Git.Git' 'git' | Out-Null
$requiredNodeMajor = 24
$nodePackageId = 'OpenJS.NodeJS.LTS'
$nodeFallbackVersion = 'v24.22.1'
# Any older Node 24 on PATH still carries the Brotli CVE, so the major alone is not enough.
$minimumNodeVersion = $nodeFallbackVersion
$nodeInfo = Get-NodeInfoFallback
if (-not (Test-NodeInfoMeetsRequirement $nodeInfo $requiredNodeMajor $minimumNodeVersion)) {
    if ($AssertOnly) {
        $found = if ($nodeInfo) { $nodeInfo.Version } else { 'unavailable' }
        throw "Node $minimumNodeVersion or newer (major $requiredNodeMajor) is required; found $found."
    }
    Install-NodeWithFallback $nodeFallbackVersion $nodePackageId $requiredNodeMajor
    $nodeInfo = Get-NodeInfoFallback
}
if (-not $nodeInfo) {
    throw "Required command 'node' is still unavailable after provisioning '$nodePackageId'."
}
Assert-NodeMajor $nodeInfo.Version $requiredNodeMajor | Out-Null
Assert-NodeVersionAtLeast $nodeInfo.Version $minimumNodeVersion
$nodeDirectory = Split-Path -Parent $nodeInfo.Path
Add-PrerequisitePath $nodeDirectory
Write-Host "[ok] Node $($nodeInfo.Version) (major $requiredNodeMajor)"

$corepack = Get-CommandPath 'corepack'
if (-not $corepack) {
    $nodeDirectory = Split-Path -Parent $nodeInfo.Path
    foreach ($candidate in @(
        (Join-Path $nodeDirectory 'corepack.cmd'),
        (Join-Path $nodeDirectory 'corepack.ps1'),
        (Join-Path $nodeDirectory 'corepack')
    )) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            $corepack = $candidate
            break
        }
    }
}
if (-not $corepack) {
    throw "Corepack is required with Node $requiredNodeMajor to activate pinned pnpm $expectedPnpm."
}
$pnpmShimDir = Join-Path $env:LOCALAPPDATA 'CodexBar\release-toolchain\pnpm'
if (-not $AssertOnly) {
    New-Item -ItemType Directory -Force -Path $pnpmShimDir | Out-Null
    Invoke-Native $corepack @('enable', '--install-directory', $pnpmShimDir)
    Add-PrerequisitePath $pnpmShimDir
    Invoke-Native $corepack @('prepare', "pnpm@$expectedPnpm", '--activate')
}
$pnpm = Get-CommandPath 'pnpm'
if (-not $pnpm) {
    $pnpmCandidate = Join-Path $pnpmShimDir 'pnpm.cmd'
    if (Test-Path -LiteralPath $pnpmCandidate -PathType Leaf) {
        $pnpm = $pnpmCandidate
    }
}
if (-not $pnpm) {
    throw "pnpm $expectedPnpm is unavailable after Corepack provisioning."
}
# Ask from the app folder: Corepack resolves the version from packageManager there.
# Under -AssertOnly, Corepack must not download the pinned pnpm if it isn't
# cached; with network off, a missing version fails instead.
$previousCorepackNetwork = $env:COREPACK_ENABLE_NETWORK
if ($AssertOnly) {
    $env:COREPACK_ENABLE_NETWORK = '0'
}
Push-Location -LiteralPath (Split-Path -Parent $packageJsonPath)
try {
    $pnpmVersion = ((& $pnpm --version) | Out-String).Trim()
} finally {
    Pop-Location
    if ($AssertOnly) {
        $env:COREPACK_ENABLE_NETWORK = $previousCorepackNetwork
    }
}
if ($pnpmVersion -ne $expectedPnpm) {
    throw "pnpm $pnpmVersion is active; expected exact $expectedPnpm."
}
Write-Host "[ok] pnpm $pnpmVersion"

Require-PrerequisiteCommand 'cargo' 'Rustlang.Rustup' 'rustup.install' | Out-Null
Require-PrerequisiteCommand 'rustc' 'Rustlang.Rustup' 'rustup.install' | Out-Null
$rustup = Require-PrerequisiteCommand 'rustup' 'Rustlang.Rustup' 'rustup.install'
$toolchain = 'stable-x86_64-pc-windows-msvc'
$target = 'x86_64-pc-windows-msvc'
if (-not $AssertOnly) {
    & $rustup default $toolchain
    if ($LASTEXITCODE -ne 0) {
        throw "$rustup default $toolchain exited with code $LASTEXITCODE"
    }
}
$installedTargets = @(& $rustup target list --installed --toolchain $toolchain)
if ($LASTEXITCODE -ne 0) {
    throw "$rustup target list --installed --toolchain $toolchain exited with code $LASTEXITCODE"
}
if ($installedTargets -notcontains $target) {
    if ($AssertOnly) {
        throw "Rust target $target is not installed for $toolchain."
    }
    & $rustup target add $target --toolchain $toolchain
    if ($LASTEXITCODE -ne 0) {
        throw "$rustup target add $target --toolchain $toolchain exited with code $LASTEXITCODE"
    }
}
Write-Host "[ok] Rust target $target ($toolchain)"

$innoSetupVersion = '6.5.4'
$innoSetupSha256 = 'FA73BF47A4DA250D185D07561C2BFDA387E5E20DB77E4570004CF6A133CC10B1'
$iscc = Get-InnoSetupCompiler
$innoVersion = if ($iscc) { Get-InnoSetupVersion $iscc } else { 'none' }
if ($innoVersion -ne $innoSetupVersion) {
    if ($AssertOnly) {
        throw "Inno Setup $innoSetupVersion is required; found $innoVersion."
    }
    Install-PinnedInnoSetup
    $iscc = Get-InnoSetupCompiler
    $innoVersion = if ($iscc) { Get-InnoSetupVersion $iscc } else { 'none' }
}
if ($innoVersion -ne $innoSetupVersion) {
    throw "Inno Setup $innoSetupVersion is unavailable after provisioning (found $innoVersion)."
}
Write-Host "[ok] Inno Setup $innoVersion ($iscc)"

if (-not $SkipVelopack) {
    Refresh-PrerequisitePath
    $dotnet = Get-CommandPath 'dotnet'
    if (-not $dotnet) {
        throw "dotnet.exe is required for .NET SDK 8 or newer. Install it with: winget install --id Microsoft.DotNet.SDK.8 --exact"
    }
    $previousErrorActionPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $sdkList = @(& $dotnet --list-sdks 2>&1)
        $sdkExitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorActionPreference
    }
    if ($sdkExitCode -ne 0) {
        throw "$dotnet --list-sdks exited with code $sdkExitCode"
    }
    $hasDotnet8Sdk = $false
    foreach ($line in $sdkList) {
        if (([string]$line) -match '^\s*(\d+)\.' -and [int]$Matches[1] -ge 8) {
            $hasDotnet8Sdk = $true
            break
        }
    }
    if (-not $hasDotnet8Sdk) {
        throw ".NET SDK 8 or newer is required. Install it with: winget install --id Microsoft.DotNet.SDK.8 --exact"
    }
    $installVpkCommand = "dotnet tool install -g vpk --version $ReleaseVpkVersion"
    $updateVpkCommand = "dotnet tool update -g vpk --version $ReleaseVpkVersion --allow-downgrade"
    $vpkVersion = Get-GlobalVpkVersion $dotnet
    if (-not $vpkVersion) {
        if ($AssertOnly) {
            throw "vpk is not installed. Run: $installVpkCommand"
        }
        Invoke-Native $dotnet @('tool', 'install', '-g', 'vpk', '--version', $ReleaseVpkVersion)
        $vpkVersion = Get-GlobalVpkVersion $dotnet
    } elseif ($vpkVersion -ne $ReleaseVpkVersion) {
        if ($AssertOnly) {
            throw "vpk $vpkVersion is installed; expected $ReleaseVpkVersion. Run: $updateVpkCommand"
        }
        Invoke-Native $dotnet @('tool', 'update', '-g', 'vpk', '--version', $ReleaseVpkVersion, '--allow-downgrade')
        $vpkVersion = Get-GlobalVpkVersion $dotnet
    }
    $vpkPath = Get-GlobalVpkPath
    if ($vpkVersion -ne $ReleaseVpkVersion -or -not $vpkPath -or -not (Test-Path -LiteralPath $vpkPath -PathType Leaf)) {
        $foundVpkVersion = if ($vpkVersion) { $vpkVersion } else { 'none' }
        throw "vpk $ReleaseVpkVersion is unavailable after provisioning (found $foundVpkVersion)."
    }
    # vpk 1.2.161 has no --version flag; its help exits 0 once the tool can start.
    Invoke-Native $vpkPath @('-h') | Out-Null
    Write-Host "[ok] vpk $vpkVersion ($vpkPath)"
}

Write-Host ''
$velopackSummary = if ($SkipVelopack) { 'Velopack skipped' } else { ".NET SDK 8+, vpk $ReleaseVpkVersion" }
Write-Host "Release prerequisites passed (Git, Node $requiredNodeMajor, pnpm $expectedPnpm, Rust MSVC target, Inno Setup $innoSetupVersion, $velopackSummary)."
