@echo off
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul
copy /y \\Mac\Home\Downloads\gpui-spike-xfer\rel\CodexBar-0.87.0-portable.exe %S%\codexbar-tauri-0.87.0.exe >nul
set CFG=%APPDATA%\CodexBar\settings.json
copy /y "%CFG%" "%S%\settings.final-backup.json" >nul
set CODEXBAR_SEED_SPEND_JSON=%S%\eval\spend3.json
set G=%USERPROFILE%\cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe
set EVAL_PROOF_MODE=
echo == flyout
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label gpui -Exe %G% -Seed %S%\eval\seed3.json
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label tauri -Exe %S%\codexbar-tauri-0.87.0.exe -Seed %S%\eval\seed3.json
echo == settings
set EVAL_PROOF_MODE=settings:providers
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label gpui -Exe %G% -Seed %S%\eval\seed3.json
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label tauri -Exe %S%\codexbar-tauri-0.87.0.exe -Seed %S%\eval\seed3.json
taskkill /f /im codexbar-tauri-0.87.0.exe >nul 2>&1
taskkill /f /im codexbar-desktop-gpui.exe >nul 2>&1
copy /y "%S%\settings.final-backup.json" "%CFG%" >nul && echo settings restored
dir %G% %S%\codexbar-tauri-0.87.0.exe | find ".exe"
