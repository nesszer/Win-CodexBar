#!/usr/bin/env bash
# Tests for scripts/precheck.sh scope_for_files: feed fixed file lists, assert
# the selected step keys. Run: bash scripts/precheck.tests.sh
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
check_scope ".github script runs fmt, frontend and interaction" $'fmt\nfrontend\ninteraction' ".github/scripts/interaction-guard.mjs"
check_scope "empty diff fails open to frontend" $'fmt\nfrontend'

if [ "$FAILS" -eq 0 ]; then
    echo "precheck scope tests: all passed"
else
    echo "precheck scope tests: $FAILS failed"
    exit 1
fi
