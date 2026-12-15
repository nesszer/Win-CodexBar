#!/usr/bin/env bash
# Tests for scripts/vm.sh with a stub prlctl; no VM needed. Run: bash scripts/vm.tests.sh
set -uo pipefail
cd "$(dirname "$0")/.."
# shellcheck source=scripts/vm.sh
source scripts/vm.sh
set +e

LOG="$(mktemp)"
FAILS=0
STUB_GAME=closed

# Stub: records each call's command-line length and answers like the guest would.
prlctl() {
    local line="$*"
    echo "${#line} $1 $3 ${*: -1:1}" >> "$LOG"
    if [ "${#line}" -ge 4000 ]; then echo "stub: command line ${#line} chars would hang" >&2; return 99; fi
    case "$1" in
        status) echo "VM $VM exist running" ;;
        exec)
            local last="${*: -1:1}"
            if [[ "$line" == *-EncodedCommand* ]]; then
                local script
                script="$(printf '%s' "$last" | base64 -d | iconv -f UTF-16LE -t UTF-8)"
                if [[ "$script" == *FIFAKC* ]]; then echo "$STUB_GAME"; fi
            fi
            ;;
    esac
    return 0
}

check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; FAILS=$((FAILS + 1)); fi; }

: > "$LOG"
guest_ps user 'echo hi' >/dev/null
check "short script runs inline" "grep -q -- ' exec ' \"$LOG\" && [ \$(wc -l < \"$LOG\") -eq 1 ]"

: > "$LOG"
long="$(printf 'Write-Output %080d\n' $(seq 1 60))"
( guest_ps user "$long" >/dev/null ) & pid=$!
for _ in $(seq 1 20); do kill -0 "$pid" 2>/dev/null || break; sleep 0.5; done
if kill -0 "$pid" 2>/dev/null; then kill "$pid"; finished=0; else finished=1; fi
check "long script finishes (no push recursion)" "[ $finished = 1 ]"
check "long script runs as a pushed -File" "grep -q -- '-File\\|\\.ps1' \"$LOG\""
check "no prlctl call reaches 4000 chars" "! awk '\$1 >= 4000' \"$LOG\" | grep -q ."

: > "$LOG"
( guest_ps system "$long" >/dev/null )
check "long SYSTEM scripts go through HKLM, never a file" "grep -q ' exec reg ' \"$LOG\" && ! grep -q -- '-File\\|dev.tmp\\|dev.sys' \"$LOG\""

STUB_GAME=open
check "guard refuses while the game is open" "! ( guard_game ) 2>/dev/null"
check "WCB_VM_IGNORE_GAME=1 skips the guard" "( WCB_VM_IGNORE_GAME=1 guard_game )"
STUB_GAME=closed
check "guard passes when the game is closed" "( guard_game )"
STUB_GAME=garbage
check "guard refuses when the window check fails" "! ( guard_game ) 2>/dev/null"
STUB_GAME=closed

check "doctor --json is valid JSON" "{ cmd_doctor --json 2>/dev/null || true; } | python3 -c 'import json,sys; json.load(sys.stdin)'"

rm -f "$LOG"
[ "$FAILS" = 0 ] && echo "all vm.sh tests passed" || { echo "$FAILS vm.sh test(s) failed"; exit 1; }
