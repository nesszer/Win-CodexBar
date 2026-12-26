#!/usr/bin/env bash
# Tests for precheck.sh: rustfmt parity with cargo fmt, parallel fmt per crate root,
# named failures in the frontend step, and unchanged --list and step/status output.
# No network, no VM, no real gh, no build. Uses cargo fmt --check only (no compile).
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
base_sha='b400ed05327a9f8046bb4f99902134537e27f9c5'
test_root="$(cd "$(mktemp -d)" && pwd -P)"
trap 'find "$test_root" -depth -delete' EXIT
unset RUSTFMT
fails=0
n=0
RC=0

record() {
  if [[ "$1" == ok ]]; then echo "ok   $2"; else echo "FAIL $2" >&2; fails=$((fails + 1)); fi
}
capture() { # capture <outfile> cmd...  sets RC
  local file="$1"; shift
  RC=0
  "$@" >"$file" 2>&1 || RC=$?
  return 0
}

bin="$test_root/bin"
mkdir -p "$bin"
cat > "$bin/pnpm" <<'EOF2'
#!/usr/bin/env bash
IFS=' ' read -ra words <<< "${BAD:-}"
for word in "${words[@]+"${words[@]}"}"; do
  for arg in "$@"; do
    if [[ "$arg" == "$word" ]]; then echo "stub pnpm: forced failure for $word" >&2; exit 1; fi
  done
done
exit 0
EOF2
cat > "$bin/cargo" <<'EOF2'
#!/usr/bin/env bash
if [[ "${CARGO_FAIL:-0}" == 1 ]]; then echo "stub cargo: forced failure" >&2; exit 1; fi
exit 0
EOF2
chmod +x "$bin/pnpm" "$bin/cargo"

old_root="$test_root/old"
mkdir -p "$old_root/scripts" "$old_root/.github/scripts"
git -C "$repo_root" show "$base_sha:scripts/precheck.sh" > "$old_root/scripts/precheck.sh"
git -C "$repo_root" show "$base_sha:.github/scripts/frontend-check-scope.mjs" > "$old_root/.github/scripts/frontend-check-scope.mjs"

write_crate() { # write_crate <dir> <edition>
  mkdir -p "$1/src"
  printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "%s"\n' "$(basename "$1")" "$2" > "$1/Cargo.toml"
  printf 'pub fn value() -> u8 {\n    1\n}\n' > "$1/src/lib.rs"
}

make_ws() { # make_ws <dir>; the outside path dependency lives in <dir>-outside
  local d="$1" out="$1-outside"
  mkdir -p "$d" "$out/src"
  printf '[package]\nname = "outside-dep"\nversion = "0.1.0"\nedition = "2021"\n' > "$out/Cargo.toml"
  printf 'pub fn outside() -> u8 {\n    1\n}\n' > "$out/src/lib.rs"
  printf '[workspace]\nresolver = "2"\nmembers = ["crate-a", "crate-b", "crate-c", "crate-d"]\n' > "$d/Cargo.toml"
  write_crate "$d/crate-a" 2021
  printf 'mod order;\n\npub fn value() -> u8 {\n    1\n}\n' > "$d/crate-a/src/lib.rs"
  printf 'use crate::{a10, a2};\n' > "$d/crate-a/src/order.rs"
  write_crate "$d/crate-b" 2024
  printf 'mod extra;\n\npub fn value() -> u8 {\n    1\n}\n' > "$d/crate-b/src/lib.rs"
  printf 'pub fn extra() -> u8 {\n    2\n}\n' > "$d/crate-b/src/extra.rs"
  write_crate "$d/crate-c" 2024
  printf 'pub mod nested;\n\npub fn value() -> u8 {\n    1\n}\n' > "$d/crate-c/src/lib.rs"
  mkdir -p "$d/crate-c/src/nested"
  printf 'pub mod leaf;\n' > "$d/crate-c/src/nested/mod.rs"
  printf 'pub fn leaf() -> u8 {\n    3\n}\n' > "$d/crate-c/src/nested/leaf.rs"
  write_crate "$d/crate-d" 2024
  printf '\n[dependencies]\noutside-dep = { path = "%s" }\n' "$out" >> "$d/crate-d/Cargo.toml"
  mkdir -p "$d/crate-d/examples"
  printf 'fn main() {}\n' > "$d/crate-d/build.rs"
  printf 'fn main() {}\n' > "$d/crate-d/examples/demo.rs"
}

fmt_case() { # fmt_case <label> <dir> <rel-file|-> <content> <want-rc>
  local label="$1" ws="$2" rel="$3" content="$4" want="$5" target cargo_rc step_rc
  make_ws "$ws"
  if [[ "$rel" != - ]]; then
    if [[ "$rel" == outside/* ]]; then target="$ws-outside/${rel#outside/}"; else target="$ws/$rel"; fi
    printf '%b' "$content" > "$target"
  fi
  capture "$ws.cargo.log" bash -c 'cd "$1" && cargo fmt --all --check' _ "$ws"; cargo_rc=$RC
  capture "$ws.step.log" env PRECHECK_SOURCE_ONLY=1 bash -c 'source "$1"; cd "$2"; step_fmt' _ "$repo_root/scripts/precheck.sh" "$ws"; step_rc=$RC
  if [[ "$step_rc" == "$cargo_rc" && "$step_rc" == "$want" ]] && cmp -s "$ws.cargo.log" "$ws.step.log"; then
    record ok "fmt parity: $label"
  else
    record FAIL "fmt parity: $label (cargo fmt rc=$cargo_rc, precheck step_fmt rc=$step_rc, want $want, or the printed output differs)"
  fi
}

fmt_case "clean workspace" "$test_root/w1" - "" 0
fmt_case "bad spacing in first crate" "$test_root/w2" crate-a/src/lib.rs 'pub fn   value( ) -> u8{1}\n' 1
fmt_case "bad spacing in last crate" "$test_root/w3" crate-d/src/lib.rs 'pub fn   value( ) -> u8{1}\n' 1
fmt_case "nested module" "$test_root/w4" crate-c/src/nested/leaf.rs 'pub fn leaf( )->u8{3}\n' 1
fmt_case "example file" "$test_root/w5" crate-d/examples/demo.rs 'fn  main( ){}\n' 1
fmt_case "build.rs" "$test_root/w6" crate-d/build.rs 'fn main( ){}\n' 1
fmt_case "outside path dependency (not a member)" "$test_root/w7" outside/src/lib.rs 'pub fn   outside( )->u8{1}\n' 1
fmt_case "syntax error" "$test_root/w8" crate-b/src/lib.rs 'pub fn broken( {\n' 1
fmt_case "2021 file that changes under 2024 style" "$test_root/w9" crate-a/src/order.rs 'use crate::{a10, a2};\n' 0
mkdir -p "$test_root/with space"
fmt_case "workspace in folder with a space, clean" "$test_root/with space/clean" - "" 0
fmt_case "workspace in folder with a space, bad" "$test_root/with space/bad" crate-b/src/lib.rs 'pub fn   value( ) -> u8{1}\n' 1

# step_fmt must judge like cargo fmt in the same folder and environment.
same_result() { # same_result <label> <dir> [VAR=value ...]
  local label="$1" dir="$2" cargo_rc; shift 2
  capture "$test_root/same.cargo.log" env "$@" bash -c 'cd "$1" && cargo fmt --all --check' _ "$dir"; cargo_rc=$RC
  capture "$test_root/same.step.log" env "$@" PRECHECK_SOURCE_ONLY=1 bash -c 'source "$1"; cd "$2"; step_fmt' _ "$repo_root/scripts/precheck.sh" "$dir"
  if [[ "$RC" == "$cargo_rc" ]] && cmp -s "$test_root/same.cargo.log" "$test_root/same.step.log"; then
    record ok "fmt parity: $label (rc $RC)"
  else
    record FAIL "fmt parity: $label (cargo fmt rc=$cargo_rc, precheck step_fmt rc=$RC, or the printed output differs)"
  fi
}

# Without its backslash the path is the clean crate next to it.
write_crate "$test_root/back\\slash" 2024
printf 'pub fn   value( ) -> u8{1}\n' > "$test_root/back\\slash/src/lib.rs"
sed -i.bak 's/^name = .*/name = "backslash"/' "$test_root/back\\slash/Cargo.toml"
write_crate "$test_root/backslash" 2024
same_result "folder with a backslash" "$test_root/back\\slash"

# The same with quotes in the path.
for mark in "'" '"'; do
  odd="$test_root/quo${mark}t${mark}ed"
  write_crate "$odd" 2024
  printf 'pub fn   value( ) -> u8{1}\n' > "$odd/src/lib.rs"
  sed -i.bak 's/^name = .*/name = "quoted"/' "$odd/Cargo.toml"
  write_crate "$test_root/quoted" 2024
  same_result "folder with two $mark marks" "$odd"
done

# Another rustfmt first on PATH, one that accepts anything.
mkdir -p "$test_root/other-rustfmt"
printf '#!/bin/sh\n[ "$1" != --version ] || echo "rustfmt 0.0.0-other"\nexit 0\n' > "$test_root/other-rustfmt/rustfmt"
chmod +x "$test_root/other-rustfmt/rustfmt"
pin="$(tr -d '[:space:]' < "$repo_root/scripts/circleci-pinned-rust.txt")"
same_result "another rustfmt first on PATH" "$test_root/w2" PATH="$test_root/other-rustfmt:$PATH"
if rustup which --toolchain "$pin" cargo-fmt >/dev/null 2>&1; then
  same_result "another rustfmt first on PATH, Rust $pin" "$test_root/w2" PATH="$test_root/other-rustfmt:$PATH" RUSTUP_TOOLCHAIN="$pin"
fi

# The same, but it reports the version of the real one.
mkdir -p "$test_root/same-version"
for tc in "" "$pin"; do
  if [[ -n "$tc" ]] && ! rustup which --toolchain "$tc" cargo-fmt >/dev/null 2>&1; then continue; fi
  version="$(env ${tc:+RUSTUP_TOOLCHAIN="$tc"} rustfmt --version)"
  printf '#!/bin/sh\n[ "$1" != --version ] || echo "%s"\nexit 0\n' "$version" > "$test_root/same-version/rustfmt"
  chmod +x "$test_root/same-version/rustfmt"
  same_result "another rustfmt with the same version on PATH${tc:+, Rust $tc}" "$test_root/w2" PATH="$test_root/same-version:$PATH" ${tc:+RUSTUP_TOOLCHAIN="$tc"}
done

# A target outside its package folder belongs to no crate the per-crate run finds.
make_ws "$test_root/w11"
mkdir -p "$test_root/w11/shared"
printf 'fn  main( ){}\n' > "$test_root/w11/shared/tool.rs"
printf '\n[[bin]]\nname = "tool"\npath = "../shared/tool.rs"\n' >> "$test_root/w11/crate-a/Cargo.toml"
same_result "target outside its package folder" "$test_root/w11"

# The folder of this target belongs to an excluded package with another edition.
odd="$test_root/w12"
mkdir -p "$odd"
printf '[workspace]\nresolver = "2"\nmembers = ["a"]\nexclude = ["b"]\n' > "$odd/Cargo.toml"
write_crate "$odd/a" 2021
write_crate "$odd/b" 2024
printf '\n[lib]\npath = "../b/src/lib.rs"\n' >> "$odd/a/Cargo.toml"
printf 'use crate::{a2, a10};\n' > "$odd/b/src/lib.rs"
same_result "target in a package with another edition" "$odd"
if [[ "$RC" == 0 ]]; then printf 'use crate::{a10, a2};\n' > "$odd/b/src/lib.rs"; same_result "target in a package with another edition, other order" "$odd"; fi

make_ws "$test_root/w13"
printf '\n[lib]\npath = "src/code"\n' >> "$test_root/w13/crate-a/Cargo.toml"
printf 'fn  odd( ){}\n' > "$test_root/w13/crate-a/src/code"
same_result "target file without .rs" "$test_root/w13"

# Split at the space, these bad paths leave only paths of the clean crates.
odd="$test_root/w14"
write_crate "$odd/clean" 2021
write_crate "$odd/prefix $odd/clean" 2021
printf 'pub fn   value( ) -> u8{1}\n' > "$odd/prefix $odd/clean/src/lib.rs"
same_result "folder that ends in the path of a clean crate" "$odd/prefix $odd/clean"

odd="$test_root/w15"
write_crate "$odd/a" 2021
printf '\n[lib]\npath = "prefix"\n' >> "$odd/a/Cargo.toml"
cp "$odd/a/src/lib.rs" "$odd/a/prefix"
write_crate "$odd/b" 2021
write_crate "$odd/ws" 2021
mkdir -p "$odd/a/prefix $odd/b/src"
printf 'pub fn   value( ) -> u8{1}\n' > "$odd/a/prefix $odd/b/src/lib.rs"
printf '\n[lib]\npath = "%s"\n' "$odd/a/prefix $odd/b/src/lib.rs" >> "$odd/ws/Cargo.toml"
same_result "target path made of two clean target paths" "$odd/ws"

make_ws "$test_root/w10"
capture "$test_root/w10.step.log" env RUSTFMT="$test_root/no-such-rustfmt" PRECHECK_SOURCE_ONLY=1 bash -c 'source "$1"; cd "$2"; step_fmt' _ "$repo_root/scripts/precheck.sh" "$test_root/w10"
if [[ "$RC" != 0 ]]; then record ok "missing RUSTFMT program makes step_fmt fail"; else record FAIL "missing RUSTFMT program makes step_fmt fail (rc 0)"; fi

# Parallelism: every crate root must reach rustfmt, and at least two calls must overlap.
ws="$test_root/par"
make_ws "$ws"
stub="$test_root/rustfmt-stub"
slog="$test_root/stub.log"
: > "$slog"
cat > "$stub" <<'EOF2'
#!/usr/bin/env bash
printf 'start %s %s\n' "$PWD" "$*" >> "$STUB_LOG"
sleep 0.4
printf 'end %s\n' "$PWD" >> "$STUB_LOG"
EOF2
chmod +x "$stub"
echo_out="$(cd "$ws" && RUSTFMT=echo cargo fmt --all --check 2>/dev/null || true)"
roots_text="$(printf '%s\n' "$echo_out" | tr ' ' '\n' | grep '\.rs$' | while IFS= read -r tok; do
  dir="$(dirname "$tok")"
  [[ "$dir" == /* ]] || dir="$ws/$dir"
  while [[ ! -f "$dir/Cargo.toml" && "$dir" != / ]]; do dir="$(dirname "$dir")"; done
  printf '%s\n' "$dir"
done | sort -u)"
capture "$test_root/par.log" env RUSTFMT="$stub" STUB_LOG="$slog" PRECHECK_SOURCE_ONLY=1 bash -c 'source "$1"; cd "$2"; step_fmt' _ "$repo_root/scripts/precheck.sh" "$ws"
if [[ -n "$roots_text" && "$RC" == 0 ]]; then
  missing=""
  while IFS= read -r root; do
    [[ -n "$root" ]] || continue
    grep -Fq -- "$root" "$slog" || missing="$missing $root"
  done <<< "$roots_text"
  if [[ -z "$missing" ]]; then record ok "every crate root reaches rustfmt"; else record FAIL "crate roots never reached rustfmt:$missing"; fi
else
  record FAIL "crate roots from RUSTFMT=echo cargo fmt (or step rc $RC)"
fi
max="$(awk '/^start/{c++; if(c>m)m=c} /^end/{c--} END{print m+0}' "$slog")"
if [[ "$max" -ge 2 ]]; then record ok "fmt calls overlap (max concurrent $max)"; else record FAIL "fmt calls run one at a time (max concurrent $max)"; fi

# Failed-check naming in the frontend step.
mk_frontend_repo() { # mk_frontend_repo <dir> <precheck.sh source>
  local r="$1"
  mkdir -p "$r/scripts" "$r/.github/scripts" "$r/apps/desktop-tauri/src" "$r/apps/desktop-tauri/node_modules"
  cp "$2" "$r/scripts/precheck.sh"
  cp "$repo_root/.github/scripts/frontend-check-scope.mjs" "$r/.github/scripts/"
  printf 'export const a = 1;\n' > "$r/apps/desktop-tauri/src/app.ts"
  printf 'placeholder\n' > "$r/apps/desktop-tauri/node_modules/.keep"
  git -C "$r" init -q
  git -C "$r" add -A
  git -C "$r" -c user.name=test -c user.email=test@example.invalid commit -qm base
}
run_frontend() { # run_frontend <dir> <bad words> <cargo fail 0|1>
  capture "$1.out" env PATH="$bin:$PATH" BAD="$2" CARGO_FAIL="$3" PRECHECK_BASE=HEAD bash -c 'cd "$1" && bash scripts/precheck.sh' _ "$1"
}
tail_after_frontend() { sed -n '/^frontend[[:space:]]/,$p' "$1" | tail -n +2; }
all_words="lint check-locale check:anti-slop test:anti-slop tsc vitest"

for w in $all_words; do
  n=$((n + 1)); r="$test_root/fe-$n"
  mk_frontend_repo "$r" "$repo_root/scripts/precheck.sh"
  printf 'export const x = 1;\n' > "$r/apps/desktop-tauri/src/x.tsx"
  run_frontend "$r" "$w" 0
  tail="$(tail_after_frontend "$r.out")"
  good=1
  [[ "$RC" -eq 1 ]] || good=0
  grep -Eq '^frontend[[:space:]]+FAIL' "$r.out" || good=0
  grep -Fq -- "$w" <<< "$tail" || good=0
  for other in $all_words; do
    [[ "$other" == "$w" ]] && continue
    if grep -Fq -- "$other" <<< "$tail"; then good=0; fi
  done
  if [[ "$good" == 1 ]]; then record ok "frontend FAIL names only $w"; else record FAIL "frontend FAIL does not name only $w (rc $RC)"; fi
done

n=$((n + 1)); r="$test_root/fe-$n"
mk_frontend_repo "$r" "$repo_root/scripts/precheck.sh"; printf 'export const x = 1;\n' > "$r/apps/desktop-tauri/src/x.tsx"
run_frontend "$r" "" 1
if [[ "$RC" -eq 1 ]] && grep -Fq 'cargo fmt --all' "$r.out"; then record ok "failing cargo names 'cargo fmt --all'"; else record FAIL "failing cargo names 'cargo fmt --all' (rc $RC)"; fi

n=$((n + 1)); r="$test_root/fe-$n"
mk_frontend_repo "$r" "$repo_root/scripts/precheck.sh"; printf 'export const x = 1;\n' > "$r/apps/desktop-tauri/src/x.tsx"
find "$r/apps/desktop-tauri/node_modules" -depth -delete
run_frontend "$r" "$all_words" 0
if [[ "$RC" -eq 1 ]] && grep -Fq 'pnpm install' "$r.out"; then record ok "missing node_modules with pnpm failing says 'pnpm install'"; else record FAIL "missing node_modules with pnpm failing says 'pnpm install' (rc $RC)"; fi

n=$((n + 1)); r="$test_root/fe-$n"
mk_frontend_repo "$r" "$repo_root/scripts/precheck.sh"; printf 'export const x = 1;\n' > "$r/apps/desktop-tauri/src/x.tsx"
run_frontend "$r" "" 0
if [[ "$RC" -eq 0 ]] && ! grep -qi 'failed' "$r.out"; then record ok "nothing failing exits 0 with no 'failed' line"; else record FAIL "nothing failing exits 0 with no 'failed' line (rc $RC)"; fi

n=$((n + 1)); r="$test_root/fe-$n"
mk_frontend_repo "$r" "$repo_root/scripts/precheck.sh"; printf 'export const x = 1;\n' > "$r/apps/desktop-tauri/src/x.tsx"
run_frontend "$r" "lint tsc" 0
tail="$(tail_after_frontend "$r.out")"
if [[ "$RC" -eq 1 ]] && grep -Fq lint <<< "$tail" && grep -Fq tsc <<< "$tail"; then record ok "two failing parts are both named"; else record FAIL "two failing parts are both named (rc $RC)"; fi

# Unchanged behaviour: --list and step/status columns match the base script.
compare_set() { # compare_set <label> <relative file> <content>
  local label="$1" file="$2" content="$3" rn ro rc_new rc_old rc_run_new rc_run_old rows_new rows_old
  rn="$test_root/same-new-$label"; ro="$test_root/same-old-$label"
  mk_frontend_repo "$rn" "$repo_root/scripts/precheck.sh"
  mk_frontend_repo "$ro" "$old_root/scripts/precheck.sh"
  for r in "$rn" "$ro"; do
    mkdir -p "$(dirname "$r/$file")"
    printf '%s\n' "$content" > "$r/$file"
  done
  capture "$rn.list" bash -c 'cd "$1" && bash scripts/precheck.sh --list' _ "$rn"; rc_new=$RC
  capture "$ro.list" bash -c 'cd "$1" && bash scripts/precheck.sh --list' _ "$ro"; rc_old=$RC
  capture "$rn.run" env PATH="$bin:$PATH" BAD="" CARGO_FAIL=0 PRECHECK_BASE=HEAD bash -c 'cd "$1" && bash scripts/precheck.sh' _ "$rn"; rc_run_new=$RC
  capture "$ro.run" env PATH="$bin:$PATH" BAD="" CARGO_FAIL=0 PRECHECK_BASE=HEAD bash -c 'cd "$1" && bash scripts/precheck.sh' _ "$ro"; rc_run_old=$RC
  rows_new="$(awk '$2 ~ /^(PASS|FAIL|SKIP)/ {print $1, $2}' "$rn.run")"
  rows_old="$(awk '$2 ~ /^(PASS|FAIL|SKIP)/ {print $1, $2}' "$ro.run")"
  if cmp -s "$rn.list" "$ro.list" && [[ "$rc_new" == "$rc_old" ]] && [[ "$rc_run_new" == "$rc_run_old" ]] && [[ "$rows_new" == "$rows_old" ]] && [[ -n "$rows_new" ]]; then
    record ok "--list and step/status unchanged: $label"
  else
    record FAIL "--list and step/status changed: $label"
  fi
}
compare_set docs docs/note.md "# note"
compare_set tsx apps/desktop-tauri/src/x.tsx "export const x = 1;"
compare_set lock Cargo.lock "version = 4"

if [[ "$fails" -gt 0 ]]; then
  echo "precheck-steps tests: $fails check(s) failed. precheck.sh is missing the step changes these checks describe." >&2
  exit 1
fi
echo "precheck-steps tests: all passed"
