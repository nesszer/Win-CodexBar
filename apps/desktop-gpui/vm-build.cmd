@echo off
rem Mirrors the repo layout (apps\desktop-gpui next to rust\) so the
rem codexbar path dependency resolves, then builds and tests in the VM.
set W=%USERPROFILE%\wcb-gpui
set S=%W%\apps\desktop-gpui
set X=\\Mac\Home\Downloads\gpui-spike-xfer
robocopy %X% %S% /E /XD target _rust _vendor _root /NFL /NDL /NJH /NJS >nul
robocopy %X%\_rust %W%\rust /E /XD target /NFL /NDL /NJH /NJS >nul
robocopy %X%\_vendor %W%\vendor /E /NFL /NDL /NJH /NJS >nul
rem Root manifest without the Tauri member, so codexbar's workspace lints resolve.
copy /y %X%\_root\Cargo.toml %W%\Cargo.toml >nul
cd /d %S%
set CARGO_TARGET_DIR=%USERPROFILE%\cargo-target\gpui-spike
set PATH=%USERPROFILE%\.cargo\bin;%PATH%
rustup toolchain install stable --profile minimal > %S%\rustup.log 2>&1
rustc +stable --version
echo START %TIME%
cargo +stable build --release > %S%\build.log 2>&1
echo BUILD %ERRORLEVEL% %TIME%
cargo +stable test --release > %S%\test.log 2>&1
echo TEST %ERRORLEVEL% %TIME%
copy /y %S%\build.log %X%\build.log >nul
copy /y %S%\test.log %X%\test.log >nul
