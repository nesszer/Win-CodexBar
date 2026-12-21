param(
    [Parameter(Mandatory = $true)]
    [string]$DesktopExe,

    [Parameter(Mandatory = $true)]
    [string]$CliExe,

    [Parameter(Mandatory = $true)]
    [string]$LegacyDesktopExe,

    [string]$GpuiExe,

    [switch]$CheckCliStdout
)

$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot 'release-pipeline-common.ps1')

function Resolve-RequiredPath {
    param(
        [string]$Path,
        [string]$Label
    )

    if (-not (Test-Path -LiteralPath $Path)) {
        throw "Missing $Label at $Path"
    }
    return (Resolve-Path -LiteralPath $Path).Path
}

function Get-PeSubsystem {
    param([string]$Path)

    $stream = [System.IO.File]::OpenRead($Path)
    try {
        $reader = [System.IO.BinaryReader]::new($stream)
        try {
            [void]$stream.Seek(0x3c, [System.IO.SeekOrigin]::Begin)
            $peOffset = $reader.ReadInt32()
            [void]$stream.Seek($peOffset + 4 + 20 + 68, [System.IO.SeekOrigin]::Begin)
            return $reader.ReadUInt16()
        } finally {
            $reader.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
}

function Get-Sha256 {
    param([string]$Path)
    return (Get-FileHash -Algorithm SHA256 -LiteralPath $Path).Hash.ToLowerInvariant()
}

$desktop = Resolve-RequiredPath -Path $DesktopExe -Label "desktop executable"
$cli = Resolve-RequiredPath -Path $CliExe -Label "CLI executable"
$legacyDesktop = Resolve-RequiredPath -Path $LegacyDesktopExe -Label "desktop compatibility executable"

$desktopHash = Get-Sha256 $desktop
$cliHash = Get-Sha256 $cli
$legacyDesktopHash = Get-Sha256 $legacyDesktop

if ($desktopHash -eq $cliHash) {
    throw "codexbar.exe and codexbar-cli.exe must not be byte-identical; the CLI must be the console binary."
}
if ($desktopHash -ne $legacyDesktopHash) {
    throw "codexbar.exe and codexbar-desktop.exe should be identical desktop binaries."
}

$desktopSubsystem = Get-PeSubsystem $desktop
$cliSubsystem = Get-PeSubsystem $cli
$legacyDesktopSubsystem = Get-PeSubsystem $legacyDesktop

if ($desktopSubsystem -ne 2) {
    throw "codexbar.exe must be a Windows GUI-subsystem desktop binary; got subsystem $desktopSubsystem."
}
if ($legacyDesktopSubsystem -ne 2) {
    throw "codexbar-desktop.exe must be a Windows GUI-subsystem desktop binary; got subsystem $legacyDesktopSubsystem."
}
if ($cliSubsystem -ne 3) {
    throw "codexbar-cli.exe must be a Windows console-subsystem CLI binary; got subsystem $cliSubsystem."
}

if ($GpuiExe) {
    $gpui = Resolve-RequiredPath -Path $GpuiExe -Label "GPUI executable"
    $gpuiHash = Get-Sha256 $gpui
    if ($gpuiHash -eq $desktopHash -or $gpuiHash -eq $cliHash) {
        throw "codexbar-gpui.exe must not be byte-identical to codexbar.exe or codexbar-cli.exe."
    }
    $gpuiVersion = (Get-Item -LiteralPath $gpui).VersionInfo
    if ([string]::IsNullOrWhiteSpace($gpuiVersion.ProductVersion)) {
        throw "codexbar-gpui.exe has no version resource (apps/desktop-gpui/build.rs)."
    }
    $gpuiSubsystem = Get-PeSubsystem $gpui
    if ($gpuiSubsystem -ne 2) {
        throw "codexbar-gpui.exe must be a Windows GUI-subsystem desktop binary; got subsystem $gpuiSubsystem."
    }
}

# Release builds link the C runtime statically (+crt-static), so both
# binaries start on a PC without the Visual C++ Redistributable.
$staticCrtBinaries = @(@{ Path = $desktop; Name = "codexbar.exe" }, @{ Path = $cli; Name = "codexbar-cli.exe" })
if ($GpuiExe) {
    $staticCrtBinaries += @{ Path = $gpui; Name = "codexbar-gpui.exe" }
}
foreach ($binary in $staticCrtBinaries) {
    $dynamicCrt = @(Get-DynamicCrtImports (Get-PeImportedDllNames $binary.Path))
    if ($dynamicCrt.Count -gt 0) {
        throw "$($binary.Name) links the C runtime dynamically ($($dynamicCrt -join ', ')); release builds must use +crt-static."
    }
}

if ($CheckCliStdout) {
    $stdoutPath = Join-Path ([System.IO.Path]::GetTempPath()) "codexbar-cli-stdout-$PID.txt"
    try {
        & $cli --help > $stdoutPath
        if ($LASTEXITCODE -ne 0) {
            throw "codexbar-cli.exe --help exited with $LASTEXITCODE"
        }
        $stdout = Get-Content -Raw -LiteralPath $stdoutPath
        if (-not $stdout -or $stdout -notmatch "Usage:" -or $stdout -notmatch "diagnose") {
            throw "codexbar-cli.exe --help did not write expected CLI help to redirected stdout."
        }
    } finally {
        Remove-Item -LiteralPath $stdoutPath -Force -ErrorAction SilentlyContinue
    }
}

Write-Host "Windows executable layout verified: desktop GUI binary + separate console CLI, both with a static C runtime."
