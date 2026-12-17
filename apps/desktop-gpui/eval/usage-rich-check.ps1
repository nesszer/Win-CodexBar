# Usage & Spend breakdown check over usage-spend-rich.json (synthetic):
# rich-steps.txt runs snap:<name>, wheel:<n>, click:<x>:<y> in order.
# settings.json is copied aside and restored either way (#1312).
param([string]$Out)
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$cfgDir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $cfgDir 'settings.json'; $bak = "$cfg.usage-check.bak"
New-Item -ItemType Directory -Force $cfgDir | Out-Null
$had = Test-Path $cfg
if ($had) { Copy-Item $cfg $bak -Force }
# api_keys.json too: the text-input proof saves a synthetic key.
$keys = Join-Path $cfgDir 'api_keys.json'; $keysBak = "$keys.usage-check.bak"; $hadKeys = Test-Path $keys
if ($hadKeys) { Copy-Item $keys $keysBak -Force }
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
  [DllImport("user32.dll")] static extern uint MapVirtualKey(uint c, uint t);
  [DllImport("user32.dll")] static extern short VkKeyScan(char c);
  // WM_KEYDOWN, WM_CHAR, WM_KEYUP for one character, posted (no focus change).
  public static void Key(IntPtr h, char c) {
    int vk = VkKeyScan(c) & 0xFF; Vk(h, vk, c);
  }
  public static void Vk(IntPtr h, int vk) { Vk(h, vk, '\0'); }
  // WM_KEYDOWN and WM_KEYUP only: the app's message loop runs TranslateMessage, which
  // makes the WM_CHAR, as with a real keyboard. Lowercase and digits only (no shift state).
  public static void Type(IntPtr h, char c) { Vk(h, VkKeyScan(c) & 0xFF, '\0'); }
  static void Vk(IntPtr h, int vk, char c) {
    int scan = (int)MapVirtualKey((uint)vk, 0);
    PostMessage(h, 0x0100, (IntPtr)vk, (IntPtr)(1 | (scan << 16)));
    if (c != '\0') PostMessage(h, 0x0102, (IntPtr)c, (IntPtr)(1 | (scan << 16)));
    PostMessage(h, 0x0101, (IntPtr)vk, (IntPtr)(1 | (scan << 16) | unchecked((int)0xC0000000)));
    System.Threading.Thread.Sleep(30);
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
  # RICH_SETTINGS: a JSON object in eval\ whose keys replace these defaults.
  if ($env:RICH_SETTINGS) {
    $extra = Get-Content -Raw (Join-Path $src $env:RICH_SETTINGS) | ConvertFrom-Json
  }
  $cfgObj = @{ enabled_providers = @('codex','claude','cursor','gemini','copilot'); ui_language = 'english'; ui_language_follows_system = $false
     theme = 'dark'; refresh_interval_secs = 300; adaptive_refresh = $false; status_checks_enabled = $true
     start_minimized = $false; start_at_login = $false; check_for_updates = $false; hide_personal_info = $false
     cost_usage_enabled = $true; spend_dashboard_period = 'rolling:30'; spend_dashboard_hidden_source_ids = @() }
  if ($env:RICH_SETTINGS) { foreach ($q in $extra.PSObject.Properties) { $cfgObj[$q.Name] = $q.Value } }
  $cfgObj | ConvertTo-Json -Depth 20 | Set-Content -Path $cfg -Encoding UTF8
  $env:CODEXBAR_SEED_USAGE_JSON = Join-Path $src $(if ($env:RICH_USAGE_SEED) { $env:RICH_USAGE_SEED } else { 'seed4.json' })
  $seedName = if ($env:RICH_SEED) { $env:RICH_SEED } else { 'usage-spend-rich.json' }
  $env:CODEXBAR_SEED_USAGE_SPEND_JSON = Join-Path $src $seedName
  $env:CODEXBAR_SEED_SESSION_DETAILS_JSON = Join-Path $src 'session-details-seed.json'
  $pane = if ($env:RICH_PANE) { $env:RICH_PANE } else { 'usageSpend' }
  $env:CODEXBAR_PROOF_MODE = "settings:$pane"
  $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '200,40'
  $sw = [Diagnostics.Stopwatch]::StartNew()
  $g = Start-Process (Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe') -PassThru
  while ($g.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 20; $g.Refresh() }
  Start-Sleep 3
  $h = $g.MainWindowHandle
  $r = [Shot]::Rect($h)
  "rect=$($r -join ',')"
  function Wheel($n) { for ($i = 0; $i -lt [Math]::Abs($n); $i++) { [Post]::Wheel($h, $r[0] + 560, $r[1] + 300, [Math]::Sign($n) * -120); Start-Sleep -Milliseconds 40 }; Start-Sleep -Milliseconds 600 }
  $prefix = if ($env:RICH_PREFIX) { $env:RICH_PREFIX } else { 'rich' }
  $stepsName = if ($env:RICH_STEPS) { $env:RICH_STEPS } else { 'rich-steps.txt' }
  function Snap($name) { [Shot]::Save($h, (Join-Path $Out "$prefix-$name.png")) }
  foreach ($step in ((Get-Content (Join-Path $src $stepsName) -Raw).Trim() -split ';')) {
    $p = $step -split ':'
    switch ($p[0]) {
      'snap'  { Snap $p[1] }
      'wheel' { Wheel ([int]$p[1]) }
      'key'   { foreach ($c in $p[1].ToCharArray()) { [Post]::Key($h, $c) }; Start-Sleep -Milliseconds 500 }
      'wait'  { Start-Sleep -Milliseconds ([int]$p[1]) }
      'esc'   { [Post]::Vk($h, 0x1B); Start-Sleep -Milliseconds 500 }
      'enter' { [Post]::Vk($h, 0x0D); Start-Sleep -Milliseconds 700 }
      'type'  { foreach ($c in $p[1].ToCharArray()) { [Post]::Type($h, $c) }; Start-Sleep -Milliseconds 500 }
      'bksp'  { [Post]::Vk($h, 0x08); Start-Sleep -Milliseconds 300 }
      # Saved API keys: provider, label and key length only (synthetic keys, never printed).
      'keys'  { if (Test-Path $keys) { $j = Get-Content -Raw $keys | ConvertFrom-Json
                  if ($j.format -eq 'codexbar.secure-file') { $j = [Text.Encoding]::UTF8.GetString([Security.Cryptography.ProtectedData]::Unprotect([Convert]::FromBase64String($j.payload), $null, 'CurrentUser')) | ConvertFrom-Json }
                  foreach ($q in $j.keys.PSObject.Properties) { "key[$($p[1])] $($q.Name) label=$($q.Value.label) len=$($q.Value.api_key.Length)" } } else { "key[$($p[1])] none" } }
      'click' { [Post]::Click($h, [int]$p[1], [int]$p[2]); Start-Sleep -Milliseconds 700 }
    }
  }
  "alive=$(-not $g.HasExited)"
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  if ($had) { Move-Item $bak $cfg -Force } else { Remove-Item $cfg -ErrorAction SilentlyContinue }
  if ($hadKeys) { Move-Item $keysBak $keys -Force } else { Remove-Item $keys -ErrorAction SilentlyContinue }
  "settings restored: $had keys restored: $hadKeys"
}
