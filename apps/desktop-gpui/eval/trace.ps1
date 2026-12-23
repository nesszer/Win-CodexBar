# Settings first-paint trace: per run, the time of each visible change and its match to the
# settled frame, plus a PNG of each change (max 10 per run). Usage: trace.ps1 -Exe -Seed -Out -Tag [-Runs 3]
param([string]$Exe, [string]$Seed, [string]$Out, [string]$Tag, [int]$Runs = 3)
Add-Type -Path (Join-Path $PSScriptRoot 'FirstPaint.cs') -ReferencedAssemblies System.Drawing
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Drawing.Imaging;
public static class Snap {
  public static void Save(int[] r, string path) { using (var b = new Bitmap(r[2], r[3])) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(r[0], r[1], 0, 0, b.Size); b.Save(path, ImageFormat.Png); } }
}
"@
$env:CODEXBAR_SEED_USAGE_JSON = $Seed
$env:CODEXBAR_PROOF_MODE = 'settings:providers'
Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
foreach ($r in 1..$Runs) {
  $sw = [Diagnostics.Stopwatch]::StartNew(); $p = Start-Process $Exe -PassThru
  while ($p.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 20000) { Start-Sleep -Milliseconds 5; $p.Refresh() }
  $win = $sw.ElapsedMilliseconds
  $frames = New-Object System.Collections.ArrayList; $prev = $null; $saved = 0
  while ($sw.ElapsedMilliseconds -lt ($win + 4000)) {
    $rect = [FirstPaint]::FindWindow([int[]]@($p.Id))
    if (-not $rect) { continue }
    $s = [FirstPaint]::Sample($rect); $t = $sw.ElapsedMilliseconds
    if ($prev -eq $null -or [FirstPaint]::Match($prev, $s) -lt 0.995) {
      [void]$frames.Add(@($t, $s))
      if ($saved -lt 10) { [Snap]::Save($rect, (Join-Path $Out ("trace-$Tag-r$r-" + $t + ".png"))); $saved++ }
      $prev = $s
    }
  }
  Start-Sleep 2
  $rect = [FirstPaint]::FindWindow([int[]]@($p.Id)); $final = [FirstPaint]::Sample($rect)
  [Snap]::Save($rect, (Join-Path $Out "trace-$Tag-r$r-final.png"))
  $line = ($frames | % { "$($_[0]):$([math]::Round([FirstPaint]::Match($_[1], $final), 3))" }) -join ' '
  "$Tag run=$r window=$win changes: $line"
  $p | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 2
}
