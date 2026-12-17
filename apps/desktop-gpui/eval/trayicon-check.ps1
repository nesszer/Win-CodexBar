# Tray icon settings check for both shells on the same seed. For each
# settings mix: the live menu read back through CODEXBAR_PROOF_TRAY_MENU_DUMP
# (status rows, float bar check, enabled providers), the tooltip (GPUI only;
# Tauri has no readback), and a real-pixel crop of the tray icon from
# Shell_NotifyIconGetRect, diffed GPUI vs Tauri. settings.json is restored in
# finally (#1312).
param([string]$Gpui, [string]$Tauri, [string]$Seed, [string]$Out)
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @"
using System; using System.Collections.Generic; using System.Text; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class N {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct NII { public uint cbSize; public IntPtr hWnd; public uint uID; public Guid guid; }
  [DllImport("shell32.dll")] static extern int Shell_NotifyIconGetRect(ref NII id, out RECT r);
  public static List<IntPtr> TrayWindows(HashSet<int> pids) {
    var o = new List<IntPtr>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (pids.Contains((int)p)) { var s = new StringBuilder(128); GetClassName(h, s, 128); if (s.ToString() == "tray_icon_app") o.Add(h); } return true; }, IntPtr.Zero);
    return o;
  }
  public static string IconRect(IntPtr h) {
    for (uint id = 0; id < 64; id++) { var n = new NII(); n.cbSize = (uint)Marshal.SizeOf(n); n.hWnd = h; n.uID = id; RECT r; if (Shell_NotifyIconGetRect(ref n, out r) == 0) return id + ":" + r.L + "," + r.T + "," + (r.R - r.L) + "," + (r.B - r.T); }
    return "";
  }
  [StructLayout(LayoutKind.Sequential)] public struct ABD { public uint cbSize; public IntPtr hWnd; public uint msg; public uint edge; public RECT rc; public IntPtr lParam; }
  [DllImport("shell32.dll")] static extern IntPtr SHAppBarMessage(uint m, ref ABD d);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern IntPtr FindWindow(string c, string w);
  // ABM_GETSTATE = 4, ABM_SETSTATE = 10; state bit 1 = ABS_AUTOHIDE.
  public static int TaskbarState(int set) {
    var d = new ABD(); d.cbSize = (uint)Marshal.SizeOf(d); d.hWnd = FindWindow("Shell_TrayWnd", null);
    if (set < 0) return (int)SHAppBarMessage(4, ref d);
    d.lParam = (IntPtr)set; SHAppBarMessage(10, ref d); return set;
  }
  public static void Crop(string path, int x, int y, int w, int h) { using (var b = new Bitmap(w, h)) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(x, y, 0, 0, b.Size); b.Save(path, ImageFormat.Png); } }
  public static string Diff(string a, string b) {
    using (var x = new Bitmap(a)) using (var y = new Bitmap(b)) {
      if (x.Width != y.Width || x.Height != y.Height) return "size " + x.Width + "x" + x.Height + " vs " + y.Width + "x" + y.Height;
      int d = 0; for (int i = 0; i < x.Width; i++) for (int j = 0; j < x.Height; j++) { var p = x.GetPixel(i, j); var q = y.GetPixel(i, j); if (Math.Abs(p.R - q.R) > 8 || Math.Abs(p.G - q.G) > 8 || Math.Abs(p.B - q.B) > 8) d++; }
      return d + "/" + (x.Width * x.Height) + " px differ";
    }
  }
}
"@
function TreeIds($rootId) {
  $all = Get-CimInstance Win32_Process
  $ids = @($rootId); $i = 0
  while ($i -lt $ids.Count) { $ids += @($all | ? { $_.ParentProcessId -eq $ids[$i] } | % { [int]$_.ProcessId }); $i++ }
  $ids
}
$cfgDir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $cfgDir 'settings.json'; $bak = "$cfg.trayicon-check.bak"
New-Item -ItemType Directory -Force $cfgDir | Out-Null
$had = Test-Path $cfg
if ($had) { Copy-Item $cfg $bak -Force }
$base = @{ enabled_providers = @('codex','claude','gemini'); float_bar_enabled = $false; start_at_login = $false; check_for_updates = $false }
$mixes = [ordered]@{
  'A-default' = @{}
  'B-percent-highest-used' = @{ menu_bar_icon_style = 'percent'; menu_bar_shows_highest_usage = $true; show_as_used = $true }
  'C-stacked-color' = @{ tray_icon_mode = 'stacked'; menu_bar_color_by_provider = $true; stacked_tray_top_provider = 'claude' }
  'D-perprovider-stackedbars-pace' = @{ tray_icon_mode = 'perprovider'; menu_bar_icon_style = 'stackedBars'; menu_bar_color_pace = $true }
}
$dump = Join-Path $env:TEMP 'trayicon-dump.json'
# Windows 11 parks new tray icons in the overflow flyout, where the icon rect
# shows no pixels. Promote both shells' icons to the taskbar for the check
# (HKCU NotifyIconSettings IsPromoted) and put the old values back after.
$promoted = @()
function Promote {
  Get-ChildItem 'HKCU:\Control Panel\NotifyIconSettings' -ErrorAction SilentlyContinue | % {
    $k = Get-ItemProperty $_.PSPath
    if ($k.ExecutablePath -match 'codexbar-desktop-(gpui|tauri)\.exe$' -and $k.IsPromoted -ne 1) {
      $script:promoted += ,@($_.PSPath, $k.IsPromoted)
      Set-ItemProperty $_.PSPath -Name IsPromoted -Value 1 -Type DWord
    }
  }
}
Promote
# The VM taskbar auto-hides, which parks the icon rect below the screen edge.
# Pin it visible for the check; the old state goes back in finally.
$taskbarState = [N]::TaskbarState(-1)
if ($taskbarState -band 1) { [N]::TaskbarState($taskbarState -band -2) | Out-Null; Start-Sleep 2 }
try {
  foreach ($mix in $mixes.Keys) {
    $s = $base.Clone(); foreach ($k in $mixes[$mix].Keys) { $s[$k] = $mixes[$mix][$k] }
    $crops = @{}
    foreach ($shell in @(@{ name='gpui'; exe=$Gpui }, @{ name='tauri'; exe=$Tauri })) {
      Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
      Set-Content -Path $cfg -Value ($s | ConvertTo-Json) -Encoding UTF8
      Remove-Item $dump -ErrorAction SilentlyContinue
      $env:CODEXBAR_SEED_USAGE_JSON = $Seed; $env:CODEXBAR_PROOF_MODE = 'hidden'; $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '40,40'; $env:CODEXBAR_PROOF_TRAY_MENU_DUMP = $dump
      $p = Start-Process $shell.exe -PassThru; Start-Sleep 4; Promote; Start-Sleep 6
      $ids = [System.Collections.Generic.HashSet[int]]::new(); TreeIds $p.Id | % { [void]$ids.Add($_) }
      $tw = @([N]::TrayWindows($ids))
      $tag = "$mix $($shell.name)"
      if (Test-Path $dump) {
        $d = Get-Content $dump -Raw | ConvertFrom-Json
        $rows = @($d.items | ? { $_.id -like 'status_*' } | % { $_.text })
        $fb = ($d.items | ? { $_.id -eq 'toggle_float_bar' }).checked
        $prov = @((($d.items | ? { $_.kind -eq 'submenu' }).children) | ? { $_.checked } | % { $_.id -replace 'toggle_provider:','' })
        "$tag status_rows=[$($rows -join ' | ')] float_bar=$fb providers_checked=[$($prov -join ',')]"
        "$tag top_level=[$((@($d.items | % { if ($_.kind -eq 'separator') { '-' } else { $_.id } })) -join ' ')]"
        if ($d.tooltip) { "$tag tooltip=$($d.tooltip -replace "\r?\n", ' / ')" }
      } else { "$tag no dump" }
      $rects = @($tw | % { [N]::IconRect($_) } | ? { $_ })
      "$tag tray_windows=$($tw.Count) icon_rects=[$($rects -join ' ; ')]"
      if ($rects.Count -gt 0) {
        $r = ($rects[0] -split ':')[1] -split ',' | % { [int]$_ }
        $crop = Join-Path $Out "trayicon-$mix-$($shell.name).png"
        [N]::Crop($crop, $r[0], $r[1], $r[2], $r[3]); $crops[$shell.name] = $crop
      }
      $p | Stop-Process -Force -ErrorAction SilentlyContinue
      Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force
      Start-Sleep 2
    }
    if ($crops.gpui -and $crops.tauri) { "$mix icon_diff: $([N]::Diff($crops.gpui, $crops.tauri))" }
  }
} finally {
  [N]::TaskbarState($taskbarState) | Out-Null
  "taskbar state restored: $([N]::TaskbarState(-1) -eq $taskbarState)"
  foreach ($e in $promoted) { if ($null -eq $e[1]) { Remove-ItemProperty $e[0] -Name IsPromoted -ErrorAction SilentlyContinue } else { Set-ItemProperty $e[0] -Name IsPromoted -Value $e[1] -Type DWord } }
  "promoted entries restored: $($promoted.Count)"
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  Remove-Item Env:CODEXBAR_SEED_USAGE_JSON, Env:CODEXBAR_PROOF_MODE, Env:CODEXBAR_PROOF_WINDOW_ORIGIN, Env:CODEXBAR_PROOF_TRAY_MENU_DUMP -ErrorAction SilentlyContinue
  if ($had) { Copy-Item $bak $cfg -Force; Remove-Item $bak } else { Remove-Item $cfg -ErrorAction SilentlyContinue }
  "settings restored: $(if ($had) { Test-Path $cfg } else { -not (Test-Path $cfg) })"
}
