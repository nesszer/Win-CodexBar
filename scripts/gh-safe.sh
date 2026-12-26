#!/usr/bin/env bash
set -euo pipefail

repo=""
verify_kind=""
target=""
allow_upstream_write=0
what_if=0

usage() {
  cat <<'EOF'
Usage:
  bash scripts/gh-safe.sh --repo owner/repo --verify-kind repo|pr|issue|release [--target id-or-tag] [--allow-upstream-write] [--what-if] -- <gh args...>

Examples:
  bash scripts/gh-safe.sh --repo nesszer/Win-CodexBar --verify-kind pr --target 361 --what-if -- pr comment 361 --body-file .review/comment.md
  bash scripts/gh-safe.sh --repo nesszer/Win-CodexBar --verify-kind repo --what-if -- pr create --title "..." --body-file body.md
  bash scripts/gh-safe.sh --repo nesszer/Win-CodexBar --verify-kind pr --target 361 --what-if -- pr enqueue 361 --match-head-commit <sha>
  bash scripts/gh-safe.sh --repo microsoft/winget-pkgs --verify-kind repo --what-if -- pr create --head Finesssee:branch --title "..." --body-file body.md

`pr enqueue <n>` is handled by this wrapper, not gh: it adds the verified PR to the
base branch's merge queue (GraphQL enqueuePullRequest) and checks that the queue entry
belongs to the same PR. gh pr merge can't do this while repository auto-merge is off.
The enqueue is pinned to one head commit: GitHub refuses it (expectedHeadOid) if the
PR head has moved since. Pass --match-head-commit <sha> to pin the commit you reviewed;
the wrapper refuses before enqueueing if the current head differs. Without it, the
pin is the head read together with the PR's node id, which only covers changes between
that read and the enqueue. --what-if shows the pinned head.
EOF
}

while (($#)); do
  case "$1" in
    --repo) repo="${2:-}"; shift 2 ;;
    --verify-kind) verify_kind="${2:-}"; shift 2 ;;
    --target) target="${2:-}"; shift 2 ;;
    --allow-upstream-write) allow_upstream_write=1; shift ;;
    --what-if) what_if=1; shift ;;
    --) shift; break ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "Unknown wrapper argument: $1" >&2
      case "$1" in
        --match-head-commit) echo "Next: move it after -- and the PR number, same command: -- pr <command> <n> --match-head-commit <sha>" >&2 ;;
        -*) ;;
        *) echo "Next: put -- before the gh command: --repo owner/repo --verify-kind repo|pr|issue|release [--target id-or-tag] -- $1 ${2:-} ..." >&2 ;;
      esac
      usage >&2
      exit 2
      ;;
  esac
done

gh_args=("$@")

[[ "$repo" =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]] || { echo "Invalid --repo '$repo'; expected owner/repo." >&2; exit 2; }
case "$verify_kind" in repo|pr|issue|release) ;; *) echo "Invalid --verify-kind '$verify_kind'; expected repo, pr, issue or release. Next: use repo for a create, the object's own kind for anything else." >&2; exit 2 ;; esac
((${#gh_args[@]} > 0)) || { echo 'No gh command supplied after --.' >&2; exit 2; }

if [[ "${repo,,}" == "steipete/codexbar" ]]; then
  ((allow_upstream_write == 1)) || { echo 'Writes to steipete/CodexBar are blocked by default. Explicit current-turn authorization is required.' >&2; exit 3; }
else
  # Winget release step: the fork receives the manifest branch, and the PR opens on microsoft/winget-pkgs.
  case "${repo,,}" in
    nesszer/win-codexbar|finesssee/winget-pkgs|microsoft/winget-pkgs) ;;
    *) echo "GitHub writes are not allowlisted for '$repo'. Expected nesszer/Win-CodexBar, Finesssee/winget-pkgs or microsoft/winget-pkgs." >&2; exit 3 ;;
  esac
fi

for arg in "${gh_args[@]}"; do
  case "$arg" in --repo|-R|--repo=*) echo "Forwarded gh args may not override the repository. Next: remove '$arg' (the wrapper binds $repo itself; --repo goes before --, not after it)." >&2; exit 3 ;; esac
done

if [[ "$verify_kind" != repo ]]; then
  [[ -n "$target" ]] || { echo "--target is required for verify kind '$verify_kind'. Next: add --target <id-or-tag>, or use --verify-kind repo for a create." >&2; exit 2; }
  [[ "${gh_args[0]}" == "$verify_kind" ]] || {
    echo "Forwarded command must target '$verify_kind'." >&2
    if [[ "${gh_args[0]}" == api && "${gh_args[1]:-}" == graphql ]]; then
      echo "Next: the wrapper sends GraphQL only for pr enqueue: -- pr enqueue <n> --match-head-commit <sha>" >&2
    elif [[ "${gh_args[0]}" == api ]]; then
      echo "Next: for a REST write use --verify-kind repo without --target: -- api repos/$repo/<path> -X <METHOD> ..." >&2
    elif [[ "${gh_args[0]}" == pr || "${gh_args[0]}" == issue || "${gh_args[0]}" == release ]]; then
      echo "Next: use --verify-kind ${gh_args[0]} --target <id-or-tag> to change an existing ${gh_args[0]}, or --verify-kind repo without --target for a create." >&2
    else
      echo "Next: use --verify-kind repo without --target for gh ${gh_args[0]}." >&2
    fi
    exit 3
  }
  ((${#gh_args[@]} >= 3)) || { echo "Forwarded command must carry its object as the third token (gh <object> <verb> <number>)." >&2; exit 3; }
  [[ "${gh_args[2]}" == "$target" ]] || { echo "Forwarded command object '${gh_args[2]:-}' is not the verified target '$target'." >&2; exit 3; }
fi
enqueue=0
if [[ "$verify_kind" == pr && "${gh_args[0]}" == pr && "${gh_args[1]}" == enqueue ]]; then
  expected_head=""
  if ((${#gh_args[@]} == 5)) && [[ "${gh_args[3]}" == --match-head-commit ]]; then
    expected_head="${gh_args[4]}"
    [[ "$expected_head" =~ ^[0-9a-f]{40}([0-9a-f]{24})?$ ]] || { echo '--match-head-commit needs the full commit hash. Next: git rev-parse <the commit you reviewed>' >&2; exit 3; }
  else
    ((${#gh_args[@]} == 3)) || { echo 'pr enqueue takes the PR number and optionally --match-head-commit <sha>.' >&2; exit 3; }
  fi
  enqueue=1
fi
api_passthrough=0
if [[ "$verify_kind" == repo && "${gh_args[0]}" == api ]]; then
  ((${#gh_args[@]} >= 2)) || { echo 'gh api requires a repository-scoped REST path.' >&2; exit 3; }
  api_path="${gh_args[1]}"
  expected_api_prefix="repos/$repo/"
  shopt -s nocasematch
  [[ "$api_path" == "$expected_api_prefix"* ]] || {
    shopt -u nocasematch
    echo "Repository API write path '$api_path' is outside '$expected_api_prefix'." >&2
    case "$api_path" in
      graphql) echo 'Next: use a REST path; the wrapper sends GraphQL only for pr enqueue.' >&2 ;;
      -*) echo "Next: put the path right after api: -- api ${expected_api_prefix}<path> -X <METHOD> ..." >&2 ;;
    esac
    exit 3
  }
  shopt -u nocasematch
  [[ "$api_path" != *'..'* ]] || { echo "Repository API write path may not contain '..'." >&2; exit 3; }
  api_passthrough=1
fi

case "$verify_kind" in
  repo)
    readback="$(gh repo view "$repo" --json url,nameWithOwner --jq '.nameWithOwner + "|" + .url')"
    readback_repo="${readback%%|*}"
    verified_url="${readback#*|}/"
    [[ "${readback_repo,,}" == "${repo,,}" ]] || { echo "Repository read-back mismatch: '$readback_repo' != '$repo'." >&2; exit 4; }
    ;;
  pr) verified_url="$(gh pr view "$target" --repo "$repo" --json url --jq .url)" ;;
  issue) verified_url="$(gh issue view "$target" --repo "$repo" --json url --jq .url)" ;;
  release) verified_url="$(gh api "repos/$repo/releases/tags/$target" --jq .html_url)" ;;
esac

expected_prefix="https://github.com/$repo/"
shopt -s nocasematch
[[ "$verified_url" == "$expected_prefix"* ]] || { echo "GitHub target mismatch: '$verified_url' is not under '$expected_prefix'." >&2; exit 4; }
case "$verify_kind" in
  pr) [[ "$verified_url" == *"/pull/$target" ]] || { echo "GitHub target mismatch: '$verified_url' does not end with '/pull/$target'." >&2; exit 4; } ;;
  issue) [[ "$verified_url" == *"/issues/$target" ]] || { echo "GitHub target mismatch: '$verified_url' does not end with '/issues/$target'." >&2; exit 4; } ;;
  release) [[ "$verified_url" == *"/releases/tag/$target" ]] || { echo "GitHub target mismatch: '$verified_url' does not end with '/releases/tag/$target'." >&2; exit 4; } ;;
esac
shopt -u nocasematch

echo "Verified GitHub write target: $verified_url"
if ((enqueue == 1)); then
  # Node ids are opaque (legacy and PR_ formats both occur), so bind the id to the
  # verified PR. The head commit comes from the same read; it must match
  # --match-head-commit when given, and the enqueue is pinned to it with expectedHeadOid.
  pr_ref="$(gh pr view "$target" --repo "$repo" --json id,url,headRefOid --jq '.id + "|" + .url + "|" + .headRefOid')"
  pr_id="${pr_ref%%|*}"
  pr_rest="${pr_ref#*|}"
  pr_url="${pr_rest%%|*}"
  head_oid="${pr_rest#*|}"
  [[ "$pr_url" == "$verified_url" ]] || { echo "Pull request read-back '$pr_ref' does not match $verified_url." >&2; exit 4; }
  [[ "$pr_id" =~ ^[A-Za-z0-9_=+/-]+$ ]] || { echo "Unexpected pull request node id '$pr_id'." >&2; exit 4; }
  [[ "$head_oid" =~ ^[0-9a-f]{40}([0-9a-f]{24})?$ ]] || { echo "Unexpected pull request head commit '$head_oid'." >&2; exit 4; }
  [[ -z "$expected_head" || "$head_oid" == "$expected_head" ]] || { echo "Pull request head is $head_oid, not the expected $expected_head." >&2; exit 4; }
  if ((what_if == 1)); then
    echo "WhatIf: enqueue $verified_url ($pr_id) at head $head_oid in its merge queue"
    exit 0
  fi
  entry="$(gh api graphql \
    -f query='mutation($id: ID!, $head: GitObjectID!) { enqueuePullRequest(input: {pullRequestId: $id, expectedHeadOid: $head}) { mergeQueueEntry { state position pullRequest { url } } } }' \
    -f id="$pr_id" \
    -f head="$head_oid" \
    --jq '.data.enqueuePullRequest.mergeQueueEntry | "\(.pullRequest.url)|\(.state)|\(.position)"')" || {
    rc=$?
    echo "Not enqueued. Next: if a required check is still pending, wait for it (gh pr checks $target --repo $repo --watch), then run this command again." >&2 || :
    exit "$rc"
  }
  [[ "${entry%%|*}" == "$verified_url" ]] || { echo "Merge queue entry '$entry' does not belong to $verified_url." >&2; exit 4; }
  echo "Enqueued: $entry"
  exit 0
fi
if ((what_if == 1)); then
  printf 'WhatIf: gh'
  printf ' %q' "${gh_args[@]}"
  if ((api_passthrough == 0)); then
    printf ' --repo %q' "$repo"
  fi
  printf '\n'
  exit 0
fi

if ((api_passthrough == 1)); then
  gh "${gh_args[@]}"
else
  gh "${gh_args[@]}" --repo "$repo" || {
    rc=$?
    if [[ "${repo,,}" == nesszer/win-codexbar && "${gh_args[0]}" == pr && "${gh_args[1]:-}" == merge ]]; then
      echo "Next: main merges through a queue. If GitHub refused because auto-merge is off, use --verify-kind pr --target <n> -- pr enqueue <n> --match-head-commit <sha>" >&2 || :
    fi
    exit "$rc"
  }
fi
