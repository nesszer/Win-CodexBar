//! Native Windows process queries for the agent-session scan and Stay Awake.
//!
//! These calls replace a PowerShell Get-CimInstance query that flashed a
//! console window on every refresh. Each one is a direct Win32 call and starts
//! no child process. Command lines are never read.

use chrono::{DateTime, Utc};

/// One row of the system process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessEntry {
    pub pid: u32,
    pub ppid: u32,
    pub name: String,
}

/// Lists every process on the machine from a ToolHelp32 snapshot.
#[cfg(windows)]
pub fn snapshot() -> Result<Vec<ProcessEntry>, String> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::{ERROR_NO_MORE_FILES, HANDLE};
    use windows::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };

    // SAFETY: a successful call returns a unique snapshot handle owned below.
    let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }
        .map_err(|error| format!("process snapshot failed: {error}"))?;
    // SAFETY: `snapshot` is a valid, unique handle returned just above; the
    // `OwnedHandle` closes it when dropped.
    let snapshot = unsafe { OwnedHandle::from_raw_handle(snapshot.0) };
    let handle = HANDLE(snapshot.as_raw_handle());

    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(std::mem::size_of::<PROCESSENTRY32W>())
            .map_err(|error| format!("invalid process entry size: {error}"))?,
        ..Default::default()
    };
    let mut processes = Vec::new();
    // SAFETY: the snapshot handle is live and `entry.dwSize` is correct.
    match unsafe { Process32FirstW(handle, &mut entry) } {
        Ok(()) => {}
        Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => return Ok(processes),
        Err(error) => return Err(format!("process enumeration failed: {error}")),
    }
    loop {
        let len = entry
            .szExeFile
            .iter()
            .position(|&unit| unit == 0)
            .unwrap_or(entry.szExeFile.len());
        processes.push(ProcessEntry {
            pid: entry.th32ProcessID,
            ppid: entry.th32ParentProcessID,
            name: String::from_utf16_lossy(&entry.szExeFile[..len]),
        });
        // SAFETY: `entry` is valid for the next snapshot entry.
        match unsafe { Process32NextW(handle, &mut entry) } {
            Ok(()) => {}
            Err(error) if error.code() == ERROR_NO_MORE_FILES.to_hresult() => break,
            Err(error) => return Err(format!("process enumeration failed: {error}")),
        }
    }
    Ok(processes)
}

#[cfg(not(windows))]
pub fn snapshot() -> Result<Vec<ProcessEntry>, String> {
    Err("native process snapshots are only available on Windows".to_string())
}

/// Start time of a live process in UTC. None when the process is gone or cannot be opened.
#[cfg(windows)]
pub fn start_time(pid: u32) -> Option<DateTime<Utc>> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{FILETIME, HANDLE};
    use windows::Win32::System::Threading::GetProcessTimes;

    let process = open_query_handle(pid)?;
    let handle = HANDLE(process.as_raw_handle());
    let mut creation = FILETIME::default();
    let mut exit = FILETIME::default();
    let mut kernel = FILETIME::default();
    let mut user = FILETIME::default();
    // SAFETY: `handle` stays valid while `process` lives, which covers this call; the four out-pointers refer to live local FILETIME values.
    unsafe { GetProcessTimes(handle, &mut creation, &mut exit, &mut kernel, &mut user) }.ok()?;
    filetime_to_utc((u64::from(creation.dwHighDateTime) << 32) | u64::from(creation.dwLowDateTime))
}

#[cfg(not(windows))]
pub fn start_time(_pid: u32) -> Option<DateTime<Utc>> {
    None
}

/// Full Win32 image path of a live process. None when the process cannot be queried.
#[cfg(windows)]
pub fn image_path(pid: u32) -> Option<String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::{ERROR_INSUFFICIENT_BUFFER, HANDLE};
    use windows::Win32::System::Threading::{PROCESS_NAME_WIN32, QueryFullProcessImageNameW};
    use windows::core::PWSTR;

    /// Longest path Windows can return for an image name (extended-length limit).
    const MAX_IMAGE_PATH_UNITS: usize = 32_768;

    let process = open_query_handle(pid)?;
    let handle = HANDLE(process.as_raw_handle());
    let mut buffer = vec![0u16; 1_024];
    loop {
        let mut length = u32::try_from(buffer.len()).ok()?;
        // SAFETY: `handle` is live with query rights; `buffer` holds `length` writable UTF-16 units. On success `length` is set to the units written, excluding the terminator.
        let result = unsafe {
            QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            )
        };
        match result {
            Ok(()) => {
                let written = usize::try_from(length).ok()?;
                return Some(String::from_utf16_lossy(&buffer[..written]));
            }
            Err(error)
                if error.code() == ERROR_INSUFFICIENT_BUFFER.to_hresult()
                    && buffer.len() < MAX_IMAGE_PATH_UNITS =>
            {
                let grown = (buffer.len() * 2).min(MAX_IMAGE_PATH_UNITS);
                buffer.resize(grown, 0);
            }
            Err(_) => return None,
        }
    }
}

#[cfg(not(windows))]
pub fn image_path(_pid: u32) -> Option<String> {
    None
}

/// Opens a process with query-only rights. The returned OwnedHandle closes it on drop.
#[cfg(windows)]
fn open_query_handle(pid: u32) -> Option<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    // SAFETY: OpenProcess takes plain values and has no pointer arguments.
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    // SAFETY: `handle` was just returned by a successful OpenProcess and no other owner holds it, so the OwnedHandle is its only closer.
    Some(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle.0) })
}

/// Converts a FILETIME tick count (100 ns units since 1601-01-01 UTC) to UTC.
#[cfg(windows)]
fn filetime_to_utc(ticks: u64) -> Option<DateTime<Utc>> {
    use chrono::TimeZone;

    /// The same tick count at 1970-01-01 UTC.
    const UNIX_EPOCH_TICKS: u64 = 116_444_736_000_000_000;
    let since_unix = ticks.checked_sub(UNIX_EPOCH_TICKS)?;
    let secs = i64::try_from(since_unix / 10_000_000).ok()?;
    let nanos = u32::try_from((since_unix % 10_000_000) * 100).ok()?;
    Utc.timestamp_opt(secs, nanos).single()
}

/// A renamed copy of PING.EXE named codex.exe, running for about 30 seconds.
/// The child is killed when the value drops.
#[cfg(all(test, windows))]
pub(crate) mod test_support {
    use std::os::windows::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Child, Command, Stdio};

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    pub(crate) struct RenamedPing {
        child: Child,
        pub(crate) path: PathBuf,
        _dir: tempfile::TempDir,
    }

    impl RenamedPing {
        pub(crate) fn spawn() -> Self {
            let system_root = std::env::var_os("SystemRoot")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
            let source = system_root.join("System32").join("PING.EXE");
            let dir = tempfile::tempdir().expect("temp dir");
            let path = dir.path().join("codex.exe");
            std::fs::copy(&source, &path).expect("copy PING.EXE");
            let child = Command::new(&path)
                .args(["-n", "30", "127.0.0.1"])
                .creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .expect("spawn renamed PING.EXE");
            Self {
                child,
                path,
                _dir: dir,
            }
        }

        pub(crate) fn pid(&self) -> u32 {
            self.child.id()
        }
    }

    impl Drop for RenamedPing {
        fn drop(&mut self) {
            self.child.kill().ok();
            self.child.wait().ok();
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::test_support::RenamedPing;
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn filetime_epoch_converts_to_unix_epoch() {
        assert_eq!(
            filetime_to_utc(116_444_736_000_000_000),
            Some(Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap())
        );
        assert_eq!(
            filetime_to_utc(116_444_736_000_000_000 + 10_000_000),
            Some(Utc.with_ymd_and_hms(1970, 1, 1, 0, 0, 1).unwrap())
        );
        assert_eq!(filetime_to_utc(0), None);
    }

    #[test]
    fn snapshot_sees_a_renamed_child_with_its_metadata() {
        let child = RenamedPing::spawn();
        let entries = snapshot().expect("process snapshot");
        let entry = entries
            .iter()
            .find(|entry| entry.pid == child.pid())
            .expect("child is in the snapshot");
        assert_eq!(entry.ppid, std::process::id());
        assert!(
            entry.name.eq_ignore_ascii_case("codex.exe"),
            "{}",
            entry.name
        );

        let image = image_path(child.pid()).expect("image path");
        let expected = child.path.to_string_lossy().to_ascii_lowercase();
        assert!(
            image.to_ascii_lowercase().ends_with(&expected),
            "{image} does not end with {expected}"
        );

        let started = start_time(child.pid()).expect("start time");
        assert!(
            (Utc::now() - started).num_seconds().abs() <= 60,
            "start time {started} is not near now"
        );
    }
}
