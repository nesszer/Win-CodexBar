@echo off
set S=%USERPROFILE%\rune-spike
set O=\\Mac\Home\Downloads\rune-spike-xfer\eval-out-rune2.txt
robocopy \\Mac\Home\Downloads\rune-spike-xfer %S% /E /NFL /NDL /NJH /NJS >nul
set CODEXBAR_SEED_SPEND_JSON=%S%\eval\answer-key\spend3.json
set EVAL_PROOF_MODE=popOut
powershell -ExecutionPolicy Bypass -File %S%\eval\eval.ps1 -Label rune -Exe %S%\codexbar-desktop-rune.exe -Seed %S%\eval\answer-key\seed3.json -Runs 7 > %O% 2>&1
