use super::*;

#[test]
fn script_accepted_matches_markers_case_insensitively_through_ansi() {
    let opts = TtyCommandOptions::new().with_script_retries(
        vec![1.0],
        vec!["Current session".to_string()],
        vec!["/usage".to_string()],
    );
    assert!(script_accepted(
        "\x1b[1mCURRENT\x1b[0m session 12% used",
        &opts
    ));
    assert!(!script_accepted("Try \"fix lint errors\"", &opts));
    assert!(!script_accepted(
        "Current session",
        &TtyCommandOptions::new()
    ));
    assert!(script_echoed("❯ /usa\x1b[0mge", &opts));
    assert!(!script_echoed("❯ Try \"fix lint errors\"", &opts));
    assert!(script_echoed("❯ /usage", &opts));
}

/// The trigger text is printed at startup, inside the initial delay, and
/// nothing is printed afterwards: the key must still be sent.
#[cfg(windows)]
#[test]
fn trigger_printed_inside_initial_delay_is_still_sent() {
    let opts = TtyCommandOptions::new()
        .with_timeout(10.0)
        // Output stops after the echo; this silence window ends the run.
        // 1.5 s is far past the echo's latency and matches the other ConPTY
        // tests on this runner.
        .with_idle_timeout(1.5)
        .with_initial_delay(1.5)
        .with_send_on_substring("Microsoft Windows", "echo LATE_%OS%\nexit\n");
    let result = TtyCommandRunner::new()
        .run("cmd", "", opts)
        .expect("pty command should run");
    assert!(result.text.contains("LATE_Windows_NT"), "{}", result.text);
}

/// Same startup timing for the screen responder: the banner is drawn inside
/// the initial delay and nothing is printed afterwards.
#[cfg(windows)]
#[test]
fn screen_responder_fires_on_output_buffered_during_initial_delay() {
    use crate::tty::responder::ScreenReading;

    fn on_banner(screen: &str) -> ScreenReading {
        if screen.contains("Microsoft Windows") {
            ScreenReading::Answer(vec!["echo LATE_%OS%\r", "exit\r"])
        } else {
            ScreenReading::Absent
        }
    }
    let opts = TtyCommandOptions::new()
        .with_timeout(10.0)
        .with_idle_timeout(3.0)
        .with_initial_delay(1.5)
        .with_screen_responder(ScreenResponder {
            read: on_banner,
            after_dialog: &[],
        });
    let result = TtyCommandRunner::new()
        .run("cmd", "", opts)
        .expect("pty command should run");
    assert!(result.text.contains("LATE_Windows_NT"), "{}", result.text);
}

#[test]
fn substring_triggers_fire_once_on_already_buffered_output() {
    let options = TtyCommandOptions::new().with_send_on_substring("Enter", "go\n");
    let mut triggered = std::collections::HashSet::new();
    let mut sent = Vec::new();
    fire_substring_triggers(&options, "Enter to confirm", &mut triggered, &mut sent);
    fire_substring_triggers(&options, "Enter to confirm", &mut triggered, &mut sent);
    assert_eq!(sent, b"go\r\n");
}

#[test]
fn test_tty_options_builder() {
    let opts = TtyCommandOptions::new()
        .with_timeout(30.0)
        .with_idle_timeout(5.0)
        .with_stop_on_url(true)
        .with_stop_on_substring("error");

    assert_eq!(opts.timeout_secs, 30.0);
    assert_eq!(opts.idle_timeout_secs, Some(5.0));
    assert!(opts.stop_on_url);
    assert!(opts.stop_on_substrings.contains(&"error".to_string()));
}

#[test]
fn test_tty_result_first_url() {
    let result = TtyCommandResult {
        text: "Visit https://example.com for more info".to_string(),
        stopped_early: false,
        detected_urls: vec!["https://example.com".to_string()],
    };

    assert_eq!(result.first_url(), Some("https://example.com"));
}

#[test]
fn test_run_sends_script_through_pty() {
    let runner = TtyCommandRunner::new();
    let opts = TtyCommandOptions::new()
        .with_timeout(15.0)
        .with_idle_timeout(6.0)
        .with_initial_delay(1.0)
        .with_script_line_delay(0.1);

    #[cfg(windows)]
    let result = runner.run("cmd", "echo CODEXBAR_PTY_OK\nexit", opts);
    #[cfg(not(windows))]
    let result = runner.run("sh", "echo CODEXBAR_PTY_OK\nexit", opts);

    let result = result.expect("pty command should run");
    assert!(result.text.contains("CODEXBAR_PTY_OK"), "{}", result.text);
}

/// Absolute path to a System32 tool, so `cmd /c` never resolves it against the working directory.
#[cfg(windows)]
fn system_tool(file: &str) -> String {
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    format!(r"{system}\System32\{file}")
}

/// A retry is input like the first attempt: a child that stays silent
/// (here `ping` with its output discarded, which never reads or echoes
/// the typed text) must not hit the idle timeout before the last retry.
#[cfg(windows)]
#[test]
fn script_retry_restarts_the_idle_window() {
    let runner = TtyCommandRunner::new();
    let opts = TtyCommandOptions::new()
        .with_timeout(8.0)
        .with_idle_timeout(1.5)
        .with_initial_delay(0.3)
        .with_extra_args(vec![
            "/d".to_string(),
            "/c".to_string(),
            format!("{} -n 10 127.0.0.1 >nul", system_tool("PING.EXE")),
        ])
        .with_script_retries(
            vec![0.8, 1.4],
            vec!["marker that never appears".to_string()],
            Vec::new(),
        );

    let started = Instant::now();
    let result = runner.run("cmd", "x", opts);
    let elapsed = started.elapsed();

    let result = result.expect("silent pty command should still finish");
    assert!(result.stopped_early, "the idle timeout should end the run");
    // Without the restart the window closes 1.5 s after the first
    // attempt (about 1.8 s); with it, no earlier than 1.4 s + 1.5 s.
    assert!(
        elapsed >= Duration::from_secs_f64(2.8),
        "idle timeout fired {elapsed:?} after launch, inside the last retry's idle window"
    );
}

/// Ending the session ends every process the PTY child started (as with a
/// `claude.cmd` launcher and its `node` child), not only the child. The
/// grandchild runs on its own hidden console, so closing the pseudoconsole
/// does not end it; only the session's job does. It holds an exclusive
/// handle on a file, so its exit is observed through that handle instead
/// of a PID that could be reused.
#[cfg(windows)]
#[test]
fn session_end_terminates_processes_started_by_the_child() {
    use base64::Engine as _;
    use std::os::windows::fs::OpenOptionsExt as _;

    fn encoded(command: &str) -> String {
        let utf16: Vec<u8> = command
            .encode_utf16()
            .flat_map(|unit| unit.to_le_bytes())
            .collect();
        base64::engine::general_purpose::STANDARD.encode(utf16)
    }
    fn quoted(path: &std::path::Path) -> String {
        format!("'{}'", path.display().to_string().replace('\'', "''"))
    }

    let dir = tempfile::tempdir().expect("temp dir");
    let held = dir.path().join("held-by-grandchild.lock");
    let ready = dir.path().join("grandchild-ready");
    let grandchild = format!(
        "$f = [IO.File]::Open({held}, 'OpenOrCreate', 'ReadWrite', 'None'); \
             [IO.File]::WriteAllText({ready}, 'ready'); Start-Sleep -Seconds 30",
        held = quoted(&held),
        ready = quoted(&ready),
    );
    let child = format!(
        "$psi = New-Object System.Diagnostics.ProcessStartInfo -ArgumentList \
             'powershell.exe', '-NoLogo -NoProfile -NonInteractive -EncodedCommand {command}'; \
             $psi.UseShellExecute = $false; $psi.CreateNoWindow = $true; \
             [void][System.Diagnostics.Process]::Start($psi); \
             while (-not (Test-Path -LiteralPath {ready})) {{ Start-Sleep -Milliseconds 50 }}; \
             Write-Output 'grandchild-holds-lock'; Start-Sleep -Seconds 30",
        command = encoded(&grandchild),
        ready = quoted(&ready),
    );
    let opts = TtyCommandOptions::new()
        .with_timeout(30.0)
        .with_initial_delay(0.2)
        .with_stop_on_substring("grandchild-holds-lock")
        .with_extra_args(
            [
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encoded(&child),
            ]
            .map(String::from)
            .to_vec(),
        );

    let result = TtyCommandRunner::new()
        .run("powershell", "", opts)
        .expect("pty command should run");
    assert!(
        result.text.contains("grandchild-holds-lock"),
        "grandchild never started: {}",
        result.text
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let exclusive = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .share_mode(0)
            .open(&held);
        if exclusive.is_ok() {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the grandchild still holds its file after the session ended"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn test_enriched_path() {
    let path = TtyCommandRunner::enriched_path();
    assert!(!path.is_empty());
    // Enrichment keeps every absolute entry already on PATH and nothing relative or empty.
    let enriched: Vec<PathBuf> = std::env::split_paths(&path).collect();
    assert!(
        enriched
            .iter()
            .all(|entry| !entry.as_os_str().is_empty() && entry.is_absolute()),
        "enriched PATH has a relative or empty entry: {}",
        path.to_string_lossy()
    );
    if let Some(current) = std::env::var_os("PATH") {
        for entry in crate::host::helper_lookup::absolute_path_entries(&current) {
            assert!(
                enriched.contains(&entry),
                "enriched PATH dropped {}",
                entry.display()
            );
        }
    }
}

#[test]
fn path_override_replaces_the_string_path() {
    use std::ffi::{OsStr, OsString};
    let mut env = std::collections::HashMap::new();
    env.insert("PATH".to_string(), r"C:\unicode".to_string());
    let custom = OsString::from(r"D:\tools");
    assert_eq!(
        super::resolved_child_path(&env, Some(&custom)).as_deref(),
        Some(custom.as_os_str())
    );
    assert_eq!(
        super::resolved_child_path(&env, None).as_deref(),
        Some(OsStr::new(r"C:\unicode"))
    );
}

/// The override is the value the child receives, not a lossy stand-in.
#[cfg(windows)]
#[test]
fn non_unicode_path_override_is_kept() {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;
    let raw = OsString::from_wide(&[u16::from(b'C'), u16::from(b':'), u16::from(b'\\'), 0xD800]);
    let mut env = std::collections::HashMap::new();
    env.insert("Path".to_string(), r"C:\dropped".to_string());
    assert_eq!(
        super::resolved_child_path(&env, Some(&raw)).as_deref(),
        Some(raw.as_os_str())
    );
    assert!(super::is_path_env_key("Path"));
}

#[cfg(not(windows))]
#[test]
fn non_unicode_path_override_is_kept() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;
    let raw = OsString::from_vec(vec![b'/', b't', b'm', b'p', b'/', 0xff]);
    let mut env = std::collections::HashMap::new();
    env.insert("PATH".to_string(), "/dropped".to_string());
    assert_eq!(
        super::resolved_child_path(&env, Some(&raw)).as_deref(),
        Some(raw.as_os_str())
    );
    assert!(super::is_path_env_key("PATH"));
    assert!(!super::is_path_env_key("Path"));
}

#[test]
fn which_does_not_fall_back_when_a_tool_locator_rejects() {
    let generic_hit = std::env::temp_dir().join("codexbar-generic-hit.exe");
    for tool in ["codex", "claude"] {
        let found = super::which_with(tool, || None, || None, |_| Some(generic_hit.clone()));
        assert_eq!(found, None, "{tool} fell back to the generic lookup");
    }
    assert_eq!(
        super::which_with("other", || None, || None, |_| Some(generic_hit.clone())),
        Some(generic_hit.clone())
    );
}

/// A graceful `/exit` gives the child time to finish saving after it prints
/// its goodbye; output drained during the wait is not captured.
#[cfg(unix)]
#[test]
fn reset_returns_while_the_child_saves_after_exit() {
    let dir = tempfile::tempdir().expect("temp dir");
    let marker = dir.path().join("saved");
    let script_path = dir.path().join("save-after-exit.sh");
    let script = format!(
        "#!/bin/sh\n\
         echo ready\n\
         while IFS= read -r line; do\n\
           case \"$line\" in *\"/exit\"*) break;; esac\n\
         done\n\
         echo bye\n\
         dd if=/dev/zero bs=131072 count=1 2>/dev/null | tr '\\0' 'x'\n\
         sleep 1\n\
         echo saved > '{}'\n\
         exit 0\n",
        marker.display()
    );
    std::fs::write(&script_path, script).expect("write script");

    let opts = TtyCommandOptions::new()
        .with_timeout(15.0)
        .with_idle_timeout(0.5)
        .with_extra_args(vec![script_path.display().to_string()])
        .with_graceful_exit("/exit", Duration::from_secs(3));
    let result = TtyCommandRunner::new()
        .run("sh", "", opts)
        .expect("pty command should run");

    assert!(marker.exists(), "child did not finish saving after /exit");
    assert!(
        !result.text.contains("bye"),
        "output drained during the graceful wait leaked into the result: {}",
        result.text
    );
}

/// A child that ignores `/exit` is killed once the graceful wait expires.
#[cfg(unix)]
#[test]
fn a_child_that_ignores_exit_is_killed_after_the_wait() {
    let dir = tempfile::tempdir().expect("temp dir");
    let pid_file = dir.path().join("pid");
    let script_path = dir.path().join("ignore-exit.sh");
    let script = format!(
        "#!/bin/sh\n\
         echo $$ > '{}'\n\
         echo ready\n\
         sleep 3\n\
         echo late\n",
        pid_file.display()
    );
    std::fs::write(&script_path, script).expect("write script");

    let opts = TtyCommandOptions::new()
        .with_timeout(15.0)
        .with_idle_timeout(0.5)
        .with_extra_args(vec![script_path.display().to_string()])
        .with_graceful_exit("/exit", Duration::from_millis(300));
    let started = Instant::now();
    let result = TtyCommandRunner::new()
        .run("sh", "", opts)
        .expect("pty command should run");
    let elapsed = started.elapsed();

    assert!(result.text.contains("ready"), "{}", result.text);
    assert!(
        elapsed < Duration::from_secs(3),
        "run waited {elapsed:?} for a child that ignores /exit"
    );
    let pid = std::fs::read_to_string(&pid_file).expect("child wrote its pid");
    let pid: u32 = pid.trim().parse().expect("numeric pid");
    let alive = std::process::Command::new("sh")
        .args(["-c", &format!("kill -0 {pid} 2>/dev/null")])
        .status()
        .expect("sh runs")
        .success();
    assert!(!alive, "the child {pid} outlived the graceful wait");
}

/// Without a configured graceful exit the child never receives `/exit`.
#[cfg(unix)]
#[test]
fn without_graceful_exit_the_child_gets_no_exit_command() {
    let dir = tempfile::tempdir().expect("temp dir");
    let marker = dir.path().join("got-exit");
    let script_path = dir.path().join("watch-exit.sh");
    let script = format!(
        "#!/bin/sh\n\
         echo ready\n\
         while IFS= read -r line; do\n\
           case \"$line\" in *\"/exit\"*) echo got > '{}'; break;; esac\n\
         done\n",
        marker.display()
    );
    std::fs::write(&script_path, script).expect("write script");

    let opts = TtyCommandOptions::new()
        .with_timeout(5.0)
        .with_idle_timeout(0.5)
        .with_extra_args(vec![script_path.display().to_string()]);
    let _result = TtyCommandRunner::new()
        .run("sh", "", opts)
        .expect("pty command should run");

    assert!(
        !marker.exists(),
        "the child received /exit without a configured graceful exit"
    );
}
