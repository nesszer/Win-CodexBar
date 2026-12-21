<#
.SYNOPSIS
Packs the GPUI desktop app and the CLI into a Velopack release (Setup.exe,
portable zip, full and delta nupkg).

.DESCRIPTION
Trial packaging for the GPUI build (apps/desktop-gpui/MIGRATION.md, Stage 5).
It runs by default in windows-release-build.ps1 unless -SkipVelopack is passed. Needs the .NET SDK and
Velopack's vpk tool (dotnet tool install -g vpk --version 1.2.161; keep it equal
to the velopack crate version in apps/desktop-gpui/Cargo.toml).

The package installs per user under %LOCALAPPDATA%\CodexBarGpui. The app is
current\codexbar-gpui.exe and the CLI is current\codexbar-cli.exe, the same file
name the Inno install used, which the Velopack install removes
(apps/desktop-gpui/src/inno_retire.rs).

.EXAMPLE
.\scripts\velopack-pack.ps1 -GpuiExe target\release-gpui\codexbar-desktop-gpui.exe -CliExe target\release\codexbar.exe -Version 0.88.0 -OutDir out\velopack
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $GpuiExe,
    [Parameter(Mandatory)] [string] $CliExe,
    [Parameter(Mandatory)] [string] $Version,
    [Parameter(Mandatory)] [string] $OutDir,
    [string] $Icon = (Join-Path $PSScriptRoot '..\rust\icons\icon.ico'),
    [string] $Vpk = 'vpk',
    [string] $PackId = 'CodexBarGpui',
    [string] $PackTitle = 'CodexBar GPUI preview'
)
$ErrorActionPreference = 'Stop'

foreach ($f in @($GpuiExe, $CliExe, $Icon)) {
    if (-not (Test-Path -LiteralPath $f -PathType Leaf)) { throw "Missing input file: $f" }
}

$stage = Join-Path ([IO.Path]::GetTempPath()) ("codexbar-velopack-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $stage | Out-Null
New-Item -ItemType Directory -Force $OutDir | Out-Null
try {
    Copy-Item -LiteralPath $GpuiExe (Join-Path $stage 'codexbar-gpui.exe')
    Copy-Item -LiteralPath $CliExe (Join-Path $stage 'codexbar-cli.exe')
    # Start menu only: Inno leaves its Desktop shortcut unticked by default.
    $vpkArgs = @(
        'pack', '--packId', $PackId, '--packVersion', $Version, '--packDir', $stage,
        '--mainExe', 'codexbar-gpui.exe', '--icon', $Icon, '--packTitle', $PackTitle,
        '--shortcuts', 'StartMenuRoot', '--outputDir', $OutDir
    )
    & $Vpk @vpkArgs
    if ($LASTEXITCODE -ne 0) { throw "vpk pack failed with exit code $LASTEXITCODE" }
} finally {
    Remove-Item -LiteralPath $stage -Recurse -Force -ErrorAction SilentlyContinue
}

$setup = Join-Path $OutDir "$PackId-win-Setup.exe"
if (-not (Test-Path -LiteralPath $setup -PathType Leaf)) { throw "vpk did not write $setup" }
Get-ChildItem -LiteralPath $OutDir -File | ForEach-Object { '{0} {1:N2} MB' -f $_.Name, ($_.Length / 1MB) }
