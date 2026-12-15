#Requires -Version 5.1
<#
.SYNOPSIS
  Installs the Win-CodexBar build tools inside a Windows VM. scripts/vm.sh setup copies this
  file into C:\dev\bin and runs it twice: -Phase System as SYSTEM, then -Phase User as the
  signed-in user. Safe to rerun: each step skips what is already installed at the pin.

  System phase: Git for Windows and Visual Studio Build Tools (C++), Node (pinned zip, SHA-256
  checked) with corepack pnpm shims, Developer Mode (tests create symlinks), and Defender
  exclusions for the build folders only. Git and VS installers must carry a valid Authenticode
  signature.

  User phase: Rust through rustup in the user's profile (rustup-init checked against its
  published SHA-256) and the pinned pnpm for that user.

  Folder rights: anything SYSTEM runs or puts on the machine PATH (C:\dev\bin, C:\dev\sys,
  C:\dev\tools) is writable only by SYSTEM and Administrators. The user writes only the repo
  (C:\dev\Win-CodexBar), C:\dev\cargo-target and C:\dev\tmp.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateSet('System', 'User')][string]$Phase,
    [Parameter(Mandatory = $true)][string]$RustVersion,
    [Parameter(Mandatory = $true)][string]$NodeVersion,
    [Parameter(Mandatory = $true)][string]$NodeSha256,
    [Parameter(Mandatory = $true)][string]$PnpmVersion
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = 'C:\dev'
$tools = Join-Path $root 'tools'
$nodeDir = Join-Path $tools "node-v$NodeVersion-win-x64"

# Write-Output, not Write-Host: prlctl exec captures the output, and Windows PowerShell 5.1
# sends Write-Host there as CLIXML.
function Write-Step([string]$Message) { Write-Output "==> $Message" }

function Invoke-Native([string]$File, [string[]]$Arguments) {
    & $File @Arguments
    if ($LASTEXITCODE -ne 0) { throw "$(Split-Path -Leaf $File) $($Arguments -join ' ') exited with $LASTEXITCODE" }
}

function Invoke-Installer([string]$File, [string[]]$Arguments, [int[]]$OkCodes = @(0)) {
    $process = Start-Process -FilePath $File -ArgumentList $Arguments -Wait -PassThru
    if ($OkCodes -notcontains $process.ExitCode) {
        throw "$(Split-Path -Leaf $File) exited with $($process.ExitCode)"
    }
}

function Test-Sha256([string]$File, [string]$Expected) {
    $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $File).Hash.ToLowerInvariant()
    if ($actual -ne $Expected.ToLowerInvariant()) {
        Remove-Item -LiteralPath $File -Force
        throw "$(Split-Path -Leaf $File) SHA-256 mismatch: expected $Expected, got $actual"
    }
}

# SYSTEM and Administrators full, Users read and run; no inherited rights (C:\ lets
# Authenticated Users modify new subfolders by default).
function Lock-Folder([string]$Path) {
    New-Item -ItemType Directory -Force -Path $Path | Out-Null
    # An owner can always rewrite rights, so Administrators must own everything here.
    Invoke-Native 'icacls.exe' @($Path, '/setowner', '*S-1-5-32-544', '/T', '/C', '/Q')
    Invoke-Native 'icacls.exe' @($Path, '/inheritance:r', '/remove:g', '*S-1-5-32-545', '*S-1-5-11', '/grant:r', '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F', '*S-1-5-32-545:(OI)(CI)RX', '/Q')
    # Children drop any explicit rights and inherit the folder's.
    if (Get-ChildItem -Force -LiteralPath $Path) {
        Invoke-Native 'icacls.exe' @((Join-Path $Path '*'), '/reset', '/T', '/C', '/Q')
    }
}

function Open-Folder([string]$Path) {
    New-Item -ItemType Directory -Force -Path $Path | Out-Null
    Invoke-Native 'icacls.exe' @($Path, '/grant', '*S-1-5-32-545:(OI)(CI)M', '/Q')
}

function Set-MachinePathEntries([string[]]$Add, [scriptblock]$Drop) {
    $entries = @([Environment]::GetEnvironmentVariable('Path', 'Machine') -split ';' | Where-Object { $_ -and -not (& $Drop $_) })
    foreach ($dir in $Add) { if ($entries -notcontains $dir) { $entries += $dir } }
    [Environment]::SetEnvironmentVariable('Path', ($entries -join ';'), 'Machine')
}

function Invoke-SystemPhase {
    # C:\dev itself: SYSTEM/Administrators full, Users read; children decide their own rights.
    New-Item -ItemType Directory -Force -Path $root | Out-Null
    Invoke-Native 'icacls.exe' @($root, '/setowner', '*S-1-5-32-544', '/Q')
    Invoke-Native 'icacls.exe' @($root, '/inheritance:r', '/remove:g', '*S-1-5-32-545', '*S-1-5-11', '/grant:r', '*S-1-5-18:(OI)(CI)F', '*S-1-5-32-544:(OI)(CI)F', '*S-1-5-32-545:RX', '/Q')
    # Undo the first layout: machine-wide Rust under C:\dev\tools and a Defender exclusion on C:\dev.
    foreach ($name in 'RUSTUP_HOME', 'CARGO_HOME', 'COREPACK_HOME') {
        [Environment]::SetEnvironmentVariable($name, $null, 'Machine')
    }
    foreach ($old in 'rustup', 'cargo', 'corepack', 'downloads') {
        foreach ($parent in $tools, $root) {
            $path = Join-Path $parent $old
            if (($parent -eq $tools -or $old -eq 'downloads') -and (Test-Path $path)) {
                # A junction left by a user must not lead a SYSTEM delete outside C:\dev.
                $item = Get-Item -Force -LiteralPath $path
                if ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) { $item.Delete() } else { Remove-Item -Recurse -Force -LiteralPath $path }
            }
        }
    }
    if (@((Get-MpPreference).ExclusionPath) -contains $root) { Remove-MpPreference -ExclusionPath $root }

    Lock-Folder (Join-Path $root 'bin')
    Lock-Folder (Join-Path $root 'sys')
    Lock-Folder $tools
    foreach ($open in 'tmp', 'cargo-target', 'Win-CodexBar') { Open-Folder (Join-Path $root $open) }
    $downloads = Join-Path $root 'sys\downloads'
    New-Item -ItemType Directory -Force -Path $downloads | Out-Null
    [Environment]::SetEnvironmentVariable('WCB_CARGO_TARGET_ROOT', (Join-Path $root 'cargo-target'), 'Machine')

    Write-Step 'Developer Mode'
    $unlock = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\AppModelUnlock'
    New-Item -Path $unlock -Force | Out-Null
    Set-ItemProperty -Path $unlock -Name AllowDevelopmentWithoutDevLicense -Value 1 -Type DWord

    # Real-time scanning slows cargo and pnpm a lot; exclude only folders that hold build
    # output and the checkout, never folders SYSTEM runs code from.
    foreach ($path in (Join-Path $root 'cargo-target'), (Join-Path $root 'Win-CodexBar')) {
        try { Add-MpPreference -ExclusionPath $path } catch { Write-Warning "Defender exclusion skipped for ${path}: $_" }
    }

    $gitExe = 'C:\Program Files\Git\cmd\git.exe'
    if (-not (Test-Path $gitExe)) {
        Write-Step 'Git for Windows'
        $release = Invoke-RestMethod -Uri 'https://api.github.com/repos/git-for-windows/git/releases/latest' -Headers @{ 'User-Agent' = 'win-codexbar-vm-setup' }
        $asset = $release.assets | Where-Object { $_.name -match '^Git-[\d.]+-64-bit\.exe$' } | Select-Object -First 1
        if (-not $asset) { throw 'No 64-bit Git installer in the latest git-for-windows release' }
        $installer = Join-Path $downloads $asset.name
        Invoke-WebRequest -Uri $asset.browser_download_url -OutFile $installer -UseBasicParsing
        Assert-Signed $installer
        Invoke-Installer $installer @('/VERYSILENT', '/NORESTART', '/SUPPRESSMSGBOXES', '/NOCANCEL', '/SP-')
    }

    $vswhere = 'C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe'
    $vcPath = if (Test-Path $vswhere) { & $vswhere -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath } else { $null }
    if (-not $vcPath) {
        Write-Step 'Visual Studio Build Tools (C++ workload; the longest step)'
        $installer = Join-Path $downloads 'vs_BuildTools.exe'
        Invoke-WebRequest -Uri 'https://aka.ms/vs/17/release/vs_BuildTools.exe' -OutFile $installer -UseBasicParsing
        Assert-Signed $installer
        Invoke-Installer $installer @('--quiet', '--wait', '--norestart', '--nocache',
            '--add', 'Microsoft.VisualStudio.Workload.VCTools', '--includeRecommended') -OkCodes @(0, 3010)
    }

    if (-not (Test-Path (Join-Path $nodeDir 'node.exe'))) {
        Write-Step "Node $NodeVersion"
        $zip = Join-Path $downloads "node-v$NodeVersion-win-x64.zip"
        Invoke-WebRequest -Uri "https://nodejs.org/dist/v$NodeVersion/node-v$NodeVersion-win-x64.zip" -OutFile $zip -UseBasicParsing
        Test-Sha256 $zip $NodeSha256
        Expand-Archive -LiteralPath $zip -DestinationPath $tools -Force
    }
    Invoke-Native (Join-Path $nodeDir 'corepack.cmd') @('enable', '--install-directory', $nodeDir, 'pnpm')
    # Only the pinned Node goes on the machine PATH; an older pin's folder is dropped.
    Set-MachinePathEntries -Add @('C:\Program Files\Git\cmd', $nodeDir) -Drop {
        param($entry) ($entry -like "$tools\node-v*" -and $entry -ne $nodeDir) -or $entry -like "$tools\cargo*"
    }
    [Environment]::SetEnvironmentVariable('COREPACK_ENABLE_DOWNLOAD_PROMPT', '0', 'Machine')
}

function Assert-Signed([string]$File) {
    $signature = Get-AuthenticodeSignature -FilePath $File
    if ($signature.Status -ne 'Valid') {
        Remove-Item -LiteralPath $File -Force
        throw "Refusing $(Split-Path -Leaf $File): Authenticode status $($signature.Status)"
    }
}

function Invoke-UserPhase {
    $env:COREPACK_ENABLE_DOWNLOAD_PROMPT = '0'
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    $rustup = Join-Path $cargoBin 'rustup.exe'
    if (-not (Test-Path $rustup)) {
        Write-Step "Rust $RustVersion"
        $rustupUrl = 'https://static.rust-lang.org/rustup/dist/x86_64-pc-windows-msvc/rustup-init.exe'
        $installer = Join-Path $env:TEMP 'rustup-init.exe'
        $shaFile = "$installer.sha256"
        Invoke-WebRequest -Uri $rustupUrl -OutFile $installer -UseBasicParsing
        # rustup-init.exe carries no Authenticode signature; static.rust-lang.org publishes its SHA-256.
        Invoke-WebRequest -Uri "$rustupUrl.sha256" -OutFile $shaFile -UseBasicParsing
        Test-Sha256 $installer ((Get-Content -Raw -LiteralPath $shaFile).Trim() -split '\s+')[0]
        # rustup adds %USERPROFILE%\.cargo\bin to the user PATH.
        Invoke-Native $installer @('-y', '--profile', 'minimal', '--default-toolchain', $RustVersion, '-c', 'rustfmt', '-c', 'clippy')
    } else {
        Invoke-Native $rustup @('toolchain', 'install', $RustVersion, '--profile', 'minimal', '-c', 'rustfmt', '-c', 'clippy')
        Invoke-Native $rustup @('default', $RustVersion)
    }
    Invoke-Native (Join-Path $nodeDir 'corepack.cmd') @('prepare', "pnpm@$PnpmVersion", '--activate')

    Write-Step 'Installed'
    & 'C:\Program Files\Git\cmd\git.exe' --version
    & (Join-Path $cargoBin 'rustc.exe') --version
    & (Join-Path $nodeDir 'node.exe') --version
    & (Join-Path $nodeDir 'pnpm.cmd') --version
}

if ($Phase -eq 'System') { Invoke-SystemPhase } else { Invoke-UserPhase }
