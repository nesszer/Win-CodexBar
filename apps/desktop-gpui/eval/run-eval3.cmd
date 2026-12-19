@echo off
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul
set CODEXBAR_SEED_SPEND_JSON=%S%\eval\spend3.json
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label gpui -Exe %USERPROFILE%\cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe -Seed %S%\eval\seed3.json
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label tauri -Exe C:\Users\truong\cargo-target\wcb-main\release\codexbar-desktop-tauri.exe -Seed %S%\eval\seed3.json
