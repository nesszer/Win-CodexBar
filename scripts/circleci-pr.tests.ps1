#Requires -Version 5.1
<##
Focused, dependency-free checks for the CircleCI pr-check helpers: checksum
parsing, gate decisions, script parsing, and YAML validation. Runs entirely
without CircleCI or network access.

Run with: powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts\circleci-pr.tests.ps1
#>

[CmdletBinding()]
param()

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$scriptRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$repoRoot = Split-Path -Parent $scriptRoot
. (Join-Path $scriptRoot 'circleci-pr-common.ps1')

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

Write-Host '==> Checksum parsing (Get-ExpectedSha256)'
$goodDigest = 'd8f2a0d5d8ba5d4d5d7c6e5a4b3c2d1e0f9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c'
$shasums = "a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4a1b2c3d4  node-v24.18.0-win-x64.zip`n$goodDigest  rustup-init.exe`n"
Assert-Equal (Get-ExpectedSha256 -ChecksumText $shasums -FileName 'rustup-init.exe') $goodDigest 'SHASUMS256 entry for rustup-init'
Assert-Throws { Get-ExpectedSha256 -ChecksumText $shasums -FileName 'node-v99.0.0-win-x64.zip' } 'missing SHASUMS256 entry throws'
$binary = "$goodDigest *node-v24.18.0-win-x64.zip`n"
Assert-Equal (Get-ExpectedSha256 -ChecksumText $binary -FileName 'node-v24.18.0-win-x64.zip') $goodDigest 'binary-mode SHASUMS256 entry'
$crlf = "$goodDigest  node-v24.18.0-win-x64.zip`r`n"
Assert-Equal (Get-ExpectedSha256 -ChecksumText $crlf -FileName 'node-v24.18.0-win-x64.zip') $goodDigest 'CRLF SHASUMS256 entry'
Assert-Equal (Get-ExpectedSha256 -ChecksumText "$goodDigest`n" -FileName 'rustup-init.exe') $goodDigest 'bare adjacent .sha256 digest'
Assert-Equal (Get-ExpectedSha256 -ChecksumText $goodDigest -FileName 'ignored') $goodDigest 'bare digest ignores filename'
Assert-Throws { Get-ExpectedSha256 -ChecksumText '' -FileName 'x' } 'empty checksum text throws'
Assert-Throws { Get-ExpectedSha256 -ChecksumText 'not-a-digest' -FileName 'x' } 'malformed checksum text throws'
Assert-Throws { Get-ExpectedSha256 -ChecksumText 'abc123  node.zip' -FileName 'node.zip' } 'short digest entry throws'

$testRoot = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-circleci-tests-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force -Path $testRoot | Out-Null
$fixture = Join-Path $testRoot 'fixture.bin'
[IO.File]::WriteAllText($fixture, 'deterministic fixture')
$shaForTest = [System.Security.Cryptography.SHA256]::Create()
try {
    $streamForTest = [System.IO.File]::OpenRead($fixture)
    try {
        $hashBytesForTest = $shaForTest.ComputeHash($streamForTest)
    } finally {
        $streamForTest.Dispose()
    }
} finally {
    $shaForTest.Dispose()
}
$actualSha = ([System.BitConverter]::ToString($hashBytesForTest) -replace '-', '').ToLowerInvariant()
Assert-Equal (Assert-FileSha256 -Path $fixture -ExpectedSha256 $actualSha) $actualSha 'matching digest passes'
Assert-Throws { Assert-FileSha256 -Path $fixture -ExpectedSha256 $goodDigest } 'mismatching digest throws'
Assert-Throws { Assert-FileSha256 -Path $fixture -ExpectedSha256 'tooshort' } 'non-64-hex expected digest throws'

Write-Host '==> Docs-only diff test (Test-DocsOnlyDiff)'
Assert-True (Test-DocsOnlyDiff -ChangedFiles @('docs/release/ci-cd.md', 'CONTEXT.md', 'notes.md')) 'docs-only diff detected'
Assert-True (-not (Test-DocsOnlyDiff -ChangedFiles @('docs/x.md', 'Cargo.toml'))) 'code file breaks docs-only'
Assert-True (Test-DocsOnlyDiff -ChangedFiles @()) 'empty diff treated as docs-only'

Write-Host '==> Frontend gate (Test-FrontendSkippableDiff, Get-FrontendSkipDecision)'
Assert-True (Test-FrontendSkippableDiff -ChangedFiles @('rust/src/providers/claude/mod.rs')) 'a rust/src source skips the frontend'
Assert-True (Test-FrontendSkippableDiff -ChangedFiles @('rust/src/cost_scanner/tests/codex_symlink.rs', 'rust/build.rs', 'rust/tests/cli.rs')) 'other Rust sources under rust/ skip the frontend'
Assert-True (Test-FrontendSkippableDiff -ChangedFiles @('apps/desktop-tauri/src-tauri/src/commands/providers.rs', 'docs/CLI.md', 'CONTEXT.md')) 'shell Rust sources plus docs skip the frontend'
foreach ($frontendInput in @(
        'rust/src/locale.rs',
        'rust/src/locale/en-US.ftl',
        'rust/src/locale/tests.rs',
        'rust/src/core/provider/spec.rs',
        'Cargo.toml',
        'Cargo.lock',
        'rust/Cargo.toml',
        'apps/desktop-tauri/src-tauri/Cargo.toml',
        'apps/desktop-tauri/src-tauri/build.rs.bak',
        'apps/desktop-tauri/src-tauri/src/commands/bridge/fixtures/codex_accounts_state_full.json',
        'apps/desktop-tauri/src/App.tsx',
        'apps/desktop-tauri/src/types/generated/bridgeNames.ts',
        'apps/desktop-tauri/README.md',
        'apps/desktop-tauri/package.json',
        'NOTICE',
        '.circleci/config.yml',
        '.github/scripts/interaction-guard.mjs',
        'scripts/local-check.ps1',
        'scripts/circleci-pinned-node.txt',
        'Rust/src/x.rs'
    )) {
    Assert-True (-not (Test-FrontendSkippableDiff -ChangedFiles @('rust/src/lib.rs', $frontendInput))) "$frontendInput is a frontend input"
}
Assert-True (-not (Test-FrontendSkippableDiff -ChangedFiles @())) 'an empty diff runs the frontend'
Assert-True (Get-FrontendSkipDecision -Slice 'ci-frontend' -ChangedFiles @('rust/src/lib.rs') -BaseState 'success' -ProofOnMainline $true).Skip 'frontend node, Rust-only diff, green base skips'
Assert-True (-not (Get-FrontendSkipDecision -Slice 'ci-tests' -ChangedFiles @('rust/src/lib.rs') -BaseState 'success' -ProofOnMainline $true).Skip) 'only the frontend node skips'
Assert-True (-not (Get-FrontendSkipDecision -Slice 'ci' -ChangedFiles @('rust/src/lib.rs') -BaseState 'success' -ProofOnMainline $true).Skip) 'the full ci slice never skips'
foreach ($state in @('pending', 'failure', 'error', '')) {
    Assert-True (-not (Get-FrontendSkipDecision -Slice 'ci-frontend' -ChangedFiles @('rust/src/lib.rs') -BaseState $state -ProofOnMainline $true).Skip) "a base pr-check state of '$state' runs the frontend"
}
Assert-True (-not (Get-FrontendSkipDecision -Slice 'ci-frontend' -ChangedFiles @('rust/src/lib.rs') -BaseState 'success' -ProofOnMainline $false).Skip) 'a merge-base off the main first-parent line runs the frontend (a branch push or port PR can halt green)'
Assert-True (-not (Test-FrontendSkippableDiff -ChangedFiles @('rust/src/lib.rs', 'rust/src/core/provider/spec.rs', 'rust/src/core/provider/spec/mod.rs'))) 'a moved frontend input lists its old path (--no-renames) and runs the frontend'
Assert-True (-not (Get-FrontendSkipDecision -Slice 'ci-frontend' -ChangedFiles @('rust/src/lib.rs', 'apps/desktop-tauri/src/App.tsx') -BaseState 'success' -ProofOnMainline $true).Skip) 'a frontend file in the diff runs the frontend'

# Every Rust path the frontend slice reads must be in FrontendRustInputs. These
# are the code lines in frontend files that name a Rust path. A new or changed
# line fails here until its Rust inputs are listed in circleci-pr-common.ps1.
$frontendRustReads = @(
    'apps/desktop-tauri/scripts/check-locale-drift.mjs: const rustPath = resolve(repoRoot, "rust", "src", "locale.rs");',
    'apps/desktop-tauri/scripts/check-locale-drift.mjs: die(2, "could not locate `locale_keys!` block in rust/src/locale.rs");',
    'apps/desktop-tauri/src/components/MenuCard.test.tsx: import codexAccountsStateFull from "../../src-tauri/src/commands/bridge/fixtures/codex_accounts_state_full.json";',
    'apps/desktop-tauri/src/components/providers/providerIcons.test.ts: const source = readFileSync(REPO_ROOT + "rust/src/core/provider/spec.rs", "utf8");',
    'apps/desktop-tauri/src/proof/locale.ts: import englishFtl from "../../../../rust/src/locale/en-US.ftl?raw";',
    'apps/desktop-tauri/src/proof/locale.ts: import ukFtl from "../../../../rust/src/locale/uk-UA.ftl?raw";',
    'apps/desktop-tauri/src/test/localeHarness.tsx: const text = readFileSync(`${import.meta.dirname}/../../../../rust/src/locale/${file}`, "utf8");',
    'apps/desktop-tauri/vite.config.ts: fileURLToPath(new URL("../../rust/src/locale", import.meta.url)),'
)
$codeExtensions = @('.ts', '.tsx', '.mts', '.cts', '.js', '.jsx', '.mjs', '.cjs')
$appRoot = Join-Path $repoRoot 'apps\desktop-tauri'
$scanFiles = @()
foreach ($dir in @((Join-Path $appRoot 'src'), (Join-Path $appRoot 'scripts'), (Join-Path $appRoot 'tools'), (Join-Path $repoRoot '.github\scripts'))) {
    if (Test-Path -LiteralPath $dir) { $scanFiles += @(Get-ChildItem -LiteralPath $dir -Recurse -File) }
}
$scanFiles += @(Get-ChildItem -LiteralPath $appRoot -File)
$rustReference = '(rust[/\\"''`]|src-tauri|\.rs[''"`?])'
$foundReads = @(foreach ($scanFile in $scanFiles) {
    if ($scanFile.FullName -match '[\\/](node_modules|generated)[\\/]') { continue }
    if ($scanFile.Extension -notin $codeExtensions -and $scanFile.Name -ne 'package.json') { continue }
    $relative = $scanFile.FullName.Substring($repoRoot.Length + 1).Replace('\', '/')
    foreach ($line in @(Get-Content -LiteralPath $scanFile.FullName)) {
        $code = $line.Trim()
        if ($code -cmatch $rustReference -and $code -notmatch '^(//|\*|/\*)') { "$($relative): $code" }
    }
}) | Sort-Object
Assert-Equal ($foundReads -join [Environment]::NewLine) (($frontendRustReads | Sort-Object) -join [Environment]::NewLine) 'the frontend code lines that name a Rust path are the pinned set (list a new reader and its Rust inputs in FrontendRustInputs)'
foreach ($reader in @('rust/src/locale.rs', 'rust/src/locale', 'rust/src/core/provider/spec.rs')) {
    Assert-True (Test-Path -LiteralPath (Join-Path $repoRoot $reader)) "frontend Rust input $reader exists (a rename must update FrontendRustInputs)"
}
$gatesText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-pr-gates.ps1')
Assert-True ($gatesText.Contains('Get-FrontendSkipDecision -Slice $slice -ChangedFiles $frontendChanged -BaseState $baseState -ProofOnMainline $onMainline')) 'gates apply the frontend decision to the merge-base diff'
Assert-True ($gatesText.Contains('diff --name-only --no-renames "$proofSha..$Sha"')) 'the frontend gate diff lists both paths of a move'
Assert-True ($gatesText.Contains('diff --name-only --no-renames "$base..$Sha"')) 'the docs gate diff lists both paths of a move'
Assert-True ($gatesText.IndexOf('Test-DocsOnlyDiff') -lt $gatesText.IndexOf('Get-FrontendSkipDecision')) 'the frontend gate runs inside the PR-only docs gate block'

Write-Host '==> Trigger trigger gate decisions (Get-TriggerGateDecision)'
$decision = Get-TriggerGateDecision -BudgetMode 'off' -Branch 'feature/x' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/405'
Assert-True $decision.Skip 'budget off skips'
Assert-True ($decision.Reason -match 'emergency') 'budget off reason'
$decision = Get-TriggerGateDecision -BudgetMode '' -Branch 'main' -PrUrl ''
Assert-True (-not $decision.Skip) 'main push runs (budget normal)'
$decision = Get-TriggerGateDecision -BudgetMode 'normal' -Branch 'master' -PrUrl ''
Assert-True (-not $decision.Skip) 'master push runs'
$decision = Get-TriggerGateDecision -BudgetMode 'normal' -Branch 'main' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/405'
Assert-True (-not $decision.Skip) 'PR on main runs'
$decision = Get-TriggerGateDecision -BudgetMode 'normal' -Branch 'codex/topic' -PrUrl ''
Assert-True $decision.Skip 'non-PR topic branch skips'
Assert-True ($decision.Reason -match 'codex/topic') 'topic branch skip reason'
$decision = Get-TriggerGateDecision -BudgetMode 'off' -Branch 'main' -PrUrl ''
Assert-True $decision.Skip 'budget off wins over main push'

Write-Host '==> Merge-queue pushes (Test-MainLikePushBranch, Get-TriggerGateDecision)'
Assert-True (Test-MainLikePushBranch -Branch 'main') 'main is main-like'
Assert-True (Test-MainLikePushBranch -Branch 'master') 'master is main-like'
Assert-True (Test-MainLikePushBranch -Branch 'gh-readonly-queue/main/pr-805-abc') 'queue branch is main-like'
Assert-True (-not (Test-MainLikePushBranch -Branch 'feature/gh-readonly-queue/main/pr-1')) 'queue prefix must start the branch name'
Assert-True (-not (Test-MainLikePushBranch -Branch 'codex/topic')) 'topic branch is not main-like'
$decision = Get-TriggerGateDecision -BudgetMode '' -Branch 'gh-readonly-queue/main/pr-805-abc' -PrUrl ''
Assert-True (-not $decision.Skip) 'merge-queue push runs (budget normal, no PR URL)'
$decision = Get-TriggerGateDecision -BudgetMode 'normal' -Branch 'feature/gh-readonly-queue/main/pr-1' -PrUrl ''
Assert-True $decision.Skip 'branch containing the queue prefix mid-name still skips'
$decision = Get-TriggerGateDecision -BudgetMode 'off' -Branch 'gh-readonly-queue/main/pr-805-abc' -PrUrl ''
Assert-True $decision.Skip 'budget off wins over merge-queue push'

Write-Host '==> Hosted Node provisioning guard'
$prRunnerText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'run-circleci-pr-check.ps1')
Assert-True ($prRunnerText -match '\$installedNodeVersion\s*=\s*\$imageNodeVersion') 'Node status is initialized when the hosted image already has the pinned version'
Assert-True ($prRunnerText -match '\$imageNodeVersion -ne "v\$NodeVersion"') 'hosted image Node must match the exact pin, not only the major'
Assert-True ($prRunnerText -notmatch 'activeNodeMajor') 'hosted Node check no longer accepts any patch of the major'

Write-Host '==> CI node slice mapping (Get-CiSliceForNode)'
Assert-Equal (Get-CiSliceForNode -NodeIndex '' -NodeTotal '1') 'ci' 'total 1 runs the full ci slice'
Assert-Equal (Get-CiSliceForNode -NodeIndex '0' -NodeTotal '') 'ci' 'unset total runs the full ci slice'
Assert-Equal (Get-CiSliceForNode -NodeIndex '0' -NodeTotal 'abc') 'ci' 'non-numeric total runs the full ci slice'
Assert-Equal (Get-CiSliceForNode -NodeIndex '0' -NodeTotal '3') 'ci-rust-checks' 'node 0 of 3 runs ci-rust-checks'
Assert-Equal (Get-CiSliceForNode -NodeIndex '1' -NodeTotal '3') 'ci-tests' 'node 1 of 3 runs ci-tests'
Assert-Equal (Get-CiSliceForNode -NodeIndex '2' -NodeTotal '3') 'ci-frontend' 'node 2 of 3 runs ci-frontend'
Assert-Throws { Get-CiSliceForNode -NodeIndex '3' -NodeTotal '3' } 'node 3 of 3 throws'
Assert-Throws { Get-CiSliceForNode -NodeIndex '0' -NodeTotal '2' } 'a 2-node split throws instead of dropping a slice'
Assert-Throws { Get-CiSliceForNode -NodeIndex '0' -NodeTotal '4' } 'a 4-node split throws'
Assert-Throws { Get-CiSliceForNode -NodeIndex 'x' -NodeTotal '3' } 'non-numeric node index of a split run throws'

Write-Host '==> Proven main tree decision (Get-ProvenTreeDecision)'
$treeA = 'aaaa'
$parentOk = [pscustomobject]@{ Sha = 'p1'; Tree = $treeA; PrCheckState = 'success' }
$parentFail = [pscustomobject]@{ Sha = 'p2'; Tree = $treeA; PrCheckState = 'failure' }
$parentPending = [pscustomobject]@{ Sha = 'p4'; Tree = $treeA; PrCheckState = 'pending' }
$parentMissing = [pscustomobject]@{ Sha = 'p5'; Tree = $treeA; PrCheckState = '' }
$parentOtherTree = [pscustomobject]@{ Sha = 'p3'; Tree = 'bbbb'; PrCheckState = 'success' }
$proven = Get-ProvenTreeDecision -HeadTree $treeA -Parents @($parentOk)
Assert-True $proven.Skip 'matching tree with success skips'
Assert-True ($proven.Reason -match 'tree aaaa already passed pr-check on p1') 'skip reason names the tree and parent'
Assert-True (-not (Get-ProvenTreeDecision -HeadTree $treeA -Parents @($parentFail)).Skip) 'matching tree with failure runs'
Assert-True (-not (Get-ProvenTreeDecision -HeadTree $treeA -Parents @($parentPending)).Skip) 'matching tree with pending runs'
Assert-True (-not (Get-ProvenTreeDecision -HeadTree $treeA -Parents @($parentMissing)).Skip) 'matching tree with missing status runs'
Assert-True (-not (Get-ProvenTreeDecision -HeadTree $treeA -Parents @($parentOtherTree)).Skip) 'no matching tree runs even when a parent is green'
Assert-True (-not (Get-ProvenTreeDecision -HeadTree '' -Parents @($parentOk)).Skip) 'empty head tree runs'
Assert-True (-not (Get-ProvenTreeDecision -HeadTree $treeA -Parents @()).Skip) 'empty parents runs'
Assert-True (Get-ProvenTreeDecision -HeadTree $treeA -Parents @($parentFail, $parentOk)).Skip 'a green matching parent skips even when another matching parent failed'

Write-Host '==> pr-check status aggregation (Get-PrCheckAggregateState)'
$ctx = 'ci/circleci: pr-check'
function New-Status([string]$State, [string]$Job, [string]$Context = $ctx) { [pscustomobject]@{ context = $Context; state = $State; target_url = $Job } }
Assert-Equal (Get-PrCheckAggregateState -Statuses @()) '' 'no statuses yields empty'
Assert-Equal (Get-PrCheckAggregateState -Statuses @((New-Status 'success' 'j1' 'other'))) '' 'other contexts are ignored'
Assert-Equal (Get-PrCheckAggregateState -Statuses @((New-Status 'success' 'j1'), (New-Status 'pending' 'j1'))) 'success' 'newest status per job wins'
Assert-Equal (Get-PrCheckAggregateState -Statuses @((New-Status 'success' 'halt'), (New-Status 'pending' 'pr'), (New-Status 'pending' 'halt'))) 'pending' 'a branch-push halt does not hide a running PR job'
Assert-Equal (Get-PrCheckAggregateState -Statuses @((New-Status 'success' 'halt'), (New-Status 'failure' 'pr'), (New-Status 'pending' 'pr'))) 'failure' 'a branch-push halt does not hide a failed PR job'
Assert-Equal (Get-PrCheckAggregateState -Statuses @((New-Status 'success' 'pr'), (New-Status 'pending' 'pr'), (New-Status 'success' 'halt'))) 'success' 'every job green yields success'

Write-Host '==> GitHub remote parsing (Get-GitHubRepoFromRemote)'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'https://github.com/nesszer/Win-CodexBar.git') 'nesszer/Win-CodexBar' 'https remote with .git'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'https://x-access-token@github.com/nesszer/Win-CodexBar') 'nesszer/Win-CodexBar' 'https remote with a user in the URL'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'git@github.com:nesszer/Win-CodexBar.git') 'nesszer/Win-CodexBar' 'scp-style ssh remote'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'ssh://git@github.com/nesszer/Win-CodexBar.git') 'nesszer/Win-CodexBar' 'ssh URL remote'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'https://gitlab.com/a/b.git') '' 'non-GitHub remote yields empty'

Write-Host '==> Local check slices (local-check.ps1 text guard)'
$localCheckText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'local-check.ps1')
Assert-True ($localCheckText -match '\[ValidateSet\("ci",\s*"ci-rust-checks",\s*"ci-frontend",\s*"ci-tests"\)\]') 'local-check -Slice accepts ci, ci-rust-checks, ci-frontend and ci-tests'
Assert-True ($localCheckText -match '"test", "--workspace", "--no-run", "--timings"') 'local-check builds the test binaries in their own step'
Assert-True ($localCheckText -match '"clippy", "--workspace"') 'local-check runs workspace clippy'
$sliceSteps = @(
    'CircleCI helper tests', 'Rust format check', 'GitHub write-safety tests', 'Interaction guard script tests',
    'Frontend install', 'Third-party notices freshness', 'Frontend Oxlint', 'Anti-slop tooling type check',
    'Anti-slop rule tests', 'Frontend type check / build', 'Frontend tests', 'Rust clippy (workspace)',
    'Rust test build (workspace)', 'Rust tests (workspace)'
)
foreach ($step in $sliceSteps) {
    Assert-True ($localCheckText -match [regex]::Escape('"' + $step + '"')) "local-check still runs step '$step'"
}
Assert-True ($localCheckText -match [regex]::Escape('$Slice -in @(''ci'', ''ci-rust-checks'')')) 'the ci slice still includes the ci-rust-checks steps'
Assert-True ($localCheckText -match [regex]::Escape('$Slice -in @(''ci'', ''ci-frontend'')')) 'the ci slice still includes the ci-frontend steps'
Assert-True ($localCheckText -match [regex]::Escape('$Slice -in @(''ci'', ''ci-tests'')')) 'the ci slice still includes the ci-tests steps'
Assert-True ($localCheckText -match 'Assert-GeneratedBindingsClean\s*\r?\n') 'ci-tests still checks the generated bindings'

Write-Host '==> ISO week stamp for the target cache key (Get-IsoWeekStamp)'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2026-12-09')) '2026-W50' 'Wed 2026-12-09 is in 2026-W50'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2027-01-01')) '2026-W53' 'Fri 2027-01-01 belongs to 2026-W53'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2026-01-01')) '2026-W01' 'Thu 2026-01-01 is 2026-W01'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2024-12-30')) '2025-W01' 'Mon 2024-12-30 is 2025-W01'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2021-01-03')) '2020-W53' 'Sun 2021-01-03 belongs to 2020-W53'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2026-12-06')) '2026-W49' 'Sun 2026-12-06 ends 2026-W49'
Assert-Equal (Get-IsoWeekStamp -Date ([datetime]'2026-12-07')) '2026-W50' 'Mon 2026-12-07 starts 2026-W50'

Write-Host '==> Target cache epoch (Get-TargetCacheEpoch)'
$now = [datetime]'2026-12-09T13:45:00'
$staleTests = "step                                                seconds`r`nRust test build (workspace)                           453.9`r`nRust tests (workspace)                                130.3`r`ntotal                                                 589.0`r`n"
$freshTests = $staleTests.Replace('453.9', '160.7')
$staleClippy = "Rust clippy (workspace)                               169.7`r`n"
Assert-Equal (Get-StepTimingSeconds -TimingsText $staleTests -Step 'Rust test build (workspace)') 453.9 'reads one step from a timings table'
Assert-Equal (Get-StepTimingSeconds -TimingsText 'Rust test build (workspace)      1234.5' -Step 'Rust test build (workspace)') 1234.5 'reads the invariant decimals local-check writes above 1000 seconds'
Assert-True ((Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'local-check.ps1')) -notmatch '\bN1\b') 'local-check writes step timings without culture-dependent N1 grouping, in either -f or ToString form'
Assert-True ($null -eq (Get-StepTimingSeconds -TimingsText $staleTests -Step 'Rust clippy (workspace)')) 'a missing step reads as null'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests' -TimingsText $staleTests -UtcNow $now) '2026-12-09-h12' 'a slow main test build saves the current 6-hour epoch'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-rust-checks' -TimingsText $staleClippy -UtcNow ([datetime]'2026-12-09T05:59:00')) '2026-12-09-h00' 'a slow main clippy saves the current 6-hour epoch'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests' -TimingsText $freshTests -UtcNow $now) 'base' 'a fast main test build keeps base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'feature/x' -Slice 'ci-tests' -TimingsText $staleTests -UtcNow $now) 'base' 'a PR branch never adds an epoch'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-frontend' -TimingsText $staleTests -UtcNow $now) 'base' 'the frontend node keeps base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests' -TimingsText '' -UtcNow $now) 'base' 'missing timings keep base'

Write-Host '==> Setup timing rows (Format-SetupTimingLine)'
Assert-Equal (Format-SetupTimingLine -Name 'Rust toolchain provisioning' -Seconds 12.34) ('Rust toolchain provisioning'.PadRight(32) + ' ' + '12.3'.PadLeft(8)) 'setup timing row is padded and rounded'
Assert-Equal (Format-SetupTimingLine -Name 'Node and pnpm provisioning' -Seconds 0) ('Node and pnpm provisioning'.PadRight(32) + ' ' + '0.0'.PadLeft(8)) 'zero seconds print as 0.0'

Write-Host '==> Stale incremental sessions (Select-StaleIncrementalSessions)'
$oldSession = 's-hox3up0vg8-1e45g0u-9425121q4ke58caetptykwv0v'
$newSession = 's-hoxbmc2rys-0d03kd6-9425121q4ke58caetptykwv0v'
Assert-Equal (@(Select-StaleIncrementalSessions -Names @($newSession, 's-hoxbmc2rys-0d03kd6.lock', $oldSession, 's-hox3up0vg8-1e45g0u.lock')) -join ',') "$oldSession,s-hox3up0vg8-1e45g0u.lock" 'the older finalized session and its lock go; the newest stays'
Assert-Equal (@(Select-StaleIncrementalSessions -Names @($oldSession, $newSession)) -join ',') $oldSession 'the newest is chosen by start time, not by list order'
Assert-Equal (@(Select-StaleIncrementalSessions -Names @('s-zz-a-b', 's-100-a-c')) -join ',') 's-zz-a-b' 'a longer start time is newer even though it sorts first as text'
Assert-Equal @(Select-StaleIncrementalSessions -Names @($newSession, 's-hoxbmc2rys-0d03kd6.lock')).Count 0 'a single session is kept'
Assert-Equal @(Select-StaleIncrementalSessions -Names @($oldSession, 's-hoxbmc2rys-0d03kd6-working', 's-hoxbmc2rys-0d03kd6.lock')).Count 0 'a working session is neither counted nor removed'
Assert-Equal @(Select-StaleIncrementalSessions -Names @('s-hox-a-b', 'notes.txt', 's-HOX-a-c')).Count 0 'names that are not lowercase sessions are ignored'
Assert-Equal @(Select-StaleIncrementalSessions -Names @()).Count 0 'an empty crate folder removes nothing'
Assert-Equal (ConvertFrom-Base36 '100') ([decimal]1296) 'base 36 reads the most significant digit first'
Assert-Throws { ConvertFrom-Base36 'HOX' } 'base 36 rejects uppercase digits'

Write-Host '==> CircleCI toolchains: no caches, pinned Node zip hash (config and runner guards)'
$configText = Get-Content -Raw -LiteralPath (Join-Path $repoRoot '.circleci\config.yml')
$pinnedNode = (Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-pinned-node.txt')).Trim()
Assert-True ($pinnedNode -match '^24\.\d+\.\d+$') 'pinned Node file holds an exact 24.x version'
Assert-True ($configText.Contains('circleci-pinned-node.txt')) 'config reads the pinned Node version from its file'
Assert-True (-not $configText.Contains("-NodeVersion '")) 'config does not hard-code the Node pin'
Assert-True (-not $configText.Contains('pr-check-rustup')) 'config has no rustup toolchain cache key (a)'
Assert-True (-not $configText.Contains('pr-check-node')) 'config has no Node install cache key (a)'
Assert-True (-not ($configText -match '(?m)^\s*-\s*\S*(\.rustup|\.cargo[\\/]bin|node-v|nodejs|corepack)')) 'no cache path holds a Rust or Node toolchain (a)'
Assert-True ($configText -match 'pr-check-target-v\d+-') 'target cache is still configured (any key generation, so a documented prefix bump passes)'
Assert-True ($configText -match 'key: pr-check-target-v\d+-.*checksum "\.circleci-cache-week" \}\}-\{\{ checksum "\.circleci-cache-epoch" \}\}') 'target cache saves under week then epoch, so the week restore prefix finds refreshed states'
Assert-True ($configText -match '(?m)^\s*- pr-check-target-v\d+-.*checksum "\.circleci-cache-week" \}\}-\s*$') 'restore key 1 ends in a dash, so an exact older key cannot shadow a newer epoch'
Assert-True ($configText.Contains('Remove-StaleIncrementalSessions')) 'config prunes stale incremental sessions before the target cache is saved'
Assert-True ($configText.IndexOf('Remove-StaleIncrementalSessions') -lt $configText.IndexOf('name: Save Cargo target cache')) 'the prune runs before the target cache save'
Assert-True ($configText -match '(?m)^\s*CBX_GITHUB_REPO: nesszer/Win-CodexBar\s*$') 'config names the GitHub repo for the gate API reads'
Assert-True (-not (Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-pr-gates.ps1')).Contains('$env:CIRCLE_PROJECT_USERNAME')) 'gates never build a GitHub repo from the CircleCI org and project names'
Assert-True ($prRunnerText.Contains('circleci-pinned-node.sha256')) 'runner reads the pinned Node checksum file (b)'
Assert-True ($prRunnerText -match 'Assert-FileSha256 -Path \$zipPath') 'runner verifies the Node zip with Assert-FileSha256 (b)'
Assert-True (-not ($prRunnerText -match 'msiexec')) 'runner no longer calls msiexec (c)'
Assert-True (-not $prRunnerText.Contains('C:\node-v')) 'runner no longer uses the cached C:\node-v directory (c)'
$pinnedShaText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-pinned-node.sha256')
$pinnedZipSha = Get-ExpectedSha256 -ChecksumText $pinnedShaText -FileName "node-v$pinnedNode-win-x64.zip"
Assert-True ($pinnedZipSha -match '^[0-9a-f]{64}$') 'pinned .sha256 has a 64-hex entry for the pinned Node zip (d)'
Assert-True ($pinnedShaText -match ('(?m)^[0-9a-f]{64}\s+\*?' + [regex]::Escape("node-v$pinnedNode-win-x64.zip") + '\s*$')) 'pinned .sha256 names the pinned Node zip, not a bare hash (d)'
Assert-True ($prRunnerText.Contains('has no entry for $zipName')) 'runner requires a named entry for the zip (d)'
Assert-True ($prRunnerText.Contains('setup-timings-$Slice.txt')) 'runner writes setup timings per slice'

Write-Host 'CircleCI focused tests passed.'
