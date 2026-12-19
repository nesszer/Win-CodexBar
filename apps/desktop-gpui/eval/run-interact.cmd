@echo off
set CODEXBAR_SEED_USAGE_JSON=%USERPROFILE%\gpui-spike\eval\seed3.json
set CODEXBAR_SEED_SPEND_JSON=%USERPROFILE%\gpui-spike\eval\spend3.json
set CODEXBAR_PROOF_WINDOW_ORIGIN=1013,9
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %USERPROFILE%\gpui-spike\eval /NFL /NDL /NJH /NJS >nul
powershell -ExecutionPolicy Bypass -File %USERPROFILE%\gpui-spike\eval\interact.ps1 -Exe %USERPROFILE%\cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe -Out \\Mac\Home\Downloads\gpui-spike-xfer\eval
