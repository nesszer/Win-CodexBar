# Live check of the round 17-18 GPUI views: background screenshots only (no focus
# change), settings read back from disk. settings.json and window_geometry.json are
# copied aside and restored in finally (#1312). Start at login is never touched.
param([string]$Out, [string]$Pass = 'snap')
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$exe = Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe'
$dir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $dir 'settings.json'; $geo = Join-Path $dir 'window_geometry.json'; $fbp = Join-Path $dir 'floatbar-position.json'
$keep = @{}
foreach ($f in @($cfg, $geo, $fbp)) { if (Test-Path $f) { Copy-Item $f "$f.live.bak" -Force; $keep[$f] = $true } else { $keep[$f] = $false } }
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
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUTINFO i);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] struct LASTINPUTINFO { public uint cb, t; }
  public static uint IdleMs() { var i = new LASTINPUTINFO(); i.cb = 8; GetLastInputInfo(ref i); return (uint)Environment.TickCount - i.t; }
  [DllImport("user32.dll")] static extern bool GetGUIThreadInfo(uint t, ref GTI g);
  [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
  [StructLayout(LayoutKind.Sequential)] struct GTI { public uint cb, flags; public IntPtr a, f, c, m, ms, caret; public RECT rc; }
  public static string Thread(IntPtr h) { uint pid; uint t = GetWindowThreadProcessId(h, out pid); var g = new GTI(); g.cb = (uint)Marshal.SizeOf(g); GetGUIThreadInfo(t, ref g); return "flags=0x" + g.flags.ToString("x") + " capture=" + g.c + " active=" + g.a; }
  public static string Cur() { POINT p; GetCursorPos(out p); return p.X + "," + p.Y; }
  public static void MoveAbs(int x, int y) { int w = GetSystemMetrics(0) - 1, hh = GetSystemMetrics(1) - 1; mouse_event(0x8001, x * 65535 / w, y * 65535 / hh, 0, IntPtr.Zero); }
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  public static IntPtr Smallest(int pid) { IntPtr best = IntPtr.Zero; int bh = int.MaxValue; EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid && IsWindowVisible(h)) { var r = Rect(h); if (r[3] > 0 && r[3] < bh) { bh = r[3]; best = h; } } return true; }, IntPtr.Zero); return best; }
  public static void Down() { mouse_event(0x0002, 0, 0, 0, IntPtr.Zero); }
  public static void Up() { mouse_event(0x0004, 0, 0, 0, IntPtr.Zero); }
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
  if ($Pass -eq 'drag') {
    # A real drag needs the real cursor. Run it only when nobody is using the VM:
    # no input for 2 minutes and no game or full-screen app in front.
    Remove-Item Env:CODEXBAR_PROOF_WINDOW_ORIGIN
    $fg = [W]::GetForegroundWindow(); $fgPid = 0; [void][W]::GetWindowThreadProcessId($fg, [ref]$fgPid)
    $fgName = (Get-Process -Id $fgPid -ErrorAction SilentlyContinue).ProcessName
    $idle = [W]::IdleMs()
    "gate: idle $idle ms, foreground $fgName"
    if ($env:DRAG_FORCE -eq '1') { "gate: owner said the VM is free; idle check skipped" } elseif ($idle -lt 120000 -or $fgName -match 'fc|fifa|league|game|steam|nexon') { "SKIP real drag: VM in use"; return }
    if ($fgName -match 'fc|fifa|league|game|steam|nexon') { "SKIP real drag: a game is in front"; return }
    Base 'dark' $true
    if (Test-Path $geo) { Remove-Item $geo }
    $p = Open $null; $h = $p.MainWindowHandle; $r = [W]::Rect($h); $s = [W]::GetDpiForWindow($h) / 96.0
    "flyout opened at $($r -join ',') scale $s"
    [W]::Shot($h, (Join-Path $Out 'drag-before.png'))
    Start-Sleep 3
    $c = New-Object W+POINT; [void][W]::GetCursorPos([ref]$c)
    $gx = $r[0] + [int]($r[2] / 2); $gy = $r[1] + [int](($env:DRAG_GRIP_Y -as [int]) * $s)
    try {
      [W]::MoveAbs($gx, $gy); Start-Sleep -Milliseconds 150
      "cursor at $([W]::Cur()) (wanted $gx,$gy); thread $([W]::Thread($h))"
      [W]::Down(); Start-Sleep -Milliseconds 150
      "after down: thread $([W]::Thread($h))"
      for ($i = 1; $i -le 20; $i++) { [W]::MoveAbs($gx - 20 * $i, $gy + 8 * $i); Start-Sleep -Milliseconds 25 }
      "mid-drag: cursor $([W]::Cur()); window $(([W]::Rect($h)) -join ','); thread $([W]::Thread($h))"
      Start-Sleep -Milliseconds 150; [W]::Up()
    } finally { [W]::Up(); [void][W]::SetCursorPos($c.X, $c.Y) }
    Start-Sleep 2
    "after drag $(([W]::Rect($h)) -join ',') (expected about $($r[0] - 400),$($r[1] + 160))"
    [W]::Shot($h, (Join-Path $Out 'drag-after.png'))
    if (Test-Path $geo) { "geometry: $((Get-Content -Raw $geo) -replace '\s+',' ')" } else { "geometry: no file" }
    [void][W]::SetForegroundWindow($fg)
    $p = Open $null; $h = $p.MainWindowHandle; "reopened at $(([W]::Rect($h)) -join ',')"
    # A real double-click on the grip puts the panel back next to the tray.
    $r2 = [W]::Rect($h); $c = New-Object W+POINT; [void][W]::GetCursorPos([ref]$c)
    try {
      [W]::MoveAbs($r2[0] + [int]($r2[2] / 2), $r2[1] + [int](($env:DRAG_GRIP_Y -as [int]) * $s)); Start-Sleep -Milliseconds 150
      [W]::Down(); [W]::Up(); Start-Sleep -Milliseconds 90; [W]::Down(); [W]::Up()
    } finally { [W]::Up(); [void][W]::SetCursorPos($c.X, $c.Y) }
    Start-Sleep 2; [void][W]::SetForegroundWindow($fg)
    $q = Get-Process codexbar-desktop-gpui -ErrorAction SilentlyContinue | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
    if ($q) { "after double-click $(([W]::Rect($q.MainWindowHandle)) -join ',')" } else { "after double-click: no window" }
    if (Test-Path $geo) { "geometry: $((Get-Content -Raw $geo) -replace '\s+',' ')" } else { "geometry: no file" }
  }
  if ($Pass -eq 'fbdrag') {
    if ($env:DRAG_FORCE -ne '1') { "SKIP: needs the owner's go"; return }
    Remove-Item Env:CODEXBAR_PROOF_WINDOW_ORIGIN
    @{ enabled_providers = @('codex','claude','gemini'); ui_language = 'english'; ui_language_follows_system = $false
       theme = 'dark'; float_bar_enabled = $true; float_bar_scale = 150; float_bar_opacity = 100
       start_at_login = $false; check_for_updates = $false } | ConvertTo-Json | Set-Content -Path $cfg -Encoding UTF8
    if (Test-Path $fbp) { Remove-Item $fbp }
    $fg = [W]::GetForegroundWindow()
    $p = Open $null; Start-Sleep 2; $h = [W]::Smallest($p.Id); $r = [W]::Rect($h); $s = [W]::GetDpiForWindow($h) / 96.0
    "float bar at $($r -join ',') scale $s"
    [W]::Shot($h, (Join-Path $Out 'fb-before.png'))
    $c = New-Object W+POINT; [void][W]::GetCursorPos([ref]$c)
    $gx = $r[0] + [int](12 * $s); $gy = $r[1] + [int]($r[3] / 2)
    try {
      [W]::MoveAbs($gx, $gy); Start-Sleep -Milliseconds 150
      [W]::Down(); Start-Sleep -Milliseconds 150
      for ($i = 1; $i -le 20; $i++) { [W]::MoveAbs($gx - 15 * $i, $gy + 10 * $i); Start-Sleep -Milliseconds 25 }
      "mid-drag: window $(([W]::Rect($h)) -join ','); thread $([W]::Thread($h))"
      Start-Sleep -Milliseconds 150; [W]::Up()
    } finally { [W]::Up(); [void][W]::SetCursorPos($c.X, $c.Y); [void][W]::SetForegroundWindow($fg) }
    Start-Sleep 2
    "after drag $(([W]::Rect($h)) -join ',') (expected about $($r[0] - 300),$($r[1] + 200))"
    [W]::Shot($h, (Join-Path $Out 'fb-after.png'))
    if (Test-Path $fbp) { "position file: $((Get-Content -Raw $fbp) -replace '\s+',' ')" } else { "position file: none" }
    $p = Open $null; Start-Sleep 2; "reopened at $(([W]::Rect([W]::Smallest($p.Id))) -join ',')"
  }
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  foreach ($f in @($cfg, $geo, $fbp)) { if ($keep[$f]) { Move-Item "$f.live.bak" $f -Force } else { Remove-Item $f -ErrorAction SilentlyContinue } }
  "restored settings and geometry"
}
