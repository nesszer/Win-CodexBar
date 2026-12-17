# Hotkey check for the GPUI shell, background only (no key presses).
# 1) While the app runs, RegisterHotKey(Ctrl+Shift+U) from this process fails
#    with 1409 (already registered); after exit it succeeds.
# 2) WM_HOTKEY posted to global-hotkey's own window reaches the handler, and a
#    wrong id is ignored (stderr trace).
# 3) Proof mode (no blur-dismiss, flyout open at start): the posted hotkey
#    closes the flyout and a second one reopens it.
param([string]$Exe, [string]$Out)
Add-Type -TypeDefinition @"
using System; using System.Collections.Generic; using System.Text; using System.Runtime.InteropServices;
public static class H {
  delegate bool EnumProc(IntPtr h, IntPtr l);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc f, IntPtr l);
  [DllImport("user32.dll")] static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] static extern int GetClassName(IntPtr h, StringBuilder s, int n);
  [DllImport("user32.dll")] public static extern IntPtr PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll", SetLastError=true)] public static extern bool RegisterHotKey(IntPtr h, int id, uint mods, uint vk);
  [DllImport("user32.dll")] public static extern bool UnregisterHotKey(IntPtr h, int id);
  public static List<string> Windows(int pid) {
    var o = new List<string>();
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p); if (p == pid) { var s = new StringBuilder(128); GetClassName(h, s, 128); o.Add(h.ToInt64() + "|" + s + "|" + (IsWindowVisible(h) ? "visible" : "hidden")); } return true; }, IntPtr.Zero);
    return o;
  }
}
"@
function Flyouts($id) { @([H]::Windows($id) | ? { $_ -match '\|Zed::Window\|visible' }).Count }
function HkWindow($id) { [IntPtr][long](([H]::Windows($id) | ? { $_ -match 'global_hotkey_app' } | Select-Object -First 1) -split '\|')[0] }
function Try-Register { $ok = [H]::RegisterHotKey([IntPtr]::Zero, 7777, 0x0006 -bor 0x4000, 0x55); $err = [Runtime.InteropServices.Marshal]::GetLastWin32Error(); if ($ok) { [void][H]::UnregisterHotKey([IntPtr]::Zero, 7777) }; "ok=$ok err=$err" }
function Press($h, $id) { [void][H]::PostMessage($h, 0x0312, [IntPtr]$id, [IntPtr]0); Start-Sleep -Milliseconds 800 }
Get-Process codexbar* -ErrorAction SilentlyContinue | Stop-Process -Force; Start-Sleep 1
Remove-Item Env:CODEXBAR_SEED_USAGE_JSON, Env:CODEXBAR_PROOF_MODE, Env:CODEXBAR_SEED_SPEND_JSON, Env:CODEXBAR_PROOF_WINDOW_ORIGIN -ErrorAction SilentlyContinue
"before_app: $(Try-Register)"
$errf = Join-Path $env:TEMP 'gpui-hotkey-stderr.txt'
$p = Start-Process $Exe -PassThru -RedirectStandardError $errf; Start-Sleep 3
"while_app (expect ok=False err=1409): $(Try-Register)"
$line = Get-Content $errf | ? { $_ -match 'hotkey: registered' } | Select-Object -First 1
"stderr: $line"
$id = [long]([regex]::Match($line, 'id (\d+)').Groups[1].Value)
$hk = HkWindow $p.Id
Press $hk ($id + 1)
"live wrong_id presses=$(@(Get-Content $errf | ? { $_ -match 'hotkey: pressed' }).Count) (expect 0)"
Press $hk $id
"live right_id presses=$(@(Get-Content $errf | ? { $_ -match 'hotkey: pressed' }).Count) (expect 1)"
$p | Stop-Process -Force; Start-Sleep 1
"after_exit: $(Try-Register)"
$env:CODEXBAR_PROOF_MODE = 'hotkey'
$p = Start-Process $Exe -PassThru -RedirectStandardError $errf; Start-Sleep 3
$hk = HkWindow $p.Id
"proof flyouts_start=$(Flyouts $p.Id) (expect 1)"
Press $hk $id
"proof after_press1=$(Flyouts $p.Id) (expect 0)"
Press $hk $id
"proof after_press2=$(Flyouts $p.Id) (expect 1)"
$p | Stop-Process -Force; Start-Sleep 1
Remove-Item Env:CODEXBAR_PROOF_MODE
