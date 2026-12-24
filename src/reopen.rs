//! macOS: a click on the Dock icon (or opening the app again from Finder) asks
//! the running copy to show its window. winit's application delegate does not
//! implement `applicationShouldHandleReopen`, so the method is added to it at
//! run time. The request is only recorded here; the UI tick acts on it.

use objc2::ffi;
use objc2::runtime::{AnyClass, AnyObject, Bool, Sel};
use objc2::{class, msg_send, sel};
use std::sync::atomic::{AtomicBool, Ordering};

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// True once after each reopen request.
pub fn take() -> bool {
    REQUESTED.swap(false, Ordering::Relaxed)
}

extern "C" fn should_handle_reopen(_: &AnyObject, _: Sel, _: &AnyObject, _visible: Bool) -> Bool {
    REQUESTED.store(true, Ordering::Relaxed);
    Bool::YES
}

/// Call on the main thread after the first window was created (the delegate exists by then).
pub fn install() {
    type Method = extern "C" fn(&AnyObject, Sel, &AnyObject, Bool) -> Bool;
    // SAFETY: main thread; NSApplication and its delegate live for the whole process. The
    // function's signature matches the type encoding given for the selector.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        let delegate: *mut AnyObject = msg_send![app, delegate];
        let Some(delegate) = delegate.as_ref() else {
            tracing::warn!("no application delegate; Dock reopen not handled");
            return;
        };
        let class: *const AnyClass = delegate.class();
        let imp: unsafe extern "C" fn() = std::mem::transmute(should_handle_reopen as Method);
        // "c@:@c" on Intel, "B@:@B" on Apple silicon
        let types = if cfg!(target_arch = "aarch64") { c"B@:@B" } else { c"c@:@c" };
        let added = ffi::class_addMethod(
            class.cast_mut().cast(),
            sel!(applicationShouldHandleReopen:hasVisibleWindows:).as_ptr(),
            Some(imp),
            types.as_ptr(),
        );
        if added == ffi::NO {
            tracing::warn!("Dock reopen handler not added");
        }
    }
}
