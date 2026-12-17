#!/usr/bin/env bash
# Diff-aware pre-push check for macOS. Runs only the checks the changed files
# can break. Not a git hook: run it by hand before pushing (see AGENTS.md "Working from a Mac").
#
#   scripts/precheck.sh           run the selected steps and print a table
#   scripts/precheck.sh --list    print the selected step keys only
#
# Env: PRECHECK_BASE (default origin/main), PRECHECK_WIN_CLIPPY=1 (piece 13b),
#      PRECHECK_SOURCE_ONLY=1 (define functions without running; for tests).
set -euo pipefail

PRECHECK_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PRECHECK_BASE_REF="${PRECHECK_BASE:-origin/main}"

# Exit 0 when the frontend slice could see a difference in the file names on
# stdin, 1 when it could not. Delegates to needsFrontendCheck in
# .github/scripts/frontend-check-scope.mjs and fails open on any error.
frontend_scope_node() {
  local out
  out="$(cd "$PRECHECK_ROOT" && PRECHECK_SCOPE_MODULE="$PRECHECK_ROOT/.github/scripts/frontend-check-scope.mjs" node --input-type=module -e '
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
try {
  const mod = await import(pathToFileURL(process.env.PRECHECK_SCOPE_MODULE).href);
  const files = readFileSync(0, "utf8").split("\n").map((l) => l.trim()).filter(Boolean);
  process.stdout.write(mod.needsFrontendCheck(files) ? "yes\n" : "no\n");
} catch {
  process.stdout.write("yes\n");
}
' 2>/dev/null)" || out="yes"
  [ "$out" = "yes" ]
}

# Reads repo-relative file names on stdin and prints the step keys to run, one
# per line, in run order. Kept free of git so tests can feed it fixed lists.
scope_for_files() {
  local files
  files="$(cat)"
  local -a steps=(fmt)
  local frontend=0

  if printf '%s\n' "$files" | grep -qE '(^|/)Cargo\.lock$|(^|/)Cargo\.toml$|(^|/)NOTICE$|^apps/desktop-tauri/package\.json$|^apps/desktop-tauri/pnpm-lock\.yaml$'; then
    steps+=(notices)
  fi

  if printf '%s\n' "$files" | frontend_scope_node; then
    steps+=(frontend)
    frontend=1
  fi

  # check-locale already runs inside the frontend step; only run it alone
  # when the frontend slice did not trigger.
  if [ "$frontend" -eq 0 ] && printf '%s\n' "$files" | grep -qE '^rust/src/locale|^apps/desktop-tauri/src/i18n/'; then
    steps+=(locale)
  fi

  if printf '%s\n' "$files" | grep -qE '^scripts/gh-safe'; then
    steps+=(ghsafe)
  fi

  if printf '%s\n' "$files" | grep -qE '^scripts/vm\.sh$|^scripts/vm\.tests\.sh$'; then
    steps+=(vmsh)
  fi

  if printf '%s\n' "$files" | grep -qE '^scripts/circleci-pr.*\.ps1$|^scripts/local-check\.ps1$|^scripts/run-circleci-pr-check\.ps1$'; then
    steps+=(ciscripts)
  fi

  if printf '%s\n' "$files" | grep -qE '^\.github/scripts/'; then
    steps+=(interaction)
  fi

  if [ "${PRECHECK_WIN_CLIPPY:-0}" = "1" ]; then
    steps+=(clippy-win)
  fi

  printf '%s\n' "${steps[@]}"
}

step_fmt() { cargo fmt --all --check; }

step_notices() { (cd apps/desktop-tauri && pnpm run notices:check); }

step_frontend() {
  # cd so corepack resolves the packageManager-pinned pnpm from package.json.
  local rc=0
  (cd apps/desktop-tauri && pnpm run lint) || rc=1
  (cd apps/desktop-tauri && pnpm run check-locale) || rc=1
  (cd apps/desktop-tauri && pnpm run check:anti-slop) || rc=1
  (cd apps/desktop-tauri && pnpm run test:anti-slop) || rc=1
  # Type check only; CI's `pnpm run build` also runs vite build, left to CI.
  (cd apps/desktop-tauri && pnpm exec tsc --noEmit) || rc=1
  (cd apps/desktop-tauri && pnpm exec vitest run --changed "$PRECHECK_BASE_REF") || rc=1
  return "$rc"
}

step_locale() { (cd apps/desktop-tauri && pnpm run check-locale); }

step_ghsafe() { bash scripts/gh-safe.tests.sh; }

step_vmsh() { bash scripts/vm.tests.sh; }

step_ciscripts() {
  if ! command -v pwsh >/dev/null 2>&1; then
    echo "skipped: no pwsh"
    return 77
  fi
  pwsh -NoProfile -File scripts/circleci-pr.tests.ps1
}

step_interaction() { node --test .github/scripts/*.test.mjs; }

step_clippy_win() {
  if [ ! -f scripts/precheck-win-clippy.sh ]; then
    echo "skipped: not set up"
    return 77
  fi
  bash scripts/precheck-win-clippy.sh
}

main() {
  local base="${PRECHECK_BASE:-origin/main}"
  local list_only=0
  for arg in "$@"; do
    case "$arg" in
      --list) list_only=1 ;;
      *)
        echo "precheck: unknown argument '$arg' (usage: precheck.sh [--list])" >&2
        exit 2
        ;;
    esac
  done

  cd "$PRECHECK_ROOT"

  local changed
  changed="$(
    {
      git diff --name-only "$base"...HEAD
      git diff --name-only HEAD
      git ls-files --others --exclude-standard
    } | sort -u
  )"

  local steps
  steps="$(printf '%s\n' "$changed" | scope_for_files)"

  if [ "$list_only" -eq 1 ]; then
    printf '%s\n' "$steps"
    return 0
  fi

  echo "precheck: base=$base files=$(printf '%s\n' "$changed" | grep -c . || true)"

  local -a names=() results=() times=()
  local step fn start status elapsed rc=0
  for step in $steps; do
    fn="step_${step//-/_}"
    printf '\n==> %s\n' "$step"
    start="${EPOCHREALTIME:-$(date +%s)}"
    status=0
    "$fn" || status=$?
    elapsed="$(awk -v s="$start" -v e="${EPOCHREALTIME:-$(date +%s)}" 'BEGIN { printf "%.1f", e - s }')"
    case "$status" in
      0) results+=(PASS) ;;
      77) results+=(SKIP) ;;
      *) results+=(FAIL); rc=1 ;;
    esac
    names+=("$step")
    times+=("$elapsed")
  done

  printf '\n%-12s %-5s %8s\n' 'step' 'status' 'seconds'
  local i
  for i in "${!names[@]}"; do
    printf '%-12s %-5s %8s\n' "${names[$i]}" "${results[$i]}" "${times[$i]}"
  done

  return "$rc"
}

if [ "${PRECHECK_SOURCE_ONLY:-0}" != "1" ]; then
  main "$@"
fi
