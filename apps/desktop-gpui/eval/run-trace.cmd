@echo off
rem run-trace.cmd <exe> <tag>
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul
set CFG=%APPDATA%\CodexBar\settings.json
copy /y "%CFG%" "%S%\settings.trace-backup.json" >nul
set CODEXBAR_SEED_SPEND_JSON=%S%\eval\spend3.json
set O=\\Mac\Home\Downloads\gpui-spike-xfer\trace
if not exist %O% mkdir %O%
powershell -ExecutionPolicy Bypass -File %S%\eval\trace.ps1 -Exe %1 -Seed %S%\eval\seed3.json -Out %O% -Tag %2 -Runs 5
taskkill /f /im codexbar-desktop-gpui.exe >nul 2>&1
taskkill /f /im gpui-r16.exe >nul 2>&1
copy /y "%S%\settings.trace-backup.json" "%CFG%" >nul && echo settings restored
