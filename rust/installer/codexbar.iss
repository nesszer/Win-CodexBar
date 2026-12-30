; Microsoft's engine flags every new installer from Inno Setup 6.7 with LZMA as
; Trojan:Win32/Wacatac.B!ml, even one that holds only our icon (VirusTotal,
; 2026-12-30). The same files built with 6.5.4 got no flag. Scan a test
; installer before changing this version, here and in
; scripts/install-release-prerequisites.ps1.
#if DecodeVer(Ver, 3) != "6.5.4"
  #error Build this installer with Inno Setup 6.5.4 (scripts\install-release-prerequisites.ps1 installs it).
#endif

#define MyAppName "CodexBar"
#ifndef AppVersion
  #define AppVersion "0.0.0-dev"
#endif
#ifndef TargetBinDir
  #define TargetBinDir "..\\..\\target\\release"
#endif
#ifndef OutputDir
  #define OutputDir "..\\target\\installer"
#endif
#ifndef OutputBaseFilename
  #define OutputBaseFilename "CodexBar-" + AppVersion + "-Setup"
#endif
#ifndef WebView2BootstrapperPath
  #define WebView2BootstrapperPath "..\\target\\installer-deps\\MicrosoftEdgeWebview2Setup.exe"
#endif

[Setup]
AppId=WinCodexBar
AppName={#MyAppName}
AppVersion={#AppVersion}
AppVerName={#MyAppName} {#AppVersion}
AppPublisher=CodexBar Contributors
AppPublisherURL=https://github.com/Finesssee/Win-CodexBar
AppSupportURL=https://github.com/Finesssee/Win-CodexBar/issues
AppUpdatesURL=https://github.com/Finesssee/Win-CodexBar/releases
DefaultDirName={localappdata}\Programs\CodexBar
DefaultGroupName=CodexBar
DisableProgramGroupPage=yes
DisableDirPage=auto
PrivilegesRequired=lowest
UsePreviousAppDir=yes
CloseApplications=yes
WizardStyle=modern
Compression=lzma
SolidCompression=yes
OutputDir={#OutputDir}
OutputBaseFilename={#OutputBaseFilename}
SetupIconFile=..\icons\icon.ico
UninstallDisplayIcon={app}\codexbar.exe
ArchitecturesAllowed=x64compatible
ArchitecturesInstallIn64BitMode=x64compatible

[Tasks]
Name: "desktopicon"; Description: "Create a desktop shortcut"; Flags: unchecked

[Files]
Source: "{#TargetBinDir}\codexbar.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#TargetBinDir}\codexbar-cli.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#TargetBinDir}\codexbar-desktop.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#TargetBinDir}\codexbar-legacy.exe"; DestDir: "{app}"; Flags: ignoreversion
Source: "..\icons\icon.ico"; DestDir: "{app}"; Flags: ignoreversion
Source: "{#WebView2BootstrapperPath}"; Flags: dontcopy

[Icons]
Name: "{autoprograms}\CodexBar"; Filename: "{app}\codexbar.exe"; Parameters: "menubar"; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"
Name: "{autodesktop}\CodexBar"; Filename: "{app}\codexbar.exe"; Parameters: "menubar"; WorkingDir: "{app}"; Tasks: desktopicon; IconFilename: "{app}\icon.ico"
Name: "{autoprograms}\CodexBar (previous version)"; Filename: "{app}\codexbar-legacy.exe"; Parameters: "menubar"; WorkingDir: "{app}"; IconFilename: "{app}\icon.ico"

[InstallDelete]
Type: files; Name: "{app}\codexbar-gpui.exe"
Type: files; Name: "{autoprograms}\CodexBar GPUI preview.lnk"

[Run]
; Interactive installs: optional checkbox on the finish page.
Filename: "{app}\codexbar.exe"; Parameters: "menubar"; Description: "Launch CodexBar"; Flags: nowait postinstall skipifsilent; Check: CanLaunchCodexBar
; Silent upgrades (winget): relaunch so the tray icon returns after
; CloseApplications kills the previous process. The in-app updater relaunches
; an installed CodexBar itself. Its helper waits for Setup and everything Setup started, so
; a launch from here would keep it waiting and reopen CodexBar when the user quits.
Filename: "{app}\codexbar.exe"; Parameters: "menubar"; Flags: nowait postinstall skipifnotsilent; Check: CanLaunchAfterSilentSetup

[Code]
var
  NeedsWebView2Restart: Boolean;
  WasInstalled: Boolean;

function WebView2InstalledInView(RootKey: Integer): Boolean;
var
  RuntimeVersion: String;
begin
  Result :=
    RegQueryStringValue(
      RootKey,
      'SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
      'pv',
      RuntimeVersion
    ) and
    (RuntimeVersion <> '');
end;

function WebView2NeedsInstall(): Boolean;
begin
  Result :=
    not WebView2InstalledInView(HKLM64) and
    not WebView2InstalledInView(HKLM32) and
    not WebView2InstalledInView(HKCU);
end;

procedure EnsureWebView2Installed();
var
  ResultCode: Integer;
begin
  if not WebView2NeedsInstall() then
    exit;

  ExtractTemporaryFile('MicrosoftEdgeWebview2Setup.exe');

  WizardForm.StatusLabel.Caption := 'Installing Microsoft Edge WebView2 Runtime...';
  WizardForm.ProgressGauge.Style := npbstMarquee;
  try
    if not Exec(
      ExpandConstant('{tmp}\MicrosoftEdgeWebview2Setup.exe'),
      '/silent /install',
      '',
      SW_HIDE,
      ewWaitUntilTerminated,
      ResultCode
    ) then
      RaiseException('Failed to start the Microsoft Edge WebView2 Runtime installer.');

    if (ResultCode <> 0) and (ResultCode <> 1638) and (ResultCode <> 3010) then
      RaiseException(
        'Microsoft Edge WebView2 Runtime installation failed with exit code ' +
        IntToStr(ResultCode) +
        '.'
      );

    if ResultCode = 3010 then
      NeedsWebView2Restart := True;
  finally
    WizardForm.ProgressGauge.Style := npbstNormal;
  end;
end;

procedure CurStepChanged(CurStep: TSetupStep);
begin
  if CurStep = ssInstall then begin
    WasInstalled := FileExists(ExpandConstant('{app}\codexbar.exe'));
    EnsureWebView2Installed();
  end;
end;

function NeedRestart(): Boolean;
begin
  Result := NeedsWebView2Restart;
end;

function CanLaunchCodexBar(): Boolean;
begin
  Result := not NeedsWebView2Restart;
end;

function HasSetupSwitch(const Name: String): Boolean;
var
  I: Integer;
begin
  Result := False;
  for I := 1 to ParamCount do
    if CompareText(ParamStr(I), Name) = 0 then
      Result := True;
end;

// The in-app updater runs Setup with /SILENT and /CLOSEAPPLICATIONS
// (rust/src/updater.rs). winget passes /SILENT or /VERYSILENT without
// /CLOSEAPPLICATIONS. An update started from the portable app reopens that old
// file, so a first install still launches the new app.
function CanLaunchAfterSilentSetup(): Boolean;
begin
  Result := CanLaunchCodexBar() and
    not (WasInstalled and HasSetupSwitch('/SILENT') and HasSetupSwitch('/CLOSEAPPLICATIONS'));
end;
