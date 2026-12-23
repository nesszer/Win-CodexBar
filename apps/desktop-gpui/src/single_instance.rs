//! Single instance across both desktop apps. This speaks the protocol of
//! tauri-plugin-single-instance 2.4.1 (platform_impl/windows.rs): a session
//! mutex marks the running app, and a later launch sends its args to a hidden
//! window with WM_COPYDATA, then exits. So the Tauri app, old releases
//! included, and this app exclude each other in either launch order.

use gpui::App;

#[cfg(windows)]
use std::ffi::c_void;
#[cfg(windows)]
use std::sync::{Mutex, OnceLock, PoisonError};
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
use futures::StreamExt;
#[cfg(windows)]
use futures::channel::mpsc;
#[cfg(windows)]
use windows::Win32::Foundation::{
    CloseHandle, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM,
    LRESULT, WPARAM,
};
#[cfg(windows)]
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
#[cfg(windows)]
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
#[cfg(windows)]
use windows::Win32::System::Threading::CreateMutexW;
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowW,
    GetWindowThreadProcessId, RegisterClassExW, SMTO_NORMAL, SendMessageTimeoutW, WM_CLOSE,
    WM_COPYDATA, WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_OVERLAPPED,
};
#[cfg(windows)]
use windows::core::{HSTRING, PCWSTR};

// `{identifier}-sim/-sic/-siw`, as the Tauri plugin derives them.
#[cfg_attr(not(windows), allow(dead_code))]
const MUTEX_NAME: &str = "com.codexbar.desktop-sim";
#[cfg_attr(not(windows), allow(dead_code))]
const CLASS_NAME: &str = "com.codexbar.desktop-sic";
#[cfg_attr(not(windows), allow(dead_code))]
const WINDOW_NAME: &str = "com.codexbar.desktop-siw";
#[cfg_attr(not(windows), allow(dead_code))]
const COPYDATA_ID: usize = 1542;

/// Whether this process is the first app or a second launch.
pub enum Launch {
    Primary,
    #[cfg_attr(not(windows), allow(dead_code))]
    Secondary,
}

#[cfg_attr(not(windows), allow(dead_code))]
fn encode_handoff(cwd: &str, argv: &[String]) -> Vec<u8> {
    format!("{cwd}|{}\0", argv.join("|")).into_bytes()
}

/// The args of a hand-off payload, without the cwd and the exe path.
#[cfg_attr(not(windows), allow(dead_code))]
fn decode_handoff(data: &[u8]) -> Vec<String> {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end])
        .split('|')
        .skip(2)
        .map(str::to_owned)
        .collect()
}

#[cfg(windows)]
static REOPEN_TX: OnceLock<mpsc::UnboundedSender<()>> = OnceLock::new();
#[cfg(windows)]
static REOPEN_RX: Mutex<Option<mpsc::UnboundedReceiver<()>>> = Mutex::new(None);

#[cfg(windows)]
unsafe extern "system" fn window_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_COPYDATA => {
            // SAFETY: for WM_COPYDATA, lparam points to a COPYDATASTRUCT valid for this call.
            let cds = unsafe { &*(lparam.0 as *const COPYDATASTRUCT) };
            if cds.dwData != COPYDATA_ID || cds.lpData.is_null() {
                return LRESULT(0);
            }
            // SAFETY: lpData holds cbData bytes for the duration of the message.
            let data =
                unsafe { std::slice::from_raw_parts(cds.lpData.cast::<u8>(), cds.cbData as usize) };
            let args = decode_handoff(data);
            let reopen = reopen_from_args(&args);
            eprintln!("single instance: second launch args={args:?} reopen={reopen}");
            if reopen && let Some(tx) = REOPEN_TX.get() {
                let _ = tx.unbounded_send(());
            }
            LRESULT(1)
        }
        // A closed window would leave the mutex held with no way to reach us.
        WM_CLOSE => LRESULT(0),
        // SAFETY: default handling with the arguments Windows passed in.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

#[cfg(windows)]
fn create_window() -> windows::core::Result<HWND> {
    let (class, title) = (HSTRING::from(CLASS_NAME), HSTRING::from(WINDOW_NAME));
    // SAFETY: the strings outlive both calls; window_proc has the WNDPROC signature.
    unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: PCWSTR(class.as_ptr()),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            &class,
            &title,
            WS_OVERLAPPED,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
    }
}

/// Sends this launch's args to the running app. Retries, because the Tauri
/// plugin creates its mutex a moment before its window.
#[cfg(windows)]
fn hand_off() {
    let (class, title) = (HSTRING::from(CLASS_NAME), HSTRING::from(WINDOW_NAME));
    let cwd = std::env::current_dir()
        .map(|d| d.to_string_lossy().into_owned())
        .unwrap_or_default();
    let argv: Vec<String> = std::env::args_os()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    let data = encode_handoff(&cwd, &argv);
    let cds = COPYDATASTRUCT {
        dwData: COPYDATA_ID,
        cbData: data.len() as u32,
        lpData: data.as_ptr() as *mut c_void,
    };
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        // SAFETY: both names are NUL-terminated and outlive the call.
        if let Ok(hwnd) = unsafe { FindWindowW(&class, &title) } {
            let mut pid = 0u32;
            // SAFETY: pid is a live out-parameter.
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) };
            // SAFETY: plain value argument. Failure only means no foreground.
            let _ = unsafe { AllowSetForegroundWindow(pid) };
            let left = deadline
                .saturating_duration_since(Instant::now())
                .as_millis()
                .max(1) as u32;
            let mut reply = 0usize;
            // SAFETY: cds and data outlive this synchronous send.
            let sent = unsafe {
                SendMessageTimeoutW(
                    hwnd,
                    WM_COPYDATA,
                    WPARAM(0),
                    LPARAM(&cds as *const COPYDATASTRUCT as isize),
                    SMTO_NORMAL,
                    left,
                    Some(&mut reply),
                )
            };
            if sent.0 != 0 && reply == 1 {
                eprintln!("single instance: handed off to pid {pid}");
                return;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    eprintln!("single instance: the running app did not answer; exiting");
}

/// Marks this process as the running app, or hands off to the one that runs.
#[cfg(windows)]
pub fn claim() -> Launch {
    let (tx, rx) = mpsc::unbounded();
    let _ = REOPEN_TX.set(tx);
    *REOPEN_RX.lock().unwrap_or_else(PoisonError::into_inner) = Some(rx);
    // Window first: whoever finds our mutex then also finds the window.
    let window = create_window()
        .inspect_err(|e| eprintln!("single instance: can't create the window: {e}"))
        .ok();
    let name = HSTRING::from(MUTEX_NAME);
    // SAFETY: the name outlives the call. The winner's handle is kept until process exit.
    match unsafe { CreateMutexW(None, true, &name) } {
        // SAFETY: reads the error code CreateMutexW left on this thread.
        Ok(mutex) if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS => {
            // Held through the hand-off, our handle would keep the name alive after
            // the running app quits, and the next Tauri launch would find no window.
            // SAFETY: our own handle, not used again.
            let _ = unsafe { CloseHandle(mutex) };
        }
        Ok(_) => {
            eprintln!("single instance: primary");
            return Launch::Primary;
        }
        // An elevated app holds the mutex, so one is running.
        Err(error) if error.code() == ERROR_ACCESS_DENIED.to_hresult() => {}
        Err(error) => {
            eprintln!("single instance: can't create the mutex: {error}");
            return Launch::Primary;
        }
    }
    if let Some(window) = window {
        // SAFETY: our own window, made on this thread. It must go before FindWindowW.
        let _ = unsafe { DestroyWindow(window) };
    }
    hand_off();
    Launch::Secondary
}

#[cfg(not(windows))]
pub fn claim() -> Launch {
    Launch::Primary
}

/// Runs `on_reopen` on the app thread for each hand-off that asks for the flyout.
/// The window's messages arrive through GPUI's message loop on the main thread.
#[cfg(windows)]
pub fn listen(cx: &mut App, on_reopen: fn(&mut App)) {
    let Some(mut rx) = REOPEN_RX
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
    else {
        return;
    };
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
#[cfg_attr(not(windows), allow(dead_code))]
pub fn reopen_from_args<I, S>(args: I) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args = nonblank_launch_args(args);
    args.is_empty() || should_open_primary_window_from_args(&args)
}

/// Whether the primary launch opens the flyout: a plain launch does unless
/// start-minimized is on, and so does a `menubar` or `tray-panel` arg.
pub fn opens_flyout_at_launch<I, S>(args: I, start_minimized: bool) -> bool
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args = nonblank_launch_args(args);
    should_open_primary_window_from_args(&args) || (args.is_empty() && !start_minimized)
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

    #[test]
    fn launch_flyout_follows_args_and_start_minimized() {
        assert!(opens_flyout_at_launch(std::iter::empty::<&str>(), false));
        assert!(!opens_flyout_at_launch(std::iter::empty::<&str>(), true));
        assert!(opens_flyout_at_launch(["menubar"], true));
        assert!(!opens_flyout_at_launch(["--x"], false));
    }

    #[test]
    fn names_follow_the_tauri_identifier() {
        let conf: serde_json::Value = serde_json::from_str(include_str!(
            "../../desktop-tauri/src-tauri/tauri.conf.json"
        ))
        .unwrap();
        let identifier = conf["identifier"].as_str().unwrap();
        assert_eq!(MUTEX_NAME, format!("{identifier}-sim"));
        assert_eq!(CLASS_NAME, format!("{identifier}-sic"));
        assert_eq!(WINDOW_NAME, format!("{identifier}-siw"));
    }

    #[test]
    fn tauri_plugin_has_no_semver_suffix() {
        let cargo = include_str!("../../desktop-tauri/src-tauri/Cargo.toml");
        assert!(cargo.contains("tauri-plugin-single-instance = \"2\""));
    }

    #[test]
    fn handoff_matches_the_plugin_format() {
        let argv = vec!["a.exe".to_string(), "menubar".to_string()];
        assert_eq!(encode_handoff("C:\\w", &argv), b"C:\\w|a.exe|menubar\0");
    }

    #[test]
    fn handoff_decode_skips_cwd_and_exe() {
        assert!(decode_handoff(b"c|x.exe\0").is_empty());
        assert_eq!(decode_handoff(b"c|x.exe|menubar\0"), vec!["menubar"]);
        assert_eq!(decode_handoff(b"c|x.exe|usage|-p\0"), vec!["usage", "-p"]);
        assert!(decode_handoff(b"").is_empty());
        assert_eq!(decode_handoff(b"c|x.exe|menubar"), vec!["menubar"]);
    }
}
