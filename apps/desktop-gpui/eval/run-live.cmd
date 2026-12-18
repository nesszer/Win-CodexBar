@echo off
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul
set O=\\Mac\Home\Downloads\gpui-spike-xfer\live
if not exist %O% mkdir %O%
set LIVE_COPY_X=771
set LIVE_COPY_Y=324
set LIVE_COPY_SCROLL=4
set DRAG_GRIP_Y=14
if "%2"=="force" set DRAG_FORCE=1
powershell -ExecutionPolicy Bypass -File %S%\eval\live-check.ps1 -Out %O% -Pass %1
