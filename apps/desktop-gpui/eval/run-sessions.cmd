@echo off
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul
set RICH_SEED=usage-spend-sessions.json
set RICH_STEPS=sessions-steps.txt
set RICH_PREFIX=sess
powershell -ExecutionPolicy Bypass -File %S%\eval\usage-rich-check.ps1 -Out \\Mac\Home\Downloads\gpui-spike-xfer > \\Mac\Home\Downloads\gpui-spike-xfer\sessions.log 2>&1
echo SESS %ERRORLEVEL%
