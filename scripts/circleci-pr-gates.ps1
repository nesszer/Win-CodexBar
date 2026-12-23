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
    3b. Frontend-only gate - PRs whose diff touches only docs or frontend
                        files (apps/desktop-tauri/src/**, its manifests and
                        configs, scripts/, tools/ and public/) skip, except
                        paths on the never-skip list: src/types/generated/**,
                        every file Rust reads or embeds (include_str!/
                        include_bytes! targets computed by
                        Get-RustIncludedPaths, plus the currency catalog the
                        Rust tests read, and the Vite config and package.json
                        the release-pipeline tests read), all from
                        Get-FrontendNeverSkipPaths.
                        Any scan error runs the full checks.
    2b. Proven-tree gate - main/master pushes and merge-queue pushes (not PRs)
                        whose HEAD tree equals a parent's tree skip when that
                        parent has a success 'ci/circleci: pr-check' status.
                        Any git or API error runs the full checks. On a skip,
                        a main node whose slice refreshes the target cache
                        writes .circleci-refresh-check and continues to a
                        cache-age check instead of halting; every other node
                        halts (master and merge-queue pushes always halt).

    Each true skip calls `circleci-agent step halt`, except the proven-tree
    cache-refresh check above. main/master and
    merge-queue pushes never reach the docs-only or frontend-only gates, so
    they can never be skipped by a multi-commit docs-only or frontend-only
    diff. Unknown bases fail open (the checks run).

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
    [AllowEmptyString()][string]$RepoRoot = ''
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
# $LASTEXITCODE -1 on Windows PowerShell 5.1. Under the script's Stop
# preference, 5.1 turns a redirected stderr line into a terminating error, so
# a failing git call would throw instead of returning its exit code.
function Invoke-GitFirstLine {
    param([Parameter(Mandatory)][string[]]$Arguments)

    $ErrorActionPreference = 'Continue'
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
# PR into main/master, every CircleCI job that reported pr-check on it finished
# green, and at least one of those jobs provably ran every node's slice (a gate
# halt also reports green). Otherwise returns the blocking state ('no-pr',
# 'pending', 'failure', 'unproven', '' ...). Throws on a GitHub API error; a
# CircleCI read that fails only drops that job as evidence.
function Get-PrCheckStatusState {
    param(
        [Parameter(Mandatory)][string]$Repo,
        [Parameter(Mandatory)][string]$Sha,
        [Parameter(Mandatory)][string]$Project
    )

    [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
    $headers = @{ 'User-Agent' = 'codexbar-pr-check'; 'Accept' = 'application/vnd.github+json' }
    # Windows PowerShell 5.1 emits a JSON array as ONE pipeline object; the
    # ForEach-Object pass unrolls it so @() holds the elements.
    $pulls = @(Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/commits/$Sha/pulls" -Headers $headers -Method Get | ForEach-Object { $_ })
    $prHeads = @($pulls | Where-Object { $_.head.sha -eq $Sha -and ([string]$_.base.ref -in @('main', 'master')) })
    if ($prHeads.Count -eq 0) { return 'no-pr' }
    $statuses = @(Invoke-RestMethod -Uri "https://api.github.com/repos/$Repo/commits/$Sha/statuses?per_page=100" -Headers $headers -Method Get | ForEach-Object { $_ })
    # A stalled read times out and only drops that job as evidence.
    $circleRead = { param($Uri) Invoke-RestMethod -Uri $Uri -Headers @{ 'User-Agent' = 'codexbar-pr-check' } -Method Get -TimeoutSec 20 }
    return (Get-PrCheckEvidenceState -Statuses $statuses -Sha $Sha -Project $Project -Fetch $circleRead)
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
            $project = [string]$env:CBX_CIRCLECI_PROJECT
            if ($project -cnotmatch '^circleci/[A-Za-z0-9]+/[A-Za-z0-9]+$') { return New-FailOpenDecision 'CircleCI project slug (CBX_CIRCLECI_PROJECT) is unknown.' }
            foreach ($parent in $matchingParents) {
                $parent.PrCheckState = Get-PrCheckStatusState -Repo $repo -Sha $parent.Sha -Project $project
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

# Gate 2b - proven tree. main/master and merge-queue pushes that are not PR
# builds; a proven identical parent tree skips, anything else runs the checks.
if (Test-ProvenTreeGateApplies -Branch $Branch -PrUrl $PrUrl) {
    $proven = Get-ProvenTreeGateDecision -RepoRoot $RepoRoot -Sha $Sha
    if ($proven.Skip) {
        # A node whose slice refreshes the target cache does not halt: it marks
        # the checkout so its slice step can check the restored cache age and
        # either skip the save (fresh) or rebuild and save under a unique epoch
        # (stale). Every other slice halts exactly as before.
        $nodeSlice = 'ci'
        try {
            $nodeSlice = Get-CiSliceForNode -NodeIndex ([string]$env:CIRCLE_NODE_INDEX) -NodeTotal ([string]$env:CIRCLE_NODE_TOTAL)
        } catch {
            Write-Host "Node slice lookup failed ($($_.Exception.Message)): halting as before."
        }
        # Only main refreshes: master and merge-queue branches save under
        # 'branch:' scope with a 'base' epoch, so a stale stamp there could
        # never be replaced and every push would rebuild.
        if ($Branch -ceq 'main' -and (Get-ProvenSkipSliceAction -Slice $nodeSlice -RefreshLimits $script:TargetCacheRefreshLimits) -eq 'refresh-check') {
            Write-Host "$($proven.Reason) (checking target cache age)"
            if (-not $PlanOnly) {
                $markerPath = Join-Path $RepoRoot '.circleci-refresh-check'
                # The marker holds this job's id, which no commit can know ahead of time,
                # so a committed .circleci-refresh-check never passes the slice step's check.
                [System.IO.File]::WriteAllText($markerPath, [string]$env:CIRCLE_WORKFLOW_JOB_ID, (New-Object System.Text.UTF8Encoding($false)))
            }
            exit 0
        }
        Invoke-GateHalt -Reason $proven.Reason
        exit 0
    }
    Write-Host $proven.Reason
}

# Gates 3 and 3b - docs-only, then frontend-only: docs-only mirrors
# paths-ignore (docs/**, **/*.md, CONTEXT.md, .github/CI.md); frontend-only
# accepts the docs set plus the frontend files the Windows slices never
# read, minus the never-skip list. Both apply to PR pipelines only;
# main/master and merge-queue pushes always run the checks (the proven-tree
# gate may already have halted a queue build whose merge tree passed), so a
# multi-commit docs-only or frontend-only history can never suppress them.
# When the base cannot be determined the gates fail open.
$isMainPush = Test-MainLikePushBranch -Branch $Branch
$base = $PrBaseSha
if ($isMainPush) {
    Write-Host "Push to '$Branch' runs the full checks (docs-only and frontend-only skips never apply to main, master or merge-queue pushes)."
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
        Write-Host "Diff gates base resolved from GitHub pulls API: $baseSha"
    } catch {
        Write-Host "Diff gates base resolution failed ($($_.Exception.Message)): running full checks (fail open)."
        $base = ''
    }
}

if ($isMainPush -or -not [string]::IsNullOrWhiteSpace($base)) {
    if (-not $isMainPush) {
        # Two-dot tree diff: the base fetched at depth 1 may lack a merge
        # base for a three-dot diff. --no-renames lists both paths of a move:
        # with rename detection on (git's default), moving src/lib.rs to
        # docs/lib.md lists only docs/lib.md and would pass as docs-only.
        $changed = & git -C $RepoRoot diff --name-only --no-renames "$base..$Sha"
        if ($LASTEXITCODE -ne 0) {
            Write-Host 'git diff against base failed: cannot evaluate the diff gates; running full checks (fail open).'
            $changed = $null
        }
        if ($null -ne $changed) {
            $changed = @($changed)
            if (Test-DocsOnlyDiff -ChangedFiles $changed) {
                Invoke-GateHalt -Reason "All $($changed.Count) changed file(s) match paths-ignore (docs/**, **/*.md, CONTEXT.md, .github/CI.md): hosted pr-check skips."
                exit 0
            }
            Write-Host "$($changed.Count) changed file(s), at least one outside paths-ignore: hosted pr-check passes docs gate."

            # Gate 3b - frontend-only: same PR-only rule, same fail-open
            # posture as the docs gate. The never-skip list covers what the
            # Windows slices still read inside the frontend tree; it is only
            # computed when every changed path is already a frontend
            # candidate, so Rust diffs never pay for the source scan. A scan
            # error runs the full checks.
            $frontendOutside = @(
                $changed | Where-Object {
                    $_ -and -not (Test-FrontendSkipSafePath -Path $_ -NeverSkipPaths @())
                }
            )
            if ($frontendOutside.Count -gt 0) {
                Write-Host "$($changed.Count) changed file(s), first outside the frontend skip set: $($frontendOutside[0]): hosted pr-check passes frontend gate."
            } else {
                $neverSkip = $null
                try {
                    $neverSkip = @(Get-FrontendNeverSkipPaths -RepoRoot $RepoRoot)
                } catch {
                    Write-Host "Frontend never-skip scan failed ($($_.Exception.Message)): running full checks (fail open)."
                }
                if ($null -ne $neverSkip) {
                    if (Test-FrontendOnlyDiff -ChangedFiles $changed -NeverSkipPaths $neverSkip) {
                        Invoke-GateHalt -Reason "All $($changed.Count) changed file(s) are docs-only or frontend-only and clear of the never-skip list: hosted pr-check skips."
                        exit 0
                    }
                    $neverHit = $changed |
                        Where-Object { $_ -and -not (Test-FrontendSkipSafePath -Path $_ -NeverSkipPaths $neverSkip) } |
                        Select-Object -First 1
                    $hitText = ''
                    if ($null -ne $neverHit) { $hitText = " (never-skip: $neverHit)" }
                    Write-Host "$($changed.Count) changed file(s), frontend candidates but$hitText on the never-skip list: hosted pr-check passes frontend gate."
                }
            }
        }
    }
}

exit 0
