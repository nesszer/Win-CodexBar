# Live check of the round 17-18 GPUI views: background screenshots only (no focus
# change), settings read back from disk. settings.json and window_geometry.json are
# copied aside and restored in finally (#1312). Start at login is never touched.
param([string]$Out, [string]$Pass = 'snap')
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$exe = Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe'
$dir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $dir 'settings.json'; $geo = Join-Path $dir 'window_geometry.json'
$keep = @{}
foreach ($f in @($cfg, $geo)) { if (Test-Path $f) { Copy-Item $f "$f.live.bak" -Force; $keep[$f] = $true } else { $keep[$f] = $false } }
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class W {
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [DllImport("user32.dll")] static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  static IntPtr L(int x, int y) { return (IntPtr)((y << 16) | (x & 0xFFFF)); }
  public static int[] Rect(IntPtr h) { RECT r; DwmGetWindowAttribute(h, 9, out r, 16); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
  public static void Shot(IntPtr h, string p) { var r = Rect(h); using (var b = new Bitmap(r[2], r[3])) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(r[0], r[1], 0, 0, b.Size); b.Save(p, ImageFormat.Png); } }
  public static void Click(IntPtr h, int x, int y) { PostMessage(h, 0x0200, IntPtr.Zero, L(x, y)); PostMessage(h, 0x0201, (IntPtr)1, L(x, y)); PostMessage(h, 0x0202, IntPtr.Zero, L(x, y)); }
  public static void Wheel(IntPtr h, int sx, int sy, int d) { PostMessage(h, 0x020A, (IntPtr)(d << 16), L(sx, sy)); }
}
"@
Add-Type -AssemblyName System.Security
function ReadSecure($path) {
  $j = Get-Content -Raw $path | ConvertFrom-Json
  if ($j.format -eq 'codexbar.secure-file') {
    $bytes = [Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($j.payload), $null, 'CurrentUser')
    return [Text.Encoding]::UTF8.GetString($bytes)
  }
  Get-Content -Raw $path
}
function Base($theme, $movable) {
  @{ enabled_providers = @('codex','claude','gemini'); ui_language = 'english'; ui_language_follows_system = $false
     theme = $theme; refresh_interval_secs = 300; adaptive_refresh = $false; start_minimized = $false
     start_at_login = $false; check_for_updates = $false; tray_panel_movable = $movable } | ConvertTo-Json | Set-Content -Path $cfg -Encoding UTF8
}
function Open($mode) {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  if ($mode) { $env:CODEXBAR_PROOF_MODE = $mode } else { Remove-Item Env:CODEXBAR_PROOF_MODE -ErrorAction SilentlyContinue }
  $p = Start-Process $exe -PassThru; $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($p.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 20; $p.Refresh() }
  Start-Sleep 2; $p
}
function Pages($p, $tag, $n) {
  $h = $p.MainWindowHandle; $r = [W]::Rect($h)
  [W]::Shot($h, (Join-Path $Out "$tag-0.png"))
  for ($i = 1; $i -le $n; $i++) {
    for ($k = 0; $k -lt 4; $k++) { [W]::Wheel($h, $r[0] + 560, $r[1] + 350, -120); Start-Sleep -Milliseconds 30 }
    Start-Sleep -Milliseconds 700; [W]::Shot($h, (Join-Path $Out "$tag-$i.png"))
  }
}
try {
  $env:CODEXBAR_SEED_USAGE_JSON = Join-Path $src 'seed5.json'
  $env:CODEXBAR_SEED_SPEND_JSON = Join-Path $src 'spend3.json'
  $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '200,40'
  if ($Pass -eq 'snap') {
    Base 'dark' $false
    foreach ($t in @('codex','claude','gemini')) { $p = Open "settings:providers:$t"; Pages $p "live-$t" 7 }
    foreach ($t in @('advanced','about','menu')) { $p = Open "settings:$t"; Pages $p "live-$t" 3 }
    Base 'light' $false
    $p = Open 'settings:providers:codex'; Pages $p 'live-light-codex' 3
    $p = Open $null; Start-Sleep 1; [W]::Shot($p.MainWindowHandle, (Join-Path $Out 'live-light-flyout.png'))
  }
  if ($Pass -eq 'move') {
    Remove-Item Env:CODEXBAR_PROOF_WINDOW_ORIGIN
    Base 'dark' $true
    if (Test-Path $geo) { Remove-Item $geo }
    $p = Open $null; $h = $p.MainWindowHandle; $r = [W]::Rect($h)
    "flyout opened at $($r -join ',')"
    Start-Sleep 3
    [void][W]::SetWindowPos($h, [IntPtr]::Zero, 300, 200, 0, 0, 0x0001 -bor 0x0004 -bor 0x0010)
    Start-Sleep 2
    "after move $(([W]::Rect($h)) -join ',')"
    if (Test-Path $geo) { "geometry: $((Get-Content -Raw $geo) -replace '\s+',' ')" } else { "geometry: no file" }
    $p = Open $null; "reopened at $(([W]::Rect($p.MainWindowHandle)) -join ',')"
    [W]::Shot($p.MainWindowHandle, (Join-Path $Out 'live-moved-flyout.png'))
    Base 'dark' $false
    $p = Open $null; "movable off, opened at $(([W]::Rect($p.MainWindowHandle)) -join ',')"
  }
  if ($Pass -eq 'click') {
    Base 'dark' $false
    $p = Open 'settings:providers:gemini'; $h = $p.MainWindowHandle; $r = [W]::Rect($h)
    $cx = [int]$env:LIVE_COPY_X; $cy = [int]$env:LIVE_COPY_Y; $scroll = [int]$env:LIVE_COPY_SCROLL
    for ($k = 0; $k -lt $scroll; $k++) { [W]::Wheel($h, $r[0] + 560, $r[1] + 350, -120); Start-Sleep -Milliseconds 30 }
    Start-Sleep -Milliseconds 700
    [W]::Shot($h, (Join-Path $Out 'live-copy-before.png'))
    [W]::Click($h, $cx, $cy); Start-Sleep -Milliseconds 250
    [W]::Shot($h, (Join-Path $Out 'live-copy-during.png'))
    "clipboard: $((Get-Clipboard) -join ' ')"
    Start-Sleep -Milliseconds 1200
    [W]::Shot($h, (Join-Path $Out 'live-copy-after.png'))
  }
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  foreach ($f in @($cfg, $geo)) { if ($keep[$f]) { Move-Item "$f.live.bak" $f -Force } else { Remove-Item $f -ErrorAction SilentlyContinue } }
  "restored settings and geometry"
}
