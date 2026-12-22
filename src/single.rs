//! One running copy per user session: a named Win32 mutex.
//! spec://vibe#single-instance
//!
//! A second launch focuses the running window (or says it lives in the tray)
//! and exits, so two copies never play at once or overwrite each other's
//! settings. `unsafe` is confined to the Win32 calls below.

/// Mutex name: per-session (`Local\`), unique to the product.
pub const MUTEX_NAME: &str = "Local\\DuoHuman.iridium.single-instance";

/// Held for the whole run; the OS releases the mutex when the process exits.
pub struct InstanceGuard {
    #[cfg(target_os = "windows")]
    _handle: imp::Handle,
}

/// `Some` when this is the only copy, `None` when another one already runs.
/// If the mutex cannot be created at all the app is not blocked.
pub fn acquire() -> Option<InstanceGuard> {
    #[cfg(target_os = "windows")]
    {
        imp::acquire(MUTEX_NAME).map(|h| InstanceGuard { _handle: h })
    }
    #[cfg(not(target_os = "windows"))]
    {
        Some(InstanceGuard {})
    }
}

/// Bring the running copy's main window forward. False when it is hidden
/// (in the tray) or not found.
pub fn focus_existing(window_title: &str) -> bool {
    #[cfg(target_os = "windows")]
    {
        imp::focus_existing(window_title)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window_title;
        false
    }
}

/// Native message box (used before any Slint window exists).
pub fn message(title: &str, text: &str) {
    #[cfg(target_os = "windows")]
    imp::message(title, text);
    #[cfg(not(target_os = "windows"))]
    eprintln!("{title}: {text}");
}

#[cfg(target_os = "windows")]
mod imp {
    use std::ffi::c_void;
    use std::ptr::null;

    type Raw = *mut c_void;

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *const c_void, initial_owner: i32, name: *const u16) -> Raw;
        fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> Raw;
        fn IsWindowVisible(hwnd: Raw) -> i32;
        fn IsIconic(hwnd: Raw) -> i32;
        fn ShowWindow(hwnd: Raw, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: Raw) -> i32;
        fn MessageBoxW(hwnd: Raw, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }

    const ERROR_ALREADY_EXISTS: u32 = 183;
    const SW_RESTORE: i32 = 9;
    const MB_ICONINFORMATION: u32 = 0x40;
    const MB_SETFOREGROUND: u32 = 0x1_0000;

    /// Mutex handle, never closed: it lives exactly as long as the process.
    pub struct Handle(#[allow(dead_code)] Raw);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn acquire(name: &str) -> Option<Handle> {
        let name = wide(name);
        // SAFETY: valid NUL-terminated UTF-16 name, null security attributes.
        let h = unsafe { CreateMutexW(null(), 0, name.as_ptr()) };
        // SAFETY: plain thread-local error query right after the call.
        let err = unsafe { GetLastError() };
        if h.is_null() {
            tracing::warn!(err, "single-instance mutex not created; not blocking start");
            return Some(Handle(h));
        }
        (err != ERROR_ALREADY_EXISTS).then_some(Handle(h))
    }

    pub fn focus_existing(title: &str) -> bool {
        let t = wide(title);
        // SAFETY: valid NUL-terminated title; the HWND is only passed back to user32.
        unsafe {
            let hwnd = FindWindowW(null(), t.as_ptr());
            if hwnd.is_null() || IsWindowVisible(hwnd) == 0 {
                return false;
            }
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetForegroundWindow(hwnd);
        }
        true
    }

    pub fn message(title: &str, text: &str) {
        let (t, c) = (wide(text), wide(title));
        // SAFETY: valid NUL-terminated strings, no owner window.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), t.as_ptr(), c.as_ptr(), MB_ICONINFORMATION | MB_SETFOREGROUND);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mutex_name_is_session_local_and_branded() {
        assert!(super::MUTEX_NAME.starts_with("Local\\"));
        assert!(super::MUTEX_NAME.contains("iridium"));
    }
}
