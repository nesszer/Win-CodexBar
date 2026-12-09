# DIAGNOSTIC ONLY (branch ci/diag-timing, never merged). Never fails the job.
param([string]$Slice, [string]$RepoRoot)
$ErrorActionPreference = 'Continue'
Set-Location -LiteralPath $RepoRoot
$t = Join-Path $RepoRoot 'target'

function Get-DirMB([string]$Path) { [math]::Round(((Get-ChildItem -LiteralPath $Path -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum) / 1MB) }

# rustc loads only the newest finalized session of each incremental crate dir;
# older sessions and their lock files are dead weight in the cache.
function Remove-OldIncrementalSessions {
    $inc = Join-Path $t 'debug\incremental'
    if (-not (Test-Path -LiteralPath $inc)) { Write-Host 'DIAG no incremental dir'; return }
    Write-Host "DIAG incremental before: $(Get-DirMB $inc) MB"
    $sampled = $false
    foreach ($crate in Get-ChildItem -LiteralPath $inc -Directory) {
        $sessions = @(Get-ChildItem -LiteralPath $crate.FullName -Directory | Where-Object { $_.Name -notlike '*-working' } | Sort-Object Name -Descending)
        $byTime = @($sessions | Sort-Object LastWriteTimeUtc -Descending)
        if ($sessions.Count -gt 1 -and $byTime[0].Name -ne $sessions[0].Name) { Write-Host "DIAG order mismatch in $($crate.Name): name picks $($sessions[0].Name), mtime picks $($byTime[0].Name)" }
        $working = @(Get-ChildItem -LiteralPath $crate.FullName -Directory | Where-Object { $_.Name -like '*-working' })
        if ($working.Count) { Write-Host "DIAG working session dirs in $($crate.Name): $($working.Count)" }
        if ($sessions.Count -le 1) { continue }
        $old = $sessions | Select-Object -Skip 1
        if (-not $sampled -and (Get-DirMB $crate.FullName) -gt 500) {
            $sampled = $true
            foreach ($f in (Get-ChildItem -LiteralPath $old[0].FullName -File | Sort-Object Length -Descending | Select-Object -First 3)) {
                $links = @(& fsutil.exe hardlink list $f.FullName 2>$null).Count
                Write-Host ("DIAG hardlink sample {0} {1:N1} MB links={2}" -f $f.Name, ($f.Length / 1MB), $links)
            }
        }
        foreach ($s in $old) {
            $mb = Get-DirMB $s.FullName
            Remove-Item -LiteralPath $s.FullName -Recurse -Force
            $lock = Join-Path $crate.FullName ($s.Name.Substring(0, $s.Name.LastIndexOf('-')) + '.lock')
            if (Test-Path -LiteralPath $lock) { Remove-Item -LiteralPath $lock -Force }
            Write-Host "DIAG removed old session $($crate.Name)\$($s.Name) ($mb MB)"
        }
    }
    Write-Host "DIAG incremental after: $(Get-DirMB $inc) MB; target after: $(Get-DirMB $t) MB"
}

if ($Slice -eq 'ci-tests') {
    $o = & cargo test --workspace --no-run 2>&1 | ForEach-Object { ([string]$_) -replace '\x1b\[[0-9;]*m', '' }
    $lib = $o | Where-Object { $_ -match 'Executable\s+unittests src[\\/]lib\.rs \((.+codexbar-[0-9a-f]+\.exe)\)' } | ForEach-Object { $Matches[1] } | Select-Object -First 1
    $o | Where-Object { $_ -match 'Executable' } | ForEach-Object { Write-Host "DIAG $($_.Trim())" }
    if ($lib) {
        $exe = Join-Path $RepoRoot $lib
        Push-Location -LiteralPath (Join-Path $RepoRoot 'rust')
        $env:RUSTC_BOOTSTRAP = '1'
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $out = & $exe -Z unstable-options --report-time --test-threads 8 2>&1 | ForEach-Object { [string]$_ }
        $wall = $sw.Elapsed.TotalSeconds
        Remove-Item Env:\RUSTC_BOOTSTRAP
        Pop-Location
        $rows = @(foreach ($l in $out) { if ($l -match '^test (\S+) \.\.\. (\w+) <([0-9.]+)s>') { [pscustomobject]@{ Name = $Matches[1]; Result = $Matches[2]; Secs = [double]::Parse($Matches[3], [Globalization.CultureInfo]::InvariantCulture) } } })
        $sum = ($rows | Measure-Object Secs -Sum).Sum
        Write-Host ("DIAG codexbar lib: wall {0:N1} s, {1} timed tests, summed {2:N1} s, over 1 s: {3}, over 5 s: {4}, over 10 s: {5}" -f $wall, $rows.Count, $sum, @($rows | Where-Object Secs -gt 1).Count, @($rows | Where-Object Secs -gt 5).Count, @($rows | Where-Object Secs -gt 10).Count)
        if ($rows.Count -eq 0) { $out | Select-Object -Last 15 | ForEach-Object { Write-Host "DIAG raw $_" } }
        $rows | Sort-Object Secs -Descending | Select-Object -First 50 | ForEach-Object { Write-Host ("DIAG slow {0,8:N2} s {1} {2}" -f $_.Secs, $_.Result, $_.Name) }
        $rows | Group-Object { ($_.Name -split '::')[0..1] -join '::' } | ForEach-Object { [pscustomobject]@{ Module = $_.Name; Tests = $_.Count; Secs = [math]::Round((($_.Group | Measure-Object Secs -Sum).Sum), 1) } } |
            Sort-Object Secs -Descending | Select-Object -First 20 | ForEach-Object { Write-Host ("DIAG module {0,8:N1} s {1,5} tests {2}" -f $_.Secs, $_.Tests, $_.Module) }
    } else { Write-Host 'DIAG codexbar lib test exe not found' }
    Remove-OldIncrementalSessions
}

if ($Slice -eq 'ci-rust-checks') { Remove-OldIncrementalSessions }

if ($Slice -eq 'ci-frontend') {
    Push-Location -LiteralPath (Join-Path $RepoRoot 'apps\desktop-tauri')
    $outDir = Join-Path $env:USERPROFILE 'ci-timings'
    $vitestJs = Join-Path (Get-Location).Path 'node_modules\vitest\vitest.mjs'
    Write-Host "DIAG vitest.mjs exists: $(Test-Path -LiteralPath $vitestJs)"
    Write-Host "DIAG pnpm at $((Get-Command pnpm -ErrorAction SilentlyContinue).Source); cwd $((Get-Location).Path)"
    $runs = @(
        @{ Name = 'A baseline json'; Args = @('run', '--reporter=default', '--reporter=json', "--outputFile.json=$outDir\vitest-a.json") },
        @{ Name = 'B pool threads'; Args = @('run', '--pool=threads') },
        @{ Name = 'C forks 4 workers'; Args = @('run', '--maxWorkers=4', '--minWorkers=4') },
        @{ Name = 'D baseline again'; Args = @('run') },
        @{ Name = 'E shard 1 of 2'; Args = @('run', '--shard=1/2') }
    )
    foreach ($run in $runs) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $o = & node $vitestJs @($run.Args) 2>&1 | ForEach-Object { [string]$_ }
        $code = $LASTEXITCODE
        $wall = $sw.Elapsed.TotalSeconds
        $clean = $o | ForEach-Object { $_ -replace '\x1b\[[0-9;]*m', '' }
        $dur = ($clean | Where-Object { $_ -match 'Duration|Test Files|^\s*Tests ' }) -join ' / '
        Write-Host ("DIAG vitest {0}: wall {1:N1} s, exit {2} :: {3}" -f $run.Name, $wall, $code, $dur)
        if ($code -ne 0) { $clean | Select-Object -Last 25 | ForEach-Object { Write-Host "DIAG vraw $_" } }
    }
    $jsonPath = Join-Path $outDir 'vitest-a.json'
    if (Test-Path -LiteralPath $jsonPath) {
        $j = Get-Content -Raw -LiteralPath $jsonPath | ConvertFrom-Json
        $files = $j.testResults | ForEach-Object { [pscustomobject]@{ File = ($_.name -replace '.*apps[\\/]desktop-tauri[\\/]', ''); Secs = [math]::Round(($_.endTime - $_.startTime) / 1000, 2); Tests = @($_.assertionResults).Count } }
        Write-Host ("DIAG vitest per-file summed {0:N1} s over {1} files" -f (($files | Measure-Object Secs -Sum).Sum), @($files).Count)
        $files | Sort-Object Secs -Descending | Select-Object -First 25 | ForEach-Object { Write-Host ("DIAG vfile {0,7:N2} s {1,4} tests {2}" -f $_.Secs, $_.Tests, $_.File) }
    }
    Pop-Location
}
exit 0
