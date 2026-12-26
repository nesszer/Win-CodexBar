#!/usr/bin/env bash
# Tests for gh-safe.sh error hints and advice. Uses a fake gh on PATH only.
# Never touches the real repo or GitHub. Old vs new gh-safe.sh must agree on
# exit code, stdout and gh log; only stderr may differ.
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
base_sha='b400ed05327a9f8046bb4f99902134537e27f9c5'
test_root="$(mktemp -d)"
trap 'find "$test_root" -depth -delete' EXIT
fails=0
pinned='a1b2c3d4e5f60718293a4b5c6d7e8f9012345678'

mkdir -p "$test_root/bin" "$test_root/old/scripts"
git -C "$repo_root" show "$base_sha:scripts/gh-safe.sh" > "$test_root/old/scripts/gh-safe.sh"
cp "$repo_root/scripts/gh-safe.sh" "$test_root/new-gh-safe.sh"
old_sh="$test_root/old/scripts/gh-safe.sh"
new_sh="$test_root/new-gh-safe.sh"

# Fake gh: logs argv; FAKE_GH_FAIL_ON (substring of argv) makes it exit FAKE_GH_CODE.
cat > "$test_root/bin/gh" <<'EOF2'
#!/usr/bin/env bash
printf '%q ' "$@" >> "$GH_SAFE_TEST_LOG"
printf '\n' >> "$GH_SAFE_TEST_LOG"
case "$*" in
  *"${FAKE_GH_FAIL_ON:-@@none@@}"*) echo "fake gh failure" >&2; exit "${FAKE_GH_CODE:-1}" ;;
esac
case "$*" in
  "repo view "*) printf '%s|https://github.com/%s\n' "$3" "$3" ;;
  *"--json id,url,headRefOid"*) printf 'PR_kwTEST12|https://github.com/%s/pull/%s|%s\n' "$5" "$3" "$FAKE_GH_HEAD" ;;
  *"--json url"*) printf 'https://github.com/%s/pull/%s\n' "$5" "$3" ;;
  "api graphql"*) printf 'https://github.com/nesszer/Win-CodexBar/pull/12|QUEUED|1\n' ;;
  *) printf 'ok\n' ;;
esac
exit 0
EOF2
chmod +x "$test_root/bin/gh"

# run <script> <logfile> <stderrfile> args...   sets RC, OUT (stdout file)
run() {
  local script="$1" log="$2" err="$3"; shift 3
  : > "$log"
  RC=0
  env PATH="$test_root/bin:$PATH" GH_SAFE_TEST_LOG="$log" FAKE_GH_HEAD="$pinned" \
    FAKE_GH_FAIL_ON="${FAKE_GH_FAIL_ON:-}" FAKE_GH_CODE="${FAKE_GH_CODE:-1}" \
    bash "$script" "$@" >"$err.out" 2>"$err" </dev/null || RC=$?
}

pair_n=0
run_pair() { # run_pair <label> args...
  local label="$1"; shift
  pair_n=$((pair_n + 1))
  local d="$test_root/p$pair_n"; mkdir -p "$d"
  run "$old_sh" "$d/old.log" "$d/old.err" "$@"; local orc=$RC
  cp "$d/old.err.out" "$d/old.out"
  run "$new_sh" "$d/new.log" "$d/new.err" "$@"; local nrc=$RC
  cp "$d/new.err.out" "$d/new.out"
  if [[ "$orc" == "$nrc" ]] && cmp -s "$d/old.out" "$d/new.out" && cmp -s "$d/old.log" "$d/new.log"; then
    echo "ok   parity: $label (rc $nrc)"
  else
    echo "FAIL parity: $label (old rc $orc, new rc $nrc)" >&2; fails=$((fails + 1))
  fi
}

hint_case() { # hint_case <label> <needle on the Next: part> <exit code> args...   new script only
  local label="$1" needle="$2" want="$3"; shift 3
  local d="$test_root/h$pair_n-$RANDOM"; mkdir -p "$d"
  run "$new_sh" "$d/log" "$d/err" "$@"
  local rc=$RC
  sed -n 's/.*Next: //p' "$d/err" > "$d/next"
  if ! grep -Fq -- "$needle" "$d/next"; then
    echo "FAIL hint: $label (no 'Next:' with '$needle')" >&2; fails=$((fails + 1))
  elif [[ "$rc" != "$want" ]]; then
    echo "FAIL hint: $label (exit $rc, expected $want)" >&2; fails=$((fails + 1))
  elif [[ -s "$d/log" ]]; then
    echo "FAIL hint: $label (refused input reached gh)" >&2; fails=$((fails + 1))
  else
    echo "ok   hint: $label"
  fi
}

advice_case() { # advice_case <label> <expect|absent> <needle> <fail-on> <code> args...
  local label="$1" want="$2" needle="$3" failon="$4" code="$5"; shift 5
  local d="$test_root/a$RANDOM"; mkdir -p "$d"
  FAKE_GH_FAIL_ON="$failon" FAKE_GH_CODE="$code" run "$new_sh" "$d/log" "$d/err" "$@"
  local rc=$RC good=1
  [[ "$rc" == "$code" ]] || good=0
  if [[ "$want" == expect ]]; then grep -Fq -- "$needle" "$d/err" || good=0
  else grep -Fq -- "$needle" "$d/err" && good=0; fi
  if [[ "$good" == 1 ]]; then echo "ok   advice: $label"; else echo "FAIL advice: $label (rc $rc)" >&2; fails=$((fails + 1)); fi
}

# Parity inputs (old and new must match on rc, stdout and gh log).
run_pair "pr merge ok" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash
run_pair "pr comment ok" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr comment 12 --body hi
run_pair "pr view read" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr view 12
run_pair "pr edit with --" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr edit 12 --title t
run_pair "api repo path" --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/nesszer/Win-CodexBar/releases
run_pair "api outside repo" --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/other/thing
run_pair "api dotdot" --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/nesszer/Win-CodexBar/../x
run_pair "api graphql" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- api graphql -f query=x
run_pair "api DELETE before path" --repo nesszer/Win-CodexBar --verify-kind repo -- api -X DELETE repos/nesszer/Win-CodexBar/x
run_pair "pr enqueue" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr enqueue 12 --match-head-commit "$pinned"
run_pair "missing --repo" --verify-kind repo -- api repos/nesszer/Win-CodexBar/x
run_pair "bad verify-kind none" --repo nesszer/Win-CodexBar --verify-kind none -- pr view 12
run_pair "issue create no target" --repo nesszer/Win-CodexBar --verify-kind issue -- issue create --title t
run_pair "repo after --" --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/nesszer/Win-CodexBar/x --repo other/x
run_pair "match-head short" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 --match-head-commit abc -- pr merge 12
run_pair "match-head before --" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 --match-head-commit "$pinned" -- pr merge 12
run_pair "allowlist refusal" --repo evil/repo --verify-kind repo -- api repos/evil/repo/x
run_pair "wrong object" --repo nesszer/Win-CodexBar --verify-kind pr --target 999 -- pr view 12
run_pair "unknown option" --repo nesszer/Win-CodexBar --verify-kind repo --bogus -- api repos/nesszer/Win-CodexBar/x
run_pair "what-if merge" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 --what-if -- pr merge 12
run_pair "no args" 
run_pair "help" --help
FAKE_GH_FAIL_ON="pr view" FAKE_GH_CODE=1 run_pair "readback fail 1" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr view 12
FAKE_GH_FAIL_ON="pr view" FAKE_GH_CODE=4 run_pair "readback fail 4" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr view 12
FAKE_GH_FAIL_ON="pr view" FAKE_GH_CODE=7 run_pair "readback fail 7" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr view 12
FAKE_GH_FAIL_ON="enqueuePullRequest" FAKE_GH_CODE=4 run_pair "enqueue mutation fail" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr enqueue 12 --match-head-commit "$pinned"
FAKE_GH_FAIL_ON="pr merge" FAKE_GH_CODE=1 run_pair "pr merge mutation fail" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash
FAKE_GH_FAIL_ON="pr comment" FAKE_GH_CODE=4 run_pair "pr comment mutation fail" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr comment 12 --body hi
FAKE_GH_FAIL_ON="-X POST" FAKE_GH_CODE=4 run_pair "api mutation fail" --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/nesszer/Win-CodexBar/x -X POST

# Parity with gh failing during read-back.
for code in 1 4 7; do
  FAKE_GH_FAIL_ON="pr view" FAKE_GH_CODE=$code run_pair "pr view gh exit $code" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr view 12
done
FAKE_GH_FAIL_ON="pr merge" FAKE_GH_CODE=4 run_pair "pr merge gh exit 4" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash
FAKE_GH_FAIL_ON="pr merge" FAKE_GH_CODE=7 run_pair "pr merge gh exit 7" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash

# Hints for refused inputs (new script only).
hint_case "pr edit without --" "-- pr edit" 2 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 pr edit 12 --title t
hint_case "--match-head-commit before --" "move it after -- and the PR number, same command" 2 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 --match-head-commit "$pinned" pr merge 12
hint_case "--verify-kind none" "use repo for a create" 2 --repo nesszer/Win-CodexBar --verify-kind none -- pr view 12
hint_case "issue create no target" "--verify-kind repo for a create" 2 --repo nesszer/Win-CodexBar --verify-kind issue -- issue create --title t
hint_case "--repo after --" "remove '--repo'" 3 --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/nesszer/Win-CodexBar/x --repo other/x
hint_case "api under verify-kind pr" "-- api repos/nesszer/Win-CodexBar/<path> -X <METHOD>" 3 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- api repos/nesszer/Win-CodexBar/x
hint_case "api -X DELETE before path" "put the path right after api" 3 --repo nesszer/Win-CodexBar --verify-kind repo -- api -X DELETE repos/nesszer/Win-CodexBar/x
hint_case "api graphql" "GraphQL only for pr enqueue" 3 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- api graphql -f query=x
hint_case "issue command under verify-kind pr" "--verify-kind issue --target" 3 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- issue comment 12 --body hi
hint_case "pr command under verify-kind issue" "--verify-kind pr --target" 3 --repo nesszer/Win-CodexBar --verify-kind issue --target 12 -- pr comment 12 --body hi
hint_case "label command under verify-kind pr" "--verify-kind repo without --target for gh label" 3 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- label create x
run_pair "issue command under verify-kind pr" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- issue comment 12 --body hi
run_pair "label command under verify-kind pr" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- label create x
hint_case "short --match-head-commit" "git rev-parse" 3 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr enqueue 12 --match-head-commit abc

# Advice after a gh mutation failure.
advice_case "pr merge nesszer fails, mentions pr enqueue" expect "pr enqueue" "pr merge" 1 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash
advice_case "pr merge success, no pr enqueue" absent "pr enqueue" "" 0 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash
advice_case "pr comment fail, no pr enqueue" absent "pr enqueue" "pr comment" 1 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr comment 12 --body hi
advice_case "winget merge fail, no pr enqueue" absent "pr enqueue" "pr merge" 1 --repo microsoft/winget-pkgs --verify-kind pr --target 12 -- pr merge 12 --squash
advice_case "enqueue fail names gh pr checks 12" expect "gh pr checks 12" "enqueuePullRequest" 1 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr enqueue 12 --match-head-commit "$pinned"

# gh's own exit code survives when stderr is closed and the advice cannot be printed.
closed_case() { # closed_case <label> <fail-on> args...
  local label="$1" failon="$2" rc=0; shift 2
  env PATH="$test_root/bin:$PATH" GH_SAFE_TEST_LOG="$test_root/closed.log" FAKE_GH_HEAD="$pinned" \
    FAKE_GH_FAIL_ON="$failon" FAKE_GH_CODE=7 bash "$new_sh" "$@" >/dev/null 2>&- </dev/null || rc=$?
  if [[ "$rc" == 7 ]]; then echo "ok   closed stderr: $label"; else echo "FAIL closed stderr: $label (rc $rc)" >&2; fails=$((fails + 1)); fi
}
closed_case "pr merge" "pr merge" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr merge 12 --squash
closed_case "pr enqueue" "enqueuePullRequest" --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr enqueue 12 --match-head-commit "$pinned"

# Corrected forms are accepted with fake gh.
advice_case "corrected api form accepted" absent "Next:" "" 0 --repo nesszer/Win-CodexBar --verify-kind repo -- api repos/nesszer/Win-CodexBar/releases
advice_case "corrected enqueue accepted" absent "Next:" "" 0 --repo nesszer/Win-CodexBar --verify-kind pr --target 12 -- pr enqueue 12 --match-head-commit "$pinned"

if [[ "$fails" -gt 0 ]]; then
  echo "gh-safe hint tests: $fails check(s) failed. gh-safe.sh is missing the hints and advice these checks describe." >&2
  exit 1
fi
echo "gh-safe hint tests: all passed"
