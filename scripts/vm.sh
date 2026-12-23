#!/usr/bin/env bash
# Use a Parallels Windows VM as Win-CodexBar's native Windows lane from a Mac host.
# Edit and commit on the Mac; build, test and prove inside the VM.
#
# Usage: scripts/vm.sh <command> [args]
#   doctor [--json]      Check the host, the VM and the guest toolchain; prints a fix per issue
#   up                   Start or resume the VM and wait until it answers
#   setup                Lock C:\dev's rights and install the pinned build tools (rerun-safe)
#   setup-cua            Install cua-driver for the signed-in guest user
#   sync [ref]           Check out a pushed branch or commit in C:\dev\Win-CodexBar
#                        (default: the current branch, which must be pushed to origin)
#   check [slice]        Run scripts/local-check.ps1 -Slice <slice> (default: ci)
#   build                pnpm install + tauri:build:debug (fresh desktop exe for CUA proof)
#   run '<powershell>'   Run a short PowerShell command in the guest repo as the signed-in user
#   push-file <src> <guest-path>   Copy a host file into the guest as the signed-in user
#
# Builds, checks and run refuse while the FC Online game window is open, and run at
# BelowNormal priority. Set WCB_VM_IGNORE_GAME=1 to skip the game check.
# Environment: WCB_VM (VM name, default "Windows 11"), WCB_VM_REPO_URL (clone URL).
set -euo pipefail

VM="${WCB_VM:-Windows 11}"
REPO_URL="${WCB_VM_REPO_URL:-https://github.com/nesszer/Win-CodexBar.git}"
GUEST_REPO='C:\dev\Win-CodexBar'
REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
# prlctl exec hangs without an error once its command line reaches ~4k characters
# (measured on Parallels 26.5: 3000 ok, 4000 hangs). Longer scripts go through a file.
MAX_ENCODED=3200
PUSH_CHUNK=3000

die() { echo "vm.sh: $*" >&2; exit 1; }

need_prlctl() {
    command -v prlctl >/dev/null 2>&1 || die "prlctl not found; install Parallels Desktop (Pro or Business edition for prlctl)"
}

vm_status() {
    # "VM Windows 11 exist running" -> running
    prlctl status "$VM" 2>/dev/null | awk '{print $NF}'
}

ps_encode() { iconv -f UTF-8 -t UTF-16LE | base64 | tr -d '\n'; }

# Refreshes PATH and the toolchain variables from the registry: the Parallels Tools service
# starts commands with the environment it had at boot, before setup changed it.
GUEST_PREAMBLE='$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"
trap { [Console]::Error.WriteLine(($_ | Out-String).Trim()); exit 1 }
# Windows PowerShell 5.1 sends Write-Host to a redirected stdout as CLIXML; print plain text.
function global:Write-Host { param([Parameter(Position = 0, ValueFromRemainingArguments = $true)]$Object, [switch]$NoNewline, $Separator = " ", $ForegroundColor, $BackgroundColor)
    $text = (@($Object) | ForEach-Object { "$_" }) -join $Separator
    if ($NoNewline) { [Console]::Out.Write($text) } else { [Console]::Out.WriteLine($text) } }
$machine = [Environment]::GetEnvironmentVariables("Machine")
foreach ($k in "RUSTUP_HOME","CARGO_HOME","COREPACK_HOME","COREPACK_ENABLE_DOWNLOAD_PROMPT","WCB_CARGO_TARGET_ROOT") { if ($machine[$k]) { Set-Item "Env:$k" $machine[$k] } }
$env:Path = [Environment]::GetEnvironmentVariable("Path","Machine") + ";" + [Environment]::GetEnvironmentVariable("Path","User")
'

# guest_ps <user|system> <script>: short scripts go inline; longer ones are pushed as a file.
guest_ps() {
    local who="$1" script="$2" enc user_flag=() tmp guest_file rc=0
    [ "$who" = user ] && user_flag=(--current-user)
    enc="$(printf '%s\n%s' "$GUEST_PREAMBLE" "$script" | ps_encode)"
    if [ "${#enc}" -le "$MAX_ENCODED" ]; then
        prlctl exec "$VM" ${user_flag[@]+"${user_flag[@]}"} powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand "$enc"
        return
    fi
    tmp="$(mktemp)"
    # UTF-8 BOM so Windows PowerShell 5.1 reads the file as UTF-8.
    { printf '\xef\xbb\xbf'; printf '%s\n%s\n' "$GUEST_PREAMBLE" "$script"; } > "$tmp"
    if [ "$who" = system ]; then
        sys_run "$tmp" || rc=$?
        rm -f "$tmp"
        return "$rc"
    fi
    guest_file="C:\\dev\\tmp\\cmd-$$-$RANDOM.ps1"
    push_as user "$tmp" "$guest_file" >/dev/null
    rm -f "$tmp"
    prlctl exec "$VM" ${user_flag[@]+"${user_flag[@]}"} powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "$guest_file" || rc=$?
    prlctl exec "$VM" cmd /c "del /q $guest_file" >/dev/null 2>&1 || true
    return "$rc"
}

cmd_up() {
    need_prlctl
    local state
    state="$(vm_status)"
    [ -n "$state" ] || die "no VM named \"$VM\" (set WCB_VM)"
    case "$state" in
        running) ;;
        suspended|paused) prlctl resume "$VM" >/dev/null ;;
        stopped) prlctl start "$VM" >/dev/null ;;
        *) die "VM \"$VM\" is $state; wait for it to settle and rerun" ;;
    esac
    local i
    for i in $(seq 1 36); do
        # A resume can land in "stopped" when the saved state is discarded; start it then.
        if [ "$(vm_status)" = stopped ]; then prlctl start "$VM" >/dev/null; fi
        if prlctl exec "$VM" cmd /c "echo ready" 2>/dev/null | grep -q ready; then
            return 0
        fi
        sleep 5
    done
    die "VM \"$VM\" did not answer within 3 minutes"
}

# The FC Online window class is FIFAKC. FindWindow needs a real null title: PowerShell turns
# $null into "" for a .NET string parameter, which matches nothing, so pass [NullString]::Value.
game_state() {
    guest_ps_bare user 'Add-Type -Namespace WcbVm -Name User32 -MemberDefinition "[DllImport(""user32.dll"", CharSet = CharSet.Unicode)] public static extern System.IntPtr FindWindow(string c, string t);"
if ([WcbVm.User32]::FindWindow("FIFAKC", [NullString]::Value) -ne [IntPtr]::Zero) { "open" } else { "closed" }' 2>/dev/null \
        | tr -d '\r' | grep -xE 'open|closed' | head -1
}

# Fails closed: a check that can't answer counts as the game being open.
guard_game() {
    [ "${WCB_VM_IGNORE_GAME:-0}" = 1 ] && return 0
    case "$(game_state)" in
        closed) return 0 ;;
        open) die "FC Online is open in the VM; builds would steal its CPU. Close the game or set WCB_VM_IGNORE_GAME=1" ;;
        *) die "could not check for the FC Online window in the VM; set WCB_VM_IGNORE_GAME=1 to skip the check" ;;
    esac
}

# ps_quote <value>: a PowerShell single-quoted literal ('' inside).
ps_quote() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/''/g")"; }

# guest_repo_ps <script>: runs in the guest repo as the signed-in user at BelowNormal priority.
guest_repo_ps() {
    guard_game
    guest_ps user "(Get-Process -Id \$PID).PriorityClass = 'BelowNormal'
if (-not (Test-Path '$GUEST_REPO\\.git')) { throw 'No guest checkout; run: scripts/vm.sh sync' }
Set-Location '$GUEST_REPO'
# One shared Cargo target for check, build and run (C:\\dev\\cargo-target via WCB_CARGO_TARGET_ROOT).
# Pass -RepoRoot: its default comes from the caller's \$PSScriptRoot, which is C:\\dev\\tmp for spilled scripts.
. .\\scripts\\worktree-env.ps1 -RepoRoot (Get-Location).Path | Out-Null
# Native tools report through exit codes; under "Stop", PowerShell 5.1 turns their stderr
# (cargo warnings with 2>&1) into a terminating error.
\$ErrorActionPreference = 'Continue'
\$global:LASTEXITCODE = 0
$1
exit \$LASTEXITCODE"
}

# guest_ps_bare <user|system> <script>: no preamble, never spills to a file. sys_run, push_as and
# the game guard use it, so a push can't recurse into another push.
guest_ps_bare() {
    local enc user_flag=()
    [ "$1" = user ] && user_flag=(--current-user)
    enc="$(printf '$ErrorActionPreference = "Stop"\n$ProgressPreference = "SilentlyContinue"\n%s' "$2" | ps_encode)"
    [ "${#enc}" -le "$MAX_ENCODED" ] || die "internal: bare guest command too long (${#enc})"
    prlctl exec "$VM" ${user_flag[@]+"${user_flag[@]}"} powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -EncodedCommand "$enc"
}

# sys_run <host .ps1> [args]: runs a host script as SYSTEM. It travels as base64 chunks in an
# HKLM registry key, which only SYSTEM and Administrators can write, and must match the host
# copy's SHA-256 before it runs, so no guest file stands in for a script SYSTEM runs. (Installers
# the System phase downloads stay in the locked C:\\dev\\sys, signature- or hash-checked.)
sys_run() {
    local src="$1" args="${2:-}" key b64 chunk sha i=0
    [ -f "$src" ] || die "no such file: $src"
    key="HKLM\\SOFTWARE\\WinCodexBarVM\\run-$$-$RANDOM"
    sha="$(shasum -a 256 "$src" | awk '{print $1}')"
    # Keys from a run that died before it read them are cleared first.
    prlctl exec "$VM" reg delete 'HKLM\SOFTWARE\WinCodexBarVM' /f >/dev/null 2>&1 || true
    b64="$(base64 < "$src" | tr -d '\n')"
    while [ -n "$b64" ]; do
        chunk="${b64:0:$PUSH_CHUNK}"
        b64="${b64:$PUSH_CHUNK}"
        prlctl exec "$VM" reg add "$key" /v "$(printf 'c%04d' "$i")" /t REG_SZ /d "$chunk" /f >/dev/null ||
            die "could not stage $src in the guest registry"
        i=$((i + 1))
    done
    guest_ps_bare system "trap { [Console]::Error.WriteLine((\$_ | Out-String).Trim()); exit 1 }
\$k = 'Registry::$key'
\$p = Get-ItemProperty -LiteralPath \$k
\$b = -join (\$p.PSObject.Properties | Where-Object Name -like 'c*' | Sort-Object Name | ForEach-Object Value)
Remove-Item -LiteralPath \$k -Recurse
\$x = [Convert]::FromBase64String(\$b)
\$h = -join ([Security.Cryptography.SHA256]::Create().ComputeHash(\$x) | ForEach-Object { \$_.ToString('x2') })
if (\$h -ne '$sha') { throw 'script hash mismatch; not running it' }
\$s = [Text.Encoding]::UTF8.GetString(\$x).TrimStart([char]0xFEFF)
& ([ScriptBlock]::Create(\$s)) $args"
}

# push_as user <src> <dst>: copies a host file into the guest as the signed-in user, staged in
# C:\\dev\\tmp; the result must match the host copy's SHA-256.
push_as() {
    local who="$1" src="$2" dst="$3" b64 tmp first=1 chunk sha
    [ "$who" = user ] || die "internal: SYSTEM scripts go through sys_run"
    [ -f "$src" ] || die "no such file: $src"
    sha="$(shasum -a 256 "$src" | awk '{print $1}')"
    tmp="C:\\dev\\tmp\\push-$$-$RANDOM.b64"
    guest_ps_bare user "New-Item -ItemType Directory -Force -Path 'C:\\dev\\tmp' | Out-Null" >/dev/null ||
        die "C:\\dev\\tmp is missing in the guest; run scripts/vm.sh setup"
    b64="$(base64 < "$src" | tr -d '\n')"
    # An empty source still needs its (empty) staging file.
    [ -n "$b64" ] || prlctl exec "$VM" --current-user cmd /c "type nul>${tmp}" >/dev/null
    while [ -n "$b64" ]; do
        chunk="${b64:0:$PUSH_CHUNK}"
        b64="${b64:$PUSH_CHUNK}"
        if [ "$first" = 1 ]; then
            prlctl exec "$VM" --current-user cmd /c "echo ${chunk}>${tmp}" >/dev/null
            first=0
        else
            prlctl exec "$VM" --current-user cmd /c "echo ${chunk}>>${tmp}" >/dev/null
        fi
    done
    guest_ps_bare user "trap { [Console]::Error.WriteLine((\$_ | Out-String).Trim()); exit 1 }
\$t = '$tmp'
\$d = $(ps_quote "$dst")
\$b64 = [string](Get-Content -Raw -LiteralPath \$t) -replace '\\s', ''
Remove-Item -LiteralPath \$t
New-Item -ItemType Directory -Force -Path (Split-Path -Parent \$d) | Out-Null
[IO.File]::WriteAllBytes(\$d, [Convert]::FromBase64String(\$b64))
if ((Get-FileHash -Algorithm SHA256 -LiteralPath \$d).Hash.ToLowerInvariant() -ne '$sha') { Remove-Item -LiteralPath \$d; throw \"pushed file hash mismatch: \$d\" }
\"pushed \$d (\" + (Get-Item -LiteralPath \$d).Length + ' bytes)'"
}

cmd_push_file() { push_as user "$1" "$2"; }

cmd_setup() {
    cmd_up
    local rust node sha pnpm bun bun_sha
    rust="$(tr -d '[:space:]' < "$REPO_ROOT/scripts/circleci-pinned-rust.txt")"
    node="$(tr -d '[:space:]' < "$REPO_ROOT/scripts/circleci-pinned-node.txt")"
    sha="$(awk '{print $1}' "$REPO_ROOT/scripts/circleci-pinned-node.sha256")"
    pnpm="$(sed -n 's/.*"packageManager": *"pnpm@\([^"]*\)".*/\1/p' "$REPO_ROOT/apps/desktop-tauri/package.json")"
    [ -n "$pnpm" ] || die "could not read the pnpm pin from apps/desktop-tauri/package.json"
    bun="$(tr -d '[:space:]' < "$REPO_ROOT/.bun-version")"
    bun_sha="$(awk -v f="bun-v$bun/bun-windows-x64.zip" '$2 == f {print $1}' "$REPO_ROOT/scripts/circleci-pinned-bun.sha256")"
    [ -n "$bun_sha" ] || die "no checksum for Bun $bun in scripts/circleci-pinned-bun.sha256"
    local args="-RustVersion '$rust' -NodeVersion '$node' -NodeSha256 '$sha' -PnpmVersion '$pnpm' -BunVersion '$bun' -BunSha256 '$bun_sha'"
    local user_copy="C:\\dev\\tmp\\guest-setup-$$-$RANDOM.ps1"
    sys_run "$REPO_ROOT/scripts/vm/guest-lock.ps1"
    sys_run "$REPO_ROOT/scripts/vm/guest-setup.ps1" "-Phase System $args"
    push_as user "$REPO_ROOT/scripts/vm/guest-setup.ps1" "$user_copy" >/dev/null
    guest_ps user "try { & '$user_copy' -Phase User $args } finally { Remove-Item -LiteralPath '$user_copy' }"
}

cmd_setup_cua() {
    cmd_up
    # The installer waits on a prompt when stdin stays open, so it gets empty input and 10 minutes.
    guest_ps user '$exe = Join-Path $env:LOCALAPPDATA "Programs\Cua\cua-driver\bin\cua-driver.exe"
if (-not (Test-Path $exe)) {
    $empty = Join-Path $env:TEMP "wcb-empty-stdin.txt"
    Set-Content -LiteralPath $empty -Value "" -NoNewline
    $p = Start-Process powershell -ArgumentList "-NoProfile","-ExecutionPolicy","Bypass","-Command","irm https://cua.ai/driver/install.ps1 | iex" -RedirectStandardInput $empty -NoNewWindow -PassThru
    if (-not $p.WaitForExit(600000)) { Stop-Process -Id $p.Id -Force; throw "cua-driver installer timed out" }
}
if (-not (Test-Path $exe)) { throw "cua-driver not found at $exe after install" }
& $exe --version'
}

cmd_sync() {
    cmd_up
    local ref="${1:-}" sha fetch_ref
    if [ -z "$ref" ]; then
        ref="$(git -C "$REPO_ROOT" symbolic-ref --short HEAD)" || die "detached HEAD; pass a branch or commit"
        [ -z "$(git -C "$REPO_ROOT" status --porcelain)" ] || echo "vm.sh: warning: uncommitted host changes are not synced" >&2
    fi
    sha="$(git -C "$REPO_ROOT" ls-remote origin "refs/heads/$ref" | awk '{print $1}')"
    if [ -n "$sha" ]; then
        fetch_ref="+refs/heads/$ref:refs/remotes/origin/$ref"
        if [ "$(git -C "$REPO_ROOT" rev-parse -q --verify "$ref^{commit}" 2>/dev/null)" != "$sha" ]; then
            echo "vm.sh: warning: origin/$ref ($sha) differs from your local $ref; syncing origin. Push first to sync local commits." >&2
        fi
    elif [[ "$ref" =~ ^[0-9a-f]{7,40}$ ]]; then
        sha="$(git -C "$REPO_ROOT" rev-parse "$ref")"
        fetch_ref="$sha"
    else
        die "branch $ref is not on origin; push it first (git push -u origin $ref)"
    fi
    guest_ps user "if (-not (Test-Path '$GUEST_REPO\\.git')) { git clone --quiet $(ps_quote "$REPO_URL") '$GUEST_REPO'; if (\$LASTEXITCODE) { throw 'clone failed' } }
Set-Location '$GUEST_REPO'
git fetch --quiet --force origin $(ps_quote "$fetch_ref")
if (\$LASTEXITCODE) { throw 'fetch failed' }
git checkout --quiet --force --detach $(ps_quote "$sha")
if (\$LASTEXITCODE) { throw 'checkout failed' }
'guest at ' + (git log --oneline -1)"
}

cmd_check() {
    cmd_up
    local slice="${1:-ci}"
    [[ "$slice" =~ ^[a-z-]+$ ]] || die "bad slice name: $slice"
    guest_repo_ps "& .\\scripts\\local-check.ps1 -Slice '$slice'"
}

cmd_build() {
    cmd_up
    guest_repo_ps "pnpm --dir apps\\desktop-tauri install --frozen-lockfile
if (\$LASTEXITCODE) { exit \$LASTEXITCODE }
pnpm --dir apps\\desktop-tauri run tauri:build:debug"
}

cmd_run() {
    [ $# -ge 1 ] || die "usage: scripts/vm.sh run '<powershell>'"
    cmd_up
    # Errors that reach the error stream (Write-Error, a failed cmdlet) fail the run like a native
    # exit code. Output is wrapped before the streams merge, so an error record the code catches and
    # writes as output, or native stderr, doesn't.
    guest_repo_ps "\$wcbFailed = \$false
& { & {
$*
} | ForEach-Object { [pscustomobject]@{ WcbOut = \$_ } } } 2>&1 | ForEach-Object {
    if (\$_ -is [Management.Automation.ErrorRecord]) {
        if (\$_.FullyQualifiedErrorId -notlike 'NativeCommandError*') { \$wcbFailed = \$true }
        \$_
    } else { \$_.WcbOut }
}
if (-not \$LASTEXITCODE -and \$wcbFailed) { \$global:LASTEXITCODE = 1 }"
}

# ---- doctor ---------------------------------------------------------------
DOCTOR_ROWS=()
doctor_row() { DOCTOR_ROWS+=("$1"$'\t'"$2"$'\t'"$3"$'\t'"$4"); }  # status name detail fix
json_str() { local s="${1//\\/\\\\}"; s="${s//\"/\\\"}"; printf '"%s"' "$s"; }

cmd_doctor() {
    local json=0
    [ "${1:-}" = --json ] && json=1
    local free_gib state
    if command -v prlctl >/dev/null 2>&1; then
        doctor_row ok prlctl "$(prlctl --version 2>/dev/null)" ""
        state="$(vm_status)"
        if [ -z "$state" ]; then
            doctor_row fail vm "no VM named \"$VM\"" "set WCB_VM to the VM name from: prlctl list -a"
        elif [ "$state" = running ]; then
            doctor_row ok vm "$VM is running" ""
        else
            doctor_row warn vm "$VM is $state" "scripts/vm.sh up"
        fi
    else
        doctor_row fail prlctl "not found" "install Parallels Desktop Pro or Business"
        state=""
    fi
    free_gib="$(df -g "$HOME" | awk 'NR==2 {print $4}')"
    if [ "${free_gib:-0}" -lt 35 ]; then
        doctor_row fail host-disk "${free_gib} GiB free" "free space: the VM disk grows with guest build output (C:\\dev\\cargo-target)"
    elif [ "$free_gib" -lt 60 ]; then
        doctor_row warn host-disk "${free_gib} GiB free" "keep above 60 GiB; prune C:\\dev\\cargo-target in the guest"
    else
        doctor_row ok host-disk "${free_gib} GiB free" ""
    fi
    if [ "$state" = running ]; then
        local want_rust want_node want_bun out line
        want_rust="$(tr -d '[:space:]' < "$REPO_ROOT/scripts/circleci-pinned-rust.txt")"
        want_node="$(tr -d '[:space:]' < "$REPO_ROOT/scripts/circleci-pinned-node.txt")"
        want_bun="$(tr -d '[:space:]' < "$REPO_ROOT/.bun-version")"
        out="$(guest_ps user '$ErrorActionPreference = "Continue"
function V($cmd, $arg) { try { ((& $cmd $arg 2>$null) | Select-Object -First 1) } catch { "" } }
"git=" + (V git --version)
"rustc=" + (V rustc --version)
"node=" + (V node --version)
"pnpm=" + (V pnpm --version)
"bun=" + (V bun --version)
$vsw = "C:\Program Files (x86)\Microsoft Visual Studio\Installer\vswhere.exe"
"msvc=" + $(if (Test-Path $vsw) { & $vsw -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationVersion } else { "" })
"webview2=" + (Get-ItemProperty "HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}" -ErrorAction SilentlyContinue).pv
"cua=" + $(if (Test-Path (Join-Path $env:LOCALAPPDATA "Programs\Cua\cua-driver\bin\cua-driver.exe")) { "yes" } else { "" })
"repo=" + $(if (Test-Path "C:\dev\Win-CodexBar\.git") { git -C C:\dev\Win-CodexBar log --oneline -1 } else { "" })
"freegib=" + [math]::Floor((Get-PSDrive C).Free / 1GB)' 2>&1 | tr -d '\r')" || true
        get() { printf '%s\n' "$out" | sed -n "s/^$1=//p" | head -1; }
        line="$(get git)"; [ -n "$line" ] && doctor_row ok git "$line" "" || doctor_row fail git "missing" "scripts/vm.sh setup"
        line="$(get msvc)"; [ -n "$line" ] && doctor_row ok msvc "Build Tools $line" "" || doctor_row fail msvc "missing" "scripts/vm.sh setup"
        line="$(get rustc)"
        if [[ "$line" == "rustc $want_rust"* ]]; then doctor_row ok rust "$line" ""
        else doctor_row fail rust "${line:-missing} (want $want_rust)" "scripts/vm.sh setup"; fi
        line="$(get node)"
        if [ "$line" = "v$want_node" ]; then doctor_row ok node "$line" ""
        else doctor_row fail node "${line:-missing} (want v$want_node)" "scripts/vm.sh setup"; fi
        line="$(get pnpm)"; [ -n "$line" ] && doctor_row ok pnpm "$line" "" || doctor_row fail pnpm "missing" "scripts/vm.sh setup"
        line="$(get bun)"
        if [ "$line" = "$want_bun" ]; then doctor_row ok bun "$line" ""
        else doctor_row fail bun "${line:-missing} (want $want_bun)" "scripts/vm.sh setup"; fi
        line="$(get webview2)"; [ -n "$line" ] && doctor_row ok webview2 "$line" "" || doctor_row fail webview2 "missing" "install the WebView2 Evergreen runtime in the guest"
        line="$(get cua)"; [ -n "$line" ] && doctor_row ok cua-driver "installed" "" || doctor_row warn cua-driver "missing" "scripts/vm.sh setup-cua"
        line="$(get repo)"; [ -n "$line" ] && doctor_row ok checkout "$line" "" || doctor_row warn checkout "none" "scripts/vm.sh sync"
        line="$(get freegib)"; doctor_row ok guest-disk "${line:-?} GiB free (virtual)" ""
    fi
    local row status name detail fix worst=0 first=1
    if [ "$json" = 1 ]; then printf '['; fi
    for row in "${DOCTOR_ROWS[@]}"; do
        IFS=$'\t' read -r status name detail fix <<< "$row"
        [ "$status" = fail ] && worst=1
        if [ "$json" = 1 ]; then
            [ "$first" = 1 ] || printf ','
            first=0
            printf '{"status":%s,"check":%s,"detail":%s,"fix":%s}' "$(json_str "$status")" "$(json_str "$name")" "$(json_str "$detail")" "$(json_str "$fix")"
        else
            printf '%-5s %-11s %s%s\n' "$status" "$name" "$detail" "${fix:+  -> $fix}"
        fi
    done
    if [ "$json" = 1 ]; then printf ']\n'; fi
    return "$worst"
}

main() {
    local cmd="${1:-}"
    [ $# -gt 0 ] && shift
    case "$cmd" in
        doctor) cmd_doctor "$@" ;;
        up) cmd_up ;;
        setup) cmd_setup ;;
        setup-cua) cmd_setup_cua ;;
        sync) cmd_sync "$@" ;;
        check) cmd_check "$@" ;;
        build) cmd_build ;;
        run) cmd_run "$@" ;;
        push-file) [ $# -eq 2 ] || die "usage: scripts/vm.sh push-file <src> <guest-path>"; need_prlctl; cmd_push_file "$1" "$2" ;;
        ''|-h|--help|help) sed -n '2,22p' "$0" | sed 's/^# \{0,1\}//' ;;
        *) die "unknown command: $cmd (see scripts/vm.sh --help)" ;;
    esac
}

# Sourcing (for tests) loads the functions without running a command.
if [ "${BASH_SOURCE[0]}" = "$0" ]; then main "$@"; fi
