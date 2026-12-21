#Requires -Version 5.1
<##
Pure, side-effect-free helpers shared by the CircleCI pr-check scripts.
Dot-source only (from scripts\circleci-pr-gates.ps1,
scripts\run-circleci-pr-check.ps1, and scripts\circleci-pr.tests.ps1);
this file must never execute work on its own.
#>

Set-StrictMode -Version Latest

<#
.SYNOPSIS
    Docs-only diff test mirroring the GitHub workflow's paths-ignore set
    (docs/**, **/*.md, CONTEXT.md, .github/CI.md). CONTEXT.md and
    .github/CI.md end in .md, so the docs/ prefix plus .md suffix covers the
    exact ignore set. Git paths and paths-ignore globs are case-sensitive, so
    DOCS/ and .MD count as code.
#>
function Test-DocsOnlyDiff {
    param([AllowEmptyCollection()][string[]]$ChangedFiles)

    $codeFiles = @(
        $ChangedFiles | Where-Object { $_ -and ($_ -cnotmatch '^(docs/.*|.*\.md)$') }
    )
    return ($codeFiles.Count -eq 0)
}

<#
.SYNOPSIS
    True when one repo-relative changed path is safe for the frontend-only
    skip: docs-only (the same set Test-DocsOnlyDiff accepts) or a frontend
    file the Windows Rust slices cannot observe, and not on the never-skip
    list. A -NeverSkipPaths entry ending in '/' is a directory prefix; any
    other entry is an exact repo-relative file path. Git paths and globs are
    case-sensitive, so every match is ordinal.
#>
function Test-FrontendSkipSafePath {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$Path,
        [AllowEmptyCollection()][string[]]$NeverSkipPaths
    )

    foreach ($entry in @($NeverSkipPaths)) {
        if ([string]::IsNullOrEmpty($entry)) { continue }
        if ($entry.EndsWith('/')) {
            if ($Path.StartsWith($entry, [System.StringComparison]::Ordinal)) { return $false }
        } elseif ($Path -ceq $entry) {
            return $false
        }
    }

    if ($Path -cmatch '^(docs/.*|.*\.md)$') { return $true }

    # The frontend tree the ci-frontend slice owns: src/** plus the manifest,
    # lockfile, configs, entry HTML and the scripts/, tools/ and public/
    # folders. Everything else under apps/desktop-tauri (src-tauri/, dist/,
    # node_modules/, oxlint.config.ts, pnpm-workspace.yaml, .npmrc) is not
    # listed and runs the checks.
    if ($Path -cmatch '^apps/desktop-tauri/src/') { return $true }
    if ($Path -cmatch '^apps/desktop-tauri/(scripts|tools|public)/') { return $true }
    if ($Path -cmatch '^apps/desktop-tauri/(package\.json|pnpm-lock\.yaml|proof\.html|index\.html)$') { return $true }
    if ($Path -cmatch '^apps/desktop-tauri/(vite\.config\.|vitest\.config\.|eslint\.config\.)[^/]*$') { return $true }
    if ($Path -cmatch '^apps/desktop-tauri/tsconfig[^/]*\.json$') { return $true }

    return $false
}

<#
.SYNOPSIS
    Frontend-only diff test for the hosted pr-check's third skip gate: every
    changed path must be docs-only or frontend skip-safe, and none may match
    -NeverSkipPaths. Pure: the caller supplies the changed paths and the
    never-skip list (Get-FrontendNeverSkipPaths).
#>
function Test-FrontendOnlyDiff {
    param(
        [AllowEmptyCollection()][string[]]$ChangedFiles,
        [AllowEmptyCollection()][string[]]$NeverSkipPaths
    )

    $unsafeFiles = @(
        $ChangedFiles | Where-Object {
            $_ -and -not (Test-FrontendSkipSafePath -Path $_ -NeverSkipPaths $NeverSkipPaths)
        }
    )
    return ($unsafeFiles.Count -eq 0)
}

<#
.SYNOPSIS
    Repo-relative paths (forward slashes, sorted, deduplicated) of every file
    a Rust crate pulls in at compile time with include_str! or
    include_bytes!. Scans rust/**/*.rs and apps/desktop-tauri/src-tauri/**/*.rs
    for the literal form include_(str|bytes)!("<path>") and resolves each
    path against the folder of the .rs file that names it; targets outside
    the repo are dropped, and concat!-style dynamic includes never match the
    literal pattern (today's only one is crate-internal). Missing scan roots
    are skipped; any read failure throws so the caller can fail open to the
    full checks.
#>
function Get-RustIncludedPaths {
    param([Parameter(Mandatory)][string]$RepoRoot)

    $rootFull = [IO.Path]::GetFullPath($RepoRoot)
    if (-not $rootFull.EndsWith([IO.Path]::DirectorySeparatorChar)) {
        $rootFull += [IO.Path]::DirectorySeparatorChar
    }
    $found = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($scanRoot in @('rust', 'apps/desktop-tauri/src-tauri')) {
        $scanFull = Join-Path $RepoRoot $scanRoot
        if (-not (Test-Path -LiteralPath $scanFull -PathType Container)) { continue }
        foreach ($rsFile in @(Get-ChildItem -LiteralPath $scanFull -Recurse -Filter '*.rs' -File)) {
            $rsText = [IO.File]::ReadAllText($rsFile.FullName)
            foreach ($incMatch in [regex]::Matches($rsText, 'include_(?:str|bytes)!\(\s*"([^"]+)"\s*\)')) {
                $target = [IO.Path]::GetFullPath((Join-Path (Split-Path -Parent $rsFile.FullName) $incMatch.Groups[1].Value))
                if (-not $target.StartsWith($rootFull, [System.StringComparison]::OrdinalIgnoreCase)) { continue }
                [void]$found.Add($target.Substring($rootFull.Length).Replace('\', '/'))
            }
        }
    }
    return @($found | Sort-Object)
}

<#
.SYNOPSIS
    The never-skip list for the frontend-only gate: repo-relative paths (a
    trailing '/' marks a directory prefix) inside the frontend tree that the
    Windows pr-check still reads or writes. Test-FrontendOnlyDiff treats any
    changed path matching an entry as unsafe. Entries outside the skip-safe
    set are harmless: those paths already run the checks.
#>
function Get-FrontendNeverSkipPaths {
    param([Parameter(Mandatory)][string]$RepoRoot)

    $paths = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    # The 'Generated bridge types are committed' step in scripts/local-check.ps1
    # checks this whole directory with git status, and the ts-rs export tests
    # (export_to = "../../src/types/generated/") plus bridge_names.rs rewrite it.
    [void]$paths.Add('apps/desktop-tauri/src/types/generated/')
    # rust/src/currency.rs test
    # currency_catalog_typescript_matches_the_checked_in_module reads this
    # generated TypeScript module at test time.
    [void]$paths.Add('apps/desktop-tauri/src/lib/currencyCatalog.generated.ts')
    # Every file a Rust crate embeds at compile time, computed from the
    # sources so a new embed fails open instead of slipping through the skip.
    foreach ($included in (Get-RustIncludedPaths -RepoRoot $RepoRoot)) {
        [void]$paths.Add($included)
    }
    [void]$paths.Add('apps/desktop-tauri/vite.config.ts')
    [void]$paths.Add('apps/desktop-tauri/package.json')
    return @($paths | Sort-Object)
}

<#
.SYNOPSIS
    True for pushes that always run the full checks and never take the
    docs-only skip: main/master, and GitHub merge-queue builds, which push to
    gh-readonly-queue/<base>/pr-<N>-<sha> and carry no PR URL.
#>
function Test-MainLikePushBranch {
    param([AllowEmptyString()][string]$Branch)

    if ($Branch -in @('main', 'master')) { return $true }
    return ($Branch -match '^gh-readonly-queue/')
}

<#
.SYNOPSIS
    True when the proven-tree gate (Gate 2b) evaluates this build: a
    main/master push or a merge-queue push (gh-readonly-queue/...) that is not
    a PR build. PR builds and every other branch never reach the gate. A queue
    commit's parents are the base head and the PR head, so a merge tree equal
    to the PR head's tree can prove itself the same way a main push can.
#>
function Test-ProvenTreeGateApplies {
    param(
        [AllowEmptyString()][string]$Branch,
        [AllowEmptyString()][string]$PrUrl
    )

    if (-not [string]::IsNullOrWhiteSpace($PrUrl)) { return $false }
    return (Test-MainLikePushBranch -Branch $Branch)
}

<#
.SYNOPSIS
    Gates 1 and 2 of the hosted pr-check: budget emergency stop and
    branch/PR scope. Gate 3 (docs-only) needs a diff and lives in
    scripts\circleci-pr-gates.ps1; main/master and merge-queue pushes never
    reach it.
#>
function Get-TriggerGateDecision {
    param(
        [AllowEmptyString()][string]$BudgetMode,
        [AllowEmptyString()][string]$Branch,
        [AllowEmptyString()][string]$PrUrl
    )

    # Gate 1 - budget: CI_BUDGET_MODE=off is the emergency stop
    # (unset/empty = normal).
    if ($BudgetMode -eq 'off') {
        return [pscustomobject]@{
            Skip = $true
            Reason = 'CI_BUDGET_MODE is off: hosted pr-check skips (emergency stop).'
        }
    }

    # Gate 2 - scope: PR pipelines, main/master pushes and merge-queue pushes
    # (gh-readonly-queue/...) run the checks; every other branch push skips.
    # CircleCI delivers same-repo PR builds as branch pipelines, so PR
    # association comes from the compile-time GitHub App pipeline value
    # pipeline.event.context.github.pr_url.
    $isPr = -not [string]::IsNullOrWhiteSpace($PrUrl)
    $isMainPush = Test-MainLikePushBranch -Branch $Branch
    if (-not $isPr -and -not $isMainPush) {
        return [pscustomobject]@{
            Skip = $true
            Reason = "Branch push to '$Branch' (not a PR, not main/master, not a merge-queue branch): hosted pr-check skips."
        }
    }

    return [pscustomobject]@{
        Skip = $false
        Reason = "Trigger gate passed (PR: $isPr, branch: '$Branch')."
    }
}

<#
.SYNOPSIS
    Extract a SHA-256 digest for FileName from official checksum text.
    Accepts either a bare 64-hex digest (rustup-init.exe.sha256 style) or a
    SHASUMS256.txt-style list of "<digest>  <filename>" lines (an optional
    GNU binary-mode '*' before the filename is tolerated). Throws instead of
    guessing on anything empty, malformed, or missing.
#>
function Get-ExpectedSha256 {
    param(
        [Parameter(Mandatory)][string]$ChecksumText,
        [Parameter(Mandatory)][string]$FileName
    )

    $lines = @(
        $ChecksumText -split "`r?`n" |
            ForEach-Object { $_.Trim() } |
            Where-Object { $_ }
    )
    if ($lines.Count -eq 0) { throw 'Checksum source is empty.' }

    if ($lines.Count -eq 1 -and $lines[0] -match '^[0-9a-fA-F]{64}$') {
        return $lines[0].ToLowerInvariant()
    }

    foreach ($line in $lines) {
        if ($line -notmatch '^([0-9a-fA-F]{64})\s+\*?(.+)$') { continue }
        if ($Matches[2].Trim() -eq $FileName) {
            return $Matches[1].ToLowerInvariant()
        }
    }
    throw "No SHA-256 entry for '$FileName' in the checksum source."
}

<#
.SYNOPSIS
    Compare a downloaded file's SHA-256 with the expected digest and throw
    before the file is executed on mismatch.
#>
function Assert-FileSha256 {
    param(
        [Parameter(Mandatory)][string]$Path,
        [Parameter(Mandatory)][string]$ExpectedSha256
    )

    if ($ExpectedSha256 -notmatch '^[0-9a-fA-F]{64}$') {
        throw "Expected checksum '$ExpectedSha256' is not a 64-hex SHA-256 digest."
    }
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $stream = [System.IO.File]::OpenRead($Path)
        try {
            $hashBytes = $sha.ComputeHash($stream)
        } finally {
            $stream.Dispose()
        }
    } finally {
        $sha.Dispose()
    }
    $actual = ([System.BitConverter]::ToString($hashBytes) -replace '-', '').ToLowerInvariant()
    if ($actual -ne $ExpectedSha256.ToLowerInvariant()) {
        throw "SHA-256 mismatch for '$Path': expected $ExpectedSha256, got $actual."
    }
    return $actual
}

<#
.SYNOPSIS
    Map a CircleCI node to its pr-check slice. Pure: the node values come in as
    strings (CIRCLE_NODE_INDEX / CIRCLE_NODE_TOTAL). A numeric total of 3 splits
    the work: node 0 runs ci-rust-checks, node 1 runs ci-tests-a and node 2
    runs ci-tests-b. ci-frontend runs on Linux in
    .github/workflows/frontend-check.yml, not on CircleCI. Any other split total throws, so a parallelism change can never
    silently drop a slice. A missing, non-numeric or 1 total runs the full 'ci'
    slice.
#>
function Get-CiSliceForNode {
    param(
        [AllowEmptyString()][string]$NodeIndex,
        [AllowEmptyString()][string]$NodeTotal
    )

    $total = 0
    if (-not [int]::TryParse($NodeTotal, [ref]$total) -or $total -le 1) {
        return 'ci'
    }
    if ($total -ne 3) {
        throw "CIRCLE_NODE_TOTAL=$total is not supported: pr-check splits over exactly 3 nodes."
    }
    $index = 0
    if (-not [int]::TryParse($NodeIndex, [ref]$index)) {
        throw "CIRCLE_NODE_INDEX '$NodeIndex' is not an integer (CIRCLE_NODE_TOTAL=$total)."
    }
    switch ($index) {
        0 { return 'ci-rust-checks' }
        1 { return 'ci-tests-a' }
        2 { return 'ci-tests-b' }
        default { throw "No CI slice for node $index of ${total}: only nodes 0 to 2 are defined." }
    }
}

<#
.SYNOPSIS
    Decide whether a main/master or merge-queue push can skip the full checks
    because a parent commit with the same git tree already passed pr-check.
    Pure: the caller supplies the HEAD tree and, per parent, its Sha, Tree and
    the state of its 'ci/circleci: pr-check' commit status ('' when absent).
    Anything unexpected runs the full checks.
#>
function Get-ProvenTreeDecision {
    param(
        [AllowEmptyString()][string]$HeadTree,
        [AllowNull()][AllowEmptyCollection()][object[]]$Parents
    )

    if ([string]::IsNullOrWhiteSpace($HeadTree)) {
        return [pscustomobject]@{ Skip = $false; Reason = 'HEAD tree is unknown: running full checks.' }
    }
    $parentList = @($Parents | Where-Object { $null -ne $_ })
    if ($parentList.Count -eq 0) {
        return [pscustomobject]@{ Skip = $false; Reason = 'HEAD has no parent commit: running full checks.' }
    }
    $matching = @($parentList | Where-Object { [string]$_.Tree -eq $HeadTree })
    if ($matching.Count -eq 0) {
        return [pscustomobject]@{ Skip = $false; Reason = "No parent has tree ${HeadTree}: running full checks." }
    }
    foreach ($parent in $matching) {
        if ([string]$parent.PrCheckState -eq 'success') {
            return [pscustomobject]@{ Skip = $true; Reason = "tree ${HeadTree} already passed pr-check on $($parent.Sha)." }
        }
    }
    $states = @($matching | ForEach-Object {
        $state = [string]$_.PrCheckState
        if ([string]::IsNullOrWhiteSpace($state)) { $state = 'missing' }
        "$($_.Sha)=$state"
    })
    return [pscustomobject]@{ Skip = $false; Reason = "Parent with tree ${HeadTree} has no successful pr-check status ($($states -join ', ')): running full checks." }
}

<#
.SYNOPSIS
    Reduce a commit's GitHub statuses (newest first, as the API returns them) to
    one pr-check state. Each CircleCI job reports under its own target_url, and
    a branch-push pipeline halts green under the same context while the PR
    pipeline may still be running or failed. So the latest status of EVERY job
    must be success. Returns 'success', the first non-success state found, or ''
    when no job reported pr-check.
#>
function Get-PrCheckAggregateState {
    param(
        [AllowNull()][AllowEmptyCollection()][object[]]$Statuses,
        [string]$Context = 'ci/circleci: pr-check'
    )

    $latestByJob = [ordered]@{}
    foreach ($status in @($Statuses | Where-Object { $null -ne $_ })) {
        if ([string]$status.context -ne $Context) { continue }
        $job = [string]$status.target_url
        if (-not $latestByJob.Contains($job)) { $latestByJob[$job] = [string]$status.state }
    }
    if ($latestByJob.Count -eq 0) { return '' }
    foreach ($state in $latestByJob.Values) {
        if ($state -ne 'success') { return $state }
    }
    return 'success'
}

<#
.SYNOPSIS
    Distinct target_url values of a commit's statuses for one context, newest
    first. Each CircleCI job reports under its own target_url.
#>
function Get-PrCheckJobUrls {
    param(
        [AllowNull()][AllowEmptyCollection()][object[]]$Statuses,
        [string]$Context = 'ci/circleci: pr-check'
    )

    $urls = [System.Collections.Generic.List[string]]::new()
    foreach ($status in @($Statuses | Where-Object { $null -ne $_ })) {
        if ([string]$status.context -ne $Context) { continue }
        $url = [string]$status.target_url
        if (-not $urls.Contains($url)) { $urls.Add($url) }
    }
    return $urls.ToArray()
}

# Name of the config.yml step that runs a node's local-check slice. A job that
# halted at a gate (budget-off, docs-only, proven tree, out of scope) never
# reaches it.
$PrCheckSliceStepName = "Provision pinned toolchain, run this node's local-check slice, prepare the target cache"

<#
.SYNOPSIS
    Workflow and job ids from a pr-check status target_url of the form
    https://app.circleci.com/workflow/<uuid>/job/<uuid>. $null for any other
    shape, which the proven-tree gate treats as no evidence.
#>
function Get-CircleJobRefFromStatusUrl {
    param([AllowEmptyString()][string]$Url)

    $uuid = '[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}'
    if ($Url -cmatch "^https://app\.circleci\.com/workflow/($uuid)/job/($uuid)\z") {
        return [pscustomobject]@{ WorkflowId = $Matches[1]; JobId = $Matches[2] }
    }
    return $null
}

<#
.SYNOPSIS
    True only when a CircleCI v1.1 job record proves that pr-check ran every
    node's slice on $Sha: it is the pr-check job $JobId of workflow
    $WorkflowId at that revision, it succeeded ('fixed' is a success after a
    red build), and the slice step has exactly one successful action per node.
    A green status alone is not proof, because every gate halt reports success.
    Anything missing or unexpected returns false.
#>
function Test-PrCheckJobRanAllSlices {
    param(
        [AllowNull()][object]$Job,
        [Parameter(Mandatory)][string]$Sha,
        [Parameter(Mandatory)][string]$JobId,
        [Parameter(Mandatory)][string]$WorkflowId,
        [string]$StepName = $PrCheckSliceStepName
    )

    if ($null -eq $Job) { return $false }
    try {
        if ([string]$Job.vcs_revision -cne $Sha) { return $false }
        if ([string]$Job.status -cnotin @('success', 'fixed')) { return $false }
        if ([string]$Job.workflows.job_id -cne $JobId) { return $false }
        if ([string]$Job.workflows.workflow_id -cne $WorkflowId) { return $false }
        if ([string]$Job.workflows.job_name -cne 'pr-check') { return $false }
        $nodes = 0
        if (-not [int]::TryParse([string]$Job.parallel, [ref]$nodes) -or $nodes -lt 1) { return $false }
        $steps = @(@($Job.steps) | Where-Object { $null -ne $_ -and [string]$_.name -ceq $StepName })
        if ($steps.Count -ne 1) { return $false }
        $actions = @(@($steps[0].actions) | Where-Object { $null -ne $_ })
        if ($actions.Count -ne $nodes) { return $false }
        for ($node = 0; $node -lt $nodes; $node++) {
            $ran = @($actions | Where-Object { [string]$_.index -ceq [string]$node -and [string]$_.status -ceq 'success' })
            if ($ran.Count -ne 1) { return $false }
        }
        return $true
    } catch {
        return $false
    }
}

<#
.SYNOPSIS
    True when the pr-check job behind a status target_url ran every node's
    slice on $Sha. $Fetch reads a CircleCI API URL and returns the parsed JSON.
    The v2 workflow read maps the job id in the URL to a job number in the
    pinned $Project; the v1.1 job read gives the per-node steps. A URL of any
    other shape, or any read that fails, is not evidence.
#>
function Test-PrCheckJobEvidence {
    param(
        [AllowEmptyString()][string]$Url,
        [Parameter(Mandatory)][string]$Sha,
        [Parameter(Mandatory)][string]$Project,
        [Parameter(Mandatory)][scriptblock]$Fetch
    )

    $ref = Get-CircleJobRefFromStatusUrl -Url $Url
    if ($null -eq $ref) { return $false }
    try {
        $workflowJobs = & $Fetch "https://circleci.com/api/v2/workflow/$($ref.WorkflowId)/job"
        $match = @(@($workflowJobs.items) | Where-Object {
            $null -ne $_ -and [string]$_.id -ceq $ref.JobId -and [string]$_.name -ceq 'pr-check' -and [string]$_.project_slug -ceq $Project
        })
        if ($match.Count -ne 1) { return $false }
        $jobNumber = 0
        if (-not [int]::TryParse([string]$match[0].job_number, [ref]$jobNumber) -or $jobNumber -lt 1) { return $false }
        $job = & $Fetch "https://circleci.com/api/v1.1/project/$Project/$jobNumber"
    } catch {
        return $false
    }
    return (Test-PrCheckJobRanAllSlices -Job $job -Sha $Sha -JobId $ref.JobId -WorkflowId $ref.WorkflowId)
}

<#
.SYNOPSIS
    Proven-tree state of a PR head from its GitHub statuses: the blocking
    Get-PrCheckAggregateState value when not every pr-check job is green,
    'success' when one of those jobs provably ran every slice on $Sha, and
    'unproven' otherwise (green only from gate halts, or nothing checkable).
#>
function Get-PrCheckEvidenceState {
    param(
        [AllowNull()][AllowEmptyCollection()][object[]]$Statuses,
        [Parameter(Mandatory)][string]$Sha,
        [Parameter(Mandatory)][string]$Project,
        [Parameter(Mandatory)][scriptblock]$Fetch
    )

    $state = Get-PrCheckAggregateState -Statuses $Statuses
    if ($state -ne 'success') { return $state }
    foreach ($url in (Get-PrCheckJobUrls -Statuses $Statuses)) {
        if (Test-PrCheckJobEvidence -Url $url -Sha $Sha -Project $Project -Fetch $Fetch) { return 'success' }
    }
    return 'unproven'
}

<#
.SYNOPSIS
    Extract owner/repo from a GitHub remote URL (https, token-in-URL https,
    ssh:// or scp-style git@github.com:owner/repo). Returns '' for anything else.
#>
function Get-GitHubRepoFromRemote {
    param([AllowEmptyString()][string]$Url)

    if ($Url -match '^(?:https?://(?:[^@/]+@)?github\.com/|ssh://(?:[^@/]+@)?github\.com/|(?:[^@/]+@)?github\.com:)([^/\s]+)/([^/\s]+?)(?:\.git)?/?$') {
        return "$($Matches[1])/$($Matches[2])"
    }
    return ''
}

<#
.SYNOPSIS
    ISO 8601 year-week stamp (for example 2026-W50) of a date, used by the weekly
    CircleCI target cache key. Pure: only the date passed in is read. The year is
    the year of the week's Thursday, so a late-December or early-January date can
    belong to the neighbouring year.
#>
function Get-IsoWeekStamp {
    param([Parameter(Mandatory)][datetime]$Date)

    $day = $Date.Date
    $isoDayOfWeek = [int]$day.DayOfWeek
    if ($isoDayOfWeek -eq 0) { $isoDayOfWeek = 7 }
    # The ISO week containing a date is identified by its Thursday.
    $thursday = $day.AddDays(4 - $isoDayOfWeek)
    $week = [System.Globalization.CultureInfo]::InvariantCulture.Calendar.GetWeekOfYear(
        $thursday,
        [System.Globalization.CalendarWeekRule]::FirstFourDayWeek,
        [System.DayOfWeek]::Monday)
    return ('{0:0000}-W{1:00}' -f $thursday.Year, $week)
}

<#
.SYNOPSIS
    Scope segment of the Cargo target cache key (.circleci-cache-scope): 'main'
    only on a non-PR push to main (case-sensitive, like the git branch name);
    every other branch, master included, gets 'branch:<name>'. master has no
    branch protection here, so it must not write caches that main restores. The gate step writes the
    result to .circleci-cache-scope and a constant 'main' to
    .circleci-cache-scope-main, so the scope checksum sits before every other
    key segment and main never restores a cache a branch saved.
#>
function Get-TargetCacheScope {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$Branch,
        [Parameter(Mandatory)][AllowEmptyString()][string]$PrUrl
    )

    if ([string]::IsNullOrWhiteSpace($PrUrl) -and $Branch -ceq 'main') {
        return 'main'
    }
    return 'branch:' + $Branch
}

<#
.SYNOPSIS
    Build-script segment of the Cargo target cache key
    (.circleci-cache-buildrs). For every tracked path whose file name is
    exactly Cargo.toml: an explicit 'build = <value>' line in the manifest
    text wins and is emitted as '<manifest>: build = <value>'; otherwise a
    tracked build.rs directly beside the manifest is emitted. Only a build.rs
    next to a Cargo.toml counts, so a source module such as
    src/commands/usage_spend/build.rs never appears. Lines sort ordinally and
    join with LF; 'none' when no manifest has a build script. Adding or
    removing a build script changes a crate's build hash without touching
    Cargo.lock or a manifest (#1255), so this segment makes such a change miss
    the cache instead of restoring a stale state.
#>
function Get-BuildScriptStamp {
    param(
        [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$TrackedFiles,
        [Parameter(Mandatory)][hashtable]$ManifestText
    )

    $trackedSet = @{}
    foreach ($file in $TrackedFiles) { $trackedSet[$file] = $true }
    $lines = New-Object System.Collections.Generic.List[string]
    foreach ($path in $TrackedFiles) {
        if ($path.Split('/')[-1] -cne 'Cargo.toml') { continue }
        $text = ''
        if ($ManifestText.Contains($path)) { $text = [string]$ManifestText[$path] }
        # Only the [package] table's own build key counts, not one under
        # [package.metadata] or another table. The header may carry spaces and a
        # trailing comment. A line scan, not a TOML parser: Windows PowerShell
        # has none, and the repo takes no new dependency for this.
        $packageMatch = [regex]::Match($text, '(?ms)^[ \t]*\[[ \t]*package[ \t]*\][ \t]*(?:#[^\r\n]*)?\r?$(.*?)(?=^[ \t]*\[|\z)')
        $packageText = ''
        if ($packageMatch.Success) { $packageText = $packageMatch.Groups[1].Value }
        $buildMatch = [regex]::Match($packageText, '(?m)^[ \t]*build[ \t]*=[ \t]*(.+?)\s*$')
        if ($buildMatch.Success) {
            $lines.Add($path + ': build = ' + $buildMatch.Groups[1].Value.Trim())
            continue
        }
        $dir = $path.Substring(0, $path.Length - 'Cargo.toml'.Length).TrimEnd('/')
        $candidate = 'build.rs'
        if ($dir.Length -gt 0) { $candidate = $dir + '/build.rs' }
        if ($trackedSet.Contains($candidate)) { $lines.Add($candidate) }
    }
    if ($lines.Count -eq 0) { return ("none`n") }
    $sorted = [string[]]$lines.ToArray()
    [Array]::Sort($sorted, [System.StringComparer]::Ordinal)
    return ([string]::Join("`n", $sorted) + "`n")
}

<#
.SYNOPSIS
    Get-BuildScriptStamp for a real checkout: the tracked file list and the
    text of every tracked Cargo.toml come from git -C $Root ls-files -z and
    [System.IO.File]::ReadAllText. Throws when git fails.
#>
function Get-BuildScriptStampFromRepo {
    param([Parameter(Mandatory)][string]$Root)

    # -z: with the default core.quotePath, a non-ASCII path prints quoted, and
    # its file name would no longer read as Cargo.toml (same as Get-SourceManifestPaths).
    # Read git's stdout as UTF-8 directly: Windows PowerShell decodes native
    # output with the console code page, which garbles non-ASCII paths.
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = 'git'
    $startInfo.Arguments = '-C "' + $Root + '" ls-files -z'
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.StandardOutputEncoding = New-Object System.Text.UTF8Encoding($false)
    $process = [System.Diagnostics.Process]::Start($startInfo)
    $output = $process.StandardOutput.ReadToEnd()
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "git -C $Root ls-files failed with exit code $($process.ExitCode)" }
    $tracked = @($output.Split([char]0) | Where-Object { -not [string]::IsNullOrEmpty($_) })
    $manifestText = @{}
    foreach ($path in $tracked) {
        if ($path.Split('/')[-1] -cne 'Cargo.toml') { continue }
        $manifestText[$path] = [System.IO.File]::ReadAllText((Join-Path $Root $path))
    }
    return (Get-BuildScriptStamp -TrackedFiles ([string[]]$tracked) -ManifestText $manifestText)
}

# Epoch segment of the Cargo target cache key (.circleci-cache-epoch). Target
# keys are immutable, and restore takes the newest key under the week prefix, so
# 'base' saves once per week and a new epoch saves a fresh state. A main push
# gets a unique epoch (UTC time to the minute plus the CircleCI build number)
# when its Rust compile step ran past its limit or when -RefreshCheck is set
# (the proven-tree gate sent the node here to check the cache age): the
# restored cache has fallen far enough behind main that a new upload pays for
# itself, and every slow or checking main run saves, not just the first in a
# block. Other branches always get 'base', master included: it saves in
# branch scope, so a unique epoch there would save on every slow build. The limits sit between the fresh and
# stale runs. Clippy took 40-55 s fresh and 110-170 s stale (2026-12-09). The
# test build took 55-61 s fresh and 108-186 s stale once the week cache aged
# (2026-12-10). Its old 220 s limit sat above every stale run, so node 1 never
# refreshed.
$script:TargetCacheRefreshLimits = @{
    'ci-rust-checks'     = @{ Step = 'Rust clippy (workspace)'; Seconds = 90 }
    'ci-tests-a' = @{ Step = 'Rust test build (workspace)'; Seconds = 90 }
    'ci-tests-b'      = @{ Step = 'Rust test build (workspace)'; Seconds = 90 }
}

# Seconds for one step in a step-timings-<slice>.txt text, or $null when absent.
# local-check.ps1 writes invariant, ungrouped decimals ("1234.5").
function Get-StepTimingSeconds {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$TimingsText,
        [Parameter(Mandatory)][string]$Step
    )
    $match = [regex]::Match($TimingsText, '(?m)^' + [regex]::Escape($Step) + '\s+([0-9]+(?:\.[0-9]+)?)\s*$')
    if (-not $match.Success) { return $null }
    return [double]::Parse($match.Groups[1].Value, [System.Globalization.CultureInfo]::InvariantCulture)
}

function Get-TargetCacheEpoch {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$Branch,
        [Parameter(Mandatory)][AllowEmptyString()][string]$Slice,
        [Parameter(Mandatory)][AllowEmptyString()][string]$TimingsText,
        [Parameter(Mandatory)][datetime]$UtcNow,
        [switch]$RefreshCheck,
        [AllowEmptyString()][string]$BuildNumber = ''
    )
    if ($Branch -cne 'main' -or -not $script:TargetCacheRefreshLimits.ContainsKey($Slice)) { return 'base' }
    $limit = $script:TargetCacheRefreshLimits[$Slice]
    $seconds = Get-StepTimingSeconds -TimingsText $TimingsText -Step $limit.Step
    if (-not $RefreshCheck -and ($null -eq $seconds -or $seconds -le $limit.Seconds)) { return 'base' }
    $culture = [System.Globalization.CultureInfo]::InvariantCulture
    if ([string]::IsNullOrWhiteSpace($BuildNumber)) {
        return $UtcNow.ToString('yyyy-MM-dd-HHmmss', $culture)
    }
    return ('{0}-j{1}' -f $UtcNow.ToString('yyyy-MM-dd-HHmm', $culture), $BuildNumber)
}

<#
.SYNOPSIS
    Decide whether this node saves its own target cache. 'main' scope and
    slices outside $script:TargetCacheRefreshLimits always save. A branch node
    saves only when its compile step ran past the same limit the epoch uses;
    a fast or unmeasured build skips, so small PRs pay no save time and add no
    storage. The provision step writes the answer to .circleci-target-save and
    a later step halts before the save on 'skip'.
#>
function Get-TargetCacheSaveDecision {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$Scope,
        [Parameter(Mandatory)][AllowEmptyString()][string]$Slice,
        [Parameter(Mandatory)][AllowEmptyString()][string]$TimingsText
    )
    if ($Scope -ceq 'main' -or -not $script:TargetCacheRefreshLimits.ContainsKey($Slice)) { return 'save' }
    $limit = $script:TargetCacheRefreshLimits[$Slice]
    $seconds = Get-StepTimingSeconds -TimingsText $TimingsText -Step $limit.Step
    if ($null -eq $seconds -or $seconds -le $limit.Seconds) { return 'skip' }
    return 'save'
}

<#
.SYNOPSIS
    Per-slice choice when the proven-tree gate skips a main push: a slice that
    refreshes the target cache (a key of $RefreshLimits, the
    $script:TargetCacheRefreshLimits table) runs a cache-age check instead of
    halting; every other slice halts exactly as before.
#>
function Get-ProvenSkipSliceAction {
    param(
        [Parameter(Mandatory)][AllowEmptyString()][string]$Slice,
        [Parameter(Mandatory)][hashtable]$RefreshLimits
    )

    if ($RefreshLimits.ContainsKey($Slice)) { return 'refresh-check' }
    return 'halt'
}

<#
.SYNOPSIS
    True only when the gate wrote .circleci-refresh-check for this very job: a
    main push that is not a PR build (master and merge-queue builds never
    refresh), with marker text equal to the
    non-empty CIRCLE_WORKFLOW_JOB_ID. A marker committed to the tree cannot know
    that id, so it never turns the cache-age halt on.
#>
function Test-RefreshCheckMarker {
    param(
        [AllowNull()][AllowEmptyString()][string]$MarkerText,
        [AllowEmptyString()][string]$JobId = '',
        [AllowEmptyString()][string]$Branch = '',
        [AllowEmptyString()][string]$PrUrl = ''
    )

    if ($Branch -cne 'main' -or -not [string]::IsNullOrWhiteSpace($PrUrl)) { return $false }
    if ([string]::IsNullOrWhiteSpace($JobId) -or $null -eq $MarkerText) { return $false }
    return ($MarkerText.Trim() -ceq $JobId)
}

<#
.SYNOPSIS
    True only when a target/.circleci-cache-stamp text parses as a UTC time in
    the same UTC date and 6-hour block (floor(hour/6)) as $UtcNow. Missing,
    unreadable or unparseable stamp text is stale. $UtcNow is already UTC.
#>
function Test-TargetCacheStampFresh {
    param(
        [AllowNull()][AllowEmptyString()][string]$StampText,
        [Parameter(Mandatory)][datetime]$UtcNow
    )

    if ([string]::IsNullOrWhiteSpace($StampText)) { return $false }
    try {
        $stamp = [datetimeoffset]::Parse(
            $StampText.Trim(),
            [System.Globalization.CultureInfo]::InvariantCulture,
            [System.Globalization.DateTimeStyles]::RoundtripKind)
    } catch {
        return $false
    }
    $stampUtc = $stamp.UtcDateTime
    if ($stampUtc.Date -ne $UtcNow.Date) { return $false }
    return ([math]::Floor($stampUtc.Hour / 6) -eq [math]::Floor($UtcNow.Hour / 6))
}

# One row of setup-timings-<slice>.txt: name padded to 32 columns, seconds to one decimal.
function Format-SetupTimingLine {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][double]$Seconds
    )
    $secondsText = [math]::Round($Seconds, 1).ToString('0.0', [System.Globalization.CultureInfo]::InvariantCulture)
    return ('{0,-32} {1,8}' -f $Name, $secondsText)
}

# One row of step-timings-<slice>.txt, the same shape local-check.ps1's
# Write-StepTimings writes: name padded to 48 columns, seconds to one decimal.
function Format-StepTimingLine {
    param(
        [Parameter(Mandatory)][string]$Name,
        [Parameter(Mandatory)][double]$Seconds
    )
    $secondsText = [math]::Round($Seconds, 1).ToString('0.0', [System.Globalization.CultureInfo]::InvariantCulture)
    return ('{0,-48} {1,10}' -f $Name, $secondsText)
}

<#
.SYNOPSIS
    Parse libtest --format json output (one JSON object per line) into rows for
    the per-test timing report: every "type":"test" event "ok" or "failed"
    that carries exec_time, in file order. exec_time may be a JSON number of
    seconds or a string like "0.000s"; both normalize to seconds. Suite events,
    started/ignored/bench tests, lines without exec_time and non-JSON lines are
    skipped.
#>
function Get-TestTimeRows {
    param([AllowNull()][AllowEmptyCollection()][string[]]$Lines)

    $rows = [System.Collections.Generic.List[object]]::new()
    $invariant = [System.Globalization.CultureInfo]::InvariantCulture
    foreach ($line in @($Lines)) {
        if ($null -eq $line) { continue }
        $text = [string]$line
        if ($text -notmatch '"type"\s*:\s*"test"') { continue }
        if ($text -notmatch 'exec_time') { continue }
        try {
            $entry = $text | ConvertFrom-Json
            if ($null -eq $entry -or [string]$entry.type -cne 'test') { continue }
            if ([string]$entry.event -cnotin @('ok', 'failed')) { continue }
            $seconds = $null
            $rawTime = $entry.exec_time
            if ($rawTime -is [double] -or $rawTime -is [single] -or $rawTime -is [decimal] -or
                $rawTime -is [int] -or $rawTime -is [long]) {
                $seconds = [double]$rawTime
            } elseif ($null -ne $rawTime) {
                $rawText = ([string]$rawTime).Trim()
                if ($rawText.EndsWith('s')) { $rawText = $rawText.Substring(0, $rawText.Length - 1) }
                $parsed = 0.0
                if ([double]::TryParse($rawText, [System.Globalization.NumberStyles]::Float, $invariant, [ref]$parsed)) {
                    $seconds = $parsed
                }
            }
            if ($null -eq $seconds) { continue }
            $rows.Add([pscustomobject]@{
                Name    = [string]$entry.name
                Seconds = [double]$seconds
                Event   = [string]$entry.event
            })
        } catch { continue }
    }
    return $rows.ToArray()
}

<#
.SYNOPSIS
    Render Get-TestTimeRows output as the per-test timing table: a header, a
    column row, up to $Top rows of "seconds  test-name" sorted slowest first,
    and a summary with the total exec_time and the count over one second. The
    caller prints the lines and writes the same text to test-times-<slice>.txt.
#>
function Format-TestTimeTable {
    param(
        [Parameter(Mandatory)][AllowEmptyCollection()][object[]]$Rows,
        [int]$Top = 30
    )

    $invariant = [System.Globalization.CultureInfo]::InvariantCulture
    $rowList = @($Rows | Where-Object { $null -ne $_ })
    $sorted = @($rowList | Sort-Object { [double]$_.Seconds } -Descending)
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add("per-test exec_time in seconds (slowest first, top $Top of $($rowList.Count))")
    $lines.Add(('seconds'.PadLeft(10)) + '  test')
    foreach ($row in @($sorted | Select-Object -First $Top)) {
        $secondsText = ([double]$row.Seconds).ToString('0.000', $invariant)
        $lines.Add($secondsText.PadLeft(10) + '  ' + [string]$row.Name)
    }
    $total = 0.0
    $overOne = 0
    foreach ($row in $rowList) {
        $total += [double]$row.Seconds
        if ([double]$row.Seconds -gt 1) { $overOne++ }
    }
    $lines.Add('total exec_time ' + $total.ToString('0.0', $invariant) + 's across ' + $rowList.Count + ' tests; ' + $overOne + ' over 1s')
    return $lines.ToArray()
}

# rustc keeps each crate's incremental state in sessions named
# s-<start time in base-36 microseconds>-<random>-<svh>, with s-<time>-<random>.lock
# beside each (s-...-working while a build runs). It loads only the newest
# finalized session, and every build leaves the previous one behind, which nearly
# doubled the cached target: node 1 went from 7.7 GB to 5.2 GB and its upload from
# 2.2 GiB to 1.3 GiB without them (job 2450). Names in, names to remove out.
function ConvertFrom-Base36 {
    param([Parameter(Mandatory)][string]$Text)
    $digits = '0123456789abcdefghijklmnopqrstuvwxyz'
    $value = [decimal]0
    foreach ($ch in $Text.ToCharArray()) {
        $digit = $digits.IndexOf($ch)
        if ($digit -lt 0) { throw "'$Text' is not lowercase base 36." }
        $value = $value * 36 + $digit
    }
    return $value
}

function Select-StaleIncrementalSessions {
    param([AllowEmptyCollection()][string[]]$Names = @())
    $sessions = @(foreach ($name in $Names) {
        if ($name -cmatch '^s-([0-9a-z]+)-([0-9a-z]+)-([0-9a-z]+)$' -and $Matches[3] -ne 'working') {
            [pscustomobject]@{ Name = $name; Start = (ConvertFrom-Base36 $Matches[1]); Lock = "s-$($Matches[1])-$($Matches[2]).lock" }
        }
    })
    if ($sessions.Count -le 1) { return @() }
    $newest = ($sessions | Sort-Object Start -Descending)[0].Name
    $stale = foreach ($session in $sessions) {
        if ($session.Name -eq $newest) { continue }
        $session.Name
        if ($Names -contains $session.Lock) { $session.Lock }
    }
    return @($stale)
}

# CircleCI only, right before the target cache is saved: deletes the stale
# sessions chosen above. The helper tests and local-check never call it.
function Remove-StaleIncrementalSessions {
    param([Parameter(Mandatory)][string]$IncrementalDir)
    if (-not (Test-Path -LiteralPath $IncrementalDir -PathType Container)) { return 0 }
    $removed = 0
    foreach ($crate in Get-ChildItem -LiteralPath $IncrementalDir -Directory) {
        $names = @(Get-ChildItem -LiteralPath $crate.FullName -Force | ForEach-Object { $_.Name })
        foreach ($name in @(Select-StaleIncrementalSessions -Names $names)) {
            Remove-Item -LiteralPath (Join-Path $crate.FullName $name) -Recurse -Force
            $removed++
        }
    }
    return $removed
}

# Workspace crate names for Remove-StaleWorkspaceOutputs, read from
# 'cargo metadata --no-deps --format-version 1' so a crate added to the
# workspace (the upcoming split crates) is pruned without a script edit.
# Only lib, bin and example target names are kept (see
# Get-WorkspaceCrateNamesFromMetadata); each name gets the '-' to '_' mapping
# rustc applies to crate names.
# Throws when cargo fails or lists no prunable targets: the caller falls back to the
# built-in list and logs why, so this never fails the job on its own.
function Get-WorkspaceCrateNames {
    param([Parameter(Mandatory)][string]$RepoRoot)

    # Same ProcessStartInfo pattern as Get-BuildScriptStampFromRepo: git and
    # cargo resolve through PATH, stdout is read as UTF-8, stderr is inherited
    # so diagnostics reach the job log and can never fill a pipe buffer.
    $startInfo = New-Object System.Diagnostics.ProcessStartInfo
    $startInfo.FileName = 'cargo'
    $startInfo.Arguments = 'metadata --no-deps --format-version 1'
    $startInfo.WorkingDirectory = $RepoRoot
    $startInfo.UseShellExecute = $false
    $startInfo.CreateNoWindow = $true
    $startInfo.RedirectStandardOutput = $true
    $startInfo.StandardOutputEncoding = New-Object System.Text.UTF8Encoding($false)
    $process = [System.Diagnostics.Process]::Start($startInfo)
    $output = $process.StandardOutput.ReadToEnd()
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "cargo metadata --no-deps failed with exit code $($process.ExitCode)" }
    return Get-WorkspaceCrateNamesFromMetadata -MetadataJson $output
}

# Library, binary and example targets only. A build script's outputs are not
# rewritten when codexbar rebuilds, and test or bench targets can share a
# third-party crate's name, so pruning by those names would delete live files.
function Get-WorkspaceCrateNamesFromMetadata {
    param([AllowEmptyString()][string]$MetadataJson)

    $metadata = $null
    if (-not [string]::IsNullOrWhiteSpace($MetadataJson)) { $metadata = $MetadataJson | ConvertFrom-Json }
    if ($null -eq $metadata) { throw 'cargo metadata returned no JSON.' }

    $prunableKinds = @('lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro', 'bin', 'example')
    $names = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($package in @($metadata.packages)) {
        foreach ($target in @($package.targets)) {
            $name = [string]$target.name
            $kinds = @($target.kind | ForEach-Object { [string]$_ })
            $prunable = @($kinds | Where-Object { $prunableKinds -contains $_ }).Count -gt 0
            if ($prunable -and -not [string]::IsNullOrWhiteSpace($name)) {
                [void]$names.Add($name.Replace('-', '_'))
            }
        }
    }
    if ($names.Count -eq 0) { throw 'cargo metadata listed no workspace targets.' }
    $sorted = [string[]]$names
    [Array]::Sort($sorted, [System.StringComparer]::Ordinal)
    return $sorted
}

# CircleCI only, right before the target cache is saved, next to
# Remove-StaleIncrementalSessions: when this job rebuilt the codexbar library
# (its .fingerprint/codexbar-<hash>/lib-codexbar entry written at or after the job start), every
# current workspace output was rewritten too, so older generations of the
# workspace crates' deps/examples outputs and incremental folders are dead
# weight in the saved cache (the cache grew 1.3 -> 3.3 GiB on stale rlibs).
# Deletes only names matching the workspace output shapes with an mtime older
# than the job start; registry crates in deps, build/, .fingerprint/ and
# anything written during this job are never touched. Deleting an output is
# always safe (cargo rebuilds it), it only costs time, so the trigger keeps
# the prune off jobs that did not rebuild. Per-item failures skip that item.
#
# -WorkspaceCrateNames carries the crate names the patterns match, normally
# from Get-WorkspaceCrateNames (cargo metadata) gathered once by the caller.
# An empty or missing list falls back to the crates the prune covered before
# the names came from the workspace, so the prune never goes blind.
function Remove-StaleWorkspaceOutputs {
    param(
        [Parameter(Mandatory)][string]$TargetDebugDir,
        [Parameter(Mandatory)][datetime]$JobStartUtc,
        [AllowNull()][AllowEmptyCollection()][string[]]$WorkspaceCrateNames = @()
    )

    $result = [pscustomobject]@{ Triggered = $false; FilesRemoved = 0; DirsRemoved = 0; BytesRemoved = [long]0 }
    $depsDir = Join-Path $TargetDebugDir 'deps'
    if (-not [System.IO.Directory]::Exists($depsDir)) { return $result }

    # Only the library unit writes .fingerprint/codexbar-<hash>/lib-codexbar; the
    # lib test, binary and binary test write test-lib-, bin- and test-bin-codexbar.
    # (In clippy's check mode every target's output is named libcodexbar-*.rmeta,
    # so the output names can't tell the library apart.)
    $triggered = $false
    $fingerprintDir = Join-Path $TargetDebugDir '.fingerprint'
    if ([System.IO.Directory]::Exists($fingerprintDir)) {
        foreach ($unitDir in [System.IO.Directory]::GetDirectories($fingerprintDir)) {
            if ([System.IO.Path]::GetFileName($unitDir) -cnotmatch '^codexbar-[0-9a-f]{16}$') { continue }
            $libFingerprint = Join-Path $unitDir 'lib-codexbar'
            if ([System.IO.File]::Exists($libFingerprint) -and [System.IO.File]::GetLastWriteTimeUtc($libFingerprint) -ge $JobStartUtc) {
                $triggered = $true
                break
            }
        }
    }
    if (-not $triggered) { return $result }
    $result.Triggered = $true

    # The crate names come from the caller (cargo metadata over the workspace);
    # an empty list falls back to the crates the prune covered before the names
    # were read from the workspace. fake_* stays a wildcard so example targets
    # the metadata did not name are still covered.
    $crateNames = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
    foreach ($crateName in @($WorkspaceCrateNames)) {
        if ([string]::IsNullOrWhiteSpace($crateName)) { continue }
        [void]$crateNames.Add(([string]$crateName).Replace('-', '_'))
    }
    if ($crateNames.Count -eq 0) {
        [void]$crateNames.Add('codexbar')
        [void]$crateNames.Add('codexbar_desktop_tauri')
    }
    $nameList = [string[]]$crateNames
    [Array]::Sort($nameList, [System.StringComparer]::Ordinal)
    $nameAlt = (@($nameList | ForEach-Object { [regex]::Escape($_) })) -join '|'

    $depsPattern = "^(lib)?($nameAlt)-[0-9a-f]{16}\."
    $examplesPattern = "^($nameAlt|fake_[a-z0-9_]+)-[0-9a-f]{16}\."
    $incrementalPattern = "^($nameAlt|fake_[a-z0-9_]+)-[0-9a-z]+$"

    foreach ($file in [System.IO.Directory]::GetFiles($depsDir)) {
        $name = [System.IO.Path]::GetFileName($file)
        if ($name -cnotmatch $depsPattern) { continue }
        if ([System.IO.File]::GetLastWriteTimeUtc($file) -ge $JobStartUtc) { continue }
        try {
            $length = ([System.IO.FileInfo]::new($file)).Length
            [System.IO.File]::Delete($file)
            $result.FilesRemoved++
            $result.BytesRemoved += $length
        } catch { }
    }

    $examplesDir = Join-Path $TargetDebugDir 'examples'
    if ([System.IO.Directory]::Exists($examplesDir)) {
        foreach ($file in [System.IO.Directory]::GetFiles($examplesDir)) {
            $name = [System.IO.Path]::GetFileName($file)
            if ($name -cnotmatch $examplesPattern) { continue }
            if ([System.IO.File]::GetLastWriteTimeUtc($file) -ge $JobStartUtc) { continue }
            try {
                $length = ([System.IO.FileInfo]::new($file)).Length
                [System.IO.File]::Delete($file)
                $result.FilesRemoved++
                $result.BytesRemoved += $length
            } catch { }
        }
    }

    $incrementalDir = Join-Path $TargetDebugDir 'incremental'
    if ([System.IO.Directory]::Exists($incrementalDir)) {
        foreach ($dir in [System.IO.Directory]::GetDirectories($incrementalDir)) {
            $name = [System.IO.Path]::GetFileName($dir)
            if ($name -cnotmatch $incrementalPattern) { continue }
            if ([System.IO.Directory]::GetLastWriteTimeUtc($dir) -ge $JobStartUtc) { continue }
            $size = [long]0
            try {
                foreach ($inner in [System.IO.Directory]::EnumerateFiles($dir, '*', [System.IO.SearchOption]::AllDirectories)) {
                    try { $size += ([System.IO.FileInfo]::new($inner)).Length } catch { }
                }
            } catch { }
            try {
                [System.IO.Directory]::Delete($dir, $true)
                $result.DirsRemoved++
                $result.BytesRemoved += $size
            } catch { }
        }
    }

    return $result
}

# Byte size of what the target cache save carries, bucketed by top folder:
# deps, incremental, build and .fingerprint under target\debug plus 'other'
# for everything else (debug root files, examples, cargo timings, the source
# manifest, files outside debug). Diagnostics for the pre-save log line only:
# a missing dir reads as all zeros, unreadable entries are skipped, and a
# mid-walk failure keeps the buckets counted so far.
function Get-TargetCacheFolderSizes {
    param([Parameter(Mandatory)][string]$TargetDir)

    $buckets = [ordered]@{
        deps           = [long]0
        incremental    = [long]0
        build          = [long]0
        '.fingerprint' = [long]0
        other          = [long]0
    }
    if (-not [System.IO.Directory]::Exists($TargetDir)) { return $buckets }
    try {
        foreach ($file in [System.IO.Directory]::EnumerateFiles($TargetDir, '*', [System.IO.SearchOption]::AllDirectories)) {
            try {
                $size = ([System.IO.FileInfo]::new($file)).Length
            } catch { continue }
            $relative = $file.Substring($TargetDir.Length).TrimStart([char[]]@('\', '/'))
            $segments = $relative -split '[\\/]'
            $bucket = 'other'
            if ($segments.Count -ge 2 -and $segments[0] -ceq 'debug' -and $buckets.Contains($segments[1])) {
                $bucket = $segments[1]
            }
            $buckets[$bucket] += $size
        }
    } catch { }
    return $buckets
}

<#
.SYNOPSIS
    List the git-tracked source files a cargo freshness restore cares about,
    exactly as git prints them (forward slashes, NUL-separated so unusual
    names are never quoted). The pathspecs cover the Rust workspace crates,
    the vendored sources, a .cargo dir when present, and the two workspace
    manifests. Throws when git fails: an empty list must never pass for
    "nothing to restore".
#>
function Get-SourceManifestPaths {
    param([Parameter(Mandatory)][string]$RepoRoot)

    # These frontend files are embedded by the desktop crate with include_str!
    # (the three stylesheets in shell/flyout_window.rs, trayScale.ts in surface.rs).
    # They are listed one by one so that adding other frontend files never breaks the
    # file-set match; the tests fail when a new out-of-tree include appears.
    $output = @(& git -C $RepoRoot ls-files -z -- rust apps/desktop-tauri/src-tauri vendor .cargo Cargo.toml Cargo.lock apps/desktop-tauri/src/styles/tray-panel.css apps/desktop-tauri/src/styles/tokens-and-forms.css apps/desktop-tauri/src/surfaces/tray-card-dark.css apps/desktop-tauri/src/lib/trayScale.ts)
    if ($LASTEXITCODE -ne 0) {
        throw "git ls-files failed for '$RepoRoot' (exit code $LASTEXITCODE)."
    }
    $text = $output -join "`n"
    return @($text.Split([char]0) | Where-Object { -not [string]::IsNullOrEmpty($_) })
}

<#
.SYNOPSIS
    Lowercase hex SHA-256 of a file's bytes. Throws when the file cannot be
    read; callers decide whether that means skip or fail.
#>
function Get-FileSha256Hex {
    param([Parameter(Mandatory)][string]$Path)

    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $stream = [System.IO.File]::OpenRead($Path)
        try {
            $hashBytes = $sha.ComputeHash($stream)
        } finally {
            $stream.Dispose()
        }
    } finally {
        $sha.Dispose()
    }
    return ([System.BitConverter]::ToString($hashBytes) -replace '-', '').ToLowerInvariant()
}

<#
.SYNOPSIS
    Save each listed source file's SHA-256 and exact last-write UTC ticks to
    a manifest beside the cached build, one "hash<TAB>ticks<TAB>path" line
    per file after a "cbx-source-manifest v1" header. Paths that are missing,
    not regular files, or reparse points are skipped: a file we cannot hash
    must keep its checkout mtime so cargo still rebuilds it. The text goes to
    <ManifestPath>.tmp first (UTF-8 without BOM, LF endings), then replaces
    the target, so a crash never leaves a half-written manifest. Returns the
    number of file entries written.
#>
function Write-SourceManifest {
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][string]$ManifestPath,
        [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Paths
    )

    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add('cbx-source-manifest v1')
    $written = 0
    foreach ($path in $Paths) {
        if ([string]::IsNullOrEmpty($path)) { continue }
        $hash = $null
        $ticks = [long]0
        try {
            $full = Join-Path $RepoRoot $path
            if ([System.IO.File]::Exists($full)) {
                $attributes = [System.IO.File]::GetAttributes($full)
                if (($attributes -band [System.IO.FileAttributes]::ReparsePoint) -eq 0) {
                    $hash = Get-FileSha256Hex -Path $full
                    $ticks = [System.IO.File]::GetLastWriteTimeUtc($full).Ticks
                }
            }
        } catch {
            $hash = $null
        }
        if ($null -ne $hash) {
            $lines.Add("$hash`t$ticks`t$path")
            $written++
        }
    }
    $utf8NoBom = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText("$ManifestPath.tmp", (($lines -join "`n") + "`n"), $utf8NoBom)
    if ([System.IO.File]::Exists($ManifestPath)) { [System.IO.File]::Delete($ManifestPath) }
    [System.IO.File]::Move("$ManifestPath.tmp", $ManifestPath)
    return $written
}

<#
.SYNOPSIS
    Parse a source manifest written by Write-SourceManifest into an
    Ordinal (case-sensitive) map of path -> @{ Hash = <hex>; Ticks = <long> }.
    Returns $null for the whole manifest on any doubt: empty text, a wrong
    header, a malformed line, ticks outside the Int64 or DateTime range, or
    a duplicated path. Trailing empty lines are ignored.
#>
function Read-SourceManifest {
    param([AllowNull()][AllowEmptyString()][string]$Text)

    if ([string]::IsNullOrEmpty($Text)) { return $null }
    $lines = [System.Collections.Generic.List[string]]::new()
    foreach ($line in ($Text -split "`r?`n")) { $lines.Add([string]$line) }
    while ($lines.Count -gt 0 -and $lines[$lines.Count - 1].Length -eq 0) {
        $lines.RemoveAt($lines.Count - 1)
    }
    if ($lines.Count -eq 0 -or $lines[0] -cne 'cbx-source-manifest v1') { return $null }

    $entries = [System.Collections.Generic.Dictionary[string,object]]::new([System.StringComparer]::Ordinal)
    for ($i = 1; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        if ($line -cnotmatch '^[0-9a-f]{64}\t[0-9]{1,19}\t[^\t\r\n]+$') { return $null }
        $parts = $line -split "`t"
        if ($parts.Count -ne 3) { return $null }
        $ticks = [long]0
        if (-not [long]::TryParse($parts[1], [ref]$ticks)) { return $null }
        if ($ticks -lt [datetime]::MinValue.Ticks -or $ticks -gt [datetime]::MaxValue.Ticks) { return $null }
        $path = $parts[2]
        if ($entries.ContainsKey($path)) { return $null }
        $entries[$path] = @{ Hash = $parts[0]; Ticks = $ticks }
    }
    return $entries
}

<#
.SYNOPSIS
    Give each checkout source file back the mtime a cached build recorded for
    it, but only when the file's current SHA-256 still equals the saved hash:
    an unchanged file gets its old mtime so cargo sees it as fresh, a changed
    file keeps its checkout mtime so cargo rebuilds it. The manifest file is
    deleted as soon as it is read, before parsing, so it can never be
    restored twice or survive into a later save. Only paths from -Paths (the
    checkout's own list) are ever considered; manifest entries outside that
    list are ignored, and if a regular file was added or removed since the
    save, nothing is restored at all. Per-file failures skip that file with
    no rollback. When the file set matches, every ancestor folder of a listed
    path also gets an mtime back (deepest first): the max of its direct child
    files' post-restore mtimes and its child folders' new mtimes, so a build
    script watching a folder (cargo:rerun-if-changed=src) sees the same ages
    cargo recorded. A changed file keeps its checkout mtime, which is never
    older than the folder mtimes computed above it, so it still forces a
    rebuild.
    Returns Restored, Kept (paths that kept their checkout mtime), DirsRestored
    (ancestor folders whose mtime was set, 0 unless FileSetMatches), and the
    ManifestFound / ManifestValid / FileSetMatches flags.
#>
function Restore-SourceMtimes {
    param(
        [Parameter(Mandatory)][string]$RepoRoot,
        [Parameter(Mandatory)][string]$ManifestPath,
        [Parameter(Mandatory)][AllowEmptyCollection()][string[]]$Paths,
        # Folders are restored only inside these roots, where every tracked file
        # is in -Paths; ancestors of the single listed frontend files (apps,
        # apps/desktop-tauri/src, ...) hold files the manifest doesn't know.
        [string[]]$FolderRoots = @('rust', 'apps/desktop-tauri/src-tauri', 'vendor', '.cargo')
    )

    $manifestFound = [System.IO.File]::Exists($ManifestPath)
    $text = $null
    if ($manifestFound) {
        try {
            $text = [System.IO.File]::ReadAllText($ManifestPath)
        } catch {
            $text = $null
        }
        [System.IO.File]::Delete($ManifestPath)
    }
    $entries = Read-SourceManifest -Text $text
    $manifestValid = ($null -ne $entries)

    # A file added or removed since the save restores nothing. Macros that scan a
    # folder at compile time (fluent-templates' static_loader! over
    # rust/src/locale) pick up a new file that cargo's dep-info never listed, so
    # only the full rebuild is safe. Paths that are not regular files (missing,
    # directories, reparse points) were never recorded and are left out here too.
    $fileSetMatches = $false
    if ($manifestValid) {
        $fileSetMatches = $true
        $pathSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
        foreach ($path in $Paths) { if (-not [string]::IsNullOrEmpty($path)) { [void]$pathSet.Add($path) } }
        foreach ($key in $entries.Keys) {
            if (-not $pathSet.Contains($key)) { $fileSetMatches = $false; break }
        }
        if ($fileSetMatches) {
            foreach ($path in $pathSet) {
                if ($entries.ContainsKey($path)) { continue }
                $full = Join-Path $RepoRoot $path
                if ([System.IO.File]::Exists($full) -and (([System.IO.File]::GetAttributes($full) -band [System.IO.FileAttributes]::ReparsePoint) -eq 0)) {
                    $fileSetMatches = $false
                    break
                }
            }
        }
        if (-not $fileSetMatches) { $entries = $null }
    }

    $restored = 0
    $kept = 0
    foreach ($path in $Paths) {
        if ([string]::IsNullOrEmpty($path)) { $kept++; continue }
        $didRestore = $false
        if ($null -ne $entries -and $entries.ContainsKey($path)) {
            try {
                $entry = $entries[$path]
                $full = Join-Path $RepoRoot $path
                if ([System.IO.File]::Exists($full)) {
                    $attributes = [System.IO.File]::GetAttributes($full)
                    if (($attributes -band [System.IO.FileAttributes]::ReparsePoint) -eq 0) {
                        if ((Get-FileSha256Hex -Path $full) -ceq [string]$entry['Hash']) {
                            [System.IO.File]::SetLastWriteTimeUtc(
                                $full,
                                [datetime]::new([long]$entry['Ticks'], [System.DateTimeKind]::Utc))
                            $didRestore = $true
                        }
                    }
                }
            } catch {
                $didRestore = $false
            }
        }
        if ($didRestore) { $restored++ } else { $kept++ }
    }

    # Cargo's rerun-if-changed on a folder compares the newest mtime inside it,
    # folder entries included, against the last build. A fresh checkout gives
    # every folder a new mtime even when every file was restored above, so the
    # watched crate still rebuilds. Give each ancestor folder of a -Paths entry
    # (repo root excluded) the max of two things, deepest folders first: the
    # current mtimes of its direct child files that are in -Paths (read after
    # the file restore, so a changed file's fresh mtime counts) and the new
    # mtimes already computed for its direct child folders. The result is never
    # older than a file below it, so a changed file still makes every folder
    # above it look fresh.
    $dirsRestored = 0
    if ($fileSetMatches) {
        $folderSet = [System.Collections.Generic.HashSet[string]]::new([System.StringComparer]::Ordinal)
        $filesByParent = @{}
        foreach ($path in $Paths) {
            if ([string]::IsNullOrEmpty($path)) { continue }
            $slash = $path.LastIndexOf('/')
            $parent = ''
            if ($slash -gt 0) { $parent = $path.Substring(0, $slash) }
            if (-not $filesByParent.ContainsKey($parent)) {
                $filesByParent[$parent] = [System.Collections.Generic.List[string]]::new()
            }
            $filesByParent[$parent].Add($path)
            $folder = $parent
            while ($folder.Length -gt 0) {
                $insideRoot = $false
                foreach ($root in $FolderRoots) {
                    if ($folder -ceq $root -or $folder.StartsWith($root + '/', [System.StringComparison]::Ordinal)) { $insideRoot = $true; break }
                }
                if ($insideRoot) { [void]$folderSet.Add($folder) }
                $next = $folder.LastIndexOf('/')
                if ($next -lt 0) { break }
                $folder = $folder.Substring(0, $next)
            }
        }
        $childrenOf = @{}
        foreach ($folder in $folderSet) {
            $slash = $folder.LastIndexOf('/')
            $parent = ''
            if ($slash -gt 0) { $parent = $folder.Substring(0, $slash) }
            if (-not $childrenOf.ContainsKey($parent)) {
                $childrenOf[$parent] = [System.Collections.Generic.List[string]]::new()
            }
            $childrenOf[$parent].Add($folder)
        }
        $folderTicks = @{}
        # A child folder's path always extends its parent's, so sorting by
        # segment count descending visits every child before its parent.
        $foldersByDepth = @($folderSet | Sort-Object { ($_ -split '/').Count } -Descending)
        foreach ($folder in $foldersByDepth) {
            $bestTicks = [long]::MinValue
            $hasTime = $false
            if ($filesByParent.ContainsKey($folder)) {
                foreach ($filePath in $filesByParent[$folder]) {
                    $full = Join-Path $RepoRoot $filePath
                    try {
                        if ([System.IO.File]::Exists($full)) {
                            $fileTicks = [System.IO.File]::GetLastWriteTimeUtc($full).Ticks
                            if ($fileTicks -gt $bestTicks) { $bestTicks = $fileTicks }
                            $hasTime = $true
                        }
                    } catch { }
                }
            }
            if ($childrenOf.ContainsKey($folder)) {
                foreach ($child in $childrenOf[$folder]) {
                    if ($folderTicks.ContainsKey($child)) {
                        $childTicks = [long]$folderTicks[$child]
                        if ($childTicks -gt $bestTicks) { $bestTicks = $childTicks }
                        $hasTime = $true
                    }
                }
            }
            if (-not $hasTime) { continue }
            try {
                [System.IO.Directory]::SetLastWriteTimeUtc(
                    (Join-Path $RepoRoot $folder),
                    [datetime]::new($bestTicks, [System.DateTimeKind]::Utc))
                $folderTicks[$folder] = $bestTicks
                $dirsRestored++
            } catch { }
        }
    }
    return [pscustomobject]@{
        Restored       = $restored
        Kept           = $kept
        DirsRestored   = $dirsRestored
        ManifestFound  = $manifestFound
        ManifestValid  = $manifestValid
        FileSetMatches = $fileSetMatches
    }
}