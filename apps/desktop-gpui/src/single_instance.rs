//! Single instance for the GPUI app. A second launch does not start a second
//! app: a named mutex marks the first process, and the second one sets a named
//! event (when its args ask for the flyout, as the Tauri shell does) and exits.
//! The first process listens on that event and runs its reopen callback.

use gpui::App;
#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::sync::OnceLock;

#[cfg(windows)]
use futures::StreamExt;
#[cfg(windows)]
use futures::channel::mpsc;
#[cfg(windows)]
use windows::Win32::Foundation::{ERROR_ALREADY_EXISTS, GetLastError, HANDLE, WAIT_OBJECT_0};
#[cfg(windows)]
use windows::Win32::System::Threading::{
    CreateEventW, CreateMutexW, INFINITE, SetEvent, WaitForSingleObject,
};
#[cfg(windows)]
use windows::core::w;

/// Whether this process is the first app or a second launch.
pub enum Launch {
    Primary,
    Secondary,
}

/// The mutex and reopen event handles as raw values, kept for the whole process.
#[cfg(windows)]
static MUTEX: OnceLock<isize> = OnceLock::new();
#[cfg(windows)]
static REOPEN_EVENT: OnceLock<isize> = OnceLock::new();

/// Marks this process as the running app, or reports that one already runs.
#[cfg(windows)]
pub fn claim() -> Launch {
    // SAFETY: the name is a static wide string and the security attributes are None.
    let mutex = match unsafe {
        CreateMutexW(None, false, w!("Local\\CodexBarDesktopGpuiSingleInstance"))
    } {
        Ok(mutex) => mutex,
        Err(error) => {
            eprintln!("single instance: can't create the mutex: {error}");
            return Launch::Primary;
        }
    };
    // SAFETY: GetLastError reads the error code left by CreateMutexW on this thread.
    let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    let _ = MUTEX.set(mutex.0 as isize);
    // SAFETY: the name is a static wide string; with the event already made by the
    // running app, CreateEventW opens that same auto-reset event.
    match unsafe { CreateEventW(None, false, false, w!("Local\\CodexBarDesktopGpuiReopen")) } {
        Ok(event) => {
            let _ = REOPEN_EVENT.set(event.0 as isize);
        }
        Err(error) => eprintln!("single instance: can't create the reopen event: {error}"),
    }
    if already_exists {
        Launch::Secondary
    } else {
        Launch::Primary
    }
}

#[cfg(not(windows))]
pub fn claim() -> Launch {
    Launch::Primary
}

/// Asks the running app to reopen its flyout.
#[cfg(windows)]
pub fn signal_reopen() {
    let Some(&event) = REOPEN_EVENT.get() else {
        return;
    };
    // SAFETY: the handle is the named event from claim(), alive for the whole process.
    if let Err(error) = unsafe { SetEvent(HANDLE(event as *mut c_void)) } {
        eprintln!("single instance: can't signal the running app: {error}");
    }
}

#[cfg(not(windows))]
pub fn signal_reopen() {}

/// Runs `on_reopen` on the app thread each time a second launch signals the event.
#[cfg(windows)]
pub fn listen(cx: &mut App, on_reopen: fn(&mut App)) {
    let Some(&event) = REOPEN_EVENT.get() else {
        return;
    };
    let (tx, mut rx) = mpsc::unbounded::<()>();
    std::thread::spawn(move || {
        loop {
            // SAFETY: the handle is the named event from claim(), alive for the whole process.
            let signaled = unsafe { WaitForSingleObject(HANDLE(event as *mut c_void), INFINITE) };
            if signaled != WAIT_OBJECT_0 || tx.unbounded_send(()).is_err() {
                break;
            }
        }
    });
    cx.spawn(async move |cx| {
        while rx.next().await.is_some() {
            cx.update(on_reopen);
        }
    })
    .detach();
}

#[cfg(not(windows))]
pub fn listen(_cx: &mut App, _on_reopen: fn(&mut App)) {}

/// Whether a second launch with these args should open the running app's flyout:
/// a plain launch does, and so does a `menubar` or `tray-panel` arg.
pub fn reopen_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args = nonblank_launch_args(args);
    args.is_empty() || should_open_primary_window_from_args(&args)
}

fn should_open_primary_window_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter().any(|arg| {
        let normalized = arg
            .as_ref()
            .trim()
            .trim_start_matches(['-', '/'])
            .replace(['-', '_'], "")
            .to_ascii_lowercase();
        matches!(normalized.as_str(), "menubar" | "traypanel" | "tray")
    })
}

fn nonblank_launch_args<I, S>(args: I) -> Vec<String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    args.into_iter()
        .map(|arg| arg.as_ref().trim().to_string())
        .filter(|arg| !arg.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_instance_plain_launch_reopens_primary_window() {
        assert!(reopen_from_args(std::iter::empty::<&str>()));
        assert!(reopen_from_args([""]));
        assert!(reopen_from_args(["  "]));
        assert!(reopen_from_args(["menubar"]));
    }

    #[test]
    fn single_instance_unrelated_args_do_not_reopen_primary_window() {
        assert!(!reopen_from_args(["usage", "-p", "claude"]));
    }
}
