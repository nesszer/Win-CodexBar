@echo off
rem Three-way eval on the shared VM: Rune, GPUI, Tauri (shipped v0.87.0 portable), seed3 + spend3, 5 runs each.
set S=%USERPROFILE%\rune-spike
set O=\\Mac\Home\Downloads\rune-spike-xfer\eval-out.txt
robocopy \\Mac\Home\Downloads\rune-spike-xfer %S% /E /NFL /NDL /NJH /NJS >nul
set CODEXBAR_SEED_SPEND_JSON=%S%\eval\answer-key\spend3.json
set EVAL_PROOF_MODE=popOut
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label rune -Exe %S%\codexbar-desktop-rune.exe -Seed %S%\eval\answer-key\seed3.json > %O% 2>&1
set EVAL_PROOF_MODE=
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label gpui -Exe %USERPROFILE%\cargo-target\gpui-spike\release\codexbar-desktop-gpui.exe -Seed %S%\eval\answer-key\seed3.json >> %O% 2>&1
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label tauri -Exe %S%\CodexBar-0.87.0-portable.exe -Seed %S%\eval\answer-key\seed3.json >> %O% 2>&1
