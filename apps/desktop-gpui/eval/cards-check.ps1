# Card details check: Tauri DOM (CDP) and a GPUI screenshot on seed4.json.
# Reads only; settings.json is copied aside and restored either way (#1312).
param([string]$Out)
$ErrorActionPreference = 'Continue'
$src = Join-Path $env:USERPROFILE 'gpui-spike\eval'
$cfg = Join-Path $env:APPDATA 'CodexBar\settings.json'
$bak = Join-Path $env:TEMP 'codexbar-settings-cards.bak'
Copy-Item $cfg $bak -Force
Add-Type -ReferencedAssemblies System.Drawing @"
using System; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class Shot {
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static int[] Rect(IntPtr h) { RECT r; DwmGetWindowAttribute(h, 9, out r, 16); return new[] { r.L, r.T, r.R - r.L, r.B - r.T }; }
  public static void Save(IntPtr h, string path) { var r = Rect(h); using (var b = new Bitmap(r[2], r[3])) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(r[0], r[1], 0, 0, b.Size); b.Save(path, ImageFormat.Png); } }
}
"@
try {
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
  $env:CODEXBAR_SEED_USAGE_JSON = Join-Path $src 'seed4.json'
  $env:CODEXBAR_PROOF_MODE = 'popOut'
  $env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = '--remote-debugging-port=9334'
  $t = Start-Process (Join-Path $env:USERPROFILE 'cargo-target\wcb-main\release\codexbar-desktop-tauri.exe') -PassThru
  Start-Sleep 8
  & 'C:\dev\tools\node-v24.22.1-win-x64\node.exe' (Join-Path $src 'dom-dump.mjs') 9334 (Join-Path $Out 'tauri-cards.json') 2>&1 | Select-Object -Last 1
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 2
  Remove-Item Env:CODEXBAR_PROOF_MODE, Env:WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS
  $env:CODEXBAR_PROOF_WINDOW_ORIGIN = '1013,9'
  $env:CODEXBAR_SEED_SPEND_JSON = Join-Path $src 'spend3.json'
  $g = Start-Process (Join-Path $env:USERPROFILE 'cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe') -PassThru
  $sw = [Diagnostics.Stopwatch]::StartNew()
  while ($g.MainWindowHandle -eq 0 -and $sw.ElapsedMilliseconds -lt 10000) { Start-Sleep -Milliseconds 50; $g.Refresh() }
  Start-Sleep 2
  "gpui rect=$(([Shot]::Rect($g.MainWindowHandle)) -join ',')"
  [Shot]::Save($g.MainWindowHandle, (Join-Path $Out 'gpui-cards.png'))
  Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force
} finally {
  Copy-Item $bak $cfg -Force
  "settings_restored=$((Get-FileHash $cfg).Hash -eq (Get-FileHash $bak).Hash)"
}
