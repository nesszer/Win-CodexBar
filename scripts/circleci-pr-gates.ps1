#Requires -Version 5.1
<##
.SYNOPSIS
    Hosted pr-check trigger gates for the CircleCI Windows executor.

.DESCRIPTION
    Owns the three skip decisions that used to live inline in
    .circleci/config.yml:

    1. Budget gate    - CI_BUDGET_MODE=off is the emergency stop
                        (unset/empty = normal).
    2. Scope gate     - PR pipelines, main/master pushes and merge-queue
                        pushes (gh-readonly-queue/...) run the checks; any
                        other branch push skips.
    3. Docs-only gate - PRs whose diff touches only docs/**, **/*.md,
                        CONTEXT.md, and .github/CI.md skip.
    2b. Proven-tree gate - main/master pushes (not PRs, not merge-queue
                        pushes) whose HEAD tree equals a parent's tree skip
                        when that parent has a success 'ci/circleci: pr-check'
                        status. Any git or API error runs the full checks.
    4. Frontend gate  - on PRs, the ci-frontend node alone skips when every
                        file changed since the merge-base is a Rust source or
                        doc the frontend slice does not read
                        (Test-FrontendSkippableDiff), the merge-base is on
                        the first-parent line of origin/main or origin/master,
                        and its pr-check is green. Any git or API error runs
                        the frontend checks.

    Each true skip calls `circleci-agent step halt`. main/master and
    merge-queue pushes never reach the docs-only gate, so they can never be
    skipped by a multi-commit docs-only diff. Unknown bases fail open (the checks run).

    Pure decision logic lives in scripts\circleci-pr-common.ps1 and is
    exercised by scripts\circleci-pr.tests.ps1 without CircleCI.
#>
[CmdletBinding()]
param(
    # CI_BUDGET_MODE project variable value; unset/empty = normal.
    [AllowEmptyString()][string]$BudgetMode = $env:CI_BUDGET_MODE,

    # CIRCLE_BRANCH.
    [AllowEmptyString()][string]$Branch = $env:CIRCLE_BRANCH,

    # Compile-time pipeline value pipeline.event.context.github.pr_url,
    # exported as CBX_PR_URL by the job environment (empty on push
    # pipelines). Delivered via environment, never as a command-line
    # argument: an empty-string argument does not survive the Windows argv
    # handoff to a child powershell.exe -File invocation (MissingArgument).
    [AllowEmptyString()][string]$PrUrl = $env:CBX_PR_URL,

    # Compile-time pipeline value
    # pipeline.event.github.pull_request.base.sha, exported as CBX_PR_BASE_SHA
    # by the job environment (populated only on pull request events; empty on
    # push pipelines).
    [AllowEmptyString()][string]$PrBaseSha = $env:CBX_PR_BASE_SHA,

    # CIRCLE_SHA1.
    [AllowEmptyString()][string]$Sha = $env:CIRCLE_SHA1,

    # Print the decision and exit without calling circleci-agent, for
    # local proof of the gate logic.
    [switch]$PlanOnly,

    # Repository root; defaults to the checkout this script lives in.
    [AllowEmptyString()][string]$RepoRoot = '',

    # CIRCLE_NODE_INDEX / CIRCLE_NODE_TOTAL, for the frontend gate's slice.
    [AllowEmptyString()][string]$NodeIndex = $env:CIRCLE_NODE_INDEX,
    [AllowEmptyString()][string]$NodeTotal = $env:CIRCLE_NODE_TOTAL
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

if ([string]::IsNullOrWhiteSpace($RepoRoot)) {
    $RepoRoot = Split-Path -Parent $PSScriptRoot
}

. (Join-Path $PSScriptRoot 'circleci-pr-common.ps1')

function Invoke-GateHalt {
    param([Parameter(Mandatory)][string]$Reason)

    Write-Host $Reason
    if ($PlanOnly) { return }
    & circleci-agent step halt
    if ($LASTEXITCODE -ne 0) {
        throw "circleci-agent step halt exited with code $LASTEXITCODE"
    }
}

function New-FailOpenDecision {
    param([Parameter(Mandatory)][string]$Why)
    return [pscustomobject]@{ Skip = $false; Reason = "Proven-tree gate: $Why Running full checks (fail open)." }
}

# Runs git and returns its exit code and first output line. Output is captured
# in an array; piping a native command into Select-Object -First 1 makes
# $LASTEXITCODE -1 on Windows PowerShell 5.1.
function Invoke-GitFirstLine {
    param([Parameter(Mandatory)][string[]]$Arguments)

    $out = @(& git @Arguments 2>$null)
    $code = $LASTEXITCODE
    $line = ''
    if ($out.Count -gt 0) { $line = ([string]$out[0]).Trim() }
    return [pscustomobject]@{ ExitCode = $code; Line = $line }
}

# Repo for the GitHub API reads: CBX_GITHUB_REPO (owner/repo), else the origin
# remote. Returns '' when neither resolves. CIRCLE_PROJECT_USERNAME/REPONAME are
# not used: on this project they name the CircleCI org, not the GitHub owner.
function Get-GitHubRepoForStatus {
    param([Parameter(Mandatory)][string]$RepoRoot)

    $ownerRepo = '^[^/\s]+/[^/\s]+$'
    if ($env:CBX_GITHUB_REPO -match $ownerRepo) { return $env:CBX_GITHUB_REPO }
    $remote = Invoke-GitFirstLine -Arguments @('-C', $RepoRoot, 'remote', 'get-url', 'origin')
    if ($remote.ExitCode -ne 0) { return '' }
    return (Get-GitHubRepoFromRemote -Url $remote.Line)
}

# Unauthenticated reads. Returns 'success' only when the commit is the head of a
# PR into main/master (so a full PR pipeline ran for it) and every CircleCI job
# that reported pr-check on it finished green. Otherwise returns the blocking
# state ('no-pr', 'pending', 'failure', '' ...). Throws on any API error.
function Get-PrCheckStatusState {
    param(
        [Parameter(Mandatory)][string]$Repo,
        [Parameter(Mandatory)][string]$Sha
    )

    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $headers = @{ 'User-Agent' = 'codexbar-pr-check'; 'Accept' = 'application/vnd.github+json' }
    # Windows PowerShell 5.1 emits a JSON array as ONE pipeline object; the
    # ForEach-Object pass unrolls it so @() holds the elements.
    $pulls = @(Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/commits/$Sha/pulls" -Headers $headers -Method Get | ForEach-Object { $_ })
    $prHeads = @($pulls | Where-Object { $_.head.sha -eq $Sha -and ([string]$_.base.ref -in @('main', 'master')) })
    if ($prHeads.Count -eq 0) { return 'no-pr' }
    $statuses = @(Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/commits/$Sha/statuses?per_page=100" -Headers $headers -Method Get | ForEach-Object { $_ })
    return (Get-PrCheckAggregateState -Statuses $statuses)
}

# Unauthenticated read of one commit's aggregate pr-check state (any commit,
# unlike Get-PrCheckStatusState, which also requires a PR head). Throws on any
# API error.
function Get-CommitPrCheckState {
    param(
        [Parameter(Mandatory)][string]$Repo,
        [Parameter(Mandatory)][string]$Sha
    )

    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $headers = @{ 'User-Agent' = 'codexbar-pr-check'; 'Accept' = 'application/vnd.github+json' }
    $statuses = @(Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/commits/$Sha/statuses?per_page=100" -Headers $headers -Method Get | ForEach-Object { $_ })
    return (Get-PrCheckAggregateState -Statuses $statuses)
}

# Gate 2b. Fails open: any git or API problem returns a run decision.
function Get-ProvenTreeGateDecision {
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [AllowEmptyString()][string]$Sha
    )

    try {
        if ([string]::IsNullOrWhiteSpace($Sha)) { return New-FailOpenDecision 'CIRCLE_SHA1 is empty.' }
        $head = Invoke-GitFirstLine -Arguments @('-C', $RepoRoot, 'rev-parse', "$Sha^{tree}")
        if ($head.ExitCode -ne 0 -or [string]::IsNullOrWhiteSpace($head.Line)) { return New-FailOpenDecision "HEAD tree is not readable for $Sha." }
        $headTree = $head.Line

        $revList = Invoke-GitFirstLine -Arguments @('-C', $RepoRoot, 'rev-list', '--parents', '-n', '1', $Sha)
        if ($revList.ExitCode -ne 0) { return New-FailOpenDecision 'git rev-list failed.' }
        $fields = @($revList.Line -split '\s+' | Where-Object { $_ })
        $parents = @()
        foreach ($parentSha in @($fields | Select-Object -Skip 1)) {
            $parentTree = Invoke-GitFirstLine -Arguments @('-C', $RepoRoot, 'rev-parse', "$parentSha^{tree}")
            if ($parentTree.ExitCode -ne 0 -or [string]::IsNullOrWhiteSpace($parentTree.Line)) {
                return New-FailOpenDecision "parent $parentSha is not in the local checkout."
            }
            $parents += [pscustomobject]@{ Sha = $parentSha; Tree = $parentTree.Line; PrCheckState = '' }
        }

        # Only parents with the same tree need an API read.
        $matchingParents = @($parents | Where-Object { $_.Tree -eq $headTree })
        if ($matchingParents.Count -gt 0) {
            $repo = Get-GitHubRepoForStatus -RepoRoot $RepoRoot
            if ([string]::IsNullOrWhiteSpace($repo)) { return New-FailOpenDecision 'GitHub owner/repo is unknown.' }
            foreach ($parent in $matchingParents) {
                $parent.PrCheckState = Get-PrCheckStatusState -Repo $repo -Sha $parent.Sha
            }
        }
        return Get-ProvenTreeDecision -HeadTree $headTree -Parents $parents
    } catch {
        return New-FailOpenDecision "check failed ($($_.Exception.Message))."
    }
}

# Gates 1 and 2: budget emergency stop, then PR/main-master scope.
$trigger = Get-TriggerGateDecision -BudgetMode $BudgetMode -Branch $Branch -PrUrl $PrUrl
if ($trigger.Skip) {
    Invoke-GateHalt -Reason $trigger.Reason
    exit 0
}
Write-Host "CI_BUDGET_MODE is '$BudgetMode': hosted pr-check passes budget gate."
Write-Host $trigger.Reason

# Gate 2b - proven main tree. Only main/master pushes that are not PR builds.
if (($Branch -in @('main', 'master')) -and [string]::IsNullOrWhiteSpace($PrUrl)) {
    $proven = Get-ProvenTreeGateDecision -RepoRoot $RepoRoot -Sha $Sha
    if ($proven.Skip) {
        Invoke-GateHalt -Reason $proven.Reason
        exit 0
    }
    Write-Host $proven.Reason
}

# Gate 3 - docs-only: mirror paths-ignore (docs/**, **/*.md, CONTEXT.md,
# .github/CI.md). Applies to PR pipelines only; main/master and merge-queue
# pushes always run the checks, so a multi-commit docs-only history can never
# suppress them. When the base cannot be determined the gate fails open.
$isMainPush = Test-MainLikePushBranch -Branch $Branch
$base = $PrBaseSha
if ($isMainPush) {
    Write-Host "Push to '$Branch' runs the full checks (docs-only skip never applies to main, master or merge-queue pushes)."
} elseif ([string]::IsNullOrWhiteSpace($base)) {
    # PR association without a populated event value (e.g. api trigger):
    # resolve the base from the public GitHub pulls API.
    try {
        $prNumber = ''
        if ($PrUrl -match '/pull/(\d+)') { $prNumber = $Matches[1] }
        if ([string]::IsNullOrWhiteSpace($prNumber)) { throw 'PR number not available from pipeline values.' }
        $repo = Get-GitHubRepoForStatus -RepoRoot $RepoRoot
        if ([string]::IsNullOrWhiteSpace($repo)) { throw 'GitHub owner/repo is unknown for the pulls API fallback.' }
        $pr = Invoke-RestMethod -Uri "https://api.github.com/repos/$repo/pulls/$prNumber" -Headers @{ 'User-Agent' = 'codexbar-pr-check' }
        $baseSha = [string]$pr.base.sha
        if ([string]::IsNullOrWhiteSpace($baseSha)) { throw 'pulls API returned no base.sha.' }
        & git fetch origin $baseSha --depth=1
        if ($LASTEXITCODE -ne 0) { throw "git fetch base.sha exited with code $LASTEXITCODE" }
        $base = $baseSha
        Write-Host "Docs gate base resolved from GitHub pulls API: $baseSha"
    } catch {
        Write-Host "Docs gate base resolution failed ($($_.Exception.Message)): running full checks (fail open)."
        $base = ''
    }
}

if ($isMainPush -or -not [string]::IsNullOrWhiteSpace($base)) {
    if (-not $isMainPush) {
        # Two-dot tree diff: the base fetched at depth 1 may lack a merge
        # base for a three-dot diff.
        $changed = & git -C $RepoRoot diff --name-only --no-renames "$base..$Sha"
        if ($LASTEXITCODE -ne 0) {
            Write-Host 'git diff against base failed: cannot evaluate docs-only gate; running full checks (fail open).'
            $changed = $null
        }
        if ($null -ne $changed) {
            $changed = @($changed)
            if (Test-DocsOnlyDiff -ChangedFiles $changed) {
                Invoke-GateHalt -Reason "All $($changed.Count) changed file(s) match paths-ignore (docs/**, **/*.md, CONTEXT.md, .github/CI.md): hosted pr-check skips."
                exit 0
            }
            Write-Host "$($changed.Count) changed file(s), at least one outside paths-ignore: hosted pr-check passes docs gate."

            # Gate 4 - frontend. The PR is compared with the commit it branched
            # from (merge-base), because a two-dot diff against a base that moved
            # on also lists main's own changes. That commit must have a green
            # pr-check. Fails open: an unknown slice, merge-base, repo or status
            # runs the frontend checks.
            $slice = ''
            try { $slice = Get-CiSliceForNode -NodeIndex $NodeIndex -NodeTotal $NodeTotal } catch { $slice = '' }
            if ($slice -eq 'ci-frontend') {
                $proofSha = ''
                $frontendChanged = @()
                $mergeBase = Invoke-GitFirstLine -Arguments @('-C', $RepoRoot, 'merge-base', $base, $Sha)
                if ($mergeBase.ExitCode -eq 0 -and $mergeBase.Line -match '^[0-9a-f]{40}$') {
                    $proofSha = $mergeBase.Line
                    $frontendChanged = @(& git -C $RepoRoot diff --name-only --no-renames "$proofSha..$Sha")
                    if ($LASTEXITCODE -ne 0) { $proofSha = ''; $frontendChanged = @() }
                }
                $baseState = ''
                $onMainline = $false
                if ($proofSha -and (Test-FrontendSkippableDiff -ChangedFiles $frontendChanged)) {
                    try {
                        foreach ($mainRef in @('origin/main', 'origin/master')) {
                            # --quiet keeps stderr empty, so a missing ref is not a
                            # native-command error under ErrorActionPreference Stop.
                            $refSha = @(& git -C $RepoRoot rev-parse --verify --quiet "$mainRef^{commit}")
                            if ($LASTEXITCODE -ne 0 -or $refSha.Count -eq 0) { continue }
                            $mainline = @(& git -C $RepoRoot rev-list --first-parent --max-count=2000 $refSha[0])
                            if ($LASTEXITCODE -eq 0 -and $mainline -contains $proofSha) { $onMainline = $true; break }
                        }
                    } catch {
                        Write-Host "Frontend gate: main line read failed ($($_.Exception.Message))."
                        $onMainline = $false
                    }
                }
                if ($onMainline) {
                    try {
                        $repo = Get-GitHubRepoForStatus -RepoRoot $RepoRoot
                        if ([string]::IsNullOrWhiteSpace($repo)) { throw 'GitHub owner/repo is unknown.' }
                        $baseState = Get-CommitPrCheckState -Repo $repo -Sha $proofSha
                    } catch {
                        Write-Host "Frontend gate: status read for $proofSha failed ($($_.Exception.Message))."
                        $baseState = ''
                    }
                }
                $frontend = Get-FrontendSkipDecision -Slice $slice -ChangedFiles $frontendChanged -BaseState $baseState -ProofOnMainline $onMainline
                if ($frontend.Skip) {
                    Invoke-GateHalt -Reason "$($frontend.Reason) Compared with $proofSha."
                    exit 0
                }
                Write-Host $frontend.Reason
            }
        }
    }
}

exit 0
