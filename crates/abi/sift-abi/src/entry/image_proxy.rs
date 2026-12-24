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
            let user = borrowed(user, user_len)?.to_owned();
            let password = borrowed(password, password_len)?.to_owned();
            let layer = layer(app).ok_or(())?;
            ask_worker(
                layer,
                crate::layer::AccountRequest::SetImageProxyLogin { user, password },
                callback,
                context,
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
            let layer = layer(app).ok_or(())?;
            let name = borrowed(token, token_len)?;
            let faults = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.app().undelivered_images(name)
            };
            let mut open = layer.documents.lock().map_err(|_| ())?;
            let held = open.get_mut(name).ok_or(())?;
            Ok(SiftRows::new(extend_rows(undelivered(held, faults))))
        })
    }
}

/// The rows for `faults`, held by the document they describe.
///
/// Added to what it holds rather than put in its place, because a shell may still be reading an
/// earlier answer. The same faults are the same rows, so asking again keeps nothing more.
pub(super) fn undelivered<'a>(
    held: &'a mut OpenDocument,
    faults: Vec<(usize, &'static str)>,
) -> &'a [SiftWithheld<'static>] {
    if held.undelivered.last().is_none_or(|(of, _)| *of != faults) {
        let allowed = &held.document.allowed;
        let rows = faults
            .iter()
            .filter_map(|(position, why)| {
                let (_, image) = allowed.iter().find(|(at, _)| at == position)?;
                // SAFETY: the text is the open document's, which nothing changes and only
                // `sift_close_document` frees; the reason is static.
                let row = unsafe { SiftWithheld::of(image) };
                Some(SiftWithheld {
                    rule: SiftStr::new(why),
                    ..row
                })
            })
            .collect();
        held.undelivered.push((faults, rows));
    }
    held.undelivered.last().map_or(&[], |(_, rows)| rows)
}
