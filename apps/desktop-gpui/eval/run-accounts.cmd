@echo off
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul
powershell -ExecutionPolicy Bypass -File %S%\eval\accounts-check.ps1 -Out \\Mac\Home\Downloads\gpui-spike-xfer > \\Mac\Home\Downloads\gpui-spike-xfer\accounts.log 2>&1
echo ACCOUNTS %ERRORLEVEL%
