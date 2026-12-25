use super::*;

/// How many actions the register holds.
///
/// Exposed so a shell can assert at build time that it handles every one — D-66 makes an
/// unknown discriminant a **build failure, not a runtime case**, and there is deliberately
/// no runtime fallback for one.
#[unsafe(no_mangle)]
pub extern "C" fn sift_action_count() -> u32 {
    u32::try_from(sift_layer::action_ids().len()).unwrap_or(u32::MAX)
}

/// The identifier of the *n*th action.
///
/// # Safety
/// `out` must be a valid writable pointer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_action_id(index: u32, out: *mut SiftStr<'static>) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            sift_layer::action_ids()
                .nth(index as usize)
                .map(SiftStr::new)
                .ok_or(Failed)
        })
    }
}
