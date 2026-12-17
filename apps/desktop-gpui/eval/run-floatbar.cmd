@echo off
set X=\\Mac\Home\Downloads\gpui-spike-xfer\eval
powershell -ExecutionPolicy Bypass -File %X%\floatbar-check.ps1 -Gpui %USERPROFILE%\cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe -Tauri %USERPROFILE%\cargo-target\wcb-main\release\codexbar-desktop-tauri.exe -Seed %X%\seed3.json -Out %X%\shots
