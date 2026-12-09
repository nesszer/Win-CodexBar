# DIAGNOSTIC ONLY (branch ci/diag-timing, never merged). Never fails the job.
param([string]$Slice, [string]$RepoRoot)
$ErrorActionPreference = 'Continue'
Set-Location -LiteralPath $RepoRoot
if ($Slice -eq 'ci-tests') {
    $o = & cargo test --workspace --no-run 2>&1 | ForEach-Object { ([string]$_) -replace '\x1b\[[0-9;]*m', '' }
    $lib = $o | Where-Object { $_ -match 'Executable\s+unittests src[\\/]lib\.rs \((.+codexbar-[0-9a-f]+\.exe)\)' } | ForEach-Object { $Matches[1] } | Select-Object -First 1
    if (-not $lib) { Write-Host 'DIAG codexbar lib test exe not found'; exit 0 }
    Push-Location -LiteralPath (Join-Path $RepoRoot 'rust')
    $env:RUSTC_BOOTSTRAP = '1'
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $out = & (Join-Path $RepoRoot $lib) -Z unstable-options --report-time --test-threads 8 2>&1 | ForEach-Object { [string]$_ }
    $wall = $sw.Elapsed.TotalSeconds
    Remove-Item Env:\RUSTC_BOOTSTRAP
    Pop-Location
    $rows = @(foreach ($l in $out) { if ($l -match '^test (\S+) \.\.\. (\w+) <([0-9.]+)s>') { [pscustomobject]@{ Name = $Matches[1]; Secs = [double]::Parse($Matches[3], [Globalization.CultureInfo]::InvariantCulture) } } })
    Write-Host ("DIAG codexbar lib: wall {0:N1} s, {1} timed tests, summed {2:N1} s" -f $wall, $rows.Count, (($rows | Measure-Object Secs -Sum).Sum))
    $rows | Where-Object { $_.Name -like 'cli::config::*' } | Sort-Object Secs -Descending | Select-Object -First 5 | ForEach-Object { Write-Host ("DIAG config {0,8:N2} s {1}" -f $_.Secs, $_.Name) }
    $rows | Sort-Object Secs -Descending | Select-Object -First 8 | ForEach-Object { Write-Host ("DIAG slow {0,8:N2} s {1}" -f $_.Secs, $_.Name) }
}
exit 0
