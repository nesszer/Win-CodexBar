#!/usr/bin/env bash
# Tests for scripts/precheck.sh: scope_for_files on fixed file lists, and the
# cleanup of run_side_by_side. Run: bash scripts/precheck.tests.sh
set -uo pipefail
cd "$(dirname "$0")/.."
export PRECHECK_SOURCE_ONLY=1
# shellcheck source=scripts/precheck.sh
source scripts/precheck.sh
set +e

FAILS=0

check_scope() {
    local desc="$1" expected="$2"
    shift 2
    local actual
    actual="$(printf '%s\n' "$@" | scope_for_files)"
    if [ "$actual" = "$expected" ]; then
        printf 'ok   - %s\n' "$desc"
    else
        printf 'FAIL - %s\n' "$desc"
        printf '  input:    %s\n' "$*"
        printf '  expected: %s\n' "$(printf '%s' "$expected" | tr '\n' ' ')"
        printf '  actual:   %s\n' "$(printf '%s' "$actual" | tr '\n' ' ')"
        FAILS=$((FAILS + 1))
    fi
}

check_scope "docs-only change runs fmt only" "fmt" "docs/ARCHITECTURE.md"
check_scope "Cargo.lock runs fmt, notices and frontend" $'fmt\nnotices\nfrontend' "Cargo.lock"
check_scope "frontend source runs fmt and frontend" $'fmt\nfrontend' "apps/desktop-tauri/src/x.tsx"
check_scope "CI script runs fmt and ciscripts" $'fmt\nciscripts' "scripts/circleci-pr-common.ps1"
check_scope "rust provider runs fmt only" "fmt" "rust/providers/src/providers/x.rs"
check_scope "locale.rs runs fmt and locale" $'fmt\nlocale' "rust/src/locale.rs"
check_scope "i18n change is covered by the frontend step" $'fmt\nfrontend' "apps/desktop-tauri/src/i18n/keys.ts"
check_scope "gh-safe runs fmt and ghsafe" $'fmt\nghsafe' "scripts/gh-safe.sh"
check_scope "vm.sh runs fmt and vmsh" $'fmt\nvmsh' "scripts/vm.sh"
check_scope "JS lockfile runs fmt, notices and frontend" $'fmt\nnotices\nfrontend' "apps/desktop-tauri/pnpm-lock.yaml"
check_scope "NOTICE runs fmt, notices and frontend" $'fmt\nnotices\nfrontend' "NOTICE"
check_scope "mixed docs and lockfile union the steps" $'fmt\nnotices\nfrontend' "docs/X.md" "Cargo.lock"
check_scope ".github script runs fmt, frontend and ghscripts" $'fmt\nfrontend\nghscripts' ".github/scripts/frontend-check-scope.mjs"
check_scope "provider group generator runs fmt and split" $'fmt\nsplit' "rust/provider-groups/split.mjs"
check_scope "generator test runs fmt and split" $'fmt\nsplit' "rust/provider-groups/split.test.mjs"
check_scope "groups.json alone runs fmt only" "fmt" "rust/provider-groups/groups.json"
check_scope "empty diff fails open to frontend" $'fmt\nfrontend'

# Cleanup in run_side_by_side, with fake steps only. A fake step that is left
# running writes a marker file after 1 s.
CLEAN_TMP="$(mktemp -d "${TMPDIR:-/tmp}/precheck-tests.XXXXXX")"
cat >"$CLEAN_TMP/driver.sh" <<'EOF'
export PRECHECK_SOURCE_ONLY=1
source scripts/precheck.sh
step_quick() { echo quick; }
step_late() { sleep 0.3; }
step_slow() { sleep 1; touch "$CASE/marks/slow"; }
step_slow2() { sleep 1; touch "$CASE/marks/slow2"; }
step_stop() { kill -TERM $$; sleep 1; touch "$CASE/marks/stop"; }
step_nested_stop() { run_side_by_side step_stop step_slow step_slow2; }
step_nested_slow() { run_side_by_side step_slow step_slow2; }
step_nested_closed() { set -e; run_side_by_side step_quick step_slow >&-; }
case "$1" in
    signal) run_side_by_side step_stop step_slow step_slow2 ;;
    nested-signal) run_side_by_side step_nested_stop step_slow ;;
    closed) run_side_by_side step_quick step_slow step_nested_slow >&- ;;
    nested-closed) run_side_by_side step_nested_closed; [ "${SIDE_STATUS[0]}" -ne 0 ] ;;
    pipe) run_side_by_side step_late step_slow ;;
    normal) run_side_by_side step_quick; trap -p EXIT INT TERM HUP >"$CASE/traps" ;;
esac
EOF

CLEAN_CASES="signal:130 nested-signal:130 closed:1 pipe:141 nested-closed:0 normal:0"
for spec in $CLEAN_CASES; do
    dir="$CLEAN_TMP/${spec%:*}"
    mkdir -p "$dir/marks" "$dir/tmp"
    if [ "${spec%:*}" = pipe ]; then # the reader leaves at once: a real closed pipe
        CASE="$dir" TMPDIR="$dir/tmp" "$BASH" "$CLEAN_TMP/driver.sh" pipe 2>&1 | true
        echo "${PIPESTATUS[0]}" >"$dir/rc"
    else
        CASE="$dir" TMPDIR="$dir/tmp" "$BASH" "$CLEAN_TMP/driver.sh" "${spec%:*}" >/dev/null 2>&1
        echo "$?" >"$dir/rc"
    fi
done
sleep 2 # longer than any fake step, so a survivor has written its marker
for spec in $CLEAN_CASES; do
    dir="$CLEAN_TMP/${spec%:*}"
    rc="$(cat "$dir/rc")"
    left="$(ls -A "$dir/marks" "$dir/tmp" | grep -vE ':$|^$' | tr '\n' ' ')"
    if [ "$rc" = "${spec#*:}" ] && [ -z "$left" ] && [ ! -s "$dir/traps" ]; then
        printf 'ok   - cleanup: %s\n' "${spec%:*}"
    else
        printf 'FAIL - cleanup: %s (exit %s, want %s; left: %s; traps: %s)\n' \
            "${spec%:*}" "$rc" "${spec#*:}" "$left" "$(cat "$dir/traps" 2>/dev/null)"
        FAILS=$((FAILS + 1))
    fi
done
rm -rf "$CLEAN_TMP"

if [ "$FAILS" -eq 0 ]; then
    echo "precheck scope tests: all passed"
else
    echo "precheck scope tests: $FAILS failed"
    exit 1
fi
