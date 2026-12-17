# Float bar check for both shells on the same seed and the same settings file.
# For each shell: the float bar window rect, its extended styles (topmost, tool
# window, no-activate, layered), whether it took focus, a crop of its pixels,
# process-tree memory and idle CPU. The user's settings.json is copied aside
# and restored in `finally` (#1312: proof runs write the real profile).
param([string]$Gpui, [string]$Tauri, [string]$Seed, [string]$Out)
Add-Type -ReferencedAssemblies System.Drawing,System.Windows.Forms -TypeDefinition @"
using System; using System.Collections.Generic; using System.Text; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class F {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetWindowText(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static List<string> Windows(HashSet<int> pids) {
    var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (pids.Contains((int)p) && IsWindowVisible(h)) {
      var c = new StringBuilder(128); GetClassName(h, c, 128); var t = new StringBuilder(128); GetWindowText(h, t, 128);
      RECT r; DwmGetWindowAttribute(h, 9, out r, 16); long ex = GetWindowLongPtr(h, -20).ToInt64();
      o.Add(h.ToInt64() + "|" + c + "|" + t + "|" + r.L + "," + r.T + "," + (r.R - r.L) + "," + (r.B - r.T) + "|0x" + ex.ToString("x")); } return true; }, IntPtr.Zero);
    return o;
  }
  public static void Crop(string path, int x, int y, int w, int h) { using (var b = new Bitmap(w, h)) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(x, y, 0, 0, b.Size); b.Save(path, ImageFormat.Png); } }
}
"@
function TreeIds($rootId) {
  $all = Get-CimInstance Win32_Process
  $ids = @($rootId); $i = 0
  while ($i -lt $ids.Count) { $ids += @($all | ? { $_.ParentProcessId -eq $ids[$i] } | % { [int]$_.ProcessId }); $i++ }
  $ids
}
$cfgDir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $cfgDir 'settings.json'; $bak = "$cfg.floatbar-check.bak"
New-Item -ItemType Directory -Force $cfgDir | Out-Null
$had = Test-Path $cfg
if ($had) { Copy-Item $cfg $bak -Force }
# Plain JSON is accepted by secure_file::read_string; unset keys take defaults.
$settings = @{
  enabled_providers = @('codex','claude','gemini'); float_bar_enabled = $true; float_bar_show_weekly = $true
  float_bar_show_reset_inline = $true; float_bar_opacity = 100; float_bar_scale = 150; show_as_used = $false
  start_at_login = $false; check_for_updates = $false
} | ConvertTo-Json
try {
  foreach ($shell in @(@{ name='gpui'; exe=$Gpui; mode='floatbar' }, @{ name='tauri'; exe=$Tauri; mode='hidden' })) {
    Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
    Set-Content -Path $cfg -Value $settings -Encoding UTF8
    $env:CODEXBAR_SEED_USAGE_JSON = $Seed; $env:CODEXBAR_PROOF_MODE = $shell.mode; $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '200,200'
    $p = Start-Process $shell.exe -PassThru; Start-Sleep 10
    $ids = [System.Collections.Generic.HashSet[int]]::new(); TreeIds $p.Id | % { [void]$ids.Add($_) }
    $wins = @([F]::Windows($ids))
    "$($shell.name) windows: $($wins -join ' ; ')"
    $bar = $wins | ? { $_ -notmatch 'tray_icon_app|desktop-si|Tao Thread' } | Select-Object -First 1
    if ($bar) {
      $f = $bar -split '\|'; $r = $f[3] -split ',' | % { [int]$_ }; $ex = [Convert]::ToInt64($f[4].Substring(2), 16)
      "$($shell.name) bar: rect=$($f[3]) topmost=$([bool]($ex -band 0x8)) toolwindow=$([bool]($ex -band 0x80)) noactivate=$([bool]($ex -band 0x8000000)) layered=$([bool]($ex -band 0x80000)) transparent=$([bool]($ex -band 0x20)) foreground=$([F]::GetForegroundWindow().ToInt64() -eq [long]$f[0])"
      [F]::Crop((Join-Path $Out "floatbar-$($shell.name).png"), $r[0] - 8, $r[1] - 8, $r[2] + 16, $r[3] + 16)
    } else { "$($shell.name) bar: NOT FOUND" }
    $t = TreeIds $p.Id | % { Get-Process -Id $_ -ErrorAction SilentlyContinue }
    $c0 = 0; $t | % { $c0 += $_.TotalProcessorTime.TotalMilliseconds }; Start-Sleep 10
    $t = TreeIds $p.Id | % { Get-Process -Id $_ -ErrorAction SilentlyContinue }
    $c1 = 0; $t | % { $c1 += $_.TotalProcessorTime.TotalMilliseconds }
    "$($shell.name) idle: processes=$(@($t).Count) private_mb=$([math]::Round((($t | Measure-Object PrivateMemorySize64 -Sum).Sum)/1MB,1)) ws_mb=$([math]::Round((($t | Measure-Object WorkingSet64 -Sum).Sum)/1MB,1)) idle_cpu_ms_per_10s=$([math]::Round($c1 - $c0))"
    $t | Stop-Process -Force -ErrorAction SilentlyContinue; Start-Sleep 1
  }
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  if ($had) { Move-Item $bak $cfg -Force } else { Remove-Item $cfg -ErrorAction SilentlyContinue }
  "settings restored: $had"
}
