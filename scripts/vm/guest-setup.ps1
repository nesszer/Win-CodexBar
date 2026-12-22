<#
.SYNOPSIS
  Installs the Win-CodexBar build tools inside a Windows VM. scripts/vm.sh setup runs it twice:
  -Phase System as SYSTEM (sent through an HKLM registry key, after guest-lock.ps1 has set the
  folder rights), then -Phase User as the signed-in user. Safe to rerun: each step skips what
  is already installed at the pin.

  System phase: Git for Windows and Visual Studio Build Tools (C++), Node (pinned zip, SHA-256
  checked) with corepack pnpm shims, Bun (pinned zip, SHA-256 checked), Developer Mode (tests create symlinks), and Defender
  exclusions for the build folders only. Git and VS installers must carry a valid Authenticode
  signature.

  User phase: Rust through rustup in the user's profile (rustup-init checked against its
  published SHA-256) and the pinned pnpm for that user.

  Folder rights come from guest-lock.ps1.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)][ValidateSet('System', 'User')][string]$Phase,
    [Parameter(Mandatory = $true)][string]$RustVersion,
    [Parameter(Mandatory = $true)][string]$NodeVersion,
    [Parameter(Mandatory = $true)][string]$NodeSha256,
    [Parameter(Mandatory = $true)][string]$PnpmVersion,
    [Parameter(Mandatory = $true)][string]$BunVersion,
    [Parameter(Mandatory = $true)][string]$BunSha256
)

$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12

$root = 'C:\dev'
$tools = Join-Path $root 'tools'
$nodeDir = Join-Path $tools "node-v$NodeVersion-win-x64"
$bunRoot = Join-Path $tools "bun-v$BunVersion"
$bunDir = Join-Path $bunRoot 'bun-windows-x64'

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

function Set-MachinePathEntries([string[]]$Add, [scriptblock]$Drop) {
    $entries = @([Environment]::GetEnvironmentVariable('Path', 'Machine') -split ';' | Where-Object { $_ -and -not (& $Drop $_) })
    # Managed entries go first, so an older Node already on PATH can't win.
    $entries = @($Add) + @($entries | Where-Object { $Add -notcontains $_ })
    [Environment]::SetEnvironmentVariable('Path', ($entries -join ';'), 'Machine')
}

function Invoke-SystemPhase {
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

    $downloads = Join-Path $root 'sys\downloads'
    New-Item -ItemType Directory -Force -Path $downloads | Out-Null
    # Installers run as SYSTEM from here, so it must be a real folder that guest-lock.ps1 locked.
    $dl = Get-Item -Force -LiteralPath $downloads
    $dlOwner = $dl.GetAccessControl('Owner').GetOwner([Security.Principal.SecurityIdentifier]).Value
    if (($dl.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $dlOwner -notin 'S-1-5-18', 'S-1-5-32-544') {
        throw "refusing ${downloads}: it is a link or not owned by an administrator"
    }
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
    if (-not (Test-Path (Join-Path $bunDir 'bun.exe'))) {
        Write-Step "Bun $BunVersion"
        $zip = Join-Path $downloads "bun-v$BunVersion-windows-x64.zip"
        Invoke-WebRequest -Uri "https://github.com/oven-sh/bun/releases/download/bun-v$BunVersion/bun-windows-x64.zip" -OutFile $zip -UseBasicParsing
        Test-Sha256 $zip $BunSha256
        Expand-Archive -LiteralPath $zip -DestinationPath $bunRoot -Force
    }
    # Only the pinned Node and Bun go on the machine PATH; an older pin's folder is dropped.
    Set-MachinePathEntries -Add @('C:\Program Files\Git\cmd', $nodeDir, $bunDir) -Drop {
        param($entry) ($entry -like "$tools\node-v*" -and $entry -ne $nodeDir) -or
            ($entry -like "$tools\bun-v*" -and $entry -ne $bunDir) -or $entry -like "$tools\cargo*"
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
    & (Join-Path $bunDir 'bun.exe') --version
}

if ($Phase -eq 'System') { Invoke-SystemPhase } else { Invoke-UserPhase }
