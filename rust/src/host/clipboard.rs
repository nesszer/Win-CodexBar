//! Copies text to the Windows clipboard from the native side.
//!
//! WebView2 refuses `navigator.clipboard.writeText` unless the window has
//! focus. The Copilot login opens the browser right after it shows the device
//! code, so the code is copied here, before the browser takes focus. Text is
//! never logged.

#[cfg(windows)]
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
#[cfg(windows)]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
#[cfg(windows)]
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};

/// `CF_UNICODETEXT`. The named constant lives in `Win32_System_Ole`, which
/// this crate does not enable, so its value is written out.
#[cfg(windows)]
const CF_UNICODETEXT: u32 = 13;

/// How many times `OpenClipboard` is tried while another process holds it.
#[cfg(windows)]
const OPEN_ATTEMPTS: u32 = 10;

/// Pause between `OpenClipboard` attempts.
#[cfg(windows)]
const OPEN_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(20);

/// Puts `text` on the clipboard as Unicode text. Returns `false` when another
/// process kept the clipboard busy or the copy failed.
#[cfg(windows)]
pub fn set_clipboard_text(text: &str) -> bool {
    let Some(_open) = OpenClipboardGuard::open() else {
        tracing::warn!("clipboard stayed busy; text was not copied");
        return false;
    };
    // SAFETY: the clipboard is open on this thread, held by `_open`.
    if let Err(error) = unsafe { EmptyClipboard() } {
        tracing::warn!(%error, "EmptyClipboard failed; text was not copied");
        return false;
    }
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let Some(memory) = alloc_utf16(&wide) else {
        return false;
    };
    // SAFETY: the clipboard is open on this thread. On success the system owns
    // `memory` and it must not be freed; on failure the block is still ours.
    match unsafe { SetClipboardData(CF_UNICODETEXT, HANDLE(memory.0)) } {
        Ok(_) => true,
        Err(error) => {
            tracing::warn!(%error, "SetClipboardData failed; text was not copied");
            free_global(memory);
            false
        }
    }
}

/// Clipboard support is Windows-only; elsewhere nothing is copied.
#[cfg(not(windows))]
pub fn set_clipboard_text(_text: &str) -> bool {
    false
}

/// Closes the clipboard when dropped, so every return path closes what it opened.
#[cfg(windows)]
struct OpenClipboardGuard;

#[cfg(windows)]
impl OpenClipboardGuard {
    /// Opens the clipboard for this thread, retrying while another process has it.
    fn open() -> Option<Self> {
        for attempt in 0..OPEN_ATTEMPTS {
            if attempt > 0 {
                std::thread::sleep(OPEN_RETRY_DELAY);
            }
            // SAFETY: a null owner window is allowed; the guard closes the clipboard.
            if unsafe { OpenClipboard(None) }.is_ok() {
                return Some(Self);
            }
        }
        None
    }
}

#[cfg(windows)]
impl Drop for OpenClipboardGuard {
    fn drop(&mut self) {
        // SAFETY: this guard opened the clipboard on this thread.
        if let Err(error) = unsafe { CloseClipboard() } {
            tracing::warn!(%error, "CloseClipboard failed");
        }
    }
}

/// Allocates a moveable global block holding `wide` (UTF-16, NUL included).
#[cfg(windows)]
fn alloc_utf16(wide: &[u16]) -> Option<HGLOBAL> {
    let bytes = std::mem::size_of_val(wide);
    // SAFETY: plain allocation; the result is checked before use.
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes) }.ok()?;
    // SAFETY: `memory` is a live block of `bytes` bytes and is locked only here.
    let target = unsafe { GlobalLock(memory) };
    if target.is_null() {
        free_global(memory);
        return None;
    }
    // SAFETY: `target` is writable for `bytes` bytes, `wide` is readable for the
    // same count, and the two never overlap.
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr().cast::<u8>(), target.cast::<u8>(), bytes)
    };
    // SAFETY: `memory` was locked above. The call reports an error once the lock
    // count reaches zero, which is the normal result here, so it is ignored.
    drop(unsafe { GlobalUnlock(memory) });
    Some(memory)
}

/// Frees a block this process still owns.
#[cfg(windows)]
fn free_global(memory: HGLOBAL) {
    // SAFETY: the caller owns `memory` and frees it exactly once.
    if let Err(error) = unsafe { GlobalFree(memory) } {
        tracing::warn!(%error, "GlobalFree failed");
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use windows::Win32::System::DataExchange::GetClipboardData;
    use windows::core::PCWSTR;

    /// Reads back the Unicode text on the clipboard, if there is any.
    fn read_unicode_text() -> Option<String> {
        let _open = OpenClipboardGuard::open()?;
        // SAFETY: the clipboard is open on this thread.
        let handle = unsafe { GetClipboardData(CF_UNICODETEXT) }.ok()?;
        let memory = HGLOBAL(handle.0);
        // SAFETY: the clipboard owns `memory` while it is open, and it is locked
        // only for the read below.
        let ptr = unsafe { GlobalLock(memory) }.cast::<u16>();
        if ptr.is_null() {
            return None;
        }
        // SAFETY: the block holds a NUL-terminated UTF-16 string, as written by
        // `alloc_utf16`, and it stays locked while it is read.
        let text = unsafe { PCWSTR(ptr.cast_const()).to_string() }.ok();
        // SAFETY: `memory` was locked above; the result is ignored as in `alloc_utf16`.
        drop(unsafe { GlobalUnlock(memory) });
        text
    }

    /// Needs an interactive desktop session, so it runs only through a
    /// scheduled task on the VM and never in ssh or CI.
    #[test]
    #[ignore = "needs an interactive desktop session with a usable clipboard"]
    fn set_then_read_back_round_trips_unicode_text() {
        let sample = "ZZ-TEST-0000 caf\u{e9}";
        assert!(set_clipboard_text(sample));
        assert_eq!(read_unicode_text().as_deref(), Some(sample));
    }
}
