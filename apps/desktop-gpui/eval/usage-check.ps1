# Settings > Usage & Spend check: GPUI screenshots (top, scrolled bottom)
# over the synthetic fixture summary (usage-spend-seed.json, the Tauri proof
# fixture), plus background clicks on the 7d period read back from
# settings.json. Answer key: the Tauri proof capture us-tall.png.
# settings.json is copied aside and restored either way (#1312).
param([string]$Out)
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$cfgDir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $cfgDir 'settings.json'; $bak = "$cfg.usage-check.bak"
New-Item -ItemType Directory -Force $cfgDir | Out-Null
$had = Test-Path $cfg
if ($had) { Copy-Item $cfg $bak -Force }
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class Shot {
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static int[] Rect(IntPtr h) { RECT r; DwmGetWindowAttribute(h, 9, out r, 16); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
  public static void Save(IntPtr h, string path) { var r = Rect(h); using (var b = new Bitmap(r[2], r[3])) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(r[0], r[1], 0, 0, b.Size); b.Save(path, ImageFormat.Png); } }
}
public static class Post {
  [DllImport("user32.dll")] static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  static IntPtr L(int x, int y) { return (IntPtr)((y << 16) | (x & 0xFFFF)); }
  public static void Click(IntPtr h, int x, int y) {
    PostMessage(h, 0x0200, IntPtr.Zero, L(x, y)); PostMessage(h, 0x0201, (IntPtr)1, L(x, y)); PostMessage(h, 0x0202, IntPtr.Zero, L(x, y));
  }
  // WM_MOUSEWHEEL carries screen coordinates.
  public static void Wheel(IntPtr h, int sx, int sy, int delta) {
    PostMessage(h, 0x020A, (IntPtr)(delta << 16), L(sx, sy));
  }
}
"@
# The app saves settings.json as a secure_file envelope (base64 DPAPI
# payload); plain JSON reads as is.
Add-Type -AssemblyName System.Security
function Setting($name) {
  $j = Get-Content -Raw $cfg | ConvertFrom-Json
  if ($j.format -eq 'codexbar.secure-file') {
    $bytes = [Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($j.payload), $null, 'CurrentUser')
    $j = [Text.Encoding]::UTF8.GetString($bytes) | ConvertFrom-Json
  }
  $j.$name
}
try {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  @{ enabled_providers = @('codex','claude','cursor','gemini','copilot'); ui_language = 'english'; ui_language_follows_system = $false
     theme = 'dark'; refresh_interval_secs = 300; adaptive_refresh = $false; status_checks_enabled = $true
     start_minimized = $false; start_at_login = $false; check_for_updates = $false
     cost_usage_enabled = $true; spend_dashboard_period = 'rolling:30'; spend_dashboard_hidden_source_ids = @() } | ConvertTo-Json | Set-Content -Path $cfg -Encoding UTF8
  # A seed keeps the run offline (no live provider fetch).
  $env:CODEXBAR_SEED_USAGE_JSON = Join-Path $src 'seed4.json'
  $env:CODEXBAR_SEED_USAGE_SPEND_JSON = Join-Path $src 'usage-spend-seed.json'
  $env:CODEXBAR_PROOF_MODE = 'settings:usageSpend'
  $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '200,40'
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $g = Start-Process (Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe') -PassThru
  while ($g.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 20; $g.Refresh() }
  "window_ms=$($sw.ElapsedMilliseconds)"
  Start-Sleep 2
  $h = $g.MainWindowHandle
  $r = [Shot]::Rect($h)
  "rect=$($r -join ',') title=$($g.MainWindowTitle)"
  Start-Sleep 1
  [Shot]::Save($h, (Join-Path $Out 'gpui-usage-top.png'))
  # 7d: first option of the period picker (content x 284..825, y 103..133).
  [Post]::Click($h, 339, 118); Start-Sleep -Milliseconds 800
  "period after 7d click=$(Setting 'spend_dashboard_period') (want rolling:7)"
  [Shot]::Save($h, (Join-Path $Out 'gpui-usage-7d.png'))
  [Post]::Click($h, 448, 118); Start-Sleep -Milliseconds 800
  "period after 30d click=$(Setting 'spend_dashboard_period') (want rolling:30)"
  for ($i = 0; $i -lt 12; $i++) { [Post]::Wheel($h, $r[0] + 560, $r[1] + 300, -120); Start-Sleep -Milliseconds 40 }
  Start-Sleep -Milliseconds 600
  [Shot]::Save($h, (Join-Path $Out 'gpui-usage-bottom.png'))
  # Bottom view: Codex source checkbox (306,529), Copy JSON (336,572), Share (762,572).
  Set-Clipboard -Value 'empty'
  [Post]::Click($h, 336, 572); Start-Sleep -Milliseconds 600
  $clip = (Get-Clipboard -Raw)
  "copy json chars=$($clip.Length) rows=$((($clip | ConvertFrom-Json).rows).Count) (want >1000, 2)"
  [Post]::Click($h, 306, 529); Start-Sleep -Milliseconds 900
  "hidden after Codex click=$((Setting 'spend_dashboard_hidden_source_ids') -join ',') (want codex)"
  [Shot]::Save($h, (Join-Path $Out 'gpui-usage-hidden.png'))
  [Post]::Click($h, 306, 529); Start-Sleep -Milliseconds 900
  "hidden after 2nd click=[$((Setting 'spend_dashboard_hidden_source_ids') -join ',')] (want empty)"
  [Post]::Click($h, 762, 572); Start-Sleep -Milliseconds 500
  [Shot]::Save($h, (Join-Path $Out 'gpui-usage-share.png'))
  "alive=$(-not $g.HasExited)"
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  if ($had) { Move-Item $bak $cfg -Force } else { Remove-Item $cfg -ErrorAction SilentlyContinue }
  "settings restored: $had"
}
