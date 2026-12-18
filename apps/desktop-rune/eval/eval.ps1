# Measures one shell. Per run: time to a window handle, time to first paint
# (first screen sample that matches the settled frame), process-tree memory,
# and idle CPU. Usage: eval.ps1 -Label gpui|tauri -Exe <path> -Seed <json> [-Runs 5]
param([string]$Label, [string]$Exe, [string]$Seed, [int]$Runs = 5)
Add-Type -Path (Join-Path $PSScriptRoot 'FirstPaint.cs') -ReferencedAssemblies System.Drawing
$env:CODEXBAR_SEED_USAGE_JSON = $Seed
if ($env:EVAL_PROOF_MODE) { $env:CODEXBAR_PROOF_MODE = $env:EVAL_PROOF_MODE } elseif ($Label -eq 'tauri') { $env:CODEXBAR_PROOF_MODE = 'popOut' } else { Remove-Item Env:CODEXBAR_PROOF_MODE -ErrorAction SilentlyContinue }
function TreeIds($rootId) {
  $all = Get-CimInstance Win32_Process
  $ids = @($rootId); $i = 0
  while ($i -lt $ids.Count) { $ids += @($all | ? { $_.ParentProcessId -eq $ids[$i] } | % { [int]$_.ProcessId }); $i++ }
  $ids
}
function Tree($rootId) { TreeIds $rootId | % { Get-Process -Id $_ -ErrorAction SilentlyContinue } }
Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
$rows = foreach ($r in 1..$Runs) {
  $sw = [Diagnostics.Stopwatch]::StartNew(); $p = Start-Process $Exe -PassThru
  while ($p.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 20000) { Start-Sleep -Milliseconds 5; $p.Refresh() }
  $win = $sw.ElapsedMilliseconds
  # Record screen samples of the visible window for 3 s.
  $frames = New-Object System.Collections.ArrayList
  $ids = [int[]](TreeIds $p.Id); $idsAt = $sw.ElapsedMilliseconds
  while ($sw.ElapsedMilliseconds -lt ($win + 3000)) {
    if ($sw.ElapsedMilliseconds - $idsAt -gt 250) { $ids = [int[]](TreeIds $p.Id); $idsAt = $sw.ElapsedMilliseconds }
    $rect = [FirstPaint]::FindWindow($ids)
    if ($rect) { [void]$frames.Add(@($sw.ElapsedMilliseconds, [FirstPaint]::Sample($rect))) }
  }
  Start-Sleep 2
  $rect = [FirstPaint]::FindWindow([int[]](TreeIds $p.Id))
  $paint = -1
  if ($rect) {
    $final = [FirstPaint]::Sample($rect)
    foreach ($f in $frames) { if ([FirstPaint]::Match($f[1], $final) -ge 0.97) { $paint = $f[0]; break } }
  }
  $t = Tree $p.Id
  $c0 = ($t | % { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
  Start-Sleep 10
  $t = Tree $p.Id
  $c1 = ($t | % { $_.TotalProcessorTime.TotalMilliseconds } | Measure-Object -Sum).Sum
  [pscustomobject]@{ label=$Label; run=$r; window_ms=$win; first_paint_ms=$paint; frames=$frames.Count; procs=$t.Count;
    private_mb=[math]::Round((($t | Measure-Object PrivateMemorySize64 -Sum).Sum)/1MB,1);
    ws_mb=[math]::Round((($t | Measure-Object WorkingSet64 -Sum).Sum)/1MB,1);
    idle_cpu_ms_per_10s=[math]::Round($c1-$c0,0) }
  $t | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 2
}
$rows | ConvertTo-Json -Compress
"exe_mb=" + [math]::Round((Get-Item $Exe).Length/1MB,1)
