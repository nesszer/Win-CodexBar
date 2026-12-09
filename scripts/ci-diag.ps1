# DIAGNOSTIC ONLY (branch ci/diag-timing, never merged). Never fails the job.
param([string]$Slice, [string]$RepoRoot)
$ErrorActionPreference = 'Continue'
Set-Location -LiteralPath $RepoRoot
$t = Join-Path $RepoRoot 'target'

function Get-UsedArtifacts([string[]]$CargoArgs) {
    $used = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
    $sw = [Diagnostics.Stopwatch]::StartNew()
    $lines = & cargo @CargoArgs --message-format=json 2>$null
    Write-Host ("DIAG cargo {0} no-op took {1:N1} s" -f ($CargoArgs -join ' '), $sw.Elapsed.TotalSeconds)
    $units = @()
    foreach ($l in $lines) {
        if ($l -notlike '{"reason":"compiler-artifact"*') { continue }
        $m = $l | ConvertFrom-Json
        $units += $m
        foreach ($f in $m.filenames) { [void]$used.Add([IO.Path]::GetFileName($f)) }
        if ($m.executable) { [void]$used.Add([IO.Path]::GetFileName($m.executable)) }
    }
    $fresh = ($units | Where-Object { $_.fresh }).Count
    Write-Host "DIAG units $($units.Count), fresh $fresh"
    return @{ Used = $used; Units = $units }
}

function Show-Target($used) {
    if (-not (Test-Path -LiteralPath $t)) { Write-Host 'DIAG no target dir'; return }
    $all = @(Get-ChildItem -LiteralPath $t -Recurse -File -Force -ErrorAction SilentlyContinue)
    $total = ($all | Measure-Object Length -Sum).Sum
    Write-Host ("DIAG target total {0:N0} MB in {1} files" -f ($total / 1MB), $all.Count)
    $all | Group-Object { (($_.FullName.Substring($t.Length + 1)) -split '\\')[0..1] -join '\' } |
        ForEach-Object { [pscustomobject]@{ Dir = $_.Name; MB = [math]::Round((($_.Group | Measure-Object Length -Sum).Sum) / 1MB); Files = $_.Count } } |
        Sort-Object MB -Descending | Select-Object -First 12 | Format-Table -AutoSize | Out-String -Width 200 | Write-Host
    $deps = Join-Path $t 'debug\deps'
    if (Test-Path -LiteralPath $deps) {
        $files = @(Get-ChildItem -LiteralPath $deps -File)
        $stems = New-Object 'System.Collections.Generic.HashSet[string]' ([StringComparer]::OrdinalIgnoreCase)
        foreach ($u in $used) { [void]$stems.Add([IO.Path]::GetFileNameWithoutExtension($u)) }
        $keep = New-Object System.Collections.Generic.List[object]; $orphan = New-Object System.Collections.Generic.List[object]
        foreach ($f in $files) {
            if ($used.Contains($f.Name) -or $stems.Contains([IO.Path]::GetFileNameWithoutExtension($f.Name))) { $keep.Add($f) } else { $orphan.Add($f) }
        }
        Write-Host ("DIAG deps used {0:N0} MB ({1} files), not produced by this build {2:N0} MB ({3} files)" -f (($keep | Measure-Object Length -Sum).Sum / 1MB), $keep.Count, (($orphan | Measure-Object Length -Sum).Sum / 1MB), $orphan.Count)
        $orphan | Sort-Object Length -Descending | Select-Object -First 15 | ForEach-Object { Write-Host ("DIAG orphan {0,8:N1} MB {1} {2:u}" -f ($_.Length / 1MB), $_.Name, $_.LastWriteTimeUtc) }
        $files | Sort-Object Length -Descending | Select-Object -First 10 | ForEach-Object { Write-Host ("DIAG big {0,8:N1} MB {1}" -f ($_.Length / 1MB), $_.Name) }
    }
    $inc = Join-Path $t 'debug\incremental'
    if (Test-Path -LiteralPath $inc) {
        Get-ChildItem -LiteralPath $inc -Directory | ForEach-Object {
            $sz = (Get-ChildItem -LiteralPath $_.FullName -Recurse -File -Force | Measure-Object Length -Sum).Sum
            [pscustomobject]@{ Dir = $_.Name; MB = [math]::Round($sz / 1MB); Sessions = @(Get-ChildItem -LiteralPath $_.FullName -Directory).Count; Newest = (Get-ChildItem -LiteralPath $_.FullName -Directory | Sort-Object LastWriteTimeUtc -Descending | Select-Object -First 1).LastWriteTimeUtc.ToString('u') }
        } | Sort-Object MB -Descending | Select-Object -First 12 | Format-Table -AutoSize | Out-String -Width 200 | Write-Host
    }
}

if ($Slice -eq 'ci-rust-checks') {
    $r = Get-UsedArtifacts @('clippy', '--workspace', '--all-targets')
    Show-Target $r.Used
}

if ($Slice -eq 'ci-tests') {
    $r = Get-UsedArtifacts @('test', '--workspace', '--no-run')
    Show-Target $r.Used
    $tests = $r.Units | Where-Object { $_.executable -and $_.profile.test }
    foreach ($u in $tests) {
        $exe = $u.executable
        $cwd = Split-Path -Parent $u.manifest_path
        Write-Host "DIAG test exe $($u.target.name) [$($u.target.kind -join ',')] $exe (cwd $cwd)"
        if (($u.target.kind -notcontains 'lib') -and ($u.target.name -ne 'codexbar-desktop-tauri')) { continue }
        Push-Location -LiteralPath $cwd
        $env:RUSTC_BOOTSTRAP = '1'
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $out = & $exe -Z unstable-options --report-time --test-threads 8 2>&1 | ForEach-Object { [string]$_ }
        $wall = $sw.Elapsed.TotalSeconds
        Remove-Item Env:\RUSTC_BOOTSTRAP
        Pop-Location
        $rows = foreach ($l in $out) { if ($l -match '^test (\S+) \.\.\. (\w+) <([0-9.]+)s>') { [pscustomobject]@{ Name = $Matches[1]; Result = $Matches[2]; Secs = [double]::Parse($Matches[3], [Globalization.CultureInfo]::InvariantCulture) } } }
        $rows = @($rows)
        $sum = ($rows | Measure-Object Secs -Sum).Sum
        Write-Host ("DIAG {0}: wall {1:N1} s, {2} timed tests, summed {3:N1} s, over 1 s: {4}, over 5 s: {5}" -f $u.target.name, $wall, $rows.Count, $sum, @($rows | Where-Object Secs -gt 1).Count, @($rows | Where-Object Secs -gt 5).Count)
        if ($rows.Count -eq 0) { $out | Select-Object -Last 15 | ForEach-Object { Write-Host "DIAG raw $_" } }
        $rows | Sort-Object Secs -Descending | Select-Object -First 40 | ForEach-Object { Write-Host ("DIAG slow {0,8:N2} s {1} {2}" -f $_.Secs, $_.Result, $_.Name) }
        $rows | Group-Object { ($_.Name -split '::')[0..1] -join '::' } | ForEach-Object { [pscustomobject]@{ Module = $_.Name; Tests = $_.Count; Secs = [math]::Round((($_.Group | Measure-Object Secs -Sum).Sum), 1) } } |
            Sort-Object Secs -Descending | Select-Object -First 15 | Format-Table -AutoSize | Out-String -Width 200 | Write-Host
    }
}

if ($Slice -eq 'ci-frontend') {
    Push-Location -LiteralPath (Join-Path $RepoRoot 'apps\desktop-tauri')
    $outDir = Join-Path $env:USERPROFILE 'ci-timings'
    $runs = @(
        @{ Name = 'A baseline json'; Args = @('exec', 'vitest', 'run', '--reporter=json', "--outputFile=$outDir\vitest-a.json") },
        @{ Name = 'B pool threads'; Args = @('exec', 'vitest', 'run', '--pool=threads') },
        @{ Name = 'C forks 4 workers'; Args = @('exec', 'vitest', 'run', '--maxWorkers=4', '--minWorkers=4') },
        @{ Name = 'D baseline again'; Args = @('exec', 'vitest', 'run') },
        @{ Name = 'E shard 1 of 2'; Args = @('exec', 'vitest', 'run', '--shard=1/2') }
    )
    foreach ($run in $runs) {
        $sw = [Diagnostics.Stopwatch]::StartNew()
        $o = & pnpm @($run.Args) 2>&1 | ForEach-Object { [string]$_ }
        $wall = $sw.Elapsed.TotalSeconds
        $dur = ($o | Where-Object { $_ -match 'Duration|Test Files|Tests ' }) -join ' / '
        Write-Host ("DIAG vitest {0}: wall {1:N1} s, exit {2} :: {3}" -f $run.Name, $wall, $LASTEXITCODE, ($dur -replace '\x1b\[[0-9;]*m', ''))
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
