#Requires -Version 5.1
<##
Shared, side-effect-free helpers for the hosted Windows release pipeline.
This file is dot-sourced by the preflight, manifest, publisher, and focused tests.
#>

Set-StrictMode -Version Latest

$ReleaseVpkVersion = '1.2.161'
# The programs that can be built apart: part name and the exe name it is stored under.
$ReleaseParts = [ordered]@{ tauri = 'codexbar-legacy.exe'; gpui = 'codexbar.exe'; cli = 'codexbar-cli.exe' }

function Get-GlobalVpkPath {
    $root = $env:DOTNET_CLI_HOME
    if ([string]::IsNullOrWhiteSpace($root)) {
        $root = $env:USERPROFILE
    }
    if ([string]::IsNullOrWhiteSpace($root)) {
        return $null
    }
    return (Join-Path $root '.dotnet\tools\vpk.exe')
}

function Get-GlobalVpkVersion {
    param([Parameter(Mandatory)][string]$DotnetPath)

    $previousErrorActionPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $listing = @(& $DotnetPath tool list --global 2>&1)
        $exitCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $previousErrorActionPreference
    }
    if ($exitCode -ne 0) {
        throw "$DotnetPath tool list --global exited with code $exitCode"
    }
    foreach ($line in $listing) {
        $text = [string]$line
        if ($text -match '^\s*vpk\s+(\S+)(?:\s|$)') {
            return $Matches[1]
        }
    }
    return $null
}

function Get-NodeMajor {
    param([Parameter(Mandatory)][string]$Version)

    if ($Version -notmatch '^v(\d+)\.') {
        throw "Could not parse Node version '$Version'."
    }
    return [int]$Matches[1]
}

function Assert-NodeMajor {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][int]$ExpectedMajor
    )

    $actualMajor = Get-NodeMajor $Version
    if ($actualMajor -ne $ExpectedMajor) {
        throw "Node $ExpectedMajor.x is required; found $Version."
    }
    return $actualMajor
}

function Get-NodeSemVersion {
    param([Parameter(Mandatory)][string]$Version)

    if ($Version -notmatch '^v?(\d+)\.(\d+)\.(\d+)') {
        throw "Could not parse Node version '$Version'."
    }
    return [version]::new([int]$Matches[1], [int]$Matches[2], [int]$Matches[3])
}

function Test-NodeVersionAtLeast {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$Minimum
    )

    return (Get-NodeSemVersion $Version) -ge (Get-NodeSemVersion $Minimum)
}

function Assert-NodeVersionAtLeast {
    param(
        [Parameter(Mandatory)][string]$Version,
        [Parameter(Mandatory)][string]$Minimum
    )

    if (-not (Test-NodeVersionAtLeast $Version $Minimum)) {
        throw "Node $Minimum or newer is required; found $Version."
    }
}

function Assert-NoWebviewSourceMaps {
    param([Parameter(Mandatory)][string]$DistDir)
    if (-not (Test-Path -LiteralPath $DistDir -PathType Container)) {
        throw "Missing webview dist directory: $DistDir"
    }
    $leakedSourcemaps = @(Get-ChildItem -LiteralPath $DistDir -Filter "*.map" -Recurse -File -Force -ErrorAction Stop)
    if ($leakedSourcemaps.Count -gt 0) {
        throw "Source maps were found in $DistDir and would ship inside the exe: $($leakedSourcemaps[0].FullName)"
    }
}

# sentry-cli needs "<org>/<project>"; the release build calls this before it builds, so incomplete env wiring fails early.
function Get-SentryDebugFilesTarget {
    param(
        [AllowNull()][string]$Org = '',
        [AllowNull()][string]$Project = ''
    )

    if ([string]::IsNullOrWhiteSpace($Org) -or [string]::IsNullOrWhiteSpace($Project)) {
        throw "Sentry debug-files upload needs SENTRY_ORG and SENTRY_DESKTOP_PROJECT; got org '$Org' and project '$Project'."
    }
    return ('{0}/{1}' -f $Org.Trim(), $Project.Trim())
}

function Normalize-GitHubRepository {
    param([Parameter(Mandatory)][string]$Url)

    $value = $Url.Trim()
    $value = $value -replace '^git@github\.com:', ''
    $value = $value -replace '^ssh://git@github\.com/', ''
    $value = $value -replace '^https?://github\.com/', ''
    $value = $value.TrimEnd('/')
    $value = $value -replace '\.git$', ''
    return $value.ToLowerInvariant()
}

function Test-CanonicalReleaseTag {
    param([AllowNull()][string]$Tag)

    return -not [string]::IsNullOrWhiteSpace($Tag) -and $Tag -match '^v(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)\.(?:0|[1-9]\d*)$'
}

function Get-ReleaseVersionFromTag {
    param([Parameter(Mandatory)][string]$Tag)

    if (-not (Test-CanonicalReleaseTag $Tag)) {
        throw "Tag '$Tag' is not a canonical vX.Y.Z release tag."
    }
    return $Tag.Substring(1)
}

function Get-RequiredReleaseAssets {
    param([Parameter(Mandatory)][string]$Version)

    return @(
        "CodexBar-$Version-Setup.exe",
        "CodexBar-$Version-Setup.exe.sha256",
        "CodexBar-$Version-portable.exe",
        "CodexBar-$Version-portable.exe.sha256",
        "CodexBarCLI-v$Version-windows-x64.zip",
        "CodexBarCLI-v$Version-windows-x64.zip.sha256"
    )
}

function Get-AssetSha256 {
    param([Parameter(Mandatory)][string]$Path)

    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) {
        throw "Missing release asset: $Path"
    }
    return (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# Stores one built program with its logs. part.json is written last, so a half-saved part has no record.
function Save-ReleasePart {
    param(
        [Parameter(Mandatory)][string]$Part, [Parameter(Mandatory)][string]$ExePath, [Parameter(Mandatory)][string]$Commit,
        [Parameter(Mandatory)][string]$LogDir, [Parameter(Mandatory)][string]$PartsDir
    )
    $name = $Part.ToLowerInvariant()
    if (-not $ReleaseParts.Contains($name)) { throw "Unknown release part '$Part'." }
    if ($Commit -cnotmatch '^[0-9a-f]{40}$') { throw "Release part '$name' needs a full commit SHA; got '$Commit'." }
    $folder = Join-Path $PartsDir $name
    if (Test-Path -LiteralPath $folder) { Remove-Item -LiteralPath $folder -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $folder | Out-Null
    Copy-Item -LiteralPath $ExePath -Destination (Join-Path $folder $ReleaseParts[$name])
    foreach ($log in @("$name-build.log", "$name-build.err.log")) { Copy-Item -LiteralPath (Join-Path $LogDir $log) -Destination $folder }
    $record = [ordered]@{ part = $name; commit = $Commit; exe = $ReleaseParts[$name]; sha256 = Get-AssetSha256 $ExePath }
    (ConvertTo-JsonString $record) | Set-Content -LiteralPath (Join-Path $folder 'part.json') -Encoding ASCII
    Write-Host "[ok] stored release part $name ($($record.sha256))"
}

# Works on a private copy, so a part replaced meanwhile can't slip in after its check. All three are checked
# before the first one is installed, so a bad part never leaves a mix behind.
function Import-ReleaseParts {
    param(
        [Parameter(Mandatory)][string]$PartsDir, [Parameter(Mandatory)][string]$Commit,
        [Parameter(Mandatory)][string]$BinDir, [Parameter(Mandatory)][string]$LogDir
    )
    $stage = "$BinDir-parts"
    if (Test-Path -LiteralPath $stage) { Remove-Item -LiteralPath $stage -Recurse -Force }
    New-Item -ItemType Directory -Force -Path $stage | Out-Null
    try {
        foreach ($name in $ReleaseParts.Keys) {
            $source = Join-Path $PartsDir $name
            if (-not (Test-Path -LiteralPath $source -PathType Container)) { throw "Release part '$name' is missing: $source" }
            Copy-Item -LiteralPath $source -Destination $stage -Recurse
            $folder = Join-Path $stage $name
            $recordPath = Join-Path $folder 'part.json'
            $exePath = Join-Path $folder $ReleaseParts[$name]
            if (-not (Test-Path -LiteralPath $recordPath -PathType Leaf)) { throw "Release part '$name' has no record: $(Join-Path $source 'part.json')" }
            if (-not (Test-Path -LiteralPath $exePath -PathType Leaf)) { throw "Release part '$name' has no program: $(Join-Path $source $ReleaseParts[$name])" }
            $record = Get-Content -Raw -LiteralPath $recordPath | ConvertFrom-Json
            if ($record.part -cne $name -or $record.exe -cne $ReleaseParts[$name]) { throw "Release part '$name' has the record of another part." }
            if ($record.commit -cne $Commit) { throw "Release part '$name' was built from $($record.commit), not from $Commit." }
            $actual = Get-AssetSha256 $exePath
            if ($record.sha256 -cne $actual) { throw "Release part '$name' has SHA-256 $actual, but its build recorded $($record.sha256)." }
        }
        New-Item -ItemType Directory -Force -Path $BinDir | Out-Null
        foreach ($name in $ReleaseParts.Keys) {
            $folder = Join-Path $stage $name
            Copy-Item -LiteralPath (Join-Path $folder $ReleaseParts[$name]) -Destination $BinDir -Force
            Get-ChildItem -LiteralPath $folder -Filter '*.log' -File | Copy-Item -Destination $LogDir -Force
        }
    } finally {
        Remove-Item -LiteralPath $stage -Recurse -Force
    }
    # The installer also ships the desktop program under its old name.
    Copy-Item -LiteralPath (Join-Path $BinDir 'codexbar.exe') -Destination (Join-Path $BinDir 'codexbar-desktop.exe') -Force
    Write-Host "[ok] all three release parts match commit $Commit and their recorded SHA-256"
}

# Where a path really is on disk, with every junction, symbolic link, mapped folder and short name in it
# followed. The part that doesn't exist yet is kept as written. For comparing paths only: it starts with \\?\.
function Resolve-FinalPath {
    param([Parameter(Mandatory)][string]$Path)

    if (-not ('CodexBarRelease.FinalPath' -as [type])) {
        Add-Type -Namespace CodexBarRelease -Name FinalPath -MemberDefinition @'
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
private static extern Microsoft.Win32.SafeHandles.SafeFileHandle CreateFile(string name, uint access, uint share, IntPtr security, uint disposition, uint flags, IntPtr template);
[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
private static extern uint GetFinalPathNameByHandle(Microsoft.Win32.SafeHandles.SafeFileHandle file, System.Text.StringBuilder path, uint size, uint flags);
public static string Get(string path) {
    // No access rights, shared with everyone, existing only, folders allowed.
    using (var file = CreateFile(path, 0, 7, IntPtr.Zero, 3, 0x02000000, IntPtr.Zero)) {
        if (file.IsInvalid) throw new System.ComponentModel.Win32Exception();
        var text = new System.Text.StringBuilder(32768);
        uint length = GetFinalPathNameByHandle(file, text, (uint)text.Capacity, 0);
        if (length == 0 || length >= text.Capacity) throw new System.ComponentModel.Win32Exception();
        return text.ToString();
    }
}
'@
    }
    $existing = [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path))
    $missing = ''
    while (-not (Test-Path -LiteralPath $existing)) {
        $parent = [IO.Path]::GetDirectoryName($existing)
        if (-not $parent) { throw "No existing folder above $Path" }
        $missing = '\' + [IO.Path]::GetFileName($existing) + $missing
        $existing = $parent
    }
    return [CodexBarRelease.FinalPath]::Get($existing).TrimEnd('\') + $missing
}

# Whether a path is the folder itself or leads into or through it. Every step of the path counts: a link
# that sits inside the folder is lost when the folder is cleaned, even if its target is elsewhere.
function Test-PathInside {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][string]$Folder)

    $prefix = (Resolve-FinalPath $Folder).TrimEnd('\') + '\'
    $step = [IO.Path]::GetFullPath($ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path)).TrimEnd('\')
    $place = Resolve-FinalPath $Path
    while ($true) {
        if (($place.TrimEnd('\') + '\').StartsWith($prefix, [StringComparison]::OrdinalIgnoreCase)) { return $true }
        $parent = [IO.Path]::GetDirectoryName($step)
        if (-not $parent) { return $false }
        # Where this step itself sits, before following it.
        $place = (Resolve-FinalPath $parent).TrimEnd('\') + '\' + [IO.Path]::GetFileName($step)
        $step = $parent
    }
}

function Get-SidecarSha256 {
    param([Parameter(Mandatory)][string]$AssetPath)

    $sidecarPath = "$AssetPath.sha256"
    if (-not (Test-Path -LiteralPath $sidecarPath -PathType Leaf)) {
        throw "Missing SHA-256 sidecar: $sidecarPath"
    }
    $line = Get-Content -LiteralPath $sidecarPath | Select-Object -First 1
    if (-not $line -or $line -notmatch '^([0-9a-fA-F]{64})\s+') {
        throw "Invalid SHA-256 sidecar: $sidecarPath"
    }
    return $Matches[1].ToLowerInvariant()
}

function Assert-AssetMatchesSidecar {
    param([Parameter(Mandatory)][string]$AssetPath)

    $expected = Get-SidecarSha256 $AssetPath
    $actual = Get-AssetSha256 $AssetPath
    if ($actual -ne $expected) {
        throw "SHA-256 sidecar mismatch for $(Split-Path $AssetPath -Leaf): expected $expected, got $actual"
    }
}

function Get-ExpectedReleaseAssetPaths {
    param([Parameter(Mandatory)][string]$AssetsDir, [Parameter(Mandatory)][string]$Version)

    return @(
        Get-RequiredReleaseAssets $Version | ForEach-Object { Join-Path $AssetsDir $_ }
    )
}

function ConvertTo-JsonString {
    param([Parameter(Mandatory)]$Value)

    return ($Value | ConvertTo-Json -Depth 8)
}

# Import-table DLL names of a PE file, read directly so the check needs no
# objdump or dumpbin and cannot pass silently when neither is installed.
function Get-PeImportedDllNames {
    param([Parameter(Mandatory)][string]$Path)

    $bytes = [IO.File]::ReadAllBytes($Path)
    $peOffset = [BitConverter]::ToInt32($bytes, 0x3c)
    if ([BitConverter]::ToUInt32($bytes, $peOffset) -ne 0x4550) { throw "$Path is not a PE file" }
    $sectionCount = [BitConverter]::ToUInt16($bytes, $peOffset + 6)
    $optionalHeaderSize = [BitConverter]::ToUInt16($bytes, $peOffset + 20)
    $optionalHeader = $peOffset + 24
    $magic = [BitConverter]::ToUInt16($bytes, $optionalHeader)
    $dataDirectories = switch ($magic) {
        0x10b { $optionalHeader + 96 }
        0x20b { $optionalHeader + 112 }
        default { throw "$Path has an unknown optional header magic 0x$('{0:x}' -f $magic)" }
    }
    $importRva = [BitConverter]::ToUInt32($bytes, $dataDirectories + 8)
    if ($importRva -eq 0) { return @() }

    $sectionTable = $optionalHeader + $optionalHeaderSize
    $toOffset = {
        param([uint32]$Rva)
        for ($i = 0; $i -lt $sectionCount; $i++) {
            $section = $sectionTable + 40 * $i
            $virtualAddress = [BitConverter]::ToUInt32($bytes, $section + 12)
            $virtualSize = [Math]::Max([BitConverter]::ToUInt32($bytes, $section + 8), [BitConverter]::ToUInt32($bytes, $section + 16))
            if ($Rva -ge $virtualAddress -and $Rva -lt $virtualAddress + $virtualSize) {
                return [int]($Rva - $virtualAddress + [BitConverter]::ToUInt32($bytes, $section + 20))
            }
        }
        throw "$Path has an import RVA 0x$('{0:x}' -f $Rva) outside every section"
    }

    $names = [Collections.Generic.List[string]]::new()
    for ($descriptor = & $toOffset $importRva; ; $descriptor += 20) {
        $nameRva = [BitConverter]::ToUInt32($bytes, $descriptor + 12)
        if ($nameRva -eq 0) { break }
        $start = & $toOffset $nameRva
        $end = [Array]::IndexOf($bytes, [byte]0, $start)
        if ($end -lt 0) { throw "$Path has an unterminated import name at 0x$('{0:x}' -f $start)" }
        $names.Add([Text.Encoding]::ASCII.GetString($bytes, $start, $end - $start))
    }
    return $names.ToArray()
}

# DLLs that mean the binary needs the Visual C++ Redistributable (or the
# Universal CRT forwarders) at run time instead of a statically linked CRT.
function Get-DynamicCrtImports {
    param([AllowEmptyCollection()][string[]]$DllNames)

    return @($DllNames | Where-Object { $_ -match '^(vcruntime\d+(_\d+)?d?|msvcp\d+(_[a-z0-9]+)?d?|ucrtbased?|api-ms-win-crt-[\w-]+)\.dll$' })
}
