//! Retires a per-user Inno Setup install of CodexBar (the Tauri app) when the
//! Velopack build installs, so the two apps don't both run with two tray icons.
//! Settings in %APPDATA%\CodexBar are shared and Inno's uninstaller leaves them,
//! so nothing the user set is lost. Runs inside Velopack's after-install hook,
//! which Setup kills after 30 s, so every wait here is bounded.

use std::path::{Path, PathBuf};

/// The uninstaller named by Inno's UninstallString, if it sits directly in the
/// install folder and is called unins*.exe. Anything else is left alone.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn uninstaller_in(install_location: &str, uninstall_string: &str) -> Option<PathBuf> {
    let exe = PathBuf::from(uninstall_string.trim().trim_matches('"'));
    let dir = install_location.trim().trim_end_matches(['\\', '/']);
    let name = exe.file_name()?.to_str()?.to_ascii_lowercase();
    let parent = exe.parent()?.to_str()?.trim_end_matches(['\\', '/']);
    (!dir.is_empty()
        && parent.eq_ignore_ascii_case(dir)
        && name.starts_with("unins")
        && name.ends_with(".exe"))
    .then_some(exe)
}

/// Whether an exe path lies inside the install folder (case-insensitive, whole
/// path components only).
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn is_under(path: &str, dir: &str) -> bool {
    let dir = dir.trim_end_matches(['\\', '/']);
    if dir.is_empty() || path.len() <= dir.len() || !path.is_char_boundary(dir.len()) {
        return false;
    }
    let (head, rest) = path.split_at(dir.len());
    head.eq_ignore_ascii_case(dir) && rest.starts_with(['\\', '/'])
}

#[cfg(windows)]
pub(crate) fn retire() -> String {
    match win::retire() {
        Ok(msg) => msg,
        Err(e) => format!("inno retire failed: {e}"),
    }
}

#[cfg(windows)]
mod win {
    use super::{Path, is_under, uninstaller_in};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        QueryFullProcessImageNameW, TerminateProcess,
    };
    use windows::core::{HSTRING, PWSTR};

    const KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\WinCodexBar_is1";
    const UNINSTALL_WAIT: Duration = Duration::from_secs(20);

    fn reg_string(value: &str) -> Option<String> {
        let (key, name) = (HSTRING::from(KEY), HSTRING::from(value));
        let mut len = 0u32;
        // SAFETY: a size query with no buffer.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                RRF_RT_REG_SZ,
                None,
                None,
                Some(&mut len),
            )
        }
        .ok()
        .ok()?;
        let mut buf = vec![0u16; (len as usize).div_ceil(2)];
        // SAFETY: buf holds len bytes.
        unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                &key,
                &name,
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut len),
            )
        }
        .ok()
        .ok()?;
        let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..end]))
    }

    /// Ends the Tauri app (and anything else) running from the Inno folder, so
    /// the uninstaller can delete its files instead of scheduling a reboot.
    fn stop_processes_under(dir: &str) -> usize {
        let me = std::process::id();
        let mut stopped = 0;
        // SAFETY: plain Toolhelp walk; every handle opened here is closed here.
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
                return 0;
            };
            let mut entry = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            let mut more = Process32FirstW(snap, &mut entry).is_ok();
            while more {
                let pid = entry.th32ProcessID;
                if pid != me
                    && let Ok(h) = OpenProcess(
                        PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE,
                        false,
                        pid,
                    )
                {
                    let mut buf = [0u16; 1024];
                    let mut n = buf.len() as u32;
                    if QueryFullProcessImageNameW(
                        h,
                        PROCESS_NAME_WIN32,
                        PWSTR(buf.as_mut_ptr()),
                        &mut n,
                    )
                    .is_ok()
                        && is_under(&String::from_utf16_lossy(&buf[..n as usize]), dir)
                        && TerminateProcess(h, 0).is_ok()
                    {
                        stopped += 1;
                    }
                    let _ = CloseHandle(h);
                }
                more = Process32NextW(snap, &mut entry).is_ok();
            }
            let _ = CloseHandle(snap);
        }
        stopped
    }

    pub(super) fn retire() -> Result<String, String> {
        let (Some(dir), Some(uninstall)) =
            (reg_string("InstallLocation"), reg_string("UninstallString"))
        else {
            return Ok("no per-user Inno install".into());
        };
        let exe = uninstaller_in(&dir, &uninstall)
            .ok_or_else(|| format!("unexpected UninstallString {uninstall:?} for {dir:?}"))?;
        if !Path::new(&exe).is_file() {
            return Err(format!("{} is missing", exe.display()));
        }
        let stopped = stop_processes_under(&dir);
        let mut child = std::process::Command::new(&exe)
            .args(["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"])
            .spawn()
            .map_err(|e| format!("start {}: {e}", exe.display()))?;
        let start = Instant::now();
        while start.elapsed() < UNINSTALL_WAIT {
            if let Ok(Some(status)) = child.try_wait() {
                return Ok(format!(
                    "stopped {stopped} process(es); uninstaller exited {status}"
                ));
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Ok(format!(
            "stopped {stopped} process(es); uninstaller still running after 20 s"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = r"C:\Users\a\AppData\Local\Programs\CodexBar";

    #[test]
    fn takes_the_quoted_uninstaller_in_the_install_folder() {
        let got = uninstaller_in(&format!("{DIR}\\"), &format!("\"{DIR}\\unins000.exe\""));
        assert_eq!(got, Some(PathBuf::from(format!("{DIR}\\unins000.exe"))));
    }

    #[test]
    fn refuses_an_uninstaller_elsewhere_or_with_another_name() {
        assert_eq!(uninstaller_in(DIR, r#""C:\Temp\unins000.exe""#), None);
        assert_eq!(uninstaller_in(DIR, &format!("{DIR}\\codexbar.exe")), None);
        assert_eq!(
            uninstaller_in(DIR, &format!("{DIR}\\sub\\unins000.exe")),
            None
        );
        assert_eq!(uninstaller_in("", r"\unins000.exe"), None);
    }

    #[test]
    fn matches_only_whole_folder_prefixes() {
        assert!(is_under(&format!("{DIR}\\codexbar.exe"), DIR));
        assert!(is_under(
            &format!("{}\\CODEXBAR.EXE", DIR.to_uppercase()),
            &format!("{DIR}\\")
        ));
        assert!(!is_under(&format!("{DIR}2\\codexbar.exe"), DIR));
        assert!(!is_under(DIR, DIR));
        assert!(!is_under(r"C:\x.exe", ""));
    }
}
