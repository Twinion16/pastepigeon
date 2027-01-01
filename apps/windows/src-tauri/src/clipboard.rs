//! Windows clipboard access (Unicode text only) and the change watcher.
//!
//! The watcher polls `GetClipboardSequenceNumber` every 350 ms. Windows offers
//! no reliable push notification for clipboard changes without a message-only
//! window, and polling the sequence number is cheap and does not touch the
//! clipboard unless the sequence actually changed.

use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Manager};

use crate::state::{AppState, LockExt};

const POLL_INTERVAL: Duration = Duration::from_millis(350);

/// Start the background clipboard watcher thread.
pub fn spawn_watcher(app: AppHandle) {
    thread::spawn(move || watcher_loop(app));
}

#[cfg(windows)]
fn watcher_loop(app: AppHandle) {
    // Prime the engine with whatever is on the clipboard right now so stale
    // content copied before launch is not captured or broadcast.
    if let Some(text) = read_text() {
        if !text.is_empty() {
            let state = app.state::<AppState>();
            state.engine.lock_ok().prime_clipboard(Some(&text));
        }
    }

    let mut last_seq = sequence_number();
    loop {
        thread::sleep(POLL_INTERVAL);
        let seq = sequence_number();
        if seq == last_seq {
            continue;
        }
        last_seq = seq;
        // Copying files or images bumps the sequence number too; ignore
        // non-text clipboard contents.
        let Some(text) = read_text() else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        crate::net::handle_local_clipboard(&app, text);
    }
}

#[cfg(not(windows))]
fn watcher_loop(_app: AppHandle) {
    // The desktop shell targets Windows. Other platforms use their own client.
}

#[cfg(windows)]
mod win {
    use std::ptr;

    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, GetClipboardData, GetClipboardSequenceNumber, OpenClipboard,
        SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE,
    };
    use windows_sys::Win32::System::Ole::CF_UNICODETEXT;

    const CF_UNICODETEXT_U32: u32 = CF_UNICODETEXT as u32;

    const OPEN_ATTEMPTS: u32 = 8;
    const OPEN_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(15);

    /// `OpenClipboard` fails transiently while another process holds the
    /// clipboard, so retry a few times before giving up.
    unsafe fn open_with_retry() -> bool {
        for attempt in 0..OPEN_ATTEMPTS {
            if OpenClipboard(ptr::null_mut()) != 0 {
                return true;
            }
            if attempt + 1 < OPEN_ATTEMPTS {
                std::thread::sleep(OPEN_RETRY_DELAY);
            }
        }
        false
    }

    pub fn sequence_number() -> u32 {
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn read_text() -> Option<String> {
        unsafe {
            if !open_with_retry() {
                return None;
            }
            let handle = GetClipboardData(CF_UNICODETEXT_U32);
            if handle.is_null() {
                CloseClipboard();
                return None;
            }
            let ptr = GlobalLock(handle) as *const u16;
            if ptr.is_null() {
                CloseClipboard();
                return None;
            }
            // Clipboard text is NUL-terminated. Cap the scan defensively at
            // the protocol maximum plus one terminator so a malformed owner
            // cannot make us walk off the buffer.
            let max_units = pigeon_core::MAX_TEXT_BYTES + 1;
            let mut len = 0usize;
            while len < max_units && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            GlobalUnlock(handle);
            CloseClipboard();
            Some(text)
        }
    }

    pub fn write_text(text: &str) -> Result<(), String> {
        use std::mem::size_of;

        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let bytes = wide.len() * size_of::<u16>();

        unsafe {
            if !open_with_retry() {
                return Err("the clipboard is busy (another application is holding it)".into());
            }
            // EmptyClipboard returns BOOL but always succeeds once the
            // clipboard is open.
            EmptyClipboard();

            let hmem = GlobalAlloc(GMEM_MOVEABLE, bytes);
            if hmem.is_null() {
                CloseClipboard();
                return Err("Windows could not allocate clipboard memory".into());
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("Windows could not lock clipboard memory".into());
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            GlobalUnlock(hmem);

            // On success the system owns `hmem`; on failure we still own it.
            let result = SetClipboardData(CF_UNICODETEXT_U32, hmem);
            if result.is_null() {
                GlobalFree(hmem);
                CloseClipboard();
                return Err("Windows refused the clipboard update".into());
            }
            CloseClipboard();
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use win::{read_text, sequence_number, write_text};

#[cfg(not(windows))]
pub fn read_text() -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn sequence_number() -> u32 {
    0
}

#[cfg(not(windows))]
pub fn write_text(_text: &str) -> Result<(), String> {
    Err("clipboard access is implemented for Windows in this client".into())
}
