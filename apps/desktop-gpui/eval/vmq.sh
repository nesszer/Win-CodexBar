#!/bin/bash
# One-VM build and eval queue for the parallel GPUI port.
#   vmq.sh <worker> check      cargo check only (fastest; use it while editing)
#   vmq.sh <worker> build      release build only; prints errors and warnings
#   vmq.sh <worker> test       release build + unit tests
#   vmq.sh <worker> eval <steps.txt> [pane-id] [settings.json] [usage-spend-seed.json] [usage-seed.json]
#        builds, then runs eval/usage-rich-check.ps1 (all files are names in
#        apps/desktop-gpui/eval/; "-" skips one). Screenshots: .vmq/<worker>/<worker>-<snap>.png
# The VM gets HEAD of spike/gpui plus only <worker>'s files (eval/vmq-owners.txt),
# so another worker's half-done file never breaks your build. One run at a
# time: others wait (up to 8 min, then exit 75 "QUEUE BUSY": run it again).
set -uo pipefail
w=${1:?worker}; mode=${2:?build|test|eval}
G=/Users/truong/ness/Win-CodexBar-wt/gpui-spike
X=$HOME/Downloads/gpui-spike-xfer
LOCK=$HOME/Downloads/gpui-vmq.lock
OUT=$G/.vmq/$w
owners=$(grep "^$w:" "$G/apps/desktop-gpui/eval/vmq-owners.txt" | cut -d: -f2-)
[ -z "$owners" ] && { echo "unknown worker $w"; exit 2; }
mkdir -p "$OUT"
start=$(date +%s)
until mkdir "$LOCK" 2>/dev/null; do
  age=$(( $(date +%s) - $(stat -f %m "$LOCK" 2>/dev/null || date +%s) ))
  if [ "$age" -gt 2700 ]; then rm -rf "$LOCK"; continue; fi
  if [ $(( $(date +%s) - start )) -gt 480 ]; then echo "QUEUE BUSY ($(cat "$LOCK/owner" 2>/dev/null)); run the same command again"; exit 75; fi
  sleep 5
done
echo "$w $mode $(date +%T)" > "$LOCK/owner"
trap 'rm -rf "$LOCK"' EXIT
echo "queue wait $(( $(date +%s) - start ))s"
ST=$G/.vmq/stage-$w; rm -rf "$ST"; mkdir -p "$ST"
cd "$G" || exit 2
git archive HEAD apps/desktop-gpui/Cargo.toml apps/desktop-gpui/src apps/desktop-gpui/eval apps/desktop-gpui/assets rust/src | tar -x -C "$ST"
# git pathspec globs (macOS bash 3.2 has no globstar); tracked and untracked files.
specs=(); for pat in $owners; do specs+=(":(glob)$pat"); done
git ls-files -co -- "${specs[@]}" | while IFS= read -r f; do
  [ -f "$f" ] && { mkdir -p "$ST/$(dirname "$f")"; cp "$f" "$ST/$f"; }
done
# No -t: changed files get a fresh mtime so cargo always sees them.
# The VM builds from $X/Cargo.toml; keep it at HEAD's copy (profile changes too).
rsync --checksum "$ST/apps/desktop-gpui/Cargo.toml" "$X/Cargo.toml"
rsync -r --checksum --delete "$ST/apps/desktop-gpui/src/" "$X/src/"
rsync -r --checksum "$ST/apps/desktop-gpui/eval/" "$X/eval/"
rsync -r --checksum "$ST/apps/desktop-gpui/assets/" "$X/assets/"
rsync -r --checksum --delete "$ST/rust/src/" "$X/_rust/src/"
# about_pane include_str!s Tauri's generated third-party notices.
mkdir -p "$X/_tauri_gen"; rsync -r --checksum "$G/apps/desktop-tauri/src/generated/third-party-notices.json" "$X/_tauri_gen/"
cmd=vm-build-notest.cmd; [ "$mode" = test ] && cmd=vm-build.cmd; [ "$mode" = check ] && cmd=vm-check.cmd
rm -f "$X/build.log"
# Fat LTO: a clean release build plus tests takes ~25 min in the VM.
perl -e 'alarm 2400; exec @ARGV' prlctl exec "Windows 11" --current-user cmd /c "\\\\Mac\\Home\\Downloads\\gpui-spike-xfer\\$cmd" > "$OUT/vm.txt" 2>&1
grep -E "^(BUILD|TEST)" "$OUT/vm.txt"
cp "$X/build.log" "$OUT/build.log" 2>/dev/null
grep -E "^(error|warning)" -A14 "$OUT/build.log" | head -200
grep -q "^BUILD 0" "$OUT/vm.txt" || { echo "BUILD FAILED (full log: $OUT/build.log)"; exit 1; }
if [ "$mode" = test ]; then
  cp "$X/test.log" "$OUT/test.log"
  grep -E "test result|FAILED|panicked" "$OUT/test.log" | head -40
  grep -q "^TEST 0" "$OUT/vm.txt" || { echo "TESTS FAILED (full log: $OUT/test.log)"; exit 1; }
fi
if [ "$mode" = eval ]; then
  v() { [ -n "${1:-}" ] && [ "$1" != - ] && echo "$1"; }
  p="${RICH_PREFIX:-$w}"  # shot name prefix; RICH_PREFIX lets one worker keep several runs
  mkdir -p "$X/vmq"; rm -f "$X/vmq/$p"-*.png "$OUT/$p"-*.png
  printf '%s\r\n' '@echo off' 'set S=%USERPROFILE%\gpui-spike' \
    'robocopy \\Mac\Home\Downloads\gpui-spike-xfer\eval %S%\eval /NFL /NDL /NJH /NJS >nul' \
    "set RICH_STEPS=$(v "${3:-}")" "set RICH_PREFIX=$p" "set RICH_PANE=$(v "${4:-}")" \
    "set RICH_SETTINGS=$(v "${5:-}")" "set RICH_SEED=$(v "${6:-}")" "set RICH_USAGE_SEED=$(v "${7:-}")" \
    "powershell -ExecutionPolicy Bypass -File %S%\eval\usage-rich-check.ps1 -Out \\Mac\Home\Downloads\gpui-spike-xfer\vmq > \\Mac\Home\Downloads\gpui-spike-xfer\vmq\\$w.log 2>&1" \
    'echo EVAL %ERRORLEVEL%' > "$X/eval/_vmq-$w.cmd"
  perl -e 'alarm 300; exec @ARGV' prlctl exec "Windows 11" --current-user cmd /c "\\\\Mac\\Home\\Downloads\\gpui-spike-xfer\\eval\\_vmq-$w.cmd"
  cat "$X/vmq/$w.log"
  for f in "$X/vmq/$p"-*.png; do mv "$f" "$OUT/"; echo "shot: $OUT/$(basename "$f")"; done
fi
