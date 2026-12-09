# DIAGNOSTIC ONLY (branch ci/diag-timing, never merged). Never fails the job.
param([string]$Slice, [string]$RepoRoot)
$ErrorActionPreference = 'Continue'
Set-Location -LiteralPath $RepoRoot
. (Join-Path $RepoRoot 'scripts\circleci-pr-common.ps1')
try { $mp = Get-MpComputerStatus -ErrorAction Stop; Write-Host "DIAG defender realtime=$($mp.RealTimeProtectionEnabled) mode=$($mp.AMRunningMode)" } catch { Write-Host "DIAG defender status unavailable: $($_.Exception.Message)" }

function Measure-TouchedClippy([string]$Label) {
    Add-Content -LiteralPath (Join-Path $RepoRoot 'rust\src\lib.rs') -Value "// DIAG touch $Label"
    $sw = [Diagnostics.Stopwatch]::StartNew()
    & cargo clippy --workspace --all-targets -- -D warnings 2>&1 | Out-Null
    Write-Host ("DIAG clippy after a lib.rs touch ({0}): {1:N1} s, exit {2}" -f $Label, $sw.Elapsed.TotalSeconds, $LASTEXITCODE)
}

if ($Slice -eq 'ci-rust-checks') {
    $inc = Join-Path $RepoRoot 'target\debug\incremental'
    Measure-TouchedClippy 'restored state'
    Measure-TouchedClippy 'restored state, second touch'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $n = Remove-StaleIncrementalSessions -IncrementalDir $inc
    Write-Host ("DIAG pruned {0} entries in {1:N1} s" -f $n, $sw.Elapsed.TotalSeconds)
    Measure-TouchedClippy 'pruned state'
}
exit 0
