# Live check of the GPUI desktop app on a Windows desktop, following the rules in
# docs/WINDOWS_PROOF.md: background screenshots and PostMessage input by default, so the
# check never takes focus or moves the cursor unless -AllowInput is given.
#
# Usage (from the repo root, in PowerShell on Windows):
#   .\scripts\gpui-live-check.ps1 -Exe <abs path>\codexbar-desktop-gpui.exe -Out <folder>
#   .\scripts\gpui-live-check.ps1 -Exe <exe> -Out <folder> -Seed <abs path>\seed.json -Pass move
#   .\scripts\gpui-live-check.ps1 -Exe <exe> -Out <folder> -Pass drag -AllowInput
#
# Settings go to a temp folder through CODEXBAR_CONFIG, which the app reads only in proof
# mode. The real APPDATA files are copied aside and restored in finally (#1312).
# Start at login is never touched.
param(
  [Parameter(Mandatory = $true)][string]$Exe,
  [string]$Seed,
  [string]$Out = (Join-Path ([IO.Path]::GetTempPath()) 'gpui-live-check'),
  [ValidateSet('snap', 'move', 'click', 'floatbar', 'drag', 'fbdrag')][string]$Pass = 'snap',
  [switch]$AllowInput
)
$ErrorActionPreference = 'Continue'
$script:Fails = 0

function Check([string]$Name, [bool]$Ok, [string]$Why = '') {
  if ($Ok) { "PASS $($Name)" } else { $script:Fails++; "FAIL $($Name): $($Why)" }
}

if (-not (Test-Path $Exe)) { Check 'exe exists' $false "no file at $Exe"; exit 1 }
if ($Seed -and -not (Test-Path $Seed)) { Check 'seed exists' $false 'seed file not found'; exit 1 }
if ($Pass -in @('drag', 'fbdrag') -and -not $AllowInput) {
  "SKIP $($Pass): needs -AllowInput (moves the mouse)"
  exit 0
}
New-Item -ItemType Directory -Force $Out | Out-Null

# Isolated settings folder. The app keeps window_geometry.json and floatbar-position.json
# next to the CODEXBAR_CONFIG file.
$tmp = Join-Path ([IO.Path]::GetTempPath()) ('gpui-live-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Force $tmp | Out-Null
$cfg = Join-Path $tmp 'settings.json'
$geo = Join-Path $tmp 'window_geometry.json'
$fbp = Join-Path $tmp 'floatbar-position.json'
$env:CODEXBAR_CONFIG = $cfg

# Real profile: copy aside now, restore in finally.
$appDir = Join-Path $env:APPDATA 'CodexBar'
$realFiles = @((Join-Path $appDir 'settings.json'), (Join-Path $appDir 'window_geometry.json'), (Join-Path $appDir 'floatbar-position.json'))
$keep = @{}
foreach ($f in $realFiles) {
  if (Test-Path $f) { Copy-Item $f "$f.live.bak" -Force; $keep[$f] = $true } else { $keep[$f] = $false }
}

Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [DllImport("user32.dll")] static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr a, int x, int y, int cx, int cy, uint f);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool GetLastInputInfo(ref LASTINPUTINFO i);
  [DllImport("user32.dll")] static extern void mouse_event(uint f, int x, int y, uint d, IntPtr e);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll")] static extern int GetSystemMetrics(int i);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll", EntryPoint = "GetWindowLongPtrW")] static extern IntPtr GetWindowLongPtr(IntPtr h, int i);
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [StructLayout(LayoutKind.Sequential)] struct LASTINPUTINFO { public uint cb, t; }
  static IntPtr L(int x, int y) { return (IntPtr)((y << 16) | (x & 0xFFFF)); }
  [DllImport("user32.dll")] static extern bool SystemParametersInfo(uint a, uint b, out RECT r, uint c);
  public static int WorkBottom() { RECT r; SystemParametersInfo(0x30, 0, out r, 0); return r.B; }
  public static int[] Rect(IntPtr h) { RECT r; DwmGetWindowAttribute(h, 9, out r, 16); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
  public static long ExStyle(IntPtr h) { return GetWindowLongPtr(h, -20).ToInt64(); }
  public static int PidOf(IntPtr h) { uint p; GetWindowThreadProcessId(h, out p); return (int)p; }
  public static void Shot(IntPtr h, string p) { var r = Rect(h); using (var b = new Bitmap(r[2], r[3])) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(r[0], r[1], 0, 0, b.Size); b.Save(p, ImageFormat.Png); } }
  public static void Click(IntPtr h, int x, int y) { PostMessage(h, 0x0200, IntPtr.Zero, L(x, y)); PostMessage(h, 0x0201, (IntPtr)1, L(x, y)); PostMessage(h, 0x0202, IntPtr.Zero, L(x, y)); }
  public static void Wheel(IntPtr h, int sx, int sy, int d) { PostMessage(h, 0x020A, (IntPtr)(d << 16), L(sx, sy)); }
  public static uint IdleMs() { var i = new LASTINPUTINFO(); i.cb = 8; GetLastInputInfo(ref i); return (uint)Environment.TickCount - i.t; }
  public static int[] CurXY() { POINT p; GetCursorPos(out p); return new[] { p.X, p.Y }; }
  public static void MoveAbs(int x, int y) { int w = GetSystemMetrics(0) - 1, hh = GetSystemMetrics(1) - 1; mouse_event(0x8001, x * 65535 / w, y * 65535 / hh, 0, IntPtr.Zero); }
  public static void Down() { mouse_event(0x0002, 0, 0, 0, IntPtr.Zero); }
  public static void Up() { mouse_event(0x0004, 0, 0, 0, IntPtr.Zero); }
  public static IntPtr Smallest(int pid) { IntPtr best = IntPtr.Zero; int bh = int.MaxValue; EnumWindows((h, l) => { if (PidOf(h) == pid && IsWindowVisible(h)) { var r = Rect(h); if (r[3] > 0 && r[3] < bh) { bh = r[3]; best = h; } } return true; }, IntPtr.Zero); return best; }
}
"@
# Physical pixels for SetWindowPos and window rects, as the app uses on a scaled display.
[void][W]::SetProcessDPIAware()

function Base([string]$Theme, [bool]$Movable) {
  @{ enabled_providers = @('codex', 'claude', 'gemini'); ui_language = 'english'; ui_language_follows_system = $false
     theme = $Theme; refresh_interval_secs = 300; adaptive_refresh = $false; start_minimized = $false
     start_at_login = $false; check_for_updates = $false; tray_panel_movable = $Movable } | ConvertTo-Json | WriteCfg
}
# Windows PowerShell 5.1 Set-Content -Encoding UTF8 writes a BOM, which the app's JSON reader rejects.
function WriteCfg {
  process { [IO.File]::WriteAllText($cfg, $_, (New-Object Text.UTF8Encoding $false)) }
}
function StopApp { Get-Process codexbar-desktop-gpui -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1 }
# Always pass a proof mode value. CODEXBAR_CONFIG applies only in proof mode, so a launch
# without one would read the real profile. Any value that is not a named surface (flyout)
# opens the flyout.
function Open([string]$Mode) {
  StopApp
  $env:CODEXBAR_PROOF_MODE = $Mode
  $p = Start-Process $Exe -PassThru
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($p.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 20; $p.Refresh() }
  Start-Sleep 2
  $p
}
function Pages($p, [string]$Tag, [int]$N) {
  $h = $p.MainWindowHandle; $r = [W]::Rect($h)
  [W]::Shot($h, (Join-Path $Out "$Tag-0.png"))
  for ($i = 1; $i -le $N; $i++) {
    for ($k = 0; $k -lt 4; $k++) { [W]::Wheel($h, $r[0] + 560, $r[1] + 350, -120); Start-Sleep -Milliseconds 30 }
    Start-Sleep -Milliseconds 700; [W]::Shot($h, (Join-Path $Out "$Tag-$i.png"))
  }
  for ($i = 0; $i -le $N; $i++) { Check "shot $Tag-$i" (Test-Path (Join-Path $Out "$Tag-$i.png")) 'no screenshot written' }
}
function NearPoint($rect, [int]$x, [int]$y) { [Math]::Abs($rect[0] - $x) -le 8 -and [Math]::Abs($rect[1] - $y) -le 8 }
function GeoText { if (Test-Path $geo) { (Get-Content -Raw $geo) -replace '\s+', ' ' } else { 'no file' } }

if ($Seed) { $env:CODEXBAR_SEED_USAGE_JSON = $Seed } else { Remove-Item Env:CODEXBAR_SEED_USAGE_JSON -ErrorAction SilentlyContinue }
Remove-Item Env:CODEXBAR_PROOF_WINDOW_ORIGIN -ErrorAction SilentlyContinue

try {
  if ($Pass -eq 'snap') {
    Base 'dark' $false
    foreach ($t in @('codex', 'claude', 'gemini')) {
      $p = Open "settings:providers:$t"; Check "window settings:providers:$t" ($p.MainWindowHandle -ne 0) 'no window within 10 s'
      Pages $p "live-$t" 7
    }
    foreach ($t in @('advanced', 'about', 'menu')) {
      $p = Open "settings:$t"; Check "window settings:$t" ($p.MainWindowHandle -ne 0) 'no window within 10 s'
      Pages $p "live-$t" 3
    }
    Base 'light' $false
    $p = Open 'settings:providers:codex'; Check 'window light codex' ($p.MainWindowHandle -ne 0) 'no window within 10 s'
    Pages $p 'live-light-codex' 3
    $p = Open 'flyout'; Check 'window light flyout' ($p.MainWindowHandle -ne 0) 'no window within 10 s'
    Start-Sleep 1; [W]::Shot($p.MainWindowHandle, (Join-Path $Out 'live-light-flyout.png'))
    Check 'shot live-light-flyout' (Test-Path (Join-Path $Out 'live-light-flyout.png')) 'no screenshot written'
  }

  if ($Pass -eq 'move') {
    Base 'dark' $true
    if (Test-Path $geo) { Remove-Item $geo }
    $p = Open 'flyout'; $h = $p.MainWindowHandle
    Check 'flyout opened for move' ($h -ne 0) 'no window within 10 s'
    Start-Sleep 3
    [void][W]::SetWindowPos($h, [IntPtr]::Zero, 300, 200, 0, 0, (0x0001 -bor 0x0004 -bor 0x0010))
    Start-Sleep 2
    $moved = [W]::Rect($h)
    Check 'flyout moved to 300,200' (NearPoint $moved 300 200) "at $($moved -join ',')"
    Check 'geometry saved after move' (Test-Path $geo) 'no window_geometry.json in the temp folder'
    $p = Open 'flyout'; $reopened = [W]::Rect($p.MainWindowHandle)
    # The app clamps a saved spot so the whole panel stays on the work area, 8 logical px in.
    $m = [int](8 * [W]::GetDpiForWindow($p.MainWindowHandle) / 96)
    $wantY = [Math]::Max($m, [Math]::Min(200, [W]::WorkBottom() - $reopened[3] - $m))
    Check 'flyout reopens at saved position' (NearPoint $reopened 300 $wantY) "reopened at $($reopened -join ','), want 300,$wantY"
    [W]::Shot($p.MainWindowHandle, (Join-Path $Out 'live-moved-flyout.png'))
    Base 'dark' $false
    $p = Open 'flyout'; $off = [W]::Rect($p.MainWindowHandle)
    Check 'movable off ignores saved position' (-not (NearPoint $off 300 200)) "opened at $($off -join ',')"
    "info: geometry $(GeoText)"
  }

  if ($Pass -eq 'click') {
    if (-not $env:LIVE_COPY_X -or -not $env:LIVE_COPY_Y) { Check 'click inputs' $false 'set LIVE_COPY_X, LIVE_COPY_Y (and optional LIVE_COPY_SCROLL) to the copy button, in window pixels' }
    else {
      Base 'dark' $false
      $p = Open 'settings:providers:gemini'; $h = $p.MainWindowHandle; $r = [W]::Rect($h)
      Check 'window settings:providers:gemini' ($h -ne 0) 'no window within 10 s'
      $cx = [int]$env:LIVE_COPY_X; $cy = [int]$env:LIVE_COPY_Y; $scroll = [int]$env:LIVE_COPY_SCROLL
      for ($k = 0; $k -lt $scroll; $k++) { [W]::Wheel($h, $r[0] + 560, $r[1] + 350, -120); Start-Sleep -Milliseconds 30 }
      Start-Sleep -Milliseconds 700
      [W]::Shot($h, (Join-Path $Out 'live-copy-before.png'))
      Set-Clipboard -Value ''
      [W]::Click($h, $cx, $cy); Start-Sleep -Milliseconds 250
      [W]::Shot($h, (Join-Path $Out 'live-copy-during.png'))
      Start-Sleep -Milliseconds 1200
      [W]::Shot($h, (Join-Path $Out 'live-copy-after.png'))
      $clip = Get-Clipboard -Raw
      Check 'copy button wrote the clipboard' ([bool]$clip) 'clipboard still empty'
      "info: clipboard length $(@($clip).Length) (content not printed)"
    }
  }

  if ($Pass -eq 'floatbar') {
    @{ enabled_providers = @('codex', 'claude', 'gemini'); ui_language = 'english'; ui_language_follows_system = $false
       theme = 'dark'; float_bar_enabled = $true; float_bar_show_weekly = $true; float_bar_show_reset_inline = $true
       float_bar_opacity = 100; float_bar_scale = 150; show_as_used = $false
       start_at_login = $false; check_for_updates = $false } | ConvertTo-Json | WriteCfg
    if (Test-Path $fbp) { Remove-Item $fbp }
    $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '200,200'
    StopApp
    $env:CODEXBAR_PROOF_MODE = 'floatbar'
    $p = Start-Process $Exe -PassThru; Start-Sleep 10
    $bar = [W]::Smallest($p.Id)
    Check 'floatbar window found' ($bar -ne [IntPtr]::Zero) 'no visible window for the app process'
    if ($bar -ne [IntPtr]::Zero) {
      $r = [W]::Rect($bar); $ex = [W]::ExStyle($bar)
      "info: floatbar rect=$($r -join ',') topmost=$([bool]($ex -band 0x8)) toolwindow=$([bool]($ex -band 0x80)) noactivate=$([bool]($ex -band 0x8000000)) layered=$([bool]($ex -band 0x80000)) transparent=$([bool]($ex -band 0x20))"
      Check 'floatbar topmost' ([bool]($ex -band 0x8)) 'WS_EX_TOPMOST not set'
      Check 'floatbar does not take focus' ([W]::GetForegroundWindow() -ne $bar) 'the float bar is the foreground window'
      [W]::Shot($bar, (Join-Path $Out 'floatbar-gpui.png'))
      Check 'shot floatbar-gpui' (Test-Path (Join-Path $Out 'floatbar-gpui.png')) 'no screenshot written'
    }
    $tree = @($p.Id) + @(Get-CimInstance Win32_Process | Where-Object { $_.ParentProcessId -eq $p.Id } | ForEach-Object { [int]$_.ProcessId })
    $c0 = 0.0
    foreach ($id in $tree) { $q = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($q) { $c0 += $q.TotalProcessorTime.TotalMilliseconds } }
    Start-Sleep 10
    $c1 = 0.0; $mb = 0.0; $n = 0
    foreach ($id in $tree) { $q = Get-Process -Id $id -ErrorAction SilentlyContinue; if ($q) { $n++; $c1 += $q.TotalProcessorTime.TotalMilliseconds; $mb += $q.PrivateMemorySize64 / 1MB } }
    "info: idle processes=$n private_mb=$([math]::Round($mb, 1)) idle_cpu_ms_per_10s=$([math]::Round($c1 - $c0))"
    StopApp
  }

  if ($Pass -eq 'drag') {
    # The real cursor moves here. Run only when the VM is idle (no input for 2 minutes)
    # and no game is in front, unless DRAG_FORCE=1.
    $fg = [W]::GetForegroundWindow(); $fgPid = [W]::PidOf($fg)
    $fgName = (Get-Process -Id $fgPid -ErrorAction SilentlyContinue).ProcessName
    $idle = [W]::IdleMs()
    "info: gate idle $idle ms, foreground $fgName"
    $busy = $fgName -match 'fc|fifa|league|game|steam|nexon'
    if ($busy -and $env:DRAG_FORCE -ne '1') { "SKIP drag: a game is in front ($fgName); set DRAG_FORCE=1 to override" }
    elseif (-not $env:DRAG_GRIP_Y) { Check 'drag inputs' $false 'set DRAG_GRIP_Y to the grip row in window pixels' }
    elseif (($idle -lt 120000) -and $env:DRAG_FORCE -ne '1') { "SKIP drag: VM in use (input within 2 minutes); set DRAG_FORCE=1 to override" }
    else {
      Base 'dark' $true
      if (Test-Path $geo) { Remove-Item $geo }
      $p = Open 'flyout'; $h = $p.MainWindowHandle; $r = [W]::Rect($h); $s = [W]::GetDpiForWindow($h) / 96.0
      [W]::Shot($h, (Join-Path $Out 'drag-before.png'))
      Start-Sleep 3
      $cur = [W]::CurXY()
      $gx = $r[0] + [int]($r[2] / 2); $gy = $r[1] + [int](([int]$env:DRAG_GRIP_Y) * $s)
      try {
        [W]::MoveAbs($gx, $gy); Start-Sleep -Milliseconds 150
        [W]::Down(); Start-Sleep -Milliseconds 150
        for ($i = 1; $i -le 20; $i++) { [W]::MoveAbs($gx - 20 * $i, $gy + 8 * $i); Start-Sleep -Milliseconds 25 }
        Start-Sleep -Milliseconds 150; [W]::Up()
      } finally { [W]::Up(); [void][W]::SetCursorPos($cur[0], $cur[1]) }
      Start-Sleep 2
      $after = [W]::Rect($h)
      Check 'flyout dragged near expected point' ([Math]::Abs($after[0] - ($r[0] - 400)) -le 60 -and [Math]::Abs($after[1] - ($r[1] + 160)) -le 60) "at $($after -join ',') (expected about $($r[0] - 400),$($r[1] + 160))"
      [W]::Shot($h, (Join-Path $Out 'drag-after.png'))
      "info: geometry $(GeoText)"
      [void][W]::SetForegroundWindow($fg)
    }
  }

  if ($Pass -eq 'fbdrag') {
    if ($env:DRAG_FORCE -ne '1') { "SKIP fbdrag: set DRAG_FORCE=1 (the owner said the VM is free)" }
    else {
      @{ enabled_providers = @('codex', 'claude', 'gemini'); ui_language = 'english'; ui_language_follows_system = $false
         theme = 'dark'; float_bar_enabled = $true; float_bar_scale = 150; float_bar_opacity = 100
         start_at_login = $false; check_for_updates = $false } | ConvertTo-Json | WriteCfg
      if (Test-Path $fbp) { Remove-Item $fbp }
      $fg = [W]::GetForegroundWindow()
      $p = Open 'floatbar'; Start-Sleep 2; $h = [W]::Smallest($p.Id)
      Check 'floatbar window found for drag' ($h -ne [IntPtr]::Zero) 'no visible window for the app process'
      if ($h -ne [IntPtr]::Zero) {
        $r = [W]::Rect($h); $s = [W]::GetDpiForWindow($h) / 96.0
        [W]::Shot($h, (Join-Path $Out 'fb-before.png'))
        $cur = [W]::CurXY()
        $gx = $r[0] + [int](12 * $s); $gy = $r[1] + [int]($r[3] / 2)
        try {
          [W]::MoveAbs($gx, $gy); Start-Sleep -Milliseconds 150
          [W]::Down(); Start-Sleep -Milliseconds 150
          for ($i = 1; $i -le 20; $i++) { [W]::MoveAbs($gx - 15 * $i, $gy + 10 * $i); Start-Sleep -Milliseconds 25 }
          Start-Sleep -Milliseconds 150; [W]::Up()
        } finally { [W]::Up(); [void][W]::SetCursorPos($cur[0], $cur[1]); [void][W]::SetForegroundWindow($fg) }
        Start-Sleep 2
        $after = [W]::Rect($h)
        Check 'float bar dragged near expected point' ([Math]::Abs($after[0] - ($r[0] - 300)) -le 60 -and [Math]::Abs($after[1] - ($r[1] + 200)) -le 60) "at $($after -join ',') (expected about $($r[0] - 300),$($r[1] + 200))"
        [W]::Shot($h, (Join-Path $Out 'fb-after.png'))
        Check 'float bar position saved' (Test-Path $fbp) 'no floatbar-position.json in the temp folder'
      }
      StopApp
    }
  }
}
catch {
  Check "$Pass run" $false $_.Exception.Message
}
finally {
  StopApp
  foreach ($f in $realFiles) {
    if ($keep[$f]) { Move-Item "$f.live.bak" $f -Force } else { Remove-Item $f -ErrorAction SilentlyContinue }
  }
  Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
  Remove-Item Env:CODEXBAR_CONFIG, Env:CODEXBAR_PROOF_MODE, Env:CODEXBAR_PROOF_WINDOW_ORIGIN -ErrorAction SilentlyContinue
  'restored profile settings and geometry'
}
if ($script:Fails -gt 0) { exit 1 }
