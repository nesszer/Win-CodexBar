@echo off
rem Full-app three-way eval: flyout and Settings (General) for Rune, GPUI and Tauri 0.87.0, 3 runs each.
set S=%USERPROFILE%\rune-spike
set O=\\Mac\Home\Downloads\rune-spike-xfer\eval-out-full.txt
robocopy \\Mac\Home\Downloads\rune-spike-xfer %S% /E /NFL /NDL /NJH /NJS >nul
set B=%S%\settings-backup.json
if exist "%APPDATA%\CodexBar\settings.json" copy /y "%APPDATA%\CodexBar\settings.json" "%B%" >nul
set CODEXBAR_SEED_SPEND_JSON=%S%\eval\answer-key\spend3.json
set K=%S%\eval\answer-key\seed3.json
set P=powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Runs 3 -Seed %K%
echo START %TIME% > %O%
set EVAL_PROOF_MODE=popOut
%P% -Label rune-flyout -Exe %S%\codexbar-desktop-rune.exe >> %O% 2>&1
%P% -Label tauri-flyout -Exe %S%\CodexBar-0.87.0-portable.exe >> %O% 2>&1
set EVAL_PROOF_MODE=
%P% -Label gpui-flyout -Exe %S%\codexbar-desktop-gpui.exe >> %O% 2>&1
set EVAL_PROOF_MODE=settings:general
%P% -Label rune-settings -Exe %S%\codexbar-desktop-rune.exe >> %O% 2>&1
%P% -Label gpui-settings -Exe %S%\codexbar-desktop-gpui.exe >> %O% 2>&1
%P% -Label tauri-settings -Exe %S%\CodexBar-0.87.0-portable.exe >> %O% 2>&1
if exist "%B%" (copy /y "%B%" "%APPDATA%\CodexBar\settings.json" >nul) else (if exist "%APPDATA%\CodexBar\settings.json" del "%APPDATA%\CodexBar\settings.json")
echo DONE %TIME% >> %O%
