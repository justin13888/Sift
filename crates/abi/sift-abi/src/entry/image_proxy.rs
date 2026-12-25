//! D-135 across the boundary: the proxy's login on its way in, and the images it did not
//! deliver on their way out. Its address is an ordinary setting, `network.image-proxy`.

use super::*;

/// Save the login for the image proxy now set, or — with both strings empty — remove it.
///
/// **One way.** The layer keeps it in the credential store and nowhere else (NFR-23), for the
/// address the setting holds now and no other, and no call hands it back.
///
/// **Returns at once**, and the answer arrives through `callback` on the shell's main loop, its
/// account always zero. `Failed` means no proxy is set, the login is one no proxy can be sent
/// — each part is 1 to 255 bytes with no control character, and a user name has no colon — or
/// the credential store refused.
///
/// # Safety
/// `app` and `ticket` must be valid; `user` and `password` must point to their lengths in UTF-8;
/// `context` must stay valid until the callback for this ticket has returned.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_image_proxy_login(
    app: *mut SiftApp,
    user: *const u8,
    user_len: usize,
    password: *const u8,
    password_len: usize,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            layer(app)?.request_image_proxy_login(
                borrowed(user, user_len)?.to_owned(),
                borrowed(password, password_len)?.to_owned(),
                answered(callback, context),
            )
        })
    }
}

/// D-135's disclosure: the images an open document was allowed and its proxy did not deliver.
///
/// Beside [`sift_document_withheld`], which is decided when the document opens; these are known
/// only once the fetches have been answered, so a shell asks when the body view has loaded the
/// document and adds them to the count it shows. Empty where no proxy is set or it delivered.
/// An image whose own host failed is not here: that is not Sift's to explain.
///
/// The rows are valid until [`sift_close_document`], a later call's included.
///
/// # Safety
/// `app` and `out` must be valid; `token` must point to `token_len` bytes of UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_document_undelivered(
    app: *mut SiftApp,
    token: *const u8,
    token_len: usize,
    out: *mut SiftRows<'static, SiftWithheld<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let handle = handle(app)?;
            let token = borrowed(token, token_len)?;
            let missing = handle.layer.undelivered_images(token)?;
            handle.lend_document(handle.layer.document(token)?, |held| {
                held.undelivered(missing)
            })
        })
    }
}
