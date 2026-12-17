@echo off
set S=%USERPROFILE%\gpui-spike
robocopy \\Mac\Home\Downloads\gpui-spike-xfer %S% /E /NFL /NDL /NJH /NJS >nul
cd /d %S%
set CARGO_TARGET_DIR=%USERPROFILE%\cargo-target\gpui-spike
set PATH=%USERPROFILE%\.cargo\bin;%PATH%
rustup toolchain install stable --profile minimal > %S%\rustup.log 2>&1
rustc +stable --version
echo START %TIME%
cargo +stable build --release > %S%\build.log 2>&1
echo EXIT %ERRORLEVEL% %TIME%
