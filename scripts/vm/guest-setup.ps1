#Requires -Version 5.1
<#
.SYNOPSIS
  Installs the Win-CodexBar build tools inside a Windows VM. scripts/vm.sh setup copies
  this file into the guest and runs it as SYSTEM. Safe to rerun: each step skips what is
  already installed at the pinned version.

  Installs under C:\dev\tools (machine PATH): Git for Windows, Visual Studio Build Tools
  (C++ workload), Rust (pinned toolchain, rustfmt, clippy), Node (pinned zip, SHA-256
  checked) and pnpm through corepack. Git and VS installers must carry a valid Authenticode
  signature; rustup-init is checked against its published SHA-256. It also turns on
  Developer Mode so tests can create symlinks.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][string]$RustVersion,
    [Parameter(Mandatory = $true)][string]$NodeVersion,
    [Parameter(Mandatory = $true)][string]$NodeSha256,
    [Parameter(Mandatory = $true)][string]$PnpmVersion,
    [switch]$SkipDefenderExclusion
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = 'C:\dev'
$tools = Join-Path $root 'tools'
$downloads = Join-Path $root 'downloads'
New-Item -ItemType Directory -Force -Path $tools, $downloads | Out-Null
# The signed-in user builds and runs proofs, so BUILTIN\Users may modify C:\dev (inherited).
& icacls.exe $root /grant '*S-1-5-32-545:(OI)(CI)M' /Q | Out-Null

# Write-Output, not Write-Host: prlctl exec captures the output, and Windows PowerShell 5.1
# sends Write-Host there as CLIXML.
function Write-Step([string]$Message) { Write-Output "==> $Message" }

function Set-MachineEnv([string]$Name, [string]$Value) {
    [Environment]::SetEnvironmentVariable($Name, $Value, 'Machine')
    Set-Item -Path "Env:$Name" -Value $Value
}

function Add-MachinePath([string]$Dir) {
    $current = [Environment]::GetEnvironmentVariable('Path', 'Machine')
    if (($current -split ';') -notcontains $Dir) {
        [Environment]::SetEnvironmentVariable('Path', ($current.TrimEnd(';') + ';' + $Dir), 'Machine')
    }
    if (($env:Path -split ';') -notcontains $Dir) { $env:Path = $env:Path.TrimEnd(';') + ';' + $Dir }
}

function Get-SignedDownload([string]$Url, [string]$FileName) {
    $file = Join-Path $downloads $FileName
    Invoke-WebRequest -Uri $Url -OutFile $file -UseBasicParsing
    $signature = Get-AuthenticodeSignature -FilePath $file
    if ($signature.Status -ne 'Valid') {
        Remove-Item -LiteralPath $file -Force
        throw "Refusing $FileName from ${Url}: Authenticode status $($signature.Status)"
    }
    return $file
}

function Invoke-Installer([string]$File, [string[]]$Arguments, [int[]]$OkCodes = @(0)) {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -Wait -PassThru
    if ($OkCodes -notcontains $process.ExitCode) {
        throw "$(Split-Path -Leaf $File) exited with $($process.ExitCode)"
    }
}

if (-not $SkipDefenderExclusion) {
    # Build output and package caches under C:\dev only; real-time scanning slows cargo and pnpm a lot.
    try { Add-MpPreference -ExclusionPath $root } catch { Write-Warning "Defender exclusion skipped: $_" }
}

# Developer Mode lets the signed-in user create symlinks, which the Rust symlink tests need
# (CircleCI's Windows image has it on).
$unlock = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock'
New-Item -Path $unlock -Force | Out-Null
Set-ItemProperty -Path $unlock -Name AllowDevelopmentWithoutDevLicense -Value 1 -Type DWord

# Git for Windows
$gitExe = 'C:\Program Files\Git\cmd\git.exe'
if (-not (Test-Path $gitExe)) {
    Write-Step 'Git for Windows'
    $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/git-for-windows/git/releases/latest' -Headers @{ 'User-Agent' = 'win-codexbar-vm-setup' }
    $asset = $release.assets | Where-Object { $_.name -match '^Git-[\d.]+-64-bit\.exe$' } | Select-Object -First 1
    if (-not $asset) { throw 'No 64-bit Git installer in the latest git-for-windows release' }
    $installer = Get-SignedDownload $asset.browser_download_url $asset.name
    Invoke-Installer $installer @('/VERYSILENT', '/NORESTART', '/SUPPRESSMSGBOXES', '/NOCANCEL', '/SP-')
}
Add-MachinePath 'C:\Program Files\Git\cmd'

# Visual Studio Build Tools with the MSVC x64 toolchain and a Windows SDK
$vswhere = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
$vcPath = if (Test-Path $vswhere) { & $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath } else { $null }
if (-not $vcPath) {
    Write-Step 'Visual Studio Build Tools (C++ workload; the longest step)'
    $installer = Get-SignedDownload 'https://aka.ms/vs/17/release/vs_BuildTools.exe' 'vs_BuildTools.exe'
    Invoke-Installer $installer @('--quiet', '--wait', '--norestart', '--nocache',
        '--add', 'Microsoft.VisualStudio.Workload.VCTools', '--includeRecommended') -OkCodes @(0, 3010)
}

# Rust, shared by SYSTEM and the signed-in user through machine-wide RUSTUP_HOME and CARGO_HOME
Set-MachineEnv 'RUSTUP_HOME' (Join-Path $tools 'rustup')
Set-MachineEnv 'CARGO_HOME' (Join-Path $tools 'cargo')
Set-MachineEnv 'WCB_CARGO_TARGET_ROOT' (Join-Path $root 'cargo-target')
$rustup = Join-Path $env:CARGO_HOME 'bin\rustup.exe'
if (-not (Test-Path $rustup)) {
    Write-Step "Rust $RustVersion"
    # rustup-init.exe carries no Authenticode signature; check it against the SHA-256 that
    # static.rust-lang.org publishes beside it.
    $rustupUrl = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
    $installer = Join-Path $downloads 'rustup-init.exe'
    Invoke-WebRequest -Uri $rustupUrl -OutFile $installer -UseBasicParsing
    $shaFile = "$installer.sha256"
    Invoke-WebRequest -Uri "$rustupUrl.sha256" -OutFile $shaFile -UseBasicParsing
    $expected = ((Get-Content -Raw -LiteralPath $shaFile).Trim() -split '\s+')[0].ToLowerInvariant()
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $installer).Hash.ToLowerInvariant()
    if ($actual -ne $expected) {
        Remove-Item -LiteralPath $installer -Force
        throw "rustup-init.exe SHA-256 mismatch: expected $expected, got $actual"
    }
    Invoke-Installer $installer @('-y', '--no-modify-path', '--profile', 'minimal',
        '--default-toolchain', $RustVersion, '-c', 'rustfmt', '-c', 'clippy')
} else {
    & $rustup toolchain install $RustVersion --profile minimal -c rustfmt -c clippy
    if ($LASTEXITCODE -ne 0) { throw "rustup toolchain install $RustVersion failed" }
    & $rustup default $RustVersion | Out-Null
}
Add-MachinePath (Join-Path $env:CARGO_HOME 'bin')

# Node (pinned zip, checked against the CircleCI SHA-256 pin) and pnpm via corepack
$nodeDir = Join-Path $tools "node-v$NodeVersion-win-x64"
if (-not (Test-Path (Join-Path $nodeDir 'node.exe'))) {
    Write-Step "Node $NodeVersion"
    $zip = Join-Path $downloads "node-v$NodeVersion-win-x64.zip"
    Invoke-WebRequest -Uri "https://nodejs.org/dist/v$NodeVersion/node-v$NodeVersion-win-x64.zip" -OutFile $zip -UseBasicParsing
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
    if ($actual -ne $NodeSha256.ToLowerInvariant()) {
        Remove-Item -LiteralPath $zip -Force
        throw "Node zip SHA-256 mismatch: expected $NodeSha256, got $actual"
    }
    Expand-Archive -LiteralPath $zip -DestinationPath $tools -Force
}
Add-MachinePath $nodeDir
Set-MachineEnv 'COREPACK_HOME' (Join-Path $tools 'corepack')
Set-MachineEnv 'COREPACK_ENABLE_DOWNLOAD_PROMPT' '0'
& (Join-Path $nodeDir 'corepack.cmd') enable --install-directory $nodeDir pnpm
if ($LASTEXITCODE -ne 0) { throw 'corepack enable failed' }
& (Join-Path $nodeDir 'corepack.cmd') prepare "pnpm@$PnpmVersion" --activate
if ($LASTEXITCODE -ne 0) { throw "corepack prepare pnpm@$PnpmVersion failed" }

Write-Step 'Installed'
& $gitExe --version
& (Join-Path $env:CARGO_HOME 'bin\rustc.exe') --version
& (Join-Path $nodeDir 'node.exe') --version
& (Join-Path $nodeDir 'pnpm.cmd') --version
