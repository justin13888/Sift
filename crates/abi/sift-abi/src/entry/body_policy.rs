use super::*;

/// The one scheme a body view registers, and the only one it may load from (N-1).
///
/// Never registered with the operating system, unlike the scheme [`sift_callback_scheme`]
/// answers. The string is constant for the life of the process, and needs no running layer.
///
/// # Safety
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_internal_scheme(out: *mut SiftStr<'static>) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            Ok(SiftStr::new(sift_foundation::identifiers::INTERNAL_SCHEME))
        })
    }
}

/// The engine's per-load policy for a body view (N-1): deny every scheme but the internal one.
///
/// In WebKit's content-blocker format, which its Cocoa and GTK ports both compile. **A shell
/// installs exactly this list before the first document, and shows no body without it.** The
/// string is constant for the life of the process, and needs no running layer.
///
/// # Safety
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_body_content_rules(out: *mut SiftStr<'static>) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            Ok(SiftStr::new(sift_broker::policy::content_rules()))
        })
    }
}
