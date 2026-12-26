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
    steps+=(ghscripts)
  fi

  if printf '%s\n' "$files" | grep -qE '^rust/provider-groups/split[^/]*\.mjs$'; then
    steps+=(split)
  fi

  if [ "${PRECHECK_WIN_CLIPPY:-0}" = "1" ]; then
    steps+=(clippy-win)
  fi

  printf '%s\n' "${steps[@]}"
}

# Process ids and temp folder of the run_side_by_side call in this shell.
SIDE_PIDS=()
SIDE_DIR=""
SIDE_STOP=0

# Runs the named functions at the same time, each in its own process group with
# its output held back, then prints the outputs in the order given. Leaves exit
# codes in SIDE_STATUS, seconds in SIDE_SECONDS and the "failed: frontend/..."
# lines in SIDE_FAILED. A stop signal or an early exit ends them all.
run_side_by_side() {
  local fn i
  SIDE_STATUS=()
  SIDE_SECONDS=()
  SIDE_FAILED=()
  SIDE_PIDS=()
  SIDE_DIR=""
  SIDE_STOP=0
  # A signal during the launch is only noted, so no started check can be missed.
  trap 'SIDE_STOP=1' INT TERM HUP
  # A closed pipe would end the shell without the cleanup, so exit instead.
  trap 'trap "" PIPE; exit 141' PIPE
  trap end_side_by_side EXIT
  # mktemp ignores the signals, so it cannot die after making the folder and
  # before handing back its name.
  SIDE_DIR="$(trap '' INT TERM HUP; mktemp -d "${TMPDIR:-/tmp}/precheck.XXXXXX")"
  set -m
  for fn in "$@"; do
    (
      set +e
      start="${EPOCHREALTIME:-$(date +%s)}"
      ("$fn")
      status=$?
      awk -v s="$start" -v e="${EPOCHREALTIME:-$(date +%s)}" 'BEGIN { printf "%.1f", e - s }' >"$SIDE_DIR/$fn.seconds"
      exit "$status"
    ) >"$SIDE_DIR/$fn.log" 2>&1 </dev/null &
    SIDE_PIDS+=("$!")
  done
  set +m
  trap stop_side_by_side INT TERM HUP
  if [ "$SIDE_STOP" -ne 0 ]; then stop_side_by_side; fi
  i=0
  for fn in "$@"; do
    local status=0
    wait "${SIDE_PIDS[$i]}" || status=$?
    if [ "${FUNCNAME[1]}" = "main" ]; then # not for the parts inside one step
      printf '\n==> %s\n' "${fn#step_}"
    fi
    cat "$SIDE_DIR/$fn.log"
    SIDE_STATUS+=("$status")
    SIDE_FAILED+=("$(grep '^failed: frontend/' "$SIDE_DIR/$fn.log" || true)")
    SIDE_SECONDS+=("$(cat "$SIDE_DIR/$fn.seconds" 2>/dev/null || echo 0)")
    i=$((i + 1))
  done
  rm -rf "$SIDE_DIR"
  trap - EXIT INT TERM HUP PIPE
}

# Ends the recorded check groups and removes the temp folder.
end_side_by_side() {
  local pid tries
  trap '' INT TERM HUP PIPE
  set +m
  for pid in ${SIDE_PIDS[@]+"${SIDE_PIDS[@]}"}; do kill -TERM -- "-$pid" 2>/dev/null || true; done
  # A check signalled while it was still starting can miss that TERM, so send it
  # again while the group lives, for at most 5 s per group.
  for pid in ${SIDE_PIDS[@]+"${SIDE_PIDS[@]}"}; do
    tries=0
    while [ "$tries" -lt 50 ] && kill -TERM -- "-$pid" 2>/dev/null; do
      sleep 0.1
      tries=$((tries + 1))
    done
  done
  wait
  if [ -n "$SIDE_DIR" ]; then rm -rf "$SIDE_DIR"; fi
}

stop_side_by_side() {
  trap - EXIT
  end_side_by_side
  exit 130
}

# "<edition> <path>" for each path in the rustfmt commands that cargo fmt prints.
# The paths come before or after the options and need not end in .rs.
rust_roots() {
  awk '{
    e = 0
    for (i = 1; i < NF; i++) if ($i == "--edition") e = i + 1
    if (e) for (i = 1; i <= NF; i++)
      if (i != e && $i != "--edition" && $i != "--check" && !(i == 1 && $i == "rustfmt")) print $e, $i
  }'
}

# One crate through cargo fmt; prints the editions and crate roots it checked.
fmt_crate() {
  local out
  out="$(cargo fmt --check --verbose --manifest-path "$1")" || return 1
  # One short write per line, so lines from parallel crates don't mix.
  rust_roots <<<"$out" | while IFS= read -r root; do printf '%s\n' "$root"; done
}

# cargo fmt --all hands every crate root to one single-threaded rustfmt. This runs
# cargo fmt per crate instead, 8 at a time, so cargo fmt still picks the rustfmt.
# The largest crate is listed last, so it starts first. The check passes only when
# the crates together checked the same roots as --all, each with the same edition.
fmt_side_by_side() {
  local roots root dir manifest checked
  local -a manifests=()
  roots="$(RUSTFMT=echo cargo fmt --all --check | rust_roots)" || return 1
  [ -n "$roots" ] || return 1
  while read -r _ root; do
    dir="${root%/*}"
    until [ -f "$dir/Cargo.toml" ]; do
      case "$dir" in */*) dir="${dir%/*}" ;; *) return 1 ;; esac
    done
    manifest="$dir/Cargo.toml"
    case " ${manifests[*]-} " in *" $manifest "*) ;; *) manifests=("$manifest" ${manifests[@]+"${manifests[@]}"}) ;; esac
  done <<<"$roots"
  export -f rust_roots fmt_crate
  checked="$(printf '%s\0' "${manifests[@]}" |
    xargs -0 -P 8 -n 1 bash -c 'set -o pipefail; fmt_crate "$1"' _)" || return 1
  [ "$(sort <<<"$checked")" = "$(sort <<<"$roots")" ]
}

# Anything but a clean pass is decided and printed by the plain command.
step_fmt() { fmt_side_by_side >/dev/null 2>&1 || cargo fmt --all --check; }

step_notices() { (cd apps/desktop-tauri && pnpm run notices:check); }

# cd so corepack resolves the packageManager-pinned pnpm from package.json.
part_lint() { cd apps/desktop-tauri && pnpm run lint; }
part_anti_slop() { cd apps/desktop-tauri && pnpm run check:anti-slop; }
part_anti_slop_tests() { cd apps/desktop-tauri && pnpm run test:anti-slop; }
# Type check only; CI's `pnpm run build` also runs vite build, left to CI.
part_tsc() { cd apps/desktop-tauri && pnpm exec tsc --noEmit; }
# Past about 8 workers Vitest gets slower here: 18 s with 35 workers, 11 s with 8.
part_vitest() {
  local cpus workers=8
  cpus="$(getconf _NPROCESSORS_ONLN 2>/dev/null || echo 4)"
  if [ "$cpus" -lt "$workers" ]; then workers="$cpus"; fi
  cd apps/desktop-tauri && pnpm exec vitest run --changed "$PRECHECK_BASE_REF" --maxWorkers="$workers"
}

step_frontend() {
  local rc=0 i part
  local -a parts=(part_lint step_locale part_anti_slop part_anti_slop_tests part_tsc part_vitest)
  run_side_by_side "${parts[@]}"
  for i in "${!parts[@]}"; do
    if [ "${SIDE_STATUS[$i]}" -ne 0 ]; then
      rc=1
      part="${parts[$i]#*_}"
      echo "failed: frontend/$part -> $(next_command "$part")"
    fi
  done
  return "$rc"
}

# Prints the command to run next when the named step or frontend part fails.
next_command() {
  local web='cd apps/desktop-tauri && pnpm'
  case "$1" in
    fmt) echo 'cargo fmt --all' ;;
    notices) echo "($web run notices)" ;;
    lint) echo "($web run lint)" ;;
    locale) echo "($web run check-locale)" ;;
    anti_slop) echo "($web run check:anti-slop)" ;;
    anti_slop_tests) echo "($web run test:anti-slop)" ;;
    tsc) echo "($web exec tsc --noEmit)" ;;
    vitest) echo "($web exec vitest run --changed $PRECHECK_BASE_REF --maxWorkers=8)" ;;
    ghsafe) echo 'bash scripts/gh-safe.tests.sh' ;;
    vmsh) echo 'bash scripts/vm.tests.sh' ;;
    ciscripts) echo 'pwsh -NoProfile -File scripts/circleci-pr.tests.ps1' ;;
    ghscripts) echo 'node --test .github/scripts/*.test.mjs' ;;
    split) echo 'node --test rust/provider-groups/split.test.mjs' ;;
    clippy-win) echo 'bash scripts/precheck-win-clippy.sh' ;;
  esac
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

step_ghscripts() { node --test .github/scripts/*.test.mjs; }

step_split() { node --test rust/provider-groups/split.test.mjs; }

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

  local -a names=() fns=()
  local step result i rc=0
  for step in $steps; do
    names+=("$step")
    fns+=("step_${step//-/_}")
  done
  run_side_by_side "${fns[@]}"

  printf '\n%-12s %-5s %8s\n' 'step' 'status' 'seconds'
  for i in "${!names[@]}"; do
    case "${SIDE_STATUS[$i]}" in
      0) result=PASS ;;
      77) result=SKIP ;;
      *) result=FAIL; rc=1 ;;
    esac
    printf '%-12s %-5s %8s\n' "${names[$i]}" "$result" "${SIDE_SECONDS[$i]}"
  done

  # After the table, so a caller that keeps only the last lines still sees why.
  for i in "${!names[@]}"; do
    case "${SIDE_STATUS[$i]}" in 0 | 77) continue ;; esac
    case "${names[$i]}" in
      notices | frontend)
        if [ ! -d apps/desktop-tauri/node_modules ]; then
          echo "failed: ${names[$i]}, no node_modules -> (cd apps/desktop-tauri && pnpm install --frozen-lockfile)"
          continue
        fi
        ;;
    esac
    if [ -n "${SIDE_FAILED[$i]}" ]; then
      printf '%s\n' "${SIDE_FAILED[$i]}"
    else
      echo "failed: ${names[$i]} -> $(next_command "${names[$i]}")"
    fi
  done

  return "$rc"
}

if [ "${PRECHECK_SOURCE_ONLY:-0}" != "1" ]; then
  main "$@"
fi
