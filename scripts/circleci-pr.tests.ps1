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
Assert-True (-not (Test-DocsOnlyDiff -ChangedFiles @('DOCS/a.rs'))) 'paths-ignore is case-sensitive: DOCS/ is code'
Assert-True (-not (Test-DocsOnlyDiff -ChangedFiles @('x.MD'))) 'paths-ignore is case-sensitive: .MD is code'

Write-Host '==> Frontend-only diff test (Test-FrontendOnlyDiff)'
$neverSkipSample = @(
    'apps/desktop-tauri/src/types/generated/',
    'apps/desktop-tauri/src/lib/currencyCatalog.generated.ts',
    'apps/desktop-tauri/src/lib/trayScale.ts',
    'apps/desktop-tauri/src/styles/tray-panel.css'
)
Assert-True (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/App.tsx', 'apps/desktop-tauri/src/hooks/useProviders.ts', 'docs/guide.md') -NeverSkipPaths $neverSkipSample) 'frontend-only diff detected'
Assert-True (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/vitest.config.mts', 'apps/desktop-tauri/tsconfig.anti-slop.json', 'apps/desktop-tauri/eslint.config.js', 'apps/desktop-tauri/proof.html', 'apps/desktop-tauri/index.html', 'apps/desktop-tauri/pnpm-lock.yaml') -NeverSkipPaths $neverSkipSample) 'listed frontend root files skip'
Assert-True (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/scripts/proof-check.mjs', 'apps/desktop-tauri/tools/oxlint/rules/a.ts', 'apps/desktop-tauri/public/favicon.png') -NeverSkipPaths $neverSkipSample) 'frontend scripts, tools and public folders skip'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/styles/tray-panel.css') -NeverSkipPaths $neverSkipSample)) 'an include_str! target runs the checks'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/types/generated/ProviderUsage.ts') -NeverSkipPaths $neverSkipSample)) 'a generated bridge type runs the checks'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/lib/currencyCatalog.generated.ts') -NeverSkipPaths $neverSkipSample)) 'the runtime-read currency catalog runs the checks'
Assert-True (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/lib/trayScale.ts.bak') -NeverSkipPaths @('apps/desktop-tauri/src/lib/trayScale.ts')) 'an exact never-skip entry does not overmatch siblings'
Assert-True (Test-FrontendOnlyDiff -ChangedFiles @() -NeverSkipPaths $neverSkipSample) 'empty diff treated as frontend-only'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('rust/src/lib.rs', 'apps/desktop-tauri/src/App.tsx') -NeverSkipPaths $neverSkipSample)) 'mixed Rust and frontend runs the checks'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src-tauri/src/main.rs') -NeverSkipPaths $neverSkipSample)) 'src-tauri is not frontend skip-safe'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/oxlint.config.ts') -NeverSkipPaths $neverSkipSample)) 'unlisted frontend root file runs the checks'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/pnpm-workspace.yaml') -NeverSkipPaths $neverSkipSample)) 'unlisted workspace file runs the checks'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/.npmrc') -NeverSkipPaths $neverSkipSample)) 'unlisted dotfile runs the checks'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/dist/index.js') -NeverSkipPaths $neverSkipSample)) 'build output is not skip-safe'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('Apps/Desktop-Tauri/src/App.tsx') -NeverSkipPaths $neverSkipSample)) 'frontend paths are case-sensitive'
Assert-True (Test-FrontendSkipSafePath -Path 'apps/desktop-tauri/src/types/generated-other/x.ts' -NeverSkipPaths $neverSkipSample) 'a generated-sibling folder is not under the never-skip prefix'
Assert-True (-not (Test-FrontendSkipSafePath -Path 'apps/desktop-tauri/src/types/generated/ProviderUsage.ts' -NeverSkipPaths $neverSkipSample)) 'a file inside the generated dir hits the never-skip prefix'

Write-Host '==> Rust include scan (Get-RustIncludedPaths)'
$realIncludes = @(Get-RustIncludedPaths -RepoRoot $repoRoot)
foreach ($expected in @('apps/desktop-tauri/src/lib/trayScale.ts', 'apps/desktop-tauri/src/styles/tray-panel.css', 'apps/desktop-tauri/src/styles/tokens-and-forms.css', 'apps/desktop-tauri/src/surfaces/tray-card-dark.css')) {
    Assert-True ($realIncludes -contains $expected) "include scan finds $expected"
}
$realNeverSkip = @(Get-FrontendNeverSkipPaths -RepoRoot $repoRoot)
$releaseInputs = @(
    'apps/desktop-tauri/vite.config.ts', 'apps/desktop-tauri/package.json',
    'Cargo.toml', '.circleci/config.yml', '.signpath/artifact-configuration.xml',
    '.github/workflows/release.yml', '.github/workflows/signpath-test.yml',
    '.github/workflows/unsigned-release-build.yml',
    'scripts/windows-release-build.ps1', 'scripts/install-release-prerequisites.ps1',
    'scripts/publish-github-release.ps1', 'scripts/finalize-signed-release.ps1',
    'scripts/verify-windows-executables.ps1'
) + @(& git -C $repoRoot ls-files 'scripts/release-pipeline*.ps1')
Assert-Equal $LASTEXITCODE 0 'release helper input enumeration succeeds'
foreach ($path in $releaseInputs) {
    Assert-True (-not (Test-DocsOnlyDiff -ChangedFiles @($path))) "$path is not docs-only"
    Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @($path, 'docs/guide.md') -NeverSkipPaths $realNeverSkip)) "$path keeps the Windows checks active"
}
Assert-True ($realNeverSkip -contains 'apps/desktop-tauri/src/types/generated/') 'never-skip list carries the generated types dir'
Assert-True ($realNeverSkip -contains 'apps/desktop-tauri/src/lib/currencyCatalog.generated.ts') 'never-skip list carries the currency catalog'
foreach ($included in $realIncludes) {
    Assert-True ($realNeverSkip -contains $included) "never-skip list carries include target $included"
}
$incFixture = Join-Path $testRoot 'include-fixture'
New-Item -ItemType Directory -Force -Path (Join-Path $incFixture 'rust/src'), (Join-Path $incFixture 'rust/assets/sounds'), (Join-Path $incFixture 'apps/desktop-tauri/src-tauri/src'), (Join-Path $incFixture 'apps/desktop-tauri/src/lib') | Out-Null
[IO.File]::WriteAllText((Join-Path $incFixture 'rust/src/sound.rs'), 'const W: &[u8] = include_bytes!("../assets/sounds/x.wav");' + "`n")
[IO.File]::WriteAllText((Join-Path $incFixture 'apps/desktop-tauri/src-tauri/src/lib.rs'), 'const CSS: &str = include_str!("../../src/lib/fixture.css");' + "`n" + 'const ICON: &[u8] = include_bytes!("../../../../rust/icons/icon.png");' + "`n" + 'const DYN: &str = include_str!(concat!("icons/", "x.svg"));' + "`n")
$incPaths = @(Get-RustIncludedPaths -RepoRoot $incFixture)
Assert-True ($incPaths -contains 'rust/assets/sounds/x.wav') 'include scan resolves a rust-crate embed'
Assert-True ($incPaths -contains 'apps/desktop-tauri/src/lib/fixture.css') 'include scan resolves a synthetic frontend embed'
Assert-True ($incPaths -contains 'rust/icons/icon.png') 'include scan resolves a synthetic rust icon embed'
Assert-True (-not (@($incPaths) | Where-Object { $_ -match 'x\.svg' })) 'concat! includes are never resolved'
Assert-True (-not (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/lib/fixture.css') -NeverSkipPaths $incPaths)) 'a changed include_str! target runs the checks'
Assert-True (Test-FrontendOnlyDiff -ChangedFiles @('apps/desktop-tauri/src/lib/other.ts') -NeverSkipPaths $incPaths) 'a sibling frontend file still skips'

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

Write-Host '==> Proven-tree gate branch scope (Test-ProvenTreeGateApplies)'
Assert-True (Test-ProvenTreeGateApplies -Branch 'main' -PrUrl '') 'a main push without a PR URL reaches the proven-tree gate'
Assert-True (Test-ProvenTreeGateApplies -Branch 'master' -PrUrl '') 'a master push without a PR URL reaches the proven-tree gate'
Assert-True (Test-ProvenTreeGateApplies -Branch 'gh-readonly-queue/main/pr-1-abc' -PrUrl '') 'a merge-queue push reaches the proven-tree gate'
Assert-True (-not (Test-ProvenTreeGateApplies -Branch 'feature/x' -PrUrl '')) 'a feature branch never reaches the proven-tree gate'
Assert-True (-not (Test-ProvenTreeGateApplies -Branch 'main' -PrUrl 'https://github.com/o/r/pull/1')) 'a PR build on main never reaches the proven-tree gate'
Assert-True (-not (Test-ProvenTreeGateApplies -Branch 'gh-readonly-queue/main/pr-1-abc' -PrUrl 'https://github.com/o/r/pull/1')) 'a PR-associated queue build never reaches the proven-tree gate'
Assert-True (-not (Test-ProvenTreeGateApplies -Branch '' -PrUrl '')) 'an empty branch never reaches the proven-tree gate'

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
Assert-Equal (Get-CiSliceForNode -NodeIndex '1' -NodeTotal '3') 'ci-tests-a' 'node 1 of 3 runs ci-tests-a'
Assert-Equal (Get-CiSliceForNode -NodeIndex '2' -NodeTotal '3') 'ci-tests-b' 'node 2 of 3 runs ci-tests-b'
Assert-Throws { Get-CiSliceForNode -NodeIndex '3' -NodeTotal '3' } 'node 3 of 3 throws'
Assert-Throws { Get-CiSliceForNode -NodeIndex '0' -NodeTotal '2' } 'a 2-node split throws instead of dropping a slice'
Assert-Throws { Get-CiSliceForNode -NodeIndex '0' -NodeTotal '4' } 'a 4-node split throws'
Assert-Throws { Get-CiSliceForNode -NodeIndex 'x' -NodeTotal '3' } 'non-numeric node index of a split run throws'
$configText = Get-Content -Raw -LiteralPath (Join-Path (Split-Path -Parent $scriptRoot) '.circleci\config.yml')
Assert-True ($configText -match '(?m)^\s*parallelism:\s*3\s*$') 'config.yml runs the three nodes Get-CiSliceForNode maps'
$frontendWorkflowText = Get-Content -Raw -LiteralPath (Join-Path (Split-Path -Parent $scriptRoot) '.github\workflows\frontend-check.yml')
Assert-True ($frontendWorkflowText -match 'local-check\.ps1 -Slice ci-frontend') 'the GitHub frontend-check workflow runs the ci-frontend slice CircleCI no longer runs'
Assert-True ($frontendWorkflowText -match 'FRONTEND_TEST_SHARD: \$\{\{ matrix\.shard \}\}/2') 'the frontend-check workflow passes each matrix shard to local-check'
Assert-True ($frontendWorkflowText -match '(?m)^    name: Frontend check\s*$') 'a job named Frontend check still reports the required status'
$localCheckShardText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'local-check.ps1')
Assert-True ($localCheckShardText -match [regex]::Escape('$testArgs += "--shard=$testShard"')) 'local-check passes FRONTEND_TEST_SHARD to Vitest'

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

Assert-True (-not (Get-ProvenTreeDecision -HeadTree $treeA -Parents @([pscustomobject]@{ Sha = 'p6'; Tree = $treeA; PrCheckState = 'unproven' })).Skip) 'a green parent whose job never ran the slices runs'
$urlA = 'https://app.circleci.com/workflow/7a6f391b-68df-4f5c-b1c1-fd125ea9d93c/job/51f4621a-96e9-4f3c-9173-4404436d9b70'
$urlB = 'https://app.circleci.com/workflow/5597cbd9-353c-468a-820b-1e84ab91643a/job/ebe5ecc6-3d49-4460-a697-eda4b1639807'
Assert-Equal (@(Get-PrCheckJobUrls -Statuses @((New-Status 'success' $urlA), (New-Status 'pending' $urlA), (New-Status 'success' $urlB), (New-Status 'success' 'x' 'other'))) -join ',') "$urlA,$urlB" 'job URLs are distinct, newest first, pr-check only'
Assert-Equal @(Get-PrCheckJobUrls -Statuses @()).Count 0 'no statuses yields no job URLs'

Write-Host '==> pr-check job evidence (Get-CircleJobRefFromStatusUrl, Test-PrCheckJobRanAllSlices)'
$ref = Get-CircleJobRefFromStatusUrl -Url $urlA
Assert-Equal $ref.WorkflowId '7a6f391b-68df-4f5c-b1c1-fd125ea9d93c' 'workflow id from a status URL'
Assert-Equal $ref.JobId '51f4621a-96e9-4f3c-9173-4404436d9b70' 'job id from a status URL'
foreach ($badUrl in @('', 'https://circleci.com/gh/x/y/12', "$urlA/extra", $urlA.ToUpperInvariant(), $urlA.Replace('app.circleci.com', 'app.circleci.com.evil.example'))) {
    Assert-True ($null -eq (Get-CircleJobRefFromStatusUrl -Url $badUrl)) "no job ref from '$badUrl'"
}
# Fixtures keep only the fields the check reads (live jobs 2489 and 2442 have
# this shape; their author and committer fields are left out).
$jobSha = 'a1b2c3d4e5f60718293a4b5c6d7e8f9012345678'
$jobId = '51f4621a-96e9-4f3c-9173-4404436d9b70'
$workflowId = '7a6f391b-68df-4f5c-b1c1-fd125ea9d93c'
function New-JobStep([string]$Name, [object[]]$Statuses) {
    $i = 0
    [pscustomobject]@{ name = $Name; actions = @($Statuses | ForEach-Object { [pscustomobject]@{ index = $i; status = $_ }; $i++ }) }
}
function New-CiJob {
    param([int]$Parallel = 4, [object[]]$Steps, [string]$Status = 'success', [string]$Sha = $jobSha, [string]$JobName = 'pr-check')
    [pscustomobject]@{
        vcs_revision = $Sha; status = $Status; parallel = $Parallel
        workflows = [pscustomobject]@{ job_id = $jobId; job_name = $JobName; workflow_id = $workflowId }
        steps = $Steps
    }
}
$gateStep = New-JobStep 'Budget, trigger, and docs-only gates; stamp the target cache week' @('success', 'success', 'success', 'success')
$sliceStep = New-JobStep $PrCheckSliceStepName @('success', 'success', 'success', 'success')
$ran = New-CiJob -Steps @($gateStep, $sliceStep)
Assert-True (Test-PrCheckJobRanAllSlices -Job $ran -Sha $jobSha -JobId $jobId -WorkflowId $workflowId) 'a job whose slice step succeeded on every node is evidence'
Assert-True (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Parallel 3 -Steps @((New-JobStep $PrCheckSliceStepName @('success', 'success', 'success')))) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId) 'node count comes from the job (older 3-node jobs count)'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @($gateStep)) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a job that halted at a gate (budget-off, docs-only, proven tree) is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @($gateStep, (New-JobStep $PrCheckSliceStepName @('success', 'failed', 'success', 'success')))) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a failed node is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @($gateStep, (New-JobStep $PrCheckSliceStepName @('success', 'success', 'success')))) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a node that never reached the slice step is not evidence'
$dupStep = [pscustomobject]@{ name = $PrCheckSliceStepName; actions = @(0, 0, 1, 2 | ForEach-Object { [pscustomobject]@{ index = $_; status = 'success' } }) }
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @($dupStep)) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'four actions that miss node 3 are not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @($gateStep, $sliceStep, $sliceStep)) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a repeated slice step is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @($gateStep, (New-JobStep "Provision pinned toolchain and run this node's local-check slice" @('success', 'success', 'success', 'success')))) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'only the exact slice step name counts'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Status 'failed' -Steps @($gateStep, $sliceStep)) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a failed job is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -JobName 'other' -Steps @($gateStep, $sliceStep)) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'another job name is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job $ran -Sha ('0' * 40) -JobId $jobId -WorkflowId $workflowId)) 'a job for another commit is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job $ran -Sha $jobSha -JobId '00000000-0000-0000-0000-000000000000' -WorkflowId $workflowId)) 'a job other than the one in the status is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Parallel 0 -Steps @()) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a job with no nodes is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job $null -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'no job is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job ([pscustomobject]@{ vcs_revision = $jobSha; status = 'success' }) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a job record missing fields is not evidence'
Assert-True (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Status 'fixed' -Steps @($gateStep, $sliceStep)) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId) "a 'fixed' job (green after a red build) is evidence"
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job $ran -Sha $jobSha -JobId $jobId -WorkflowId '00000000-0000-0000-0000-000000000000')) 'a job from another workflow is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Parallel 0 -Steps @((New-JobStep $PrCheckSliceStepName @()))) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'a zero-node job with an empty slice step is not evidence'
Assert-True (-not (Test-PrCheckJobRanAllSlices -Job (New-CiJob -Steps @((New-JobStep $PrCheckSliceStepName @('success', 'success', 'success', 'success', 'failed')))) -Sha $jobSha -JobId $jobId -WorkflowId $workflowId)) 'an extra failed action on the slice step is not evidence'
Assert-True ($null -eq (Get-CircleJobRefFromStatusUrl -Url "$urlA`n")) 'no job ref from a URL with a trailing newline'

Write-Host '==> Proven-tree evidence state (Get-PrCheckEvidenceState, Test-PrCheckJobEvidence)'
$project = 'circleci/NEXu54nDSfmgyJzxZ94jPH/D9XGye15Fdwi1TbFiykFTY'
$urlHalted = 'https://app.circleci.com/workflow/11111111-1111-4111-8111-111111111111/job/22222222-2222-4222-8222-222222222222'
$urlBroken = 'https://app.circleci.com/workflow/33333333-3333-4333-8333-333333333333/job/44444444-4444-4444-8444-444444444444'
$haltedJob = New-CiJob -Steps @($gateStep)
$haltedJob.workflows = [pscustomobject]@{ job_id = '22222222-2222-4222-8222-222222222222'; job_name = 'pr-check'; workflow_id = '11111111-1111-4111-8111-111111111111' }
function New-FakeCircle([hashtable]$Responses) {
    $script:fakeCircleCalls = 0
    return { param($Uri) $script:fakeCircleCalls++; if (-not $Responses.ContainsKey($Uri)) { throw "404 $Uri" }; $Responses[$Uri] }.GetNewClosure()
}
function New-V2Jobs([string]$Id, [object]$Number, [string]$Slug = $project) { [pscustomobject]@{ items = @([pscustomobject]@{ id = $Id; name = 'pr-check'; project_slug = $Slug; job_number = $Number }) } }
$circle = @{
    'https://circleci.com/api/v2/workflow/7a6f391b-68df-4f5c-b1c1-fd125ea9d93c/job' = (New-V2Jobs $jobId 2489)
    "https://circleci.com/api/v1.1/project/$project/2489" = $ran
    'https://circleci.com/api/v2/workflow/11111111-1111-4111-8111-111111111111/job' = (New-V2Jobs '22222222-2222-4222-8222-222222222222' 2442)
    "https://circleci.com/api/v1.1/project/$project/2442" = $haltedJob
}
# A proven-tree-skipped main push: nodes 0, 1 and 3 ran the slice step for a
# cache-age check while node 2 (ci-frontend) halted in the gate, so the slice
# step has actions for nodes 0, 1 and 3 only.
$urlRefreshCheck = 'https://app.circleci.com/workflow/55555555-5555-4555-8555-555555555555/job/66666666-6666-4666-8666-666666666666'
$refreshCheckSliceStep = [pscustomobject]@{
    name = $PrCheckSliceStepName
    actions = @(
        [pscustomobject]@{ index = 0; status = 'success' },
        [pscustomobject]@{ index = 1; status = 'success' },
        [pscustomobject]@{ index = 3; status = 'success' }
    )
}
$refreshCheckJob = New-CiJob -Steps @($gateStep, $refreshCheckSliceStep)
$refreshCheckJob.workflows = [pscustomobject]@{ job_id = '66666666-6666-4666-8666-666666666666'; job_name = 'pr-check'; workflow_id = '55555555-5555-4555-8555-555555555555' }
$circle['https://circleci.com/api/v2/workflow/55555555-5555-4555-8555-555555555555/job'] = (New-V2Jobs '66666666-6666-4666-8666-666666666666' 2490)
$circle["https://circleci.com/api/v1.1/project/$project/2490"] = $refreshCheckJob
$fetch = New-FakeCircle $circle
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlA)) -Sha $jobSha -Project $project -Fetch $fetch) 'success' 'a green job that ran every slice proves the parent'
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlHalted)) -Sha $jobSha -Project $project -Fetch $fetch) 'unproven' 'a parent green only from a gate halt is unproven'
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlRefreshCheck)) -Sha $jobSha -Project $project -Fetch $fetch) 'unproven' 'a refresh-check job that skipped node 2 never proves the parent'
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' ''), (New-Status 'success' $urlBroken), (New-Status 'success' $urlHalted), (New-Status 'success' $urlA)) -Sha $jobSha -Project $project -Fetch $fetch) 'success' 'an empty URL, a failed read and a halted job before the proving job do not stop the search'
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlA)) -Sha ('0' * 40) -Project $project -Fetch $fetch) 'unproven' 'a job for another commit leaves the parent unproven'
$fetch = New-FakeCircle $circle
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlA), (New-Status 'pending' $urlHalted)) -Sha $jobSha -Project $project -Fetch $fetch) 'pending' 'a pending job blocks before any CircleCI read'
Assert-Equal $script:fakeCircleCalls 0 'no CircleCI read while a pr-check job is not green'
$otherSlug = $circle.Clone(); $otherSlug['https://circleci.com/api/v2/workflow/7a6f391b-68df-4f5c-b1c1-fd125ea9d93c/job'] = (New-V2Jobs $jobId 2489 'circleci/other/project')
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlA)) -Sha $jobSha -Project $project -Fetch (New-FakeCircle $otherSlug)) 'unproven' 'a job in another CircleCI project is not evidence'
$noNumber = $circle.Clone(); $noNumber['https://circleci.com/api/v2/workflow/7a6f391b-68df-4f5c-b1c1-fd125ea9d93c/job'] = (New-V2Jobs $jobId $null)
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlA)) -Sha $jobSha -Project $project -Fetch (New-FakeCircle $noNumber)) 'unproven' 'a v2 job without a job number is not evidence'
Assert-Equal (Get-PrCheckEvidenceState -Statuses @((New-Status 'success' $urlA)) -Sha $jobSha -Project $project -Fetch (New-FakeCircle @{})) 'unproven' 'CircleCI reads that all fail leave the parent unproven'
$configText = Get-Content -Raw -LiteralPath (Join-Path $repoRoot '.circleci\config.yml')
Assert-True ($configText.Contains("name: $PrCheckSliceStepName")) 'config.yml still names the slice step the proven-tree gate looks for'
Assert-True ($configText -match '(?m)^\s+CBX_CIRCLECI_PROJECT: circleci/NEXu54nDSfmgyJzxZ94jPH/D9XGye15Fdwi1TbFiykFTY\s*$') 'config.yml pins the CircleCI project for the evidence reads'
Assert-True ($configText.Contains('target\.circleci-cache-stamp') -and $configText.Contains('.circleci-refresh-check')) 'config.yml writes the target cache stamp and honors the refresh-check marker'
Assert-True ((Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-pr-gates.ps1')).Contains('.circleci-refresh-check')) 'the gates write the refresh-check marker the slice step reads'

Write-Host '==> GitHub remote parsing (Get-GitHubRepoFromRemote)'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'https://github.com/nesszer/Win-CodexBar.git') 'nesszer/Win-CodexBar' 'https remote with .git'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'https://x-access-token@github.com/nesszer/Win-CodexBar') 'nesszer/Win-CodexBar' 'https remote with a user in the URL'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'git@github.com:nesszer/Win-CodexBar.git') 'nesszer/Win-CodexBar' 'scp-style ssh remote'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'ssh://git@github.com/nesszer/Win-CodexBar.git') 'nesszer/Win-CodexBar' 'ssh URL remote'
Assert-Equal (Get-GitHubRepoFromRemote -Url 'https://gitlab.com/a/b.git') '' 'non-GitHub remote yields empty'

Write-Host '==> Docs-only gate diff (circleci-pr-gates.ps1)'
# Behaviour: run the real gate on a rename of lib.rs to lib.md. The probe
# commits come from a scratch index inside the git dir (overwritten on each
# run), so the working tree and the real index are never touched.
$gitId = @('-c', 'user.name=gate-probe', '-c', 'user.email=gate-probe@example.invalid')
$probeBlob = (& git -C $repoRoot rev-parse 'HEAD:Cargo.toml')
$savedIndex = $env:GIT_INDEX_FILE
$env:GIT_INDEX_FILE = Join-Path (& git -C $repoRoot rev-parse --absolute-git-dir) 'gate-probe-index'
try {
    & git -C $repoRoot read-tree --empty
    & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,lib.rs"
    $probeTreeRs = (& git -C $repoRoot write-tree)
    & git -C $repoRoot read-tree --empty
    & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,lib.md"
    $probeTreeMd = (& git -C $repoRoot write-tree)
} finally {
    $env:GIT_INDEX_FILE = $savedIndex
}
$probeBase = (& git -C $repoRoot @gitId commit-tree $probeTreeRs -m 'gate probe base')
$probeHead = (& git -C $repoRoot @gitId commit-tree $probeTreeMd -p $probeBase -m 'gate probe rename')
Assert-Equal (@(& git -C $repoRoot diff --name-only -M "$probeBase..$probeHead") -join ',') 'lib.md' 'probe: a rename-detecting diff the rename and lists only lib.md'
$gateOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'test/gate-probe' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/1' -PrBaseSha $probeBase -Sha $probeHead -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($gateOutput -match '2 changed file\(s\), at least one outside paths-ignore') "renaming lib.rs to lib.md runs the checks (gate said: $($gateOutput.Trim()))"

# A merge commit whose tree matches neither parent: the proven-tree gate can
# evaluate it end to end with no API read, because no parent tree matches and
# no status lookup runs. Queue pushes carry no PR URL, like main pushes.
$savedIndex = $env:GIT_INDEX_FILE
$env:GIT_INDEX_FILE = Join-Path (& git -C $repoRoot rev-parse --absolute-git-dir) 'gate-probe-index'
try {
    & git -C $repoRoot read-tree --empty
    & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,lib.rs"
    & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,lib.md"
    $probeTreeBoth = (& git -C $repoRoot write-tree)
} finally {
    $env:GIT_INDEX_FILE = $savedIndex
}
$probeMerge = (& git -C $repoRoot @gitId commit-tree $probeTreeBoth -p $probeBase -p $probeHead -m 'gate probe merge')
$queueOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'gh-readonly-queue/main/pr-1-abc' -PrUrl '' -Sha $probeMerge -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($queueOutput -match 'No parent has tree') "merge-queue push reaches the proven-tree gate (gate said: $($queueOutput.Trim()))"
Assert-True ($queueOutput -match 'frontend-only skips never apply') 'merge-queue push with an unproven tree runs the full checks'
$mainOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'main' -PrUrl '' -Sha $probeMerge -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($mainOutput -match 'No parent has tree' -and $mainOutput -match 'frontend-only skips never apply') 'a main push with an unproven tree still runs the full checks'
$featureOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'feature/x' -PrUrl '' -Sha $probeMerge -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($featureOutput -match 'hosted pr-check skips' -and $featureOutput -notmatch 'No parent has tree') 'a feature branch still skips at the trigger gate and never reaches the proven-tree gate'

# Frontend-only gate: a PR diff of only frontend files halts with the skip
# reason; a never-skip path runs the checks; main and merge-queue pushes
# never take the skip. Same scratch-index probe commits.
$savedIndex = $env:GIT_INDEX_FILE
$env:GIT_INDEX_FILE = Join-Path (& git -C $repoRoot rev-parse --absolute-git-dir) 'gate-probe-index'
try {
    & git -C $repoRoot read-tree --empty
    $probeTreeEmpty = (& git -C $repoRoot write-tree)
    & git -C $repoRoot read-tree --empty
    & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,apps/desktop-tauri/src/App.tsx"
    $probeTreeFe = (& git -C $repoRoot write-tree)
    & git -C $repoRoot read-tree --empty
    & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,apps/desktop-tauri/src/styles/tray-panel.css"
    $probeTreeCss = (& git -C $repoRoot write-tree)
    $releaseProbeTrees = @{}
    foreach ($path in @('apps/desktop-tauri/vite.config.ts', 'apps/desktop-tauri/package.json')) {
        & git -C $repoRoot read-tree --empty
        & git -C $repoRoot update-index --add --cacheinfo "100644,$probeBlob,$path"
        $releaseProbeTrees[$path] = (& git -C $repoRoot write-tree)
    }
} finally {
    $env:GIT_INDEX_FILE = $savedIndex
}
$probeFeBase = (& git -C $repoRoot @gitId commit-tree $probeTreeEmpty -m 'gate probe fe base')
$probeFeHead = (& git -C $repoRoot @gitId commit-tree $probeTreeFe -p $probeFeBase -m 'gate probe fe head')
$probeCssHead = (& git -C $repoRoot @gitId commit-tree $probeTreeCss -p $probeFeBase -m 'gate probe css head')
$feDiff = @(& git -C $repoRoot diff --name-only --no-renames "$probeFeBase..$probeFeHead")
Assert-Equal ($feDiff -join ',') 'apps/desktop-tauri/src/App.tsx' 'probe: the frontend-only diff lists one file'
$feOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'test/frontend-probe' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/1' -PrBaseSha $probeFeBase -Sha $probeFeHead -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($feOutput -match 'frontend-only' -and $feOutput -match 'hosted pr-check skips') "a frontend-only PR diff skips the Windows gate (gate said: $($feOutput.Trim()))"
$cssOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'test/css-probe' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/1' -PrBaseSha $probeFeBase -Sha $probeCssHead -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($cssOutput -match 'never-skip: apps/desktop-tauri/src/styles/tray-panel.css' -and $cssOutput -match 'passes frontend gate') "an include_str! target runs the full checks (gate said: $($cssOutput.Trim()))"
$mainFeOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'main' -PrUrl '' -Sha $probeFeHead -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($mainFeOutput -match 'frontend-only skips never apply' -and $mainFeOutput -notmatch 'clear of the never-skip list') 'a main push with a frontend-only tree never takes the frontend skip'
$queueFeOutput = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'gh-readonly-queue/main/pr-9-abc' -PrUrl '' -Sha $probeFeHead -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
Assert-True ($queueFeOutput -match 'frontend-only skips never apply' -and $queueFeOutput -notmatch 'clear of the never-skip list') 'a merge-queue push with a frontend-only tree never takes the frontend skip'
foreach ($path in $releaseProbeTrees.Keys) {
    $head = (& git -C $repoRoot @gitId commit-tree $releaseProbeTrees[$path] -p $probeFeBase -m 'release input probe')
    $output = (& (Join-Path $scriptRoot 'circleci-pr-gates.ps1') -BudgetMode '' -Branch 'test/release-input-probe' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/1' -PrBaseSha $probeFeBase -Sha $head -PlanOnly -RepoRoot $repoRoot 6>&1 | Out-String)
    Assert-True ($output -match 'passes frontend gate' -and $output -notmatch 'hosted pr-check skips') "$path keeps the real gate active"
}

Write-Host '==> Proven-tree gate wiring (circleci-pr-gates.ps1)'
$gatesText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'circleci-pr-gates.ps1')
Assert-True ($gatesText.Contains('Test-ProvenTreeGateApplies -Branch $Branch -PrUrl $PrUrl')) 'the proven-tree gate scopes itself through Test-ProvenTreeGateApplies'
$markerWriteAt = $gatesText.IndexOf('WriteAllText($markerPath')
$mainOnlyGuardAt = $gatesText.IndexOf('if ($Branch -ceq ''main'' -and (Get-ProvenSkipSliceAction')
Assert-True ($markerWriteAt -gt $mainOnlyGuardAt -and ($markerWriteAt - $mainOnlyGuardAt) -lt 800) 'the refresh-check marker write stays inside the $Branch -ceq main refresh-check branch'
Assert-Equal ([regex]::Matches($gatesText, 'WriteAllText\(\$markerPath')).Count 1 'the refresh-check marker has a single write site'

Write-Host '==> Gate git helper (Invoke-GitFirstLine)'
$gatesAst = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $scriptRoot 'circleci-pr-gates.ps1'), [ref]$null, [ref]$null)
$gitFirstLine = $gatesAst.FindAll({ param($node) $node -is [System.Management.Automation.Language.FunctionDefinitionAst] -and $node.Name -eq 'Invoke-GitFirstLine' }, $true)[0]
. ([scriptblock]::Create($gitFirstLine.Extent.Text))
$savedPreference = $ErrorActionPreference
$ErrorActionPreference = 'Stop'
try {
    $missing = Invoke-GitFirstLine -Arguments @('-C', $repoRoot, 'rev-parse', '--verify', 'refs/heads/gate-probe-missing-ref')
} finally {
    $ErrorActionPreference = $savedPreference
}
Assert-True ($missing.ExitCode -ne 0) 'a failing git call under the Stop preference returns its exit code instead of throwing'
Assert-Equal $missing.Line '' 'a failing git call returns no line'

Write-Host '==> Local check slices (local-check.ps1 text guard)'
$localCheckText = Get-Content -Raw -LiteralPath (Join-Path $scriptRoot 'local-check.ps1')
function Assert-ReleasePipelineStep {
    param([Parameter(Mandatory)][string]$Text)
    $ast = [System.Management.Automation.Language.Parser]::ParseInput($Text, [ref]$null, [ref]$null)
    $steps = @($ast.FindAll({
        param($node)
        $node -is [System.Management.Automation.Language.CommandAst] -and
        $node.GetCommandName() -ceq 'Invoke-Step' -and
        $node.CommandElements.Count -gt 1 -and
        $node.CommandElements[1].Extent.Text -ceq '"Release pipeline helper tests"'
    }, $true))
    Assert-Equal $steps.Count 1 'exactly one release helper invocation exists'
    Assert-Equal $steps[0].Extent.Text 'Invoke-Step "Release pipeline helper tests" "powershell.exe" @("-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts\release-pipeline.tests.ps1")' 'release helper command is pinned'
    $block = $steps[0].Parent.Parent
    Assert-True ($block -is [System.Management.Automation.Language.StatementBlockAst] -and $block.Parent -is [System.Management.Automation.Language.IfStatementAst]) 'release helper is directly inside its slice guard'
    Assert-Equal $block.Parent.Clauses.Count 1 'release helper has one slice condition'
    Assert-Equal $block.Parent.Clauses[0].Item1.Extent.Text '$Slice -in @(''ci'', ''ci-rust-checks'')' 'release helper runs in ci and ci-rust-checks'
    $ifBody = $block.Parent.Clauses[0].Item2
    Assert-True ($block.Extent.StartOffset -eq $ifBody.Extent.StartOffset -and $block.Extent.EndOffset -eq $ifBody.Extent.EndOffset) 'release helper sits in the if body, not its else block'
}
Assert-ReleasePipelineStep $localCheckText
Assert-Throws { Assert-ReleasePipelineStep ($localCheckText.Replace('"Release pipeline helper tests" "powershell.exe"', '"Release pipeline helper tests" "pwsh"')) } 'wrong executable rejected'
Assert-Throws { Assert-ReleasePipelineStep ($localCheckText.Replace('scripts\release-pipeline.tests.ps1', 'scripts\missing.tests.ps1')) } 'wrong script rejected'
Assert-Throws { Assert-ReleasePipelineStep ($localCheckText.Replace('$Slice -in @(''ci'', ''ci-rust-checks'')', '$Slice -in @(''ci'')')) } 'missing Rust-check slice rejected'
$releaseStepText = 'Invoke-Step "Release pipeline helper tests" "powershell.exe" @("-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File", "scripts\release-pipeline.tests.ps1")'
$anchor = '            Invoke-Step "GitHub write-safety tests" (Resolve-GitBash) @("scripts/gh-safe.tests.sh")'
$withoutStep = $localCheckText.Replace($anchor, $anchor + "`n        } else {`n" + $releaseStepText)
$movedToElse = $withoutStep.Replace('            ' + $releaseStepText, '')
Assert-Throws { Assert-ReleasePipelineStep $movedToElse } 'release helper moved into the else block rejected'
Assert-True ($localCheckText -match '\[ValidateSet\("ci",\s*"ci-rust-checks",\s*"ci-frontend",\s*"ci-tests-a",\s*"ci-tests-b"\)\]') 'local-check -Slice accepts ci, ci-rust-checks, ci-frontend and both test slices'
Assert-True ($localCheckText -match [regex]::Escape('(@("test") + $testPackages + @("--no-run", "--timings"))')) 'local-check builds the test binaries in their own step'
Assert-True ($localCheckText -match '"clippy", "--workspace"') 'local-check runs workspace clippy'
$sliceSteps = @(
    'CircleCI helper tests', 'Release pipeline helper tests', 'Rust format check', 'GitHub write-safety tests', 'Frontend check scope tests',
    'Frontend install', 'Third-party notices freshness', 'Frontend Oxlint', 'Anti-slop tooling type check',
    'Anti-slop rule tests', 'Frontend type check / build', 'Frontend tests', 'Rust clippy (workspace)',
    'Rust test build (workspace)', 'Rust tests (workspace)'
)
foreach ($step in $sliceSteps) {
    Assert-True ($localCheckText -match [regex]::Escape('"' + $step + '"')) "local-check still runs step '$step'"
}
Assert-True ($localCheckText -match [regex]::Escape('$Slice -in @(''ci'', ''ci-rust-checks'')')) 'the ci slice still includes the ci-rust-checks steps'
Assert-True ($localCheckText -match [regex]::Escape('$Slice -in @(''ci'', ''ci-frontend'')')) 'the ci slice still includes the ci-frontend steps'
Assert-True ($localCheckText -match [regex]::Escape('$Slice -in @(''ci'', ''ci-tests-a'', ''ci-tests-b'')')) 'the ci slice still includes the test steps'
$packagesA = [regex]::Match($localCheckText, "'ci-tests-a' \{ @\(([^)]*)\) \}")
$packagesB = [regex]::Match($localCheckText, "'ci-tests-b' \{ @\(([^)]*)\) \}")
Assert-True ($packagesA.Success -and $packagesB.Success) 'local-check.ps1 names the packages of each test slice on one line'
$slicePackages = @(($packagesA.Groups[1].Value + ',' + $packagesB.Groups[1].Value) -split ',' |
    ForEach-Object { $_.Trim().Trim('"') } | Where-Object { $_ -and $_ -ne '-p' })
$workspaceMembers = @([regex]::Match((Get-Content -Raw -LiteralPath (Join-Path $repoRoot 'Cargo.toml')), 'members\s*=\s*\[([^\]]*)\]').Groups[1].Value -split ',' |
    ForEach-Object { $_.Trim().Trim('"') } | Where-Object { $_ } |
    ForEach-Object { [regex]::Match((Get-Content -Raw -LiteralPath (Join-Path $repoRoot "$_/Cargo.toml")), '(?m)^name\s*=\s*"([^"]+)"').Groups[1].Value })
Assert-True ($workspaceMembers.Count -ge 4) 'the root Cargo.toml lists the workspace members'
Assert-Equal ((@($slicePackages | Sort-Object) -join ',')) ((@($workspaceMembers | Sort-Object) -join ',')) 'the two test slices together test every workspace member exactly once'
Assert-True ($localCheckText -match [regex]::Escape('default { @("--workspace") }')) 'the ci slice tests the whole workspace'
Assert-True ($localCheckText -match [regex]::Escape('& cargo test @TestPackages export_bindings')) 'the orphan check re-exports with the slice''s own packages'
Assert-True ($localCheckText -match [regex]::Escape('Assert-GeneratedBindingsClean -TestPackages $testPackages')) 'the binding checks get the slice''s package list'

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
$freshTests = $staleTests.Replace('453.9', '60.2')
$agedTests = $staleTests.Replace('453.9', '108.4')
$staleClippy = "Rust clippy (workspace)                               169.7`r`n"
Assert-Equal (Get-StepTimingSeconds -TimingsText $staleTests -Step 'Rust test build (workspace)') 453.9 'reads one step from a timings table'
Assert-Equal (Get-StepTimingSeconds -TimingsText 'Rust test build (workspace)      1234.5' -Step 'Rust test build (workspace)') 1234.5 'reads the invariant decimals local-check writes above 1000 seconds'
Assert-True ((Get-Content -Raw -LiteralPath (Join-Path $PSScriptRoot 'local-check.ps1')) -notmatch '\bN1\b') 'local-check writes step timings without culture-dependent N1 grouping, in either -f or ToString form'
Assert-True ($null -eq (Get-StepTimingSeconds -TimingsText $staleTests -Step 'Rust clippy (workspace)')) 'a missing step reads as null'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText $staleTests -UtcNow $now -BuildNumber '2518') '2026-12-09-1345-j2518' 'a slow main test build saves a unique epoch'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-rust-checks' -TimingsText $staleClippy -UtcNow ([datetime]'2026-12-09T05:59:00') -BuildNumber '2518') '2026-12-09-0559-j2518' 'a slow main clippy saves a unique epoch'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-b' -TimingsText $staleTests -UtcNow $now -BuildNumber '2518') '2026-12-09-1345-j2518' 'node 3 refreshes its own test build cache too'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText $freshTests -UtcNow $now -BuildNumber '2518') 'base' 'a fast main test build keeps base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText $agedTests -UtcNow $now -BuildNumber '2518') '2026-12-09-1345-j2518' 'a test build slowed by an aged week cache (108 s, job 2459) refreshes'
Assert-Equal (Get-TargetCacheEpoch -Branch 'feature/x' -Slice 'ci-tests-a' -TimingsText $staleTests -UtcNow $now -BuildNumber '2518') 'base' 'a PR branch never adds an epoch'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-frontend' -TimingsText $staleTests -UtcNow $now -BuildNumber '2518') 'base' 'the frontend node keeps base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText '' -UtcNow $now -BuildNumber '2518') 'base' 'missing timings keep base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText $freshTests -UtcNow $now -RefreshCheck -BuildNumber '2518') '2026-12-09-1345-j2518' 'a proven-tree-skipped main run saves a unique epoch even with fresh timings'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText '' -UtcNow $now -RefreshCheck -BuildNumber '2518') '2026-12-09-1345-j2518' 'a refresh check needs no timings at all'
Assert-Equal (Get-TargetCacheEpoch -Branch 'feature/x' -Slice 'ci-tests-a' -TimingsText $staleTests -UtcNow $now -RefreshCheck -BuildNumber '2518') 'base' 'a refresh check on a non-main branch keeps base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'master' -Slice 'ci-tests-a' -TimingsText $freshTests -UtcNow $now -RefreshCheck -BuildNumber '2518') 'base' 'master gets no unique epoch: it saves in branch scope'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci' -TimingsText '' -UtcNow $now -RefreshCheck -BuildNumber '2518') 'base' 'a refresh check on a slice outside the limits keeps base'
Assert-Equal (Get-TargetCacheEpoch -Branch 'main' -Slice 'ci-tests-a' -TimingsText $staleTests -UtcNow $now) '2026-12-09-134500' 'an empty build number falls back to a seconds-precision epoch'

Write-Host '==> Target cache save decision (Get-TargetCacheSaveDecision)'
$atLimitTests = $staleTests.Replace('453.9', '90.0')
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'main' -Slice 'ci-tests-a' -TimingsText $freshTests) 'save' 'main scope saves even after a fast build'
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'branch:feature/x' -Slice 'ci-tests-a' -TimingsText $staleTests) 'save' 'a branch saves when its test build ran past the limit'
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'branch:feature/x' -Slice 'ci-tests-a' -TimingsText $freshTests) 'skip' 'a branch skips the save after a fast test build'
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'branch:feature/x' -Slice 'ci-tests-a' -TimingsText '') 'skip' 'a branch skips the save when the timing is missing'
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'branch:feature/x' -Slice 'ci-rust-checks' -TimingsText $staleClippy) 'save' 'a branch saves when clippy ran past the limit'
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'branch:feature/x' -Slice 'ci-frontend' -TimingsText $freshTests) 'save' 'a slice without a refresh limit always saves'
Assert-Equal (Get-TargetCacheSaveDecision -Scope 'branch:feature/x' -Slice 'ci-tests-a' -TimingsText $atLimitTests) 'skip' 'exactly the 90 s limit still skips'

Write-Host '==> Target cache scope (Get-TargetCacheScope)'
Assert-Equal (Get-TargetCacheScope -Branch 'main' -PrUrl '') 'main' 'a main push is main scope'
Assert-Equal (Get-TargetCacheScope -Branch 'master' -PrUrl '') 'branch:master' 'a master push stays out of main scope (master is unprotected)'
Assert-Equal (Get-TargetCacheScope -Branch 'main' -PrUrl 'https://github.com/nesszer/Win-CodexBar/pull/405') 'branch:main' 'a PR build on main is branch scope'
Assert-Equal (Get-TargetCacheScope -Branch 'Main' -PrUrl '') 'branch:Main' 'the branch compare is case-sensitive'
Assert-Equal (Get-TargetCacheScope -Branch 'feature/x' -PrUrl '') 'branch:feature/x' 'a feature branch gets its own scope'
Assert-Equal (Get-TargetCacheScope -Branch '' -PrUrl '') 'branch:' 'an empty branch still gets a branch scope'
Assert-Equal (Get-TargetCacheScope -Branch 'main' -PrUrl '   ') 'main' 'a whitespace PR URL still counts as no PR'

Write-Host '==> Target cache scope keys (config.yml)'
$configText = Get-Content -Raw -LiteralPath (Join-Path $repoRoot '.circleci\config.yml')
$nodeToken = '{{ .Environment.CIRCLE_NODE_INDEX }}'
$ownScopeToken = '{{ checksum ".circleci-cache-scope" }}'
$mainScopeToken = '{{ checksum ".circleci-cache-scope-main" }}'
$scopeSlot = $nodeToken + '-{{ checksum ".circleci-cache-scope'
# Derive the key generation from the save key, so a recovery prefix bump
# (.github/CI.md) only has to change config.yml.
$saveMatch = [regex]::Match($configText, '(?m)^\s*key:\s*(pr-check-target-(v\d+)-[^\r\n]+)')
Assert-True $saveMatch.Success 'config.yml saves the target cache under a versioned key'
$saveKey = $saveMatch.Groups[1].Value.Trim()
$targetGen = $saveMatch.Groups[2].Value
Assert-True ($saveKey.StartsWith("pr-check-target-$targetGen-$scopeSlot")) 'the save key puts a scope checksum right after the node index'
Assert-True ($saveKey.Contains($ownScopeToken)) 'the save key uses the own-scope checksum'
Assert-True ($saveKey.Contains('checksum ".circleci-cache-week"') -and $saveKey.Contains('checksum ".circleci-cache-epoch"')) 'the save key keeps week then epoch'
$restoreKeys = @([regex]::Matches($configText, '(?m)^\s*-\s*(pr-check-target-v\d+-[^\r\n]+)') | ForEach-Object { $_.Groups[1].Value.Trim() })
Assert-Equal $restoreKeys.Count 5 'exactly five pr-check-target restore keys'
foreach ($key in $restoreKeys) {
    Assert-True ($key.StartsWith("pr-check-target-$targetGen-")) "every pr-check-target restore key is ${targetGen}: $key"
}
$scopeKeys = @($restoreKeys | Where-Object { $_.StartsWith("pr-check-target-$targetGen-") })
Assert-Equal $scopeKeys.Count 5 "five $targetGen restore keys"
foreach ($key in $scopeKeys) {
    Assert-True ($key.StartsWith("pr-check-target-$targetGen-$scopeSlot")) "a $targetGen restore key keeps a scope checksum right after the node index: $key"
}
Assert-True ($scopeKeys[0].Contains($ownScopeToken)) 'restore key a uses the own-scope checksum'
Assert-True (-not $scopeKeys[0].Contains('.circleci-cache-scope-main')) 'restore key a does not use the main scope'
Assert-True ($scopeKeys[0].EndsWith('{{ checksum ".circleci-cache-week" }}-')) 'restore key a is this week under the own scope'
foreach ($key in @($scopeKeys[1..4])) {
    Assert-True ($key.Contains($mainScopeToken)) 'restore keys b-e use the main-scope checksum'
}
$manifestsThenBuildrs = '{{ checksum "apps/desktop-tauri/src-tauri/Cargo.toml" }}-{{ checksum ".circleci-cache-buildrs" }}-'
Assert-True ($saveKey.Contains($manifestsThenBuildrs)) 'the save key checksums the build scripts right after the manifests'
foreach ($key in @($scopeKeys[0..2])) {
    Assert-True ($key.Contains($manifestsThenBuildrs)) "a $targetGen restore key checksums the build scripts right after the manifests: $key"
}
foreach ($key in @($scopeKeys[3..4])) {
    Assert-True (-not $key.Contains('.circleci-cache-buildrs')) "restore keys 4-5 leave the build scripts out so dependencies stay warm: $key"
}
for ($i = 0; $i -lt $scopeKeys.Count; $i++) { Assert-Equal $restoreKeys[$i] $scopeKeys[$i] 'the restore keys keep their config order' }
Assert-True ($configText.Contains('Get-TargetCacheScope -Branch')) 'the gate step computes the target cache scope'
Assert-True ($configText.Contains("'.circleci-cache-scope'")) 'the gate step writes .circleci-cache-scope'
Assert-True ($configText.Contains("'.circleci-cache-scope-main'")) 'the gate step writes .circleci-cache-scope-main'
Assert-True ($configText.Contains("'.circleci-cache-buildrs'")) 'the gate step writes .circleci-cache-buildrs'
Assert-True ($configText.Contains('Get-BuildScriptStampFromRepo -Root')) 'the gate step computes the build script stamp'
$gitignoreLines = Get-Content -LiteralPath (Join-Path $repoRoot '.gitignore')
Assert-True ($gitignoreLines -contains '.circleci-cache-scope') '.gitignore lists .circleci-cache-scope'
Assert-True ($gitignoreLines -contains '.circleci-cache-scope-main') '.gitignore lists .circleci-cache-scope-main'
Assert-True ($gitignoreLines -contains '.circleci-cache-buildrs') '.gitignore lists .circleci-cache-buildrs'
Assert-True ($gitignoreLines -contains '.circleci-target-save') '.gitignore lists .circleci-target-save'
$storeArtifactsIndex = $configText.IndexOf('store_artifacts:')
$skipStepIndex = $configText.IndexOf('name: Skip the target cache save after a fast branch build')
$targetSaveIndex = $configText.IndexOf('name: Save Cargo target cache')
Assert-True ($storeArtifactsIndex -ge 0 -and $skipStepIndex -gt $storeArtifactsIndex -and $skipStepIndex -lt $targetSaveIndex) 'the fast-build skip step runs after store_artifacts and before the target cache save'
$skipStepText = $configText.Substring($skipStepIndex, $targetSaveIndex - $skipStepIndex)
Assert-True ($skipStepText.Contains('circleci-agent step halt')) 'the skip step halts the job before the target cache save'
Assert-True ($configText.Contains("WriteAllText((Join-Path `$root '.circleci-target-save'")) 'the provision step writes .circleci-target-save'

Write-Host '==> Build script stamp (Get-BuildScriptStamp)'
$plainManifests = @{
    'Cargo.toml' = "[package]`nname = `"root`"`n"
    'rust/Cargo.toml' = "[package]`nname = `"codexbar`"`n"
    'apps/x/Cargo.toml' = "[package]`nname = `"x`"`n"
}
$trackedBuildRs = @('Cargo.toml', 'rust/Cargo.toml', 'rust/build.rs', 'apps/x/Cargo.toml', 'apps/x/build.rs', 'apps/x/src/build.rs')
$stampBuildRs = Get-BuildScriptStamp -TrackedFiles $trackedBuildRs -ManifestText $plainManifests
Assert-Equal $stampBuildRs "apps/x/build.rs`nrust/build.rs`n" 'a build.rs next to a tracked Cargo.toml is listed, sorted'
$stampNoRustRs = Get-BuildScriptStamp -TrackedFiles @($trackedBuildRs | Where-Object { $_ -cne 'rust/build.rs' }) -ManifestText $plainManifests
Assert-True ($stampNoRustRs -cne $stampBuildRs -and $stampNoRustRs.Contains('apps/x/build.rs') -and -not $stampNoRustRs.Contains('rust/build.rs')) 'losing rust/build.rs changes the stamp (#1255)'
$stampBuildFalse = Get-BuildScriptStamp -TrackedFiles @('vendor/t/Cargo.toml', 'vendor/t/build.rs') -ManifestText @{ 'vendor/t/Cargo.toml' = "[package]`nname = `"t`"`nbuild = false`n" }
Assert-Equal $stampBuildFalse "vendor/t/Cargo.toml: build = false`n" 'an explicit build = line wins over a sibling build.rs'
$stampBuildPath = Get-BuildScriptStamp -TrackedFiles @('vendor/t/Cargo.toml', 'vendor/t/build.rs') -ManifestText @{ 'vendor/t/Cargo.toml' = "[package]`nname = `"t`"`nbuild = `"gen/b.rs`"`n" }
Assert-Equal $stampBuildPath "vendor/t/Cargo.toml: build = `"gen/b.rs`"`n" 'a build = path is listed as written'
$stampNone = Get-BuildScriptStamp -TrackedFiles @('Cargo.toml', 'apps/x/src/build.rs') -ManifestText $plainManifests
Assert-Equal $stampNone "none`n" 'no manifest build script reads as none'
$stampMetadata = Get-BuildScriptStamp -TrackedFiles @('vendor/t/Cargo.toml', 'vendor/t/build.rs') -ManifestText @{ 'vendor/t/Cargo.toml' = "[package]`nname = `"t`"`n`n[package.metadata.x]`nbuild = `"foo`"`n" }
Assert-Equal $stampMetadata "vendor/t/build.rs`n" 'a build key under [package.metadata] is not a build declaration'
$stampCrlf = Get-BuildScriptStamp -TrackedFiles @('vendor/t/Cargo.toml', 'vendor/t/build.rs') -ManifestText @{ 'vendor/t/Cargo.toml' = "[lib]`r`nname = `"t`"`r`n[package]`r`nname = `"t`"`r`nbuild = false`r`n[dependencies]`r`n" }
Assert-Equal $stampCrlf "vendor/t/Cargo.toml: build = false`n" 'a CRLF [package] table after another table still yields its build key'
$stampCommentB = Get-BuildScriptStamp -TrackedFiles @('vendor/t/Cargo.toml') -ManifestText @{ 'vendor/t/Cargo.toml' = "[ package ] # the crate`nname = `"t`"`nbuild = `"gen/b.rs`"`n" }
$stampCommentC = Get-BuildScriptStamp -TrackedFiles @('vendor/t/Cargo.toml') -ManifestText @{ 'vendor/t/Cargo.toml' = "[ package ] # the crate`nname = `"t`"`nbuild = `"gen/c.rs`"`n" }
Assert-Equal $stampCommentB "vendor/t/Cargo.toml: build = `"gen/b.rs`"`n" 'a [package] header with spaces and a trailing comment still yields its build key'
Assert-True ($stampCommentB -cne $stampCommentC) 'changing the build path under a commented header changes the stamp'
foreach ($stamp in @($stampBuildRs, $stampNoRustRs, $stampBuildFalse, $stampBuildPath, $stampNone, $stampMetadata, $stampCrlf, $stampCommentB)) {
    Assert-True (-not $stamp.Contains("`r")) 'the stamp never contains a CR'
}
$repoStamp = Get-BuildScriptStampFromRepo -Root $repoRoot
Assert-True ($repoStamp.Contains('apps/desktop-tauri/src-tauri/build.rs')) 'the real checkout lists the Tauri build script'
Assert-True ($repoStamp.Contains('apps/desktop-gpui/vendor/gpui_platform_windows/Cargo.toml: build = false')) 'the real checkout lists the vendored build = false manifest'
Assert-True (-not $repoStamp.Contains('usage_spend')) 'a build.rs source module is not a build script'

Write-Host '==> Target cache stamp freshness (Test-TargetCacheStampFresh)'
$stampNow = [datetime]'2026-12-10T13:45:00'
Assert-True (Test-TargetCacheStampFresh -StampText '2026-12-10T12:59:59.0000000Z' -UtcNow $stampNow) 'a stamp earlier in the same 6-hour block is fresh'
Assert-True (Test-TargetCacheStampFresh -StampText '2026-12-10T17:59:00+00:00' -UtcNow $stampNow) 'a stamp later in the same block still counts as fresh'
Assert-True (Test-TargetCacheStampFresh -StampText "2026-12-10T13:45:00.1234567+00:00`n" -UtcNow $stampNow) 'a round-trip stamp with offset and trailing newline parses'
Assert-True (-not (Test-TargetCacheStampFresh -StampText '2026-12-10T11:59:59Z' -UtcNow $stampNow)) 'a stamp in the previous 6-hour block is stale'
Assert-True (-not (Test-TargetCacheStampFresh -StampText '2026-12-10T18:00:00Z' -UtcNow $stampNow)) 'a stamp in the next 6-hour block is stale'
Assert-True (-not (Test-TargetCacheStampFresh -StampText '2026-12-09T13:30:00Z' -UtcNow $stampNow)) 'the same hour on the previous day is stale'
Assert-True (-not (Test-TargetCacheStampFresh -StampText '2026-12-11T13:00:00Z' -UtcNow $stampNow)) 'a stamp dated tomorrow is stale'
Assert-True (-not (Test-TargetCacheStampFresh -StampText 'not-a-timestamp' -UtcNow $stampNow)) 'unparseable stamp text is stale'
Assert-True (-not (Test-TargetCacheStampFresh -StampText '' -UtcNow $stampNow)) 'empty stamp text is stale'
Assert-True (-not (Test-TargetCacheStampFresh -StampText '   ' -UtcNow $stampNow)) 'whitespace stamp text is stale'

Write-Host '==> Refresh-check marker (Test-RefreshCheckMarker)'
$jobId = '66666666-6666-4666-8666-666666666666'
Assert-True (Test-RefreshCheckMarker -MarkerText $jobId -JobId $jobId -Branch 'main' -PrUrl '') 'the gate marker for this main job turns the check on'
Assert-True (Test-RefreshCheckMarker -MarkerText ($jobId + "`n") -JobId $jobId -Branch 'main' -PrUrl '') 'a trailing newline is ignored'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText $jobId -JobId $jobId -Branch 'master' -PrUrl '')) 'master never checks: its base key could never take a fresh stamp'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText '' -JobId $jobId -Branch 'main' -PrUrl '')) 'an empty committed marker is ignored'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText 'other-job' -JobId $jobId -Branch 'main' -PrUrl '')) 'a marker for another job is ignored'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText '' -JobId '' -Branch 'main' -PrUrl '')) 'an empty job id never matches'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText $null -JobId $jobId -Branch 'main' -PrUrl '')) 'a missing marker is ignored'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText $jobId -JobId $jobId -Branch 'feature/x' -PrUrl '')) 'a non-main branch never checks'
Assert-True (-not (Test-RefreshCheckMarker -MarkerText $jobId -JobId $jobId -Branch 'main' -PrUrl 'https://github.com/o/r/pull/1')) 'a PR build never checks'

Write-Host '==> Proven-tree skip slice choice (Get-ProvenSkipSliceAction)'
Assert-Equal (Get-ProvenSkipSliceAction -Slice 'ci-rust-checks' -RefreshLimits $script:TargetCacheRefreshLimits) 'refresh-check' 'node 0 checks the target cache age instead of halting'
Assert-Equal (Get-ProvenSkipSliceAction -Slice 'ci-tests-a' -RefreshLimits $script:TargetCacheRefreshLimits) 'refresh-check' 'node 1 checks the target cache age instead of halting'
Assert-Equal (Get-ProvenSkipSliceAction -Slice 'ci-tests-b' -RefreshLimits $script:TargetCacheRefreshLimits) 'refresh-check' 'node 3 checks the target cache age instead of halting'
Assert-Equal (Get-ProvenSkipSliceAction -Slice 'ci-frontend' -RefreshLimits $script:TargetCacheRefreshLimits) 'halt' 'the frontend node still halts'
Assert-Equal (Get-ProvenSkipSliceAction -Slice 'ci' -RefreshLimits $script:TargetCacheRefreshLimits) 'halt' 'an unsplit run still halts'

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

Write-Host '==> Source mtime manifest'
$mtimeBase = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-mtime-tests-' + [guid]::NewGuid().ToString('N'))
$mtimeRepo = Join-Path $mtimeBase 'repo'
New-Item -ItemType Directory -Force -Path (Join-Path $mtimeRepo 'src') | Out-Null
$mtimeFileA = Join-Path $mtimeRepo 'src\a.rs'
$mtimeFileB = Join-Path $mtimeRepo 'src\b.rs'
$mtimeFileC = Join-Path $mtimeRepo 'src\c.rs'
[IO.File]::WriteAllText($mtimeFileA, 'fn a() {}')
[IO.File]::WriteAllText($mtimeFileB, 'fn b() {}')
[IO.File]::WriteAllText($mtimeFileC, 'fn c() {}')
$mtimeTicksA = [long]638700000001234567
$mtimeTicksB = [long]638700000001234568
$mtimeTicksC = [long]638700000001234569
[IO.File]::SetLastWriteTimeUtc($mtimeFileA, [datetime]::new($mtimeTicksA, [System.DateTimeKind]::Utc))
[IO.File]::SetLastWriteTimeUtc($mtimeFileB, [datetime]::new($mtimeTicksB, [System.DateTimeKind]::Utc))
[IO.File]::SetLastWriteTimeUtc($mtimeFileC, [datetime]::new($mtimeTicksC, [System.DateTimeKind]::Utc))
$mtimeManifest = Join-Path $mtimeBase 'source-manifest.txt'
$mtimePathsAB = @('src/a.rs', 'src/b.rs')

$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths $mtimePathsAB
Assert-Equal $written 2 'manifest records both source files'
$manifestText = [IO.File]::ReadAllText($mtimeManifest)
Assert-True ($manifestText.StartsWith("cbx-source-manifest v1`n")) 'manifest starts with the v1 header line'
Assert-True (-not $manifestText.Contains("`r")) 'manifest uses LF line endings only'
Assert-True (-not [IO.File]::Exists("$mtimeManifest.tmp")) 'no .tmp file is left behind'
Assert-True ($manifestText.Contains("`tsrc/a.rs`n") -and $manifestText.Contains("`tsrc/b.rs`n")) 'manifest lines carry the git-relative paths'
foreach ($f in @($mtimeFileA, $mtimeFileB)) { [IO.File]::SetLastWriteTimeUtc($f, [datetime]::UtcNow) }
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths $mtimePathsAB
Assert-True $mtimeResult.ManifestFound 'restore found the manifest'
Assert-True $mtimeResult.ManifestValid 'restore parsed the manifest'
Assert-Equal $mtimeResult.Restored 2 'round trip restores both files'
Assert-Equal $mtimeResult.Kept 0 'round trip keeps nothing'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($mtimeFileA).Ticks) $mtimeTicksA 'file a gets its exact saved ticks back'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($mtimeFileB).Ticks) $mtimeTicksB 'file b gets its exact saved ticks back'
Assert-True (-not [IO.File]::Exists($mtimeManifest)) 'a valid manifest is consumed by restore'

# A file whose bytes changed after the manifest was written keeps its fresh mtime.
[IO.File]::SetLastWriteTimeUtc($mtimeFileA, [datetime]::new($mtimeTicksA, [System.DateTimeKind]::Utc))
[IO.File]::SetLastWriteTimeUtc($mtimeFileB, [datetime]::new($mtimeTicksB, [System.DateTimeKind]::Utc))
$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths $mtimePathsAB
Assert-Equal $written 2 'second manifest records both files'
[IO.File]::WriteAllText($mtimeFileA, 'fn A() {}')
$checkoutNow = [datetime]::UtcNow
[IO.File]::SetLastWriteTimeUtc($mtimeFileA, $checkoutNow)
[IO.File]::SetLastWriteTimeUtc($mtimeFileB, $checkoutNow)
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths $mtimePathsAB
Assert-Equal $mtimeResult.Restored 1 'only the unchanged file is restored'
Assert-Equal $mtimeResult.Kept 1 'the changed file is kept'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($mtimeFileA).Ticks) $checkoutNow.Ticks 'changed content keeps the checkout mtime'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($mtimeFileB).Ticks) $mtimeTicksB 'the unchanged file still restores exactly'

# A regular file the manifest does not know (an added file) restores nothing at all.
$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs')
Assert-Equal $written 1 'manifest records only a.rs'
[IO.File]::SetLastWriteTimeUtc($mtimeFileC, [datetime]::UtcNow)
$cCheckoutTicks = [IO.File]::GetLastWriteTimeUtc($mtimeFileC).Ticks
[IO.File]::SetLastWriteTimeUtc($mtimeFileA, [datetime]::UtcNow)
$aCheckoutTicks = [IO.File]::GetLastWriteTimeUtc($mtimeFileA).Ticks
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs', 'src/c.rs')
Assert-True $mtimeResult.ManifestValid 'the added-file manifest itself parses'
Assert-True (-not $mtimeResult.FileSetMatches) 'an added file breaks the file set match'
Assert-Equal $mtimeResult.Restored 0 'an added file restores nothing'
Assert-Equal $mtimeResult.Kept 2 'every path keeps its checkout mtime'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($mtimeFileA).Ticks) $aCheckoutTicks 'an unchanged file is not restored when a file was added'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($mtimeFileC).Ticks) $cCheckoutTicks 'a path missing from the manifest keeps its checkout mtime'

# A file removed since the save restores nothing at all.
$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths $mtimePathsAB
[IO.File]::SetLastWriteTimeUtc($mtimeFileA, [datetime]::UtcNow)
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs')
Assert-True (-not $mtimeResult.FileSetMatches) 'a removed file breaks the file set match'
Assert-Equal $mtimeResult.Restored 0 'a removed file restores nothing'

# Invalid manifests restore nothing and are still consumed.
$badHash = 'a' * 64
$badCases = @(
    @{ Name = 'wrong header';        Text = "wrong header`n$badHash`t638700000001234567`tsrc/a.rs`n" },
    @{ Name = 'bad line';            Text = "cbx-source-manifest v1`nthis is not a manifest line`n" },
    @{ Name = 'duplicate path';      Text = "cbx-source-manifest v1`n$badHash`t638700000001234567`tsrc/a.rs`n$badHash`t638700000001234567`tsrc/a.rs`n" },
    @{ Name = 'ticks out of range';  Text = "cbx-source-manifest v1`n$badHash`t4000000000000000000`tsrc/a.rs`n" },
    @{ Name = 'ticks int64 overflow'; Text = "cbx-source-manifest v1`n$badHash`t9999999999999999999`tsrc/a.rs`n" }
)
foreach ($case in $badCases) {
    [IO.File]::WriteAllText($mtimeManifest, $case.Text)
    $mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs')
    Assert-True (-not $mtimeResult.ManifestValid) "$($case.Name) manifest is invalid"
    Assert-Equal $mtimeResult.Restored 0 "$($case.Name) restores nothing"
    Assert-True (-not [IO.File]::Exists($mtimeManifest)) "$($case.Name) manifest is still consumed"
}

# A manifest entry outside the checkout's own path list is never touched.
$outsideFile = Join-Path $mtimeBase 'outside.txt'
[IO.File]::WriteAllText($outsideFile, 'outside the repo')
[IO.File]::SetLastWriteTimeUtc($outsideFile, [datetime]::new($mtimeTicksA, [System.DateTimeKind]::Utc))
$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs', '../outside.txt')
Assert-Equal $written 2 'manifest records the repo file and the outside file'
$manifestText = [IO.File]::ReadAllText($mtimeManifest)
Assert-True ($manifestText.Contains("`t../outside.txt`n")) 'manifest carries the ../outside.txt entry'
[IO.File]::SetLastWriteTimeUtc($outsideFile, [datetime]::UtcNow)
$outsideCheckoutTicks = [IO.File]::GetLastWriteTimeUtc($outsideFile).Ticks
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs')
Assert-Equal $mtimeResult.Restored 0 'a manifest path outside -Paths breaks the file set match'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($outsideFile).Ticks) $outsideCheckoutTicks 'a manifest path outside -Paths is never touched'

# Manifest keys are case-sensitive: A.rs never matches a checkout path of a.rs.
$caseFile = Join-Path $mtimeRepo 'a.rs'
[IO.File]::WriteAllText($caseFile, 'case test')
[IO.File]::SetLastWriteTimeUtc($caseFile, [datetime]::new($mtimeTicksB, [System.DateTimeKind]::Utc))
$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('A.rs')
Assert-Equal $written 1 'manifest records A.rs (the same file on a case-insensitive volume)'
[IO.File]::SetLastWriteTimeUtc($caseFile, [datetime]::UtcNow)
$caseCheckoutTicks = [IO.File]::GetLastWriteTimeUtc($caseFile).Ticks
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('a.rs')
Assert-Equal $mtimeResult.Restored 0 'Ordinal keys: a.rs does not match the A.rs entry'
Assert-Equal $mtimeResult.Kept 1 'the differently-cased path is kept'
Assert-Equal ([IO.File]::GetLastWriteTimeUtc($caseFile).Ticks) $caseCheckoutTicks 'a case-mismatched path keeps its checkout mtime'

# Missing files and directories in -Paths are skipped, never errors.
$written = Write-SourceManifest -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs')
Assert-Equal $written 1 'manifest records a.rs for the missing-entry test'
$mtimeResult = Restore-SourceMtimes -RepoRoot $mtimeRepo -ManifestPath $mtimeManifest -Paths @('src/a.rs', 'src/missing.rs', 'src')
Assert-True $mtimeResult.FileSetMatches 'missing paths and directories are left out of the file set check'
Assert-Equal $mtimeResult.Restored 1 'the existing manifested file restores'
Assert-Equal $mtimeResult.Kept 2 'the missing file and the directory are kept, not errors'

# The real repo listing stays inside the five manifest pathspecs.
$repoSourcePaths = @(Get-SourceManifestPaths -RepoRoot $repoRoot)
Assert-True ($repoSourcePaths.Count -gt 0) 'git ls-files lists the workspace sources'
$outsidePrefixes = @($repoSourcePaths | Where-Object {
    $p = $_
    -not ($p.StartsWith('rust/') -or
          $p.StartsWith('apps/desktop-tauri/src-tauri/') -or
          $p.StartsWith('vendor/') -or
          $p.StartsWith('.cargo/') -or
          $p -ceq 'Cargo.toml' -or
          $p -ceq 'Cargo.lock' -or
          $p -ceq 'apps/desktop-tauri/src/styles/tray-panel.css' -or
          $p -ceq 'apps/desktop-tauri/src/styles/tokens-and-forms.css' -or
          $p -ceq 'apps/desktop-tauri/src/surfaces/tray-card-dark.css' -or
          $p -ceq 'apps/desktop-tauri/src/lib/trayScale.ts')
})
Assert-Equal $outsidePrefixes.Count 0 "every listed path stays under a manifest prefix (unexpected: $($outsidePrefixes -join ', '))"
Assert-True ($repoSourcePaths -contains 'Cargo.lock') 'the list contains Cargo.lock'
Assert-True ($repoSourcePaths -contains 'rust/Cargo.toml') 'the list contains rust/Cargo.toml'
Assert-True ($repoSourcePaths -contains 'rust/app/Cargo.toml') 'the list contains rust/app/Cargo.toml'
Assert-True ($repoSourcePaths -contains 'rust/providers/Cargo.toml') 'the list contains rust/providers/Cargo.toml'
# Every file a Rust crate embeds with include_str!/include_bytes! must be in the
# manifest list, or its crate rebuilds on every job (slower, never wrong).
$repoPathSet = [System.Collections.Generic.HashSet[string]]::new([string[]]$repoSourcePaths, [System.StringComparer]::Ordinal)
$unlistedIncludes = [System.Collections.Generic.List[string]]::new()
foreach ($rsRel in @(& git -C $repoRoot ls-files -- 'rust/*.rs' 'apps/desktop-tauri/src-tauri/*.rs')) {
    $rsFull = Join-Path $repoRoot $rsRel
    $rsText = [IO.File]::ReadAllText($rsFull)
    foreach ($inc in [regex]::Matches($rsText, 'include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)')) {
        $target = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $rsFull) $inc.Groups[1].Value))
        $rootFull = [IO.Path]::GetFullPath($repoRoot).TrimEnd('\') + '\'
        if (-not $target.StartsWith($rootFull, [StringComparison]::OrdinalIgnoreCase)) { continue }
        $targetRel = $target.Substring($rootFull.Length).Replace('\', '/')
        if (-not $repoPathSet.Contains($targetRel)) { $unlistedIncludes.Add("$rsRel -> $targetRel") }
    }
}
Assert-Equal $unlistedIncludes.Count 0 "every embedded file is in the source manifest list (unlisted: $($unlistedIncludes -join '; '))"

Write-Host '==> Source folder mtimes'
$dirBase = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-dir-mtime-tests-' + [guid]::NewGuid().ToString('N'))
$dirRepo = Join-Path $dirBase 'repo'
New-Item -ItemType Directory -Force -Path (Join-Path $dirRepo 'src\a'), (Join-Path $dirRepo 'src\b') | Out-Null
$dirFileX = Join-Path $dirRepo 'src\a\x.rs'
$dirFileY = Join-Path $dirRepo 'src\b\y.rs'
[IO.File]::WriteAllText($dirFileX, 'fn x() {}')
[IO.File]::WriteAllText($dirFileY, 'fn y() {}')
$dirTicksX = [long]638700000001234570
$dirTicksY = [long]638700000001234571
[IO.File]::SetLastWriteTimeUtc($dirFileX, [datetime]::new($dirTicksX, [System.DateTimeKind]::Utc))
[IO.File]::SetLastWriteTimeUtc($dirFileY, [datetime]::new($dirTicksY, [System.DateTimeKind]::Utc))
$dirSrc = Join-Path $dirRepo 'src'
$dirDirA = Join-Path $dirRepo 'src\a'
$dirDirB = Join-Path $dirRepo 'src\b'
$dirManifest = Join-Path $dirBase 'manifest.txt'
$dirPaths = @('src/a/x.rs', 'src/b/y.rs')

$written = Write-SourceManifest -RepoRoot $dirRepo -ManifestPath $dirManifest -Paths $dirPaths
Assert-Equal $written 2 'folder manifest records both files'
foreach ($f in @($dirFileX, $dirFileY)) { [IO.File]::SetLastWriteTimeUtc($f, [datetime]::UtcNow) }
$dirRepoMtime = [IO.Directory]::GetLastWriteTimeUtc($dirRepo)
$dirResult = Restore-SourceMtimes -RepoRoot $dirRepo -ManifestPath $dirManifest -Paths $dirPaths -FolderRoots @('src')
Assert-True $dirResult.FileSetMatches 'folder test file set matches'
Assert-Equal $dirResult.DirsRestored 3 'three ancestor folders get their mtime back'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirDirA).Ticks) $dirTicksX 'src\a gets x.rs restored ticks'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirDirB).Ticks) $dirTicksY 'src\b gets y.rs restored ticks'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirSrc).Ticks) ([Math]::Max($dirTicksX, $dirTicksY)) 'src gets the newest descendant ticks'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirRepo).Ticks) $dirRepoMtime.Ticks 'the repo root mtime is untouched'

# A file changed after the manifest was written keeps its fresh mtime, and
# every folder above it follows that fresh time instead of the saved ticks.
$written = Write-SourceManifest -RepoRoot $dirRepo -ManifestPath $dirManifest -Paths $dirPaths
Assert-Equal $written 2 'second folder manifest records both files'
[IO.File]::WriteAllText($dirFileX, 'fn X() {}')
$dirFreshTicks = [long]638700000009999999
[IO.File]::SetLastWriteTimeUtc($dirFileX, [datetime]::new($dirFreshTicks, [System.DateTimeKind]::Utc))
[IO.File]::SetLastWriteTimeUtc($dirFileY, [datetime]::new($dirFreshTicks, [System.DateTimeKind]::Utc))
$dirResult = Restore-SourceMtimes -RepoRoot $dirRepo -ManifestPath $dirManifest -Paths $dirPaths -FolderRoots @('src')
Assert-Equal $dirResult.Restored 1 'only the unchanged file restores in the changed-file case'
Assert-Equal $dirResult.DirsRestored 3 'folders still restore around the changed file'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirDirA).Ticks) $dirFreshTicks 'src\a follows the changed file'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirSrc).Ticks) $dirFreshTicks 'src follows the changed file over src\b'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($dirDirB).Ticks) $dirTicksY 'src\b keeps y.rs saved ticks'

# An added file breaks the file set match: no folder mtime is touched.
$written = Write-SourceManifest -RepoRoot $dirRepo -ManifestPath $dirManifest -Paths @('src/a/x.rs')
Assert-Equal $written 1 'mismatch manifest records only x.rs'
$dirSentinel = [datetime]::new([long]638700000005555555, [System.DateTimeKind]::Utc)
foreach ($d in @($dirSrc, $dirDirA, $dirDirB)) { [IO.Directory]::SetLastWriteTimeUtc($d, $dirSentinel) }
$dirResult = Restore-SourceMtimes -RepoRoot $dirRepo -ManifestPath $dirManifest -Paths $dirPaths -FolderRoots @('src')
Assert-True $dirResult.ManifestValid 'the mismatch manifest parses'
Assert-True (-not $dirResult.FileSetMatches) 'the extra path breaks the file set match'
Assert-Equal $dirResult.DirsRestored 0 'no folder mtime changes on a file-set mismatch'
foreach ($d in @($dirSrc, $dirDirA, $dirDirB)) {
    Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc($d).Ticks) $dirSentinel.Ticks "folder $d keeps its sentinel mtime"
}

# Folders outside -FolderRoots keep their mtime: an ancestor of a single listed
# file also holds files the manifest doesn't know about.
$rootsBase = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-dir-roots-tests-' + [guid]::NewGuid().ToString('N'))
$rootsRepo = Join-Path $rootsBase 'repo'
New-Item -ItemType Directory -Force -Path (Join-Path $rootsRepo 'rust/src'), (Join-Path $rootsRepo 'web/styles') | Out-Null
$rootsRs = Join-Path $rootsRepo 'rust/src/lib.rs'
$rootsCss = Join-Path $rootsRepo 'web/styles/panel.css'
[IO.File]::WriteAllText($rootsRs, 'fn lib() {}')
[IO.File]::WriteAllText($rootsCss, 'a {}')
$rootsTicks = [long]638700000001234570
foreach ($f in @($rootsRs, $rootsCss)) { [IO.File]::SetLastWriteTimeUtc($f, [datetime]::new($rootsTicks, [System.DateTimeKind]::Utc)) }
$rootsPaths = @('rust/src/lib.rs', 'web/styles/panel.css')
$rootsManifest = Join-Path $rootsBase 'manifest.txt'
$null = Write-SourceManifest -RepoRoot $rootsRepo -ManifestPath $rootsManifest -Paths $rootsPaths
$rootsSentinel = [datetime]::new([long]638700000005555555, [System.DateTimeKind]::Utc)
foreach ($d in @((Join-Path $rootsRepo 'web'), (Join-Path $rootsRepo 'web\styles'), (Join-Path $rootsRepo 'rust'), (Join-Path $rootsRepo 'rust\src'))) { [IO.Directory]::SetLastWriteTimeUtc($d, $rootsSentinel) }
$rootsResult = Restore-SourceMtimes -RepoRoot $rootsRepo -ManifestPath $rootsManifest -Paths $rootsPaths -FolderRoots @('rust')
Assert-Equal $rootsResult.Restored 2 'both listed files restore'
Assert-Equal $rootsResult.DirsRestored 2 'only rust and rust\src are folder-restored'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc((Join-Path $rootsRepo 'rust\src')).Ticks) $rootsTicks 'a folder inside the roots gets the restored ticks'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc((Join-Path $rootsRepo 'web\styles')).Ticks) $rootsSentinel.Ticks 'a folder outside the roots keeps its mtime'
Assert-Equal ([IO.Directory]::GetLastWriteTimeUtc((Join-Path $rootsRepo 'web')).Ticks) $rootsSentinel.Ticks 'an ancestor outside the roots keeps its mtime'

Write-Host '==> Stale workspace outputs (Remove-StaleWorkspaceOutputs)'
function New-StaleTestFile {
    param([Parameter(Mandatory)][string]$Path, [Parameter(Mandatory)][datetime]$Mtime)
    [IO.File]::WriteAllText($Path, 'stale-test-output')
    [IO.File]::SetLastWriteTimeUtc($Path, $Mtime)
}
function New-UnitFingerprint {
    param([Parameter(Mandatory)][string]$DebugDir, [Parameter(Mandatory)][string]$Hash, [Parameter(Mandatory)][string]$Kind, [Parameter(Mandatory)][datetime]$Mtime)
    $unitDir = Join-Path (Join-Path $DebugDir '.fingerprint') "codexbar-$Hash"
    New-Item -ItemType Directory -Force -Path $unitDir | Out-Null
    New-StaleTestFile -Path (Join-Path $unitDir "$Kind-codexbar") -Mtime $Mtime
}
$outBase = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-stale-tests-' + [guid]::NewGuid().ToString('N'))
$outDebug = Join-Path $outBase 'debug'
$outDeps = Join-Path $outDebug 'deps'
$outExamples = Join-Path $outDebug 'examples'
$outIncremental = Join-Path $outDebug 'incremental'
$jobStart = [datetime]::SpecifyKind([datetime]'2026-12-10T12:00:00', [System.DateTimeKind]::Utc)
$oldTime = $jobStart.AddHours(-2)
$newTime = $jobStart.AddHours(2)
$newHash = '0123456789abcdef'
$oldHash = 'fedcba9876543210'

# Triggered layout: a fresh lib-codexbar fingerprint means this job rebuilt the library, so every
# older workspace output goes and every current one stays.
foreach ($d in @($outDeps, $outExamples, $outIncremental,
        (Join-Path $outIncremental 'codexbar-oldhash'),
        (Join-Path $outIncremental 'codexbar-freshsess'),
        (Join-Path $outIncremental 'serde-oldhash'),
        (Join-Path $outDebug 'build'),
        ((Join-Path (Join-Path $outDebug 'build') "codexbar-$oldHash")),
        (Join-Path $outDebug '.fingerprint'),
        ((Join-Path (Join-Path $outDebug '.fingerprint') "codexbar-$oldHash")))) {
    New-Item -ItemType Directory -Force -Path $d | Out-Null
}
$staleFiles = @{}
foreach ($name in @(
        "libcodexbar-$newHash.rmeta", "codexbar-$newHash.exe", "libcodexbar_desktop_tauri-$newHash.rlib",
        "libcodexbar-$oldHash.rlib", "codexbar-$oldHash.exe", "codexbar_desktop_tauri-$oldHash.pdb",
        "serde-$oldHash.rlib", "libserde-$oldHash.rlib")) {
    $path = Join-Path $outDeps $name
    $isNew = ($name -match [regex]::Escape($newHash))
    New-StaleTestFile -Path $path -Mtime $(if ($isNew) { $newTime } else { $oldTime })
    $staleFiles[$name] = $path
}
$staleFiles['examples-old.exe'] = Join-Path $outExamples "fake_grok_cli-$oldHash.exe"
New-StaleTestFile -Path $staleFiles['examples-old.exe'] -Mtime $oldTime
$staleFiles['examples-new.exe'] = Join-Path $outExamples "fake_grok_cli-$newHash.exe"
New-StaleTestFile -Path $staleFiles['examples-new.exe'] -Mtime $newTime
$staleFiles['build-out.txt'] = Join-Path $outDebug "build\codexbar-$oldHash\out.txt"
New-StaleTestFile -Path $staleFiles['build-out.txt'] -Mtime $oldTime
$staleFiles['fingerprint.json'] = Join-Path $outDebug ".fingerprint\codexbar-$oldHash\lib-codexbar.json"
New-StaleTestFile -Path $staleFiles['fingerprint.json'] -Mtime $oldTime
$staleFiles['incr-old.bin'] = Join-Path $outIncremental "codexbar-oldhash\session.bin"
New-StaleTestFile -Path $staleFiles['incr-old.bin'] -Mtime $oldTime
[IO.Directory]::SetLastWriteTimeUtc((Join-Path $outIncremental 'codexbar-oldhash'), $oldTime)
$staleFiles['incr-new.bin'] = Join-Path $outIncremental "codexbar-freshsess\session.bin"
New-StaleTestFile -Path $staleFiles['incr-new.bin'] -Mtime $newTime
[IO.Directory]::SetLastWriteTimeUtc((Join-Path $outIncremental 'codexbar-freshsess'), $newTime)
$staleFiles['incr-serde.bin'] = Join-Path $outIncremental "serde-oldhash\session.bin"
New-StaleTestFile -Path $staleFiles['incr-serde.bin'] -Mtime $oldTime
[IO.Directory]::SetLastWriteTimeUtc((Join-Path $outIncremental 'serde-oldhash'), $oldTime)

New-UnitFingerprint -DebugDir $outDebug -Hash $newHash -Kind 'lib' -Mtime $newTime
$expectedBytes = [long]0
foreach ($p in @($staleFiles['libcodexbar-' + $oldHash + '.rlib'], $staleFiles['codexbar-' + $oldHash + '.exe'],
        $staleFiles['codexbar_desktop_tauri-' + $oldHash + '.pdb'], $staleFiles['examples-old.exe'], $staleFiles['incr-old.bin'])) {
    $expectedBytes += ([IO.FileInfo]::new($p)).Length
}
$outResult = Remove-StaleWorkspaceOutputs -TargetDebugDir $outDebug -JobStartUtc $jobStart
Assert-True $outResult.Triggered 'a fresh lib-codexbar fingerprint triggers the prune'
Assert-Equal $outResult.FilesRemoved 4 'three stale deps files and one stale example are removed'
Assert-Equal $outResult.DirsRemoved 1 'the stale incremental folder is removed'
Assert-Equal $outResult.BytesRemoved $expectedBytes 'BytesRemoved counts files and folder contents'
foreach ($gone in @(
        (Join-Path $outDeps "libcodexbar-$oldHash.rlib"),
        (Join-Path $outDeps "codexbar-$oldHash.exe"),
        (Join-Path $outDeps "codexbar_desktop_tauri-$oldHash.pdb"),
        (Join-Path $outExamples "fake_grok_cli-$oldHash.exe"),
        (Join-Path $outIncremental 'codexbar-oldhash'))) {
    Assert-True (-not (Test-Path -LiteralPath $gone)) "stale output removed: $gone"
}
foreach ($kept in @(
        (Join-Path $outDeps "libcodexbar-$newHash.rmeta"),
        (Join-Path $outDeps "codexbar-$newHash.exe"),
        (Join-Path $outDeps "libcodexbar_desktop_tauri-$newHash.rlib"),
        (Join-Path $outDeps "serde-$oldHash.rlib"),
        (Join-Path $outDeps "libserde-$oldHash.rlib"),
        (Join-Path $outExamples "fake_grok_cli-$newHash.exe"),
        (Join-Path $outIncremental 'codexbar-freshsess'),
        (Join-Path $outIncremental 'serde-oldhash'),
        $staleFiles['build-out.txt'],
        $staleFiles['fingerprint.json'])) {
    Assert-True (Test-Path -LiteralPath $kept) "current or unrelated output kept: $kept"
}

# Without a fresh lib-codexbar fingerprint the job did not rebuild the library,
# so nothing is deleted even though stale-looking outputs exist. This covers
# node 0's clippy run after a test-only change: the lib test unit writes a fresh
# libcodexbar-*.rmeta (check mode names every target's output that way) and a
# fresh test-lib-codexbar fingerprint, while the library stays untouched.
$outDebug2 = Join-Path $outBase 'debug2'
foreach ($d in @((Join-Path $outDebug2 'deps'), (Join-Path $outDebug2 'examples'), (Join-Path $outDebug2 'incremental'))) {
    New-Item -ItemType Directory -Force -Path $d | Out-Null
}
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug2 'deps') "libcodexbar-$oldHash.rmeta")) -Mtime $oldTime
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug2 'deps') "libcodexbar-$oldHash.rlib")) -Mtime $oldTime
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug2 'deps') "codexbar-$oldHash.exe")) -Mtime $oldTime
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug2 'examples') "fake_grok_cli-$oldHash.exe")) -Mtime $oldTime
New-Item -ItemType Directory -Force -Path ((Join-Path (Join-Path $outDebug2 'incremental') 'codexbar-oldhash')) | Out-Null
New-StaleTestFile -Path (Join-Path (Join-Path (Join-Path $outDebug2 'incremental') 'codexbar-oldhash') 'session.bin') -Mtime $oldTime
[IO.Directory]::SetLastWriteTimeUtc(((Join-Path (Join-Path $outDebug2 'incremental') 'codexbar-oldhash')), $oldTime)
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug2 'deps') "libcodexbar-$newHash.rmeta")) -Mtime $newTime
New-UnitFingerprint -DebugDir $outDebug2 -Hash $oldHash -Kind 'lib' -Mtime $oldTime
New-UnitFingerprint -DebugDir $outDebug2 -Hash $newHash -Kind 'test-lib' -Mtime $newTime
New-UnitFingerprint -DebugDir $outDebug2 -Hash '1111222233334444' -Kind 'bin' -Mtime $newTime
$outResult2 = Remove-StaleWorkspaceOutputs -TargetDebugDir $outDebug2 -JobStartUtc $jobStart
Assert-True (-not $outResult2.Triggered) 'a fresh lib-test or bin output without a fresh library fingerprint does not trigger the prune'
Assert-Equal $outResult2.FilesRemoved 0 'not triggered removes no files'
Assert-Equal $outResult2.DirsRemoved 0 'not triggered removes no folders'
Assert-Equal $outResult2.BytesRemoved 0 'not triggered removes no bytes'
Assert-True (Test-Path -LiteralPath ((Join-Path (Join-Path $outDebug2 'deps') "libcodexbar-$oldHash.rlib"))) 'stale rlib survives when not triggered'
Assert-True (Test-Path -LiteralPath ((Join-Path (Join-Path $outDebug2 'incremental') 'codexbar-oldhash'))) 'stale incremental folder survives when not triggered'

# Missing examples/incremental folders and a missing deps folder are fine.
$outDebug3 = Join-Path $outBase 'debug3'
New-Item -ItemType Directory -Force -Path (Join-Path $outDebug3 'deps') | Out-Null
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug3 'deps') "libcodexbar-$newHash.rmeta")) -Mtime $newTime
New-StaleTestFile -Path ((Join-Path (Join-Path $outDebug3 'deps') "libcodexbar-$oldHash.rlib")) -Mtime $oldTime
New-UnitFingerprint -DebugDir $outDebug3 -Hash $newHash -Kind 'lib' -Mtime $newTime
$outResult3 = Remove-StaleWorkspaceOutputs -TargetDebugDir $outDebug3 -JobStartUtc $jobStart
Assert-True $outResult3.Triggered 'deps-only debug dir still triggers'
Assert-Equal $outResult3.FilesRemoved 1 'deps-only prune removes the stale rlib'
Assert-True (-not (Test-Path -LiteralPath ((Join-Path (Join-Path $outDebug3 'deps') "libcodexbar-$oldHash.rlib")))) 'deps-only stale rlib removed'
$outResult4 = Remove-StaleWorkspaceOutputs -TargetDebugDir (Join-Path $outBase 'debug-empty') -JobStartUtc $jobStart
Assert-True (-not $outResult4.Triggered) 'a debug dir without deps or fingerprints does not trigger and does not throw'

# Workspace crate names drive the prune patterns: a crate the built-in list
# does not know (the upcoming split crates) is pruned only when the caller
# passes its name.
$outDebug5 = Join-Path $outBase 'debug5'
$deps5 = Join-Path $outDebug5 'deps'
$incr5 = Join-Path $outDebug5 'incremental'
foreach ($d in @($deps5, $incr5, (Join-Path $incr5 'codexbar_base-oldhash'), (Join-Path $incr5 'codexbar_base-freshsess'))) {
    New-Item -ItemType Directory -Force -Path $d | Out-Null
}
New-StaleTestFile -Path (Join-Path $deps5 "libcodexbar_base-$oldHash.rlib") -Mtime $oldTime
New-StaleTestFile -Path (Join-Path $deps5 "libcodexbar_base-$newHash.rlib") -Mtime $newTime
New-StaleTestFile -Path (Join-Path $deps5 "codexbar_base-$oldHash.d") -Mtime $oldTime
New-StaleTestFile -Path (Join-Path $deps5 "codexbar_base-$newHash.d") -Mtime $newTime
New-StaleTestFile -Path (Join-Path $incr5 'codexbar_base-oldhash\session.bin') -Mtime $oldTime
[IO.Directory]::SetLastWriteTimeUtc((Join-Path $incr5 'codexbar_base-oldhash'), $oldTime)
New-StaleTestFile -Path (Join-Path $incr5 'codexbar_base-freshsess\session.bin') -Mtime $newTime
[IO.Directory]::SetLastWriteTimeUtc((Join-Path $incr5 'codexbar_base-freshsess'), $newTime)
New-UnitFingerprint -DebugDir $outDebug5 -Hash $newHash -Kind 'lib' -Mtime $newTime
$outResult5 = Remove-StaleWorkspaceOutputs -TargetDebugDir $outDebug5 -JobStartUtc $jobStart -WorkspaceCrateNames @('codexbar', 'codexbar_base', 'codexbar_desktop_tauri')
Assert-True $outResult5.Triggered 'a passed crate list still triggers on the codexbar library fingerprint'
Assert-Equal $outResult5.FilesRemoved 2 'stale codexbar_base rlib and dep-info are removed'
Assert-Equal $outResult5.DirsRemoved 1 'the stale codexbar_base incremental folder is removed'
foreach ($gone in @(
        (Join-Path $deps5 "libcodexbar_base-$oldHash.rlib"),
        (Join-Path $deps5 "codexbar_base-$oldHash.d"),
        (Join-Path $incr5 'codexbar_base-oldhash'))) {
    Assert-True (-not (Test-Path -LiteralPath $gone)) "stale codexbar_base output removed: $gone"
}
foreach ($kept in @(
        (Join-Path $deps5 "libcodexbar_base-$newHash.rlib"),
        (Join-Path $deps5 "codexbar_base-$newHash.d"),
        (Join-Path $incr5 'codexbar_base-freshsess'))) {
    Assert-True (Test-Path -LiteralPath $kept) "current codexbar_base output kept: $kept"
}

# A crate missing from the passed names keeps its stale outputs.
New-StaleTestFile -Path (Join-Path $deps5 "libcodexbar_base-$oldHash.rlib") -Mtime $oldTime
$outResult6 = Remove-StaleWorkspaceOutputs -TargetDebugDir $outDebug5 -JobStartUtc $jobStart -WorkspaceCrateNames @('codexbar', 'codexbar_desktop_tauri')
Assert-Equal $outResult6.FilesRemoved 0 'codexbar_base is not pruned when its name is not passed'
Assert-True (Test-Path -LiteralPath (Join-Path $deps5 "libcodexbar_base-$oldHash.rlib")) 'codexbar_base rlib survives without its name in the list'

# An empty name list falls back to the built-in crates: codexbar is pruned,
# codexbar_base is not.
$outDebug6 = Join-Path $outBase 'debug6'
$deps6 = Join-Path $outDebug6 'deps'
New-Item -ItemType Directory -Force -Path $deps6 | Out-Null
New-StaleTestFile -Path (Join-Path $deps6 "libcodexbar-$oldHash.rlib") -Mtime $oldTime
New-StaleTestFile -Path (Join-Path $deps6 "libcodexbar_base-$oldHash.rlib") -Mtime $oldTime
New-UnitFingerprint -DebugDir $outDebug6 -Hash $newHash -Kind 'lib' -Mtime $newTime
$outResult7 = Remove-StaleWorkspaceOutputs -TargetDebugDir $outDebug6 -JobStartUtc $jobStart -WorkspaceCrateNames @()
Assert-True $outResult7.Triggered 'the empty-name fallback still triggers on the codexbar library fingerprint'
Assert-Equal $outResult7.FilesRemoved 1 'the fallback prunes only the built-in codexbar crate'
Assert-True (-not (Test-Path -LiteralPath (Join-Path $deps6 "libcodexbar-$oldHash.rlib"))) 'fallback removes the stale codexbar rlib'
Assert-True (Test-Path -LiteralPath (Join-Path $deps6 "libcodexbar_base-$oldHash.rlib")) 'fallback keeps codexbar_base, which the built-in list does not know'

Write-Host '==> Workspace crate names from cargo metadata (Get-WorkspaceCrateNamesFromMetadata)'
$metaJson = @'
{"packages":[
 {"name":"codexbar","targets":[{"name":"codexbar","kind":["lib"]},{"name":"codexbar","kind":["bin"]},{"name":"fake-grok-cli","kind":["example"]},{"name":"http","kind":["test"]},{"name":"perf","kind":["bench"]}]},
 {"name":"codexbar-desktop-tauri","targets":[{"name":"codexbar-desktop-tauri","kind":["bin"]},{"name":"build-script-build","kind":["custom-build"]}]}
]}
'@
$metaNames = Get-WorkspaceCrateNamesFromMetadata -MetadataJson $metaJson
Assert-Equal ($metaNames -join ',') 'codexbar,codexbar_desktop_tauri,fake_grok_cli' 'metadata names keep lib, bin and example targets with dashes mapped'
Assert-True (-not ($metaNames -contains 'build_script_build')) 'build scripts are never pruned by name'
Assert-True (-not ($metaNames -contains 'http')) 'test targets that share a dependency name are skipped'
Assert-Throws { Get-WorkspaceCrateNamesFromMetadata -MetadataJson '' } 'empty metadata throws so the caller falls back'
Assert-Throws { Get-WorkspaceCrateNamesFromMetadata -MetadataJson '{"packages":[{"name":"x","targets":[{"name":"build-script-build","kind":["custom-build"]}]}]}' } 'metadata with no prunable targets throws'

Write-Host '==> Step timing row and target size buckets'
Assert-Equal (Format-StepTimingLine -Name 'Target cache save prep' -Seconds 12.34) ('Target cache save prep'.PadRight(48) + ' ' + '12.3'.PadLeft(10)) 'step timing row is padded and rounded'
$sizeBase = Join-Path ([IO.Path]::GetTempPath()) ('win-codexbar-size-tests-' + [guid]::NewGuid().ToString('N'))
$sizeTarget = Join-Path $sizeBase 'target'
foreach ($d in @('debug/deps', 'debug/incremental', 'debug/build/c', 'debug/.fingerprint/d', 'debug/examples', 'cargo-timings')) {
    New-Item -ItemType Directory -Force -Path (Join-Path $sizeTarget $d) | Out-Null
}
[IO.File]::WriteAllText((Join-Path $sizeTarget 'debug/deps/a.rlib'), ('x' * 100))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'debug/incremental/b.bin'), ('x' * 200))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'debug/build/c/out.txt'), ('x' * 300))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'debug/.fingerprint/d/lib-x'), ('x' * 400))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'debug/examples/e.exe'), ('x' * 500))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'cargo-timings/f.html'), ('x' * 600))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'debug/codexbar.exe'), ('x' * 700))
[IO.File]::WriteAllText((Join-Path $sizeTarget 'CACHEDIR.TAG'), 'tag')
$sizeBuckets = Get-TargetCacheFolderSizes -TargetDir $sizeTarget
Assert-Equal $sizeBuckets['deps'] 100 'deps bucket counts its files'
Assert-Equal $sizeBuckets['incremental'] 200 'incremental bucket counts its files'
Assert-Equal $sizeBuckets['build'] 300 'build bucket counts its files'
Assert-Equal $sizeBuckets['.fingerprint'] 400 '.fingerprint bucket counts its files'
Assert-Equal $sizeBuckets['other'] 1803 'other bucket catches examples, debug root, cargo timings and the tag'
Assert-Equal (@($sizeBuckets.Keys) -join ',') 'deps,incremental,build,.fingerprint,other' 'bucket order is fixed'
$missingBuckets = Get-TargetCacheFolderSizes -TargetDir (Join-Path $sizeBase 'missing')
Assert-Equal $missingBuckets['other'] 0 'a missing target dir reads as zeros'

Write-Host '==> Source mtime manifest wiring (config.yml)'
$provisionStart = $configText.IndexOf('name: Provision pinned toolchain')
$restoreAt = $configText.IndexOf('Restore-SourceMtimes -RepoRoot $root')
$sliceAt = $configText.IndexOf('scripts\run-circleci-pr-check.ps1')
$writeAt = $configText.IndexOf('Write-SourceManifest -RepoRoot $root')
$pruneAt = $configText.IndexOf('Remove-StaleIncrementalSessions -IncrementalDir')
$targetSaveAt = $configText.IndexOf('name: Save Cargo target cache')
Assert-True ($provisionStart -ge 0 -and $restoreAt -gt $provisionStart -and $restoreAt -lt $sliceAt) 'the source mtime restore runs in the provision step before the slice'
Assert-True ($writeAt -gt $sliceAt -and $writeAt -gt $pruneAt -and $writeAt -lt $targetSaveAt) 'the source manifest is written after the slice and the prune, before the target save'
Assert-True ($configText.Contains("'target\.circleci-source-manifest'")) 'the source manifest lives inside the saved target directory'
$jobStartAt = $configText.IndexOf('$jobStartUtc = [datetime]::UtcNow')
$trimAt = $configText.IndexOf('Remove-StaleWorkspaceOutputs -TargetDebugDir')
Assert-True ($jobStartAt -gt $provisionStart -and $jobStartAt -lt $sliceAt) 'the job start time is taken before the slice builds anything'
Assert-True ($trimAt -gt $sliceAt -and $trimAt -lt $pruneAt -and $trimAt -lt $targetSaveAt) 'stale workspace outputs are removed after the slice, before the session prune and the target save'
Assert-True (-not (Test-Path -LiteralPath (Join-Path $repoRoot 'rust\build.rs'))) 'rust/build.rs stays removed: a per-commit build script rebuilds codexbar on every job'

Write-Host '==> Workspace crate names and save-size logging (config.yml)'
$crateNamesAt = $configText.IndexOf('Get-WorkspaceCrateNames -RepoRoot $root')
Assert-True ($crateNamesAt -ge 0 -and $crateNamesAt -lt $trimAt -and ($trimAt - $crateNamesAt) -lt 800) 'workspace crate names are gathered right before the stale-output prune'
Assert-True ($configText.Contains('-WorkspaceCrateNames $workspaceCrateNames')) 'the prune call receives the gathered crate names'
$prepStartAt = $configText.IndexOf('$savePrepStopwatch = [System.Diagnostics.Stopwatch]::StartNew()')
$sizeLogAt = $configText.IndexOf('Get-TargetCacheFolderSizes -TargetDir $targetDir')
$timingsAppendAt = $configText.IndexOf('Add-Content -LiteralPath $timingsPath')
Assert-True ($prepStartAt -gt $sliceAt -and $prepStartAt -lt $sizeLogAt) 'the save-prep timer starts after the slice and the size log is inside it'
Assert-True ($sizeLogAt -gt $sliceAt -and $sizeLogAt -lt $targetSaveAt) 'the target size is logged after the slice, before the target save'
Assert-True ($timingsAppendAt -gt $sizeLogAt -and $timingsAppendAt -lt $targetSaveAt) 'the save-prep seconds are appended to step timings before the target save'
Assert-True ($configText.Contains("Format-StepTimingLine -Name 'Target cache save prep'")) 'the appended timing row uses the step-timings format'

Write-Host '==> Libtest JSON per-test times (Get-TestTimeRows, Format-TestTimeTable)'
$timeFixture = @(
    '{"type":"test","event":"ok","name":"fast::test","exec_time":"0.500s"}',
    '{"type":"test","event":"failed","name":"slow::test","exec_time":2.5}',
    '{"type":"test","event":"ignored","name":"skip::test"}',
    '{"type":"suite","event":"ok","passed":1,"failed":1,"ignored":1,"measured":0,"filtered_out":0,"exec_time":3.1}'
)
$timeRows = @(Get-TestTimeRows -Lines $timeFixture)
Assert-Equal $timeRows.Count 2 'only ok/failed test events with exec_time become rows'
Assert-Equal $timeRows[0].Name 'fast::test' 'rows keep file order: the ok event first'
Assert-Equal $timeRows[0].Seconds 0.5 'a "0.500s" string exec_time parses to seconds'
Assert-Equal $timeRows[1].Name 'slow::test' 'the failed event becomes a row too'
Assert-Equal $timeRows[1].Seconds 2.5 'a numeric exec_time passes through'
Assert-Equal $timeRows[1].Event 'failed' 'the event kind is kept on the row'
$timeTable = (Format-TestTimeTable -Rows $timeRows) -join "`n"
Assert-True ($timeTable -match '2\.500\s+slow::test[\s\S]*0\.500\s+fast::test') 'the failed test prints first, slowest first'
Assert-True ($timeTable -match 'total exec_time 3\.0s across 2 tests; 1 over 1s') 'the summary totals exec_time and counts tests over 1s'
Assert-True ($timeTable -notmatch 'skip::test') 'an ignored test never reaches the table'
$manyTimeRows = @(1..35 | ForEach-Object { [pscustomobject]@{ Name = "t$_"; Seconds = [double]$_; Event = 'ok' } })
$manyTimeTable = (Format-TestTimeTable -Rows $manyTimeRows) -join "`n"
Assert-Equal ([regex]::Matches($manyTimeTable, '(?m)^\s*\d+\.\d{3}\s{2}\S')).Count 30 'the table caps at 30 rows'
Assert-True ($manyTimeTable -match '35\.000\s+t35') 'the slowest row sorts first'
Assert-True ($manyTimeTable -match '630\.0s across 35 tests; 34 over 1s') 'the summary covers every row, not just the shown 30'

Write-Host 'CircleCI focused tests passed.'
