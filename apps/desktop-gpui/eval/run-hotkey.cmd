@echo off
powershell -ExecutionPolicy Bypass -File \\Mac\Home\Downloads\gpui-spike-xfer\eval\hotkey-check.ps1 -Exe %USERPROFILE%\cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe -Out \\Mac\Home\Downloads\gpui-spike-xfer\eval
