#Requires -Version 5.1
<##
Focused, dependency-free checks for the pure release pipeline helpers.
Run with: powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\release-pipeline.tests.ps1
#>

[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$scriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
. (Join-Path $scriptRoot 'release-pipeline-common.ps1')

function Assert-True {
    param([Parameter(Mandatory)][bool]$Condition, [Parameter(Mandatory)][string]$Message)
    if (-not $Condition) { throw "Assertion failed: $Message" }
}

function Assert-Equal {
    param([Parameter(Mandatory)]$Actual, [Parameter(Mandatory)]$Expected, [Parameter(Mandatory)][string]$Message)
    if ($Actual -ne $Expected) { throw "Assertion failed: $Message (actual '$Actual', expected '$Expected')" }
}

function Assert-Throws {
    param([Parameter(Mandatory)][scriptblock]$Block, [Parameter(Mandatory)][string]$Message)
    $thrown = $false
    try { & $Block } catch { $thrown = $true }
    Assert-True $thrown $Message
}

# vite.config.ts is held to one shape instead of being lexed, so that every line starts in code: it has no
# multi-line strings (no backtick, no trailing backslash) and no block comments (a slash-star is allowed only
# inside the exact globs listed below). The handler starts its own line, so a line comment cannot precede it.
# This catches an accidental removal or disabling, not dead code, an unused object or a later override.
$viteHandlerPattern = '(?m)^[ \t]*errorHandler:\s*\(err\)\s*=>\s*\{\s*throw\s+err;\s*\}'
$viteGlobs = '"./dist/**/*.map"', '"src/**/*.{test,spec}.{ts,tsx}"'
function Assert-ViteSentryErrorHandler {
    param([Parameter(Mandatory)][string]$Text)
    Assert-True ($Text -notmatch '`|\\\r?\n') 'vite.config.ts has no multi-line strings: remove the backtick or the trailing backslash'
    $withoutGlobs = $Text
    foreach ($glob in $viteGlobs) { $withoutGlobs = $withoutGlobs.Replace($glob, '""') }
    Assert-True (-not $withoutGlobs.Contains('/*')) 'vite.config.ts uses line comments only; add a new glob containing slash-star to $viteGlobs in scripts/release-pipeline.tests.ps1'
    Assert-True ($Text -cmatch $viteHandlerPattern) 'Sentry upload errors fail the build: keep "errorHandler: (err) => { throw err; }" in vite.config.ts, starting on its own line'
}

function Assert-ReleaseDebugProfile {
    param([Parameter(Mandatory)][string]$Text)
    $section = [regex]::Match($Text, '(?ms)^[ \t]*\[profile\.release\][ \t]*(?:#[^\r\n]*)?\r?\n(?<body>.*?)(?=^[ \t]*\[|\z)')
    Assert-True $section.Success 'root release profile exists'
    $body = $section.Groups['body'].Value
    Assert-True ($body -match '(?m)^[ \t]*debug[ \t]*=[ \t]*"line-tables-only"[ \t]*(?:#[^\r\n]*)?\r?$') 'release profile writes PDB debug info'
    Assert-True ($body -match '(?m)^[ \t]*strip[ \t]*=[ \t]*"none"[ \t]*(?:#[^\r\n]*)?\r?$') 'release profile preserves debug info'
}

# Blanks comment tokens and keeps offsets and newlines, so commented-out code cannot satisfy a text check.
function Remove-PowerShellComments {
    param([Parameter(Mandatory)][string]$Text)
    $tokens = $null
    $parseErrors = $null
    [System.Management.Automation.Language.Parser]::ParseInput($Text, [ref]$tokens, [ref]$parseErrors) | Out-Null
    $chars = $Text.ToCharArray()
    # A comment inside $( ) in an expandable string is only in that token's NestedTokens, so walk those too.
    $pending = [System.Collections.Generic.Queue[object]]::new()
    foreach ($token in $tokens) { $pending.Enqueue($token) }
    while ($pending.Count -gt 0) {
        $token = $pending.Dequeue()
        if ($token -is [System.Management.Automation.Language.StringExpandableToken] -and $null -ne $token.NestedTokens) {
            foreach ($nested in $token.NestedTokens) { $pending.Enqueue($nested) }
        }
        if ($token.Kind -ne [System.Management.Automation.Language.TokenKind]::Comment) { continue }
        for ($i = $token.Extent.StartOffset; $i -lt $token.Extent.EndOffset; $i++) {
            if ($chars[$i] -ne [char]13 -and $chars[$i] -ne [char]10) { $chars[$i] = [char]32 }
        }
    }
    return [string]::new($chars)
}

function Assert-SentryBuilderWiring {
    param([Parameter(Mandatory)][string]$Text)
    $code = Remove-PowerShellComments $Text
    Assert-True ($code -match '"debug-files",\s*"upload"') 'release build uploads PDBs to Sentry'
    Assert-True ($code -match [regex]::Escape('Get-SentryDebugFilesTarget -Org $env:SENTRY_ORG -Project $env:SENTRY_DESKTOP_PROJECT')) 'release build resolves the Sentry target through the shared helper'
    Assert-True ($code -match '"debug-files",\s*"upload",\s*\$sentryTarget\s*,') 'release build passes the resolved target right after the debug-files upload verb'
    $sentryGuardAt = $code.IndexOf('$sentryTarget = if ($env:SENTRY_AUTH_TOKEN) { Get-SentryDebugFilesTarget -Org $env:SENTRY_ORG -Project $env:SENTRY_DESKTOP_PROJECT } else { $null }', [StringComparison]::Ordinal)
    $tauriStartAt = $code.IndexOf('$process = Start-Process -FilePath "cmd.exe"', [StringComparison]::Ordinal)
    Assert-True ($sentryGuardAt -ge 0) 'release build resolves the Sentry target only under a token guard'
    Assert-True ($tauriStartAt -ge 0) 'release build launches the Tauri build step'
    Assert-True ($sentryGuardAt -lt $tauriStartAt) 'release build checks the Sentry target before the long Tauri build'
}

Assert-Equal (Get-NodeMajor 'v24.18.0') 24 'Node 24 major parsing'
Assert-Equal (Assert-NodeMajor 'v24.18.0' 24) 24 'Node 24 requirement'
Assert-Throws { Assert-NodeMajor 'v23.11.0' 24 } 'non-24 Node major rejected by release prerequisite'
Assert-True (-not (Test-NodeVersionAtLeast 'v24.18.0' 'v24.22.1')) 'older Node 24 patch is below the minimum'
Assert-True (Test-NodeVersionAtLeast 'v24.22.1' 'v24.22.1') 'the minimum Node version itself is accepted'
Assert-True (Test-NodeVersionAtLeast 'v24.100.0' 'v24.22.1') 'Node minor versions compare numerically'
Assert-Throws { Assert-NodeVersionAtLeast 'v24.18.0' 'v24.22.1' } 'vulnerable Node 24 patch rejected by release prerequisite'
Assert-Throws { Get-NodeSemVersion 'node24' } 'unparsable Node version rejected'

$prerequisiteText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'install-release-prerequisites.ps1')
Assert-True ($prerequisiteText -match '\$requiredNodeMajor\s*=\s*24') 'release prerequisite pins Node major 24'
$packageJson = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\apps\desktop-tauri\package.json') | ConvertFrom-Json
$expectedPnpm = [string]$packageJson.packageManager -replace '^pnpm@', ''
Assert-True ($packageJson.packageManager -match '^pnpm@\d+\.\d+\.\d+$') 'package metadata pins an exact pnpm semver'
Assert-True ($prerequisiteText -match '\$expectedPnpm\s*=') 'release prerequisite derives pnpm from package metadata'
Assert-True ($prerequisiteText -match 'pnpm@\$expectedPnpm') 'release prerequisite activates the derived pnpm version'
Assert-True ($prerequisiteText -notmatch [regex]::Escape("pnpm $expectedPnpm,")) 'release prerequisite does not duplicate the pnpm version in status text'

Assert-Equal (Normalize-GitHubRepository 'https://github.com/nesszer/Win-CodexBar.git') 'nesszer/win-codexbar' 'HTTPS canonical URL'
Assert-Equal (Normalize-GitHubRepository 'git@github.com:nesszer/Win-CodexBar.git') 'nesszer/win-codexbar' 'SSH canonical URL'
Assert-True (Test-CanonicalReleaseTag 'v1.2.3') 'canonical release tag accepted'
Assert-True (-not (Test-CanonicalReleaseTag 'v1.2.3-rc.1')) 'prerelease tag rejected'
Assert-True (-not (Test-CanonicalReleaseTag 'v01.2.3')) 'leading-zero tag rejected'
Assert-Equal (Get-ReleaseVersionFromTag 'v0.48.0') '0.48.0' 'version extraction'
Assert-Throws { Get-ReleaseVersionFromTag 'v0.48.0+build' } 'invalid version extraction fails'

$assetNames = Get-RequiredReleaseAssets '0.48.0'
Assert-Equal $assetNames.Count 6 'exactly six release asset names including sidecars'
Assert-Equal $assetNames[0] 'CodexBar-0.48.0-Setup.exe' 'installer name'
Assert-Equal $assetNames[3] 'CodexBar-0.48.0-portable.exe.sha256' 'portable sidecar name'
Assert-Equal $assetNames[4] 'CodexBarCLI-v0.48.0-windows-x64.zip' 'CLI archive name'
Assert-Equal $assetNames[5] 'CodexBarCLI-v0.48.0-windows-x64.zip.sha256' 'CLI sidecar name'

$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-release-tests-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $testRoot | Out-Null
try {
    $cleanDist = Join-Path $testRoot 'dist[clean]'
    [IO.Directory]::CreateDirectory($cleanDist) | Out-Null
    Assert-NoWebviewSourceMaps -DistDir $cleanDist
    [IO.File]::WriteAllText((Join-Path $cleanDist 'app.js'), 'fixture')
    Assert-NoWebviewSourceMaps -DistDir $cleanDist
    $dirtyDist = Join-Path $testRoot 'dist[dirty]'
    [IO.Directory]::CreateDirectory((Join-Path $dirtyDist 'assets')) | Out-Null
    [IO.File]::WriteAllText((Join-Path $dirtyDist 'assets\app.js.map'), '{}')
    Assert-Throws { Assert-NoWebviewSourceMaps -DistDir $dirtyDist } 'nested source map rejected'
    Assert-Throws { Assert-NoWebviewSourceMaps -DistDir (Join-Path $testRoot 'missing-dist') } 'missing dist rejected'

    $asset = Join-Path $testRoot 'CodexBar-0.48.0-Setup.exe'
    [IO.File]::WriteAllText($asset, 'deterministic fixture')
    $hash = Get-AssetSha256 $asset
    [IO.File]::WriteAllText("$asset.sha256", "$hash  $(Split-Path $asset -Leaf)`n")
    Assert-Equal (Get-SidecarSha256 $asset) $hash 'sidecar parser'
    Assert-AssetMatchesSidecar $asset
    [IO.File]::WriteAllText("$asset.sha256", ('0' * 64) + "  bad`n")
    Assert-Throws { Assert-AssetMatchesSidecar $asset } 'sidecar mismatch fails'
    $partRoot = Join-Path $testRoot 'parts'
    $partLogs = Join-Path $testRoot 'part-logs'
    New-Item -ItemType Directory -Force -Path $partLogs | Out-Null
    $partCommit = 'a1' * 20
    foreach ($p in @('tauri', 'gpui', 'cli')) {
        $exeSrc = Join-Path $testRoot "$p.exe"
        [IO.File]::WriteAllText($exeSrc, "fake $p program")
        [IO.File]::WriteAllText((Join-Path $partLogs "$p-build.log"), "log")
        [IO.File]::WriteAllText((Join-Path $partLogs "$p-build.err.log"), "err")
        Save-ReleasePart -Part $p -ExePath $exeSrc -Commit $partCommit -LogDir $partLogs -PartsDir $partRoot
    }
    $binOk = Join-Path $testRoot 'bin-ok'
    Import-ReleaseParts -PartsDir $partRoot -Commit $partCommit -BinDir $binOk -LogDir $partLogs
    Assert-True ((Test-Path (Join-Path $binOk 'codexbar.exe')) -and (Test-Path (Join-Path $binOk 'codexbar-desktop.exe')) -and (Test-Path (Join-Path $binOk 'codexbar-legacy.exe')) -and (Test-Path (Join-Path $binOk 'codexbar-cli.exe'))) 'three stored parts import as the four release exes'
    # The CLI part is replaced right after its check: the checked program must be the one installed.
    $realHash = ${function:Get-AssetSha256}
    ${function:Get-AssetSha256} = {
        param([string]$Path)
        & $realHash $Path
        if ($Path -like '*codexbar-cli.exe') { [IO.File]::WriteAllText((Join-Path $partRoot 'cli\codexbar-cli.exe'), 'swapped program') }
    }
    $binSwap = Join-Path $testRoot 'bin-swap'
    try { Import-ReleaseParts -PartsDir $partRoot -Commit $partCommit -BinDir $binSwap -LogDir $partLogs } finally { ${function:Get-AssetSha256} = $realHash }
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $partRoot 'cli\codexbar-cli.exe'))) 'swapped program' 'the stored cli part was replaced during the import'
    Assert-Equal ([IO.File]::ReadAllText((Join-Path $binSwap 'codexbar-cli.exe'))) 'fake cli program' 'a part replaced after its check is not installed'
    Assert-True (-not (Test-Path -LiteralPath "$binSwap-parts")) 'the import removes its private copy'
    Save-ReleasePart -Part 'cli' -ExePath (Join-Path $testRoot 'cli.exe') -Commit $partCommit -LogDir $partLogs -PartsDir $partRoot
    $binBad = Join-Path $testRoot 'bin-bad'
    Assert-Throws { Import-ReleaseParts -PartsDir $partRoot -Commit ('b2' * 20) -BinDir $binBad -LogDir $partLogs } 'parts from another commit are refused'
    Assert-True (-not (Test-Path -LiteralPath $binBad)) 'refused commit leaves no bin folder'
    $cliExe = Join-Path (Join-Path $partRoot 'cli') 'codexbar-cli.exe'
    [IO.File]::WriteAllText($cliExe, 'changed cli program')
    Assert-Throws { Import-ReleaseParts -PartsDir $partRoot -Commit $partCommit -BinDir $binBad -LogDir $partLogs } 'changed cli exe is refused'
    Assert-True (-not (Test-Path -LiteralPath $binBad)) 'refused changed exe leaves no bin folder'
    Save-ReleasePart -Part 'cli' -ExePath (Join-Path $testRoot 'cli.exe') -Commit $partCommit -LogDir $partLogs -PartsDir $partRoot
    Remove-Item -LiteralPath (Join-Path (Join-Path $partRoot 'cli') 'part.json') -Force
    Assert-Throws { Import-ReleaseParts -PartsDir $partRoot -Commit $partCommit -BinDir $binBad -LogDir $partLogs } 'removed cli part record is refused'
    Assert-True (-not (Test-Path -LiteralPath $binBad)) 'refused missing record leaves no bin folder'
    Save-ReleasePart -Part 'cli' -ExePath (Join-Path $testRoot 'cli.exe') -Commit $partCommit -LogDir $partLogs -PartsDir $partRoot
} finally {
    if ([IO.Directory]::Exists($testRoot)) { [IO.Directory]::Delete($testRoot, $true) }
}

$builderText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'windows-release-build.ps1')
$legacySwitch = 'Upload' + 'Release'
$clobberFlag = '--' + 'clobber'
Assert-True ($builderText -notmatch $legacySwitch) 'legacy upload parameter removed'
Assert-True ($builderText -notmatch $clobberFlag) 'builder has no clobber upload path'
$publisherText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'publish-github-release.ps1')
Assert-True ($publisherText -notmatch $clobberFlag) 'publisher has no clobber flag'
Assert-True ($publisherText -match '\[Parameter\(Mandatory\)\]\[string\]\$Sha') 'publisher requires an explicit immutable SHA'
Assert-True ($publisherText -notmatch 'CIRCLE_SHA1|RELEASE_SHA') 'publisher has no CircleCI SHA dependency'

$artifactConfigText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\.signpath\artifact-configuration.xml')
Assert-True ($artifactConfigText -match '<pe-file path="CodexBar-\$\{version\}-Setup\.exe"') 'SignPath config signs installer'
Assert-True ($artifactConfigText -match '<pe-file path="CodexBar-\$\{version\}-portable\.exe"') 'SignPath config signs portable executable'
Assert-True ($artifactConfigText -match '<zip-file path="CodexBarCLI-v\$\{version\}-windows-x64\.zip"') 'SignPath config opens the CLI ZIP'
Assert-True ($artifactConfigText -match '<pe-file path="codexbar-cli\.exe"') 'SignPath config signs nested CLI executable'

$finalizerText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'finalize-signed-release.ps1')
Assert-True ($finalizerText -match 'Get-AuthenticodeSignature') 'finalizer verifies Authenticode'
Assert-True ($finalizerText -match 'ExpectedSignerThumbprint') 'finalizer can enforce the issued signer certificate'
Assert-True ($finalizerText -match 'Expand-Archive') 'finalizer inspects nested CLI archive'
Assert-True ($finalizerText -match 'codexbar-cli\.exe at its root') 'finalizer enforces the configured CLI archive path'
Assert-True ($finalizerText -match 'CLI ZIP must contain exactly one file') 'finalizer rejects extra CLI archive files'
Assert-True ($finalizerText -match 'Invoke-ManifestEmission -AssetsDir \$finalAssetsDir') 'finalizer emits manifest from signed-only assets'
Assert-True ($finalizerText -notmatch '\$BuildOutputDir|keeping unsigned|fallback') 'finalizer has no unsigned fallback'
Assert-True ($publisherText -match 'unexpected nested files') 'publisher rejects nested final-bundle files'

$releaseWorkflowText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\.github\workflows\release.yml')
Assert-True ($releaseWorkflowText -match 'signpath/github-action-submit-signing-request@v3') 'production workflow uses current SignPath action'
Assert-True ($releaseWorkflowText -match 'actions/upload-artifact@v4') 'production workflow uploads a GitHub artifact'
Assert-True ($releaseWorkflowText -match 'signing-policy-slug: release-signing') 'production workflow pins release-signing'
Assert-True ($releaseWorkflowText -match 'CodexBarCLI-v\$version-windows-x64\.zip') 'production workflow includes the CLI ZIP'
Assert-True ($releaseWorkflowText -match 'finalize-signed-release\.ps1') 'production workflow runs signed finalization'
Assert-True ($releaseWorkflowText -match 'actions/download-artifact@v4') 'production workflow transfers only the verified bundle to publisher'
Assert-True ($releaseWorkflowText -match 'contents: write') 'production publisher has release write permission'
Assert-True ($releaseWorkflowText -match 'SIGNPATH_RELEASE_CERT_THUMBPRINT') 'production workflow requires the issued certificate thumbprint'
Assert-True ($releaseWorkflowText -match [regex]::Escape('ref: ${{ needs.sign.outputs.sha }}')) 'publisher checks out the immutable signed SHA'
Assert-True ($releaseWorkflowText -notmatch 'trigger-circleci|if:.*SIGNPATH_API_TOKEN') 'production workflow cannot skip SignPath or delegate to CircleCI'
Assert-True ($releaseWorkflowText -match '(?s)actions/setup-node@v4\s+with:\s+node-version: 24\.22\.1') 'production workflow pins Node 24 over the runner default'

$testWorkflowText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\.github\workflows\signpath-test.yml')
Assert-True ($testWorkflowText -match 'workflow_dispatch') 'SignPath test is manually dispatched'
Assert-True ($testWorkflowText -match 'signing-policy-slug: test-signing') 'SignPath test pins test-signing'
Assert-True ($testWorkflowText -match 'source_ref:') 'SignPath test builds a reviewed workflow source ref'
Assert-True ($testWorkflowText -match 'AllowTagSourceMismatch') 'SignPath test separates version label from source commit'
Assert-True ($testWorkflowText -notmatch 'gh release create|Publish draft') 'SignPath test cannot publish a release'
Assert-True ($testWorkflowText -match '(?s)actions/setup-node@v4\s+with:\s+node-version: 24\.22\.1') 'SignPath test pins Node 24 over the runner default'

$unsignedWorkflowText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\.github\workflows\unsigned-release-build.yml')
Assert-True ($unsignedWorkflowText -match '(?m)^on:\r?\n  workflow_dispatch:' -and $unsignedWorkflowText -notmatch '(?m)^  (push|pull_request|pull_request_target|schedule|workflow_run|release):') 'unsigned build runs only when dispatched by hand'
Assert-True ($unsignedWorkflowText -match '(?m)^permissions:\r?\n  contents: read\r?\n' -and $unsignedWorkflowText -notmatch ':\s*write\b|write-all') 'unsigned build has no write permission'
Assert-True ($unsignedWorkflowText -notmatch 'gh release|git push|publish-github-release|SIGNPATH') 'unsigned build cannot publish or sign'
Assert-True ($unsignedWorkflowText -match [regex]::Escape('git merge-base --is-ancestor $sha origin/main')) 'unsigned build accepts only commits on main'
Assert-True ($unsignedWorkflowText -match [regex]::Escape('git grep --quiet --fixed-strings $read[0] $sha -- $read[1]')) 'unsigned build with error reporting needs a commit that reads the Sentry values'
Assert-True ($unsignedWorkflowText -match '(?s)actions/setup-node@v4\s+with:\s+node-version: 24\.22\.1') 'unsigned build pins Node 24 over the runner default'
Assert-True ($unsignedWorkflowText -match [regex]::Escape('part: [tauri, gpui, cli]')) 'unsigned build runs the three programs as a matrix'
Assert-True ($unsignedWorkflowText -match 'fail-fast: false') 'unsigned build keeps the other programs running when one fails'
Assert-True ($unsignedWorkflowText -match 'needs: identity\r?\n') 'unsigned build programs wait for the commit check'
Assert-True ($unsignedWorkflowText -match [regex]::Escape('needs: [identity, build]')) 'unsigned package job waits for all three programs'
Assert-True ($unsignedWorkflowText -match [regex]::Escape('git grep --quiet --fixed-strings ''$BuildPart'' $sha -- $part')) 'unsigned build refuses a commit older than the split release build'
$unsignedPackageMatch = [regex]::Match($unsignedWorkflowText, '(?m)^  package:')
Assert-True ($unsignedPackageMatch.Success -and $unsignedWorkflowText.Substring($unsignedPackageMatch.Index) -notmatch 'SENTRY') 'unsigned package job has no Sentry values'
Assert-True ($unsignedWorkflowText -notmatch 'actions/cache') 'unsigned build has no dependency cache'
foreach ($unsignedStep in @('Release preflight', 'Verify error reporting configuration')) {
    Assert-Equal ([regex]::Matches($unsignedWorkflowText, "(?m)^      - name: $unsignedStep\r?`$").Count) 1 "unsigned build runs the step '$unsignedStep' once"
}
Assert-True ($releaseWorkflowText -notmatch 'BuildPart') 'production workflow stays a one-job build'
Assert-True ($testWorkflowText -notmatch 'BuildPart') 'SignPath test workflow stays a one-job build'

$circleConfigText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\.circleci\config.yml')
Assert-True ($circleConfigText -notmatch 'release-build|release-publish|release-approval') 'CircleCI has no tag release jobs'
Assert-True ($circleConfigText -notmatch '(?ms)^  release:\s*$') 'CircleCI has no tag release workflow'

Assert-True ($builderText -match '(?s)if \(-not \(Get-Command node -ErrorAction SilentlyContinue\)\) \{\s+foreach \(\$nodeRoot') 'release build adds fallback Node folders only when no Node is on PATH'

# #761: release binaries link the C runtime statically and the verifier rejects dynamic CRT imports.
Assert-True ($builderText -match [regex]::Escape('-C target-feature=+crt-static')) 'release build links the C runtime statically'
Assert-True ($builderText -match [regex]::Escape('$env:STATIC_VCRUNTIME = "false"')) 'release build keeps tauri-build from linking the UCRT dynamically'
Assert-True ($builderText -match [regex]::Escape('$GpuiCargoTargetDir = Join-Path $CacheDir "cargo-target-gpui"')) 'GPUI builds in its own target dir so it runs beside the Tauri build'
Assert-True ($builderText -match [regex]::Escape('@("build", "-p", "codexbar-desktop-gpui", "--profile", "release-gpui")')) 'GPUI keeps the release-gpui profile'
Assert-True ($builderText -match [regex]::Escape('@("build", "--manifest-path", "rust\app\Cargo.toml", "--release", "--bin", "codexbar")')) 'CLI keeps its own release build without the Tauri ts feature'
Assert-True ($builderText.IndexOf('Start-LoggedCargoBuild -Name "gpui"') -ge 0 -and $builderText.IndexOf('Start-LoggedCargoBuild -Name "gpui"') -lt $builderText.IndexOf('-FilePath "cmd.exe"')) 'GPUI and CLI builds start before the Tauri build'
Assert-True ($builderText -notmatch 'PriorityClass') 'release build never changes the priority the caller set'
Assert-True ([regex]::Matches($builderText, 'Assert-LoggedCargoBuild \$(gpuiBuild|cliBuild)').Count -eq 2) 'both parallel builds are checked for failure'
Assert-True ($builderText -match [regex]::Escape('Push-Location -LiteralPath $desktopAppDir')) 'release build runs pnpm from the app folder so Corepack honors packageManager'
Assert-True ($builderText -match [regex]::Escape('Join-Path $env:LOCALAPPDATA ''Programs\nodejs''')) 'release build finds the per-user Node the prerequisite check accepts'
Assert-True ($prerequisiteText -match [regex]::Escape('$env:COREPACK_ENABLE_NETWORK = ''0''')) 'AssertOnly keeps Corepack offline'
$gpuiCargoText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\apps\desktop-gpui\Cargo.toml')
$gpuiVpkPin = [regex]::Match($gpuiCargoText, 'velopack\s*=\s*"=([^"]+)"').Groups[1].Value
Assert-True ($gpuiVpkPin -and $ReleaseVpkVersion -eq $gpuiVpkPin) 'release vpk pin matches the velopack crate pin'
Assert-True ($builderText -match '\[switch\]\$SkipVelopack') 'release build exposes the SkipVelopack switch'
Assert-True ($builderText -match '\[string\]\$BuildPart = "All"') 'release build makes everything unless a part is named'
Assert-True ($builderText -match '(?s)\r?\n    if \(\$buildTauri\) \{(?:(?!\r?\n    \}).)*Assert-NoWebviewSourceMaps -DistDir') 'the Tauri part runs the source-map guard'
Assert-True ($builderText -match [regex]::Escape('$buildVelopack = -not ($WarmCacheOnly -or $SkipVelopack)')) 'release build gates Velopack on both skip switches'
Assert-True ([regex]::Matches($builderText, 'if \(\$buildVelopack\) \{').Count -ge 2) 'both Velopack preflight and pack call are guarded'
Assert-True ($builderText -match '(?s)if \(\$buildVelopack\) \{\s+\$vpk = Get-GlobalVpkPath') 'Velopack preflight runs only when enabled'
Assert-True ($builderText -match '(?s)if \(\$buildVelopack\) \{\s+\$velopackOut = .*?& \$packer -GpuiExe \$desktopExe -CliExe \$releaseExe -Version \$version') 'Velopack pack call is guarded and binds the desktop, CLI and version inputs'
$smokeText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'windows-smoke-install.ps1')
$issText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\rust\installer\codexbar.iss')
Assert-True ($builderText -match [regex]::Escape('Compress-Archive -Path $desktopExe, $tauriExe -DestinationPath $portableZip')) 'portable zip holds both desktop exes'
Assert-True ($builderText -match [regex]::Escape('@($installerAsset, $portableExe, $portableZip, $cliZip)')) 'portable zip gets a sha256 sidecar'
# Guards on behaviour this change must not move: the published set and the installer's legacy entries.
Assert-True (@(Get-RequiredReleaseAssets '0.48.0').Count -eq 6) 'published asset set stays at six'
Assert-True ($issText -match [regex]::Escape('{#TargetBinDir}\codexbar-legacy.exe')) 'installer ships the legacy Tauri exe'
Assert-True ($issText -match [regex]::Escape('{autoprograms}\CodexBar (previous version)')) 'installer adds the previous version shortcut'
Assert-True ($issText -match [regex]::Escape('Type: files; Name: "{app}\codexbar-gpui.exe"')) 'installer deletes the GPUI exe on upgrade'
Assert-True ($issText -match [regex]::Escape('Type: files; Name: "{autoprograms}\CodexBar GPUI preview.lnk"')) 'installer deletes the GPUI preview shortcut on upgrade'
Assert-True ($smokeText -match '-TauriExe \$tauriExe') 'smoke verifies the installed legacy Tauri exe'
Assert-True ($smokeText -match [regex]::Escape('$install.WaitForExit()') -and $smokeText -notmatch '\$installArgs -Wait') 'smoke waits on Setup only, not the app a silent install starts'
Assert-True ($smokeText -match [regex]::Escape('CodexBar (previous version).lnk')) 'smoke checks the previous version shortcut'
Assert-True ($smokeText -match [regex]::Escape('$legacyDesktopExe, $tauriExe, $previousShortcut)')) 'smoke checks legacy removal on uninstall'
$circleBuildText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-release-build.ps1')
Assert-True ($circleBuildText -match "'-SkipVelopack'") 'hosted release wrapper skips Velopack until publishing is decided'
Assert-True ($circleBuildText -match "\[string\]\`$BuildPart = 'All'") 'hosted release wrapper makes everything unless a part is named'
Assert-True ($prerequisiteText -match '(?s)if \(-not \$SkipVelopack\) \{\s+Refresh-PrerequisitePath\s+\$dotnet = ') 'prerequisites skip the .NET SDK and vpk check with -SkipVelopack'
foreach ($workflowName in @('release.yml', 'signpath-test.yml', 'unsigned-release-build.yml')) {
    $workflowText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot "..\.github\workflows\$workflowName")
    Assert-True ($workflowText -match 'install-release-prerequisites\.ps1 -RepoRoot \. -SkipVelopack') "$workflowName skips vpk provisioning like its build"
}
$builderNodeMinimum = [regex]::Match($builderText, '\$minimumNodeVersion\s*=\s*''(v[\d.]+)''').Groups[1].Value
$prerequisiteNodeMinimum = [regex]::Match($prerequisiteText, '\$nodeFallbackVersion\s*=\s*''(v[\d.]+)''').Groups[1].Value
Assert-True ($builderNodeMinimum -and $builderNodeMinimum -eq $prerequisiteNodeMinimum) 'release build requires the same minimum Node as the prerequisites'
Assert-True ($builderText -match 'Assert-NodeMajor \$nodeVersion 24') 'release build checks the Node major before building'
Assert-True ($builderText -notmatch 'Add-PathIfPresent \(Join-Path \$env:LOCALAPPDATA ''Programs\\nodejs''\)') 'per-user Node is never prepended ahead of the validated Node'
Assert-True ($builderText -match [regex]::Escape('-WorkingDirectory $desktopAppDir')) 'release build runs the Tauri build from the app folder'
Assert-True ($builderText -notmatch '"--dir",\s*"apps\\desktop-tauri"') 'release build no longer runs pnpm from the source root'
Assert-True ($builderText -match '\$activePnpm -ne \$expectedPnpm') 'release build rejects a pnpm other than the pinned one'
Assert-True ($builderText -match [regex]::Escape('$env:CI = "true"')) 'release build keeps pnpm from prompting'
Assert-True ($builderText -match '(?m)^\s*Assert-NoWebviewSourceMaps -DistDir \(Join-Path \$desktopAppDir "dist"\)\s*$') 'release build runs the source-map guard on the webview dist'
$viteText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot '..\apps\desktop-tauri\vite.config.ts')
$handler = 'errorHandler: (err) => { throw err; }'
Assert-ViteSentryErrorHandler $handler
Assert-ViteSentryErrorHandler ("// Release.`r`nconst map = [`"./dist/**/*.map`", `"src/**/*.{test,spec}.{ts,tsx}`"]; // note`r`n  errorHandler: (err) => {`r`n    throw err;`r`n  },`r`n")
$inactive = @(
    "/*`r`n$handler`r`n*/",
    "// $handler`r`n",
    "const x = 1; // $handler",
    "errorHandler: (err) => {`n  // throw err;`n},",
    "const ratio = a. delete ! / 2; /*`n$handler`n*/",
    "/* `"src/**/*.ts`"`n$handler`n*/",
    'sentryVitePlugin({ telemetry: false })',
    ('const s = `' + "`n$handler`n" + '`;'),
    ('const note = ''"**/'';/*"' + "`n$handler`n*/"),
    ('const s = "\' + "`r`n$handler\`r`n" + '";')
)
foreach ($fixture in $inactive) {
    Assert-Throws { Assert-ViteSentryErrorHandler $fixture } "inactive handler rejected: $fixture"
}
Assert-ViteSentryErrorHandler $viteText
$activeHandler = [regex]::Match($viteText, $viteHandlerPattern).Value
$handlerMutants = @(
    "/*$activeHandler*/",
    ($activeHandler -replace '(?m)^', '//'),
    '',
    $activeHandler.Replace('throw err;', '// throw err;')
)
foreach ($mutant in $handlerMutants) {
    Assert-Throws { Assert-ViteSentryErrorHandler $viteText.Replace($activeHandler, $mutant) } "vite.config.ts mutant rejected: '$mutant'"
}
Assert-True ($releaseWorkflowText -match [regex]::Escape('SENTRY_AUTH_TOKEN: ${{ secrets.SENTRY_AUTH_TOKEN }}')) 'release workflow reads the Sentry token from a secret'
$rootCargoText = Get-Content -Raw -LiteralPath (Join-Path (Split-Path -Parent $scriptRoot) 'Cargo.toml')
foreach ($eol in @("`n", "`r`n")) {
    $dev = '[profile.dev]' + $eol + 'debug = "line-tables-only"' + $eol + 'strip = "none"' + $eol
    $release = '[profile.release]' + $eol + 'debug = "line-tables-only"' + $eol + 'strip = "none"' + $eol
    Assert-ReleaseDebugProfile ($dev + $release)
    Assert-ReleaseDebugProfile ($dev + $release + '[profile.release.package."*"]' + $eol + 'debug = false' + $eol)
    Assert-Throws { Assert-ReleaseDebugProfile $dev } 'dev profile alone rejected'
    Assert-Throws { Assert-ReleaseDebugProfile ($dev + ($release.Replace('debug = "line-tables-only"', ''))) } 'missing release debug rejected'
    Assert-Throws { Assert-ReleaseDebugProfile ($dev + ($release.Replace('debug = "line-tables-only"', 'debug = false'))) } 'wrong release debug rejected'
    Assert-Throws { Assert-ReleaseDebugProfile ($dev + ($release.Replace('strip = "none"', ''))) } 'missing release strip rejected'
    Assert-Throws { Assert-ReleaseDebugProfile ($dev + ($release.Replace('strip = "none"', 'strip = "symbols"'))) } 'wrong release strip rejected'
}
Assert-ReleaseDebugProfile $rootCargoText
Assert-Equal (Get-SentryDebugFilesTarget -Org 'nesszer' -Project 'win-codexbar-desktop') 'nesszer/win-codexbar-desktop' 'Sentry target joins org and project'
Assert-Equal (Get-SentryDebugFilesTarget -Org ' nesszer ' -Project ' win-codexbar-desktop ') 'nesszer/win-codexbar-desktop' 'Sentry target trims blanks'
Assert-Throws { Get-SentryDebugFilesTarget -Org '' -Project 'win-codexbar-desktop' } 'empty Sentry org rejected'
Assert-Throws { Get-SentryDebugFilesTarget -Org '   ' -Project 'win-codexbar-desktop' } 'whitespace-only Sentry org rejected'
Assert-Throws { Get-SentryDebugFilesTarget -Org 'nesszer' -Project '' } 'empty Sentry project rejected'
Assert-Throws { Get-SentryDebugFilesTarget } 'missing Sentry values rejected'
Assert-True ($builderText -notmatch '\$\(\$env:SENTRY_ORG\)\s*/|\$env:SENTRY_ORG\s*/') 'release build never builds the Sentry target inline'
Assert-SentryBuilderWiring $builderText
$builderCode = Remove-PowerShellComments $builderText
Assert-True ($builderCode -match [regex]::Escape('$gpuiPdb = Join-Path $gpuiBinDir "codexbar_desktop_gpui.pdb"')) 'release build uploads the GPUI PDB'
Assert-True ($builderCode -match [regex]::Escape('Get-Item -LiteralPath $sourceGpuiExe, $gpuiPdb')) 'release build uploads the GPUI exe and its PDB'
Assert-Equal ([regex]::Matches($builderCode, '"debug-files",\s*"upload",\s*\$sentryTarget\s*,').Count) 2 'release build uploads both Tauri and GPUI debug files'
Assert-True ($releaseWorkflowText -match [regex]::Escape('CODEXBAR_SENTRY_DSN: ${{ vars.SENTRY_DSN_DESKTOP }}')) 'release workflow passes the Sentry DSN to the build'

# Mutation checks: each mutant keeps the text but comments part of it out, so it must be rejected.
$sentryGuardLine = '$sentryTarget = if ($env:SENTRY_AUTH_TOKEN) { Get-SentryDebugFilesTarget -Org $env:SENTRY_ORG -Project $env:SENTRY_DESKTOP_PROJECT } else { $null }'
$tauriLine = '$process = Start-Process -FilePath "cmd.exe"'
$sentryFixture = @'
$sentryTarget = if ($env:SENTRY_AUTH_TOKEN) { Get-SentryDebugFilesTarget -Org $env:SENTRY_ORG -Project $env:SENTRY_DESKTOP_PROJECT } else { $null }
$process = Start-Process -FilePath "cmd.exe"
Invoke-Native $pnpm.Source @(
    "exec", "sentry-cli", "debug-files", "upload",
    $sentryTarget,
    "--wait"
)
'@
Assert-SentryBuilderWiring $sentryFixture
$mutations = @(
    @($sentryGuardLine, "# $sentryGuardLine"),
    @($sentryGuardLine, "<#`n$sentryGuardLine`n#>"),
    @($tauriLine, "# $tauriLine"),
    @('"debug-files", "upload",', '# "debug-files", "upload",'),
    @('"debug-files", "upload",', '<# "debug-files", "upload", #>'),
    @('$sentryTarget,', '# $sentryTarget,'),
    @('$sentryTarget,', '<# $sentryTarget, #>')
)
foreach ($mutation in $mutations) {
    $mutant = $sentryFixture.Replace($mutation[0], $mutation[1])
    Assert-Throws { Assert-SentryBuilderWiring $mutant } "commented-out builder text rejected: $($mutation[1])"
}
Assert-Equal (Remove-PowerShellComments '$a = "#kept" # gone') ('$a = "#kept" ' + (' ' * 6)) 'comment blanked, quoted hash kept'
Assert-Equal (Remove-PowerShellComments '"a $( "b $( <# gone #> 1 ) c" ) d"') ('"a $( "b $( ' + (' ' * 10) + ' 1 ) c" ) d"') 'comment in a nested string subexpression blanked'
foreach ($eol in @("`n", "`r`n")) {
    Assert-Equal (Remove-PowerShellComments ('"a $( # gone' + $eol + '1 ) b"')) ('"a $( ' + (' ' * 6) + $eol + '1 ) b"') 'comment in a string subexpression blanked'
    Assert-Equal (Remove-PowerShellComments ('@"' + $eol + '$( # gone' + $eol + '1 )' + $eol + '"@')) ('@"' + $eol + '$( ' + (' ' * 6) + $eol + '1 )' + $eol + '"@') 'comment in a here-string subexpression blanked'
}
# The upload arguments survive only in a nested comment, so the builder text must be rejected.
$noUploadFixture = $sentryFixture.Replace('"debug-files", "upload",', '"debug", "files",')
$nestedComment = 'a $( # "debug-files", "upload", $sentryTarget,' + "`n1 ) b"
foreach ($quoted in @(('"' + $nestedComment + '"'), ("@`"`n" + $nestedComment + "`n`"@"))) {
    $mutant = $noUploadFixture + "`n" + '$x = ' + $quoted
    Assert-Throws { Assert-SentryBuilderWiring $mutant } "nested-comment builder text rejected: $quoted"
}
Assert-True ($releaseWorkflowText -match [regex]::Escape('SENTRY_ORG: nesszer')) 'release workflow sets the Sentry org'
Assert-True ($releaseWorkflowText -match [regex]::Escape('SENTRY_DESKTOP_PROJECT: win-codexbar-desktop')) 'release workflow sets the desktop Sentry project'
Assert-True ($prerequisiteText -match '(?s)function Add-PrerequisitePath.*?if \(\$AssertOnly\) \{\s*return') 'AssertOnly does not persist PATH changes'
$verifierText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'verify-windows-executables.ps1')
Assert-True ($verifierText -match 'Get-DynamicCrtImports \(Get-PeImportedDllNames') 'executable verifier rejects dynamic CRT imports'
Assert-Equal (@(Get-DynamicCrtImports @('KERNEL32.dll', 'VCRUNTIME140.dll', 'vcruntime140_1.dll', 'MSVCP140.dll', 'api-ms-win-crt-runtime-l1-1-0.dll', 'ucrtbase.dll', 'WS2_32.dll', 'api-ms-win-core-synch-l1-2-0.dll', 'msvcrt.dll', 'VCRUNTIME140D.dll', 'ucrtbased.dll')) -join ',') 'VCRUNTIME140.dll,vcruntime140_1.dll,MSVCP140.dll,api-ms-win-crt-runtime-l1-1-0.dll,ucrtbase.dll,VCRUNTIME140D.dll,ucrtbased.dll' 'dynamic CRT import classification'
Assert-Equal (@(Get-DynamicCrtImports @()).Count) 0 'no imports means no dynamic CRT'
$systemExe = Join-Path $env:SystemRoot 'System32\where.exe'
$systemImports = @(Get-PeImportedDllNames $systemExe)
Assert-True ($systemImports.Count -gt 0 -and ($systemImports | Where-Object { $_ -ieq 'KERNEL32.dll' -or $_ -like 'api-ms-win-core-*' })) "PE import reader lists the imports of $systemExe"
Assert-Throws { Get-PeImportedDllNames (Join-Path $scriptRoot 'release-pipeline-common.ps1') } 'PE import reader rejects a non-PE file'

Write-Host 'Release pipeline focused tests passed.'
