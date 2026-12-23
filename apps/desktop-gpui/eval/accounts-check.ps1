# Account lanes check: GPUI screenshots of the Overview with "Show all accounts"
# on, public and private, from seed-accounts*.json (the Tauri proof fixture
# overview-all-accounts, classic panel). The answer key is the Tauri DOM from
# the browser proof. settings.json is copied aside and restored either way (#1312).
param([string]$Out)
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$cfgDir = Join-Path $env:APPDATA 'CodexBar'; $cfg = Join-Path $cfgDir 'settings.json'; $bak = "$cfg.accounts-check.bak"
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
"@
# {{N}} in a seed is now plus N minutes, so reset countdowns read like the fixture's.
function Stamp($name) {
  $now = [DateTimeOffset]::UtcNow
  $raw = Get-Content -Raw -Encoding UTF8 (Join-Path $src $name)
  $raw = [regex]::Replace($raw, '\{\{(-?\d+)\}\}', { param($m) $now.AddMinutes([int]$m.Groups[1].Value).ToString("yyyy-MM-ddTHH:mm:ssK") })
  $path = Join-Path $env:TEMP "codexbar-$name"; [IO.File]::WriteAllText($path, $raw); $path
}
try {
  foreach ($run in @(@{ name='public'; hide=$false; seed='seed-accounts.json' }, @{ name='private'; hide=$true; seed='seed-accounts-private.json' })) {
    Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
    # Plain JSON is accepted by secure_file::read_string; unset keys take defaults.
    @{ enabled_providers = @('codex','claude'); merged_overview_all_accounts = $true; hide_personal_info = $run.hide; show_as_used = $true
       tray_panel_style = 'classic'; start_at_login = $false; check_for_updates = $false } | ConvertTo-Json | Set-Content -Path $cfg -Encoding UTF8
    $env:CODEXBAR_SEED_USAGE_JSON = Join-Path $src 'seed4.json'
    $env:CODEXBAR_SEED_SPEND_JSON = Join-Path $src 'spend3.json'
    $env:CODEXBAR_SEED_ACCOUNTS_JSON = Stamp $run.seed
    $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '1013,9'
    $g = Start-Process (Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe') -PassThru
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while ($g.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 50; $g.Refresh() }
    Start-Sleep 2
    "$($run.name) rect=$(([Shot]::Rect($g.MainWindowHandle)) -join ',')"
    [Shot]::Save($g.MainWindowHandle, (Join-Path $Out "gpui-accounts-$($run.name).png"))
  }
} finally {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  if ($had) { Move-Item $bak $cfg -Force } else { Remove-Item $cfg -ErrorAction SilentlyContinue }
  "settings restored: $had"
}
