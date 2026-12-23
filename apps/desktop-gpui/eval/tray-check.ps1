# Live-mode tray check for the GPUI shell (no seed): the app starts with only a
# tray icon, a left click (posted to tray-icon's own window as Explorer would)
# opens the flyout next to the icon, a second click hides it, and losing focus
# hides it. Also samples memory and idle CPU with the flyout hidden.
param([string]$Exe, [string]$Out)
Add-Type -ReferencedAssemblies System.Drawing,System.Windows.Forms -TypeDefinition @"
using System; using System.Collections.Generic; using System.Text; using System.Drawing; using System.Drawing.Imaging; using System.Runtime.InteropServices;
public static class T {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern IntPtr GetForegroundWindow();
  [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("dwmapi.dll")] static extern int DwmGetWindowAttribute(IntPtr h, int a, out RECT r, int s);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  public static List<string> Windows(int pid) {
    var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid) { var s = new StringBuilder(128); GetClassName(h, s, 128); RECT r; DwmGetWindowAttribute(h, 9, out r, 16); o.Add(h.ToInt64() + "|" + s + "|" + (IsWindowVisible(h) ? "visible" : "hidden") + "|" + r.L + "," + r.T + "," + (r.R - r.L) + "," + (r.B - r.T)); } return true; }, IntPtr.Zero);
    return o;
  }
  public static void Shot(string path) { var b0 = System.Windows.Forms.Screen.PrimaryScreen.Bounds; using (var b = new Bitmap(b0.Width, b0.Height)) { using (var g = Graphics.FromImage(b)) g.CopyFromScreen(0, 0, 0, 0, b.Size); b.Save(path, ImageFormat.Png); } }
}
"@
function Visible($id) { [T]::Windows($id) | ? { $_ -match '\|visible\|' -and $_ -notmatch 'tray_icon_app' } }
function TrayHwnd($id) { [IntPtr][long](([T]::Windows($id) | ? { $_ -match 'tray_icon_app' } | Select-Object -First 1) -split '\|')[0] }
function Click($id) { [void][T]::PostMessage((TrayHwnd $id), 6002, [IntPtr]::Zero, [IntPtr]0x202) }
Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
Remove-Item Env:CODEXBAR_SEED_USAGE_JSON, Env:CODEXBAR_PROOF_MODE, Env:CODEXBAR_SEED_SPEND_JSON, Env:CODEXBAR_PROOF_WINDOW_ORIGIN -ErrorAction SilentlyContinue
$p = Start-Process $Exe -PassThru; Start-Sleep 3
"start: tray_window=$((TrayHwnd $p.Id) -ne 0) visible_windows=$(@(Visible $p.Id).Count)"
Click $p.Id; Start-Sleep -Milliseconds 800
"click1: $(Visible $p.Id)"
[T]::Shot((Join-Path $Out 'tray-open.png'))
Click $p.Id; Start-Sleep -Milliseconds 800
"click2: visible_windows=$(@(Visible $p.Id).Count)"
Start-Sleep -Milliseconds 500
Click $p.Id; Start-Sleep -Milliseconds 800
"click3: $(Visible $p.Id)"
$fly = [IntPtr][long]((@(Visible $p.Id)[0]) -split '\|')[0]
"click3 flyout_is_foreground=$([T]::GetForegroundWindow() -eq $fly)"
# A posted click carries no foreground right, so Windows may not activate the
# flyout here; deliver the deactivation GPUI would get from a real blur.
[void][T]::PostMessage($fly, 0x0006, [IntPtr]::Zero, [IntPtr]::Zero)  # WM_ACTIVATE, WA_INACTIVE
Start-Sleep -Milliseconds 800
"after_blur: visible_windows=$(@(Visible $p.Id).Count)"
Click $p.Id; Start-Sleep -Milliseconds 800
"click_right_after_blur (ignored if under 400 ms, else reopens): visible_windows=$(@(Visible $p.Id).Count)"
Click $p.Id; Start-Sleep -Milliseconds 800
Start-Sleep 20   # let the live refresh finish
Click $p.Id; Start-Sleep -Milliseconds 800
"click4 after refresh: $(Visible $p.Id)"
[T]::Shot((Join-Path $Out 'tray-live.png'))
Click $p.Id; Start-Sleep 3
$p.Refresh(); $c0 = $p.TotalProcessorTime.TotalMilliseconds; Start-Sleep 10; $p.Refresh()
"hidden idle: private_mb=$([math]::Round($p.PrivateMemorySize64/1MB,1)) ws_mb=$([math]::Round($p.WorkingSet64/1MB,1)) idle_cpu_ms_per_10s=$([math]::Round($p.TotalProcessorTime.TotalMilliseconds - $c0))"
$p | Stop-Process -Force
