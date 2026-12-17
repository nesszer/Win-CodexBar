# Settings > General check: GPUI screenshots (top, scrolled bottom, an open
# select) plus background clicks on Start minimized and the Appearance select,
# read back from settings.json. Answer key: the Tauri proof capture
# .proof/screens/settings-general-*.  settings.json is copied aside and
# restored either way (#1312). Start at login is never clicked (registry).
param([string]$Out)
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$cfgDir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $cfgDir 'settings.json'; $bak = "$cfg.settings-check.bak"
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
     start_minimized = $false; start_at_login = $false; check_for_updates = $false } | ConvertTo-Json | Set-Content -Path $cfg -Encoding UTF8
  # A seed keeps the run offline (no live provider fetch).
  $env:CODEXBAR_SEED_USAGE_JSON = Join-Path $src 'seed4.json'
  $env:CODEXBAR_PROOF_MODE = 'settings:general'
  $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '200,40'
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $g = Start-Process (Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe') -PassThru
  while ($g.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 20; $g.Refresh() }
  "window_ms=$($sw.ElapsedMilliseconds)"
  Start-Sleep 2
  $h = $g.MainWindowHandle
  $r = [Shot]::Rect($h)
  "rect=$($r -join ',') title=$($g.MainWindowTitle)"
  [Shot]::Save($h, (Join-Path $Out 'gpui-settings-top.png'))

  # Start minimized toggle: right edge of the content box, 5th System row.
  [Post]::Click($h, 797, 335); Start-Sleep -Milliseconds 600
  "start_minimized after click=$(Setting 'start_minimized') (want True)"
  [Post]::Click($h, 797, 335); Start-Sleep -Milliseconds 600
  "start_minimized after 2nd click=$(Setting 'start_minimized') (want False)"

  # Appearance select (3rd row): open it, shoot, pick Light.
  [Post]::Click($h, 772, 236); Start-Sleep -Milliseconds 600
  [Shot]::Save($h, (Join-Path $Out 'gpui-settings-select.png'))
  [Post]::Click($h, 772, 293); Start-Sleep -Milliseconds 600
  "theme after pick=$(Setting 'theme') (want light)"

  # Scroll the content to the bottom.
  for ($i = 0; $i -lt 12; $i++) { [Post]::Wheel($h, $r[0] + 560, $r[1] + 300, -120); Start-Sleep -Milliseconds 40 }
  Start-Sleep -Milliseconds 600
  [Shot]::Save($h, (Join-Path $Out 'gpui-settings-bottom.png'))

  # Sidebar: click Advanced, then back with the title-bar arrow.
  [Post]::Click($h, 60, 230); Start-Sleep -Milliseconds 500
  [Shot]::Save($h, (Join-Path $Out 'gpui-settings-advanced.png'))
  [Post]::Click($h, 23, 16); Start-Sleep -Milliseconds 500
  [Shot]::Save($h, (Join-Path $Out 'gpui-settings-back.png'))
  "alive=$(-not $g.HasExited)"
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  if ($had) { Move-Item $bak $cfg -Force } else { Remove-Item $cfg -ErrorAction SilentlyContinue }
  "settings restored: $had"
}
