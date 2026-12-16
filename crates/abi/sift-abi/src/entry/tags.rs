use super::*;

/// FR-37 — every tag a message in the selection carries, by name, once each (#312).
///
/// What *Remove Tag…* offers, so a person chooses a tag the selection has rather than typing
/// one: a typed name nothing carries is a removal that settles as success and changes
/// nothing. Read through the overlay (D-51), so a removal still on its way is not offered
/// again and a pending addition is. Ordered by name without regard to case.
///
/// The rows are borrowed like every other row array here. Their text lives in the layer until
/// the next call to this or to [`sift_account_tags`] replaces it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_selection_tags(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftStr<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let names = {
                let session = layer.session.lock().map_err(|_| ())?;
                session.selection_tags().map_err(|_| ())?
            };
            lend(layer, names)
        })
    }
}

/// FR-37 — every tag one account's messages carry, by name, once each (#312).
///
/// What *Add Tag…* offers before a person types a new name. A tag a pending addition is
/// applying is included; one no stored message carries is not. Ordered and borrowed as
/// [`sift_selection_tags`]'s rows are. An account this installation does not hold is an error.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_account_tags(
    app: *mut SiftApp,
    account: SiftId,
    out: *mut SiftRows<'static, SiftStr<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let names = {
                let session = layer.session.lock().map_err(|_| ())?;
                let name = session
                    .app()
                    .accounts()
                    .find(|(_, a)| a.id.as_u128() == account.to_u128())
                    .map(|(name, _)| name.clone())
                    .ok_or(())?;
                session.account_tags(&name).map_err(|_| ())?
            };
            lend(layer, names)
        })
    }
}

/// Keep `names` in the layer and hand back rows that borrow them, replacing the last call's.
///
/// # Safety
/// The rows borrow layer-owned storage that the next call to either tag entry point frees, as
/// both entry points document to the shell.
unsafe fn lend(
    layer: &Layer,
    names: Vec<String>,
) -> Result<SiftRows<'static, SiftStr<'static>>, ()> {
    let mut stored = layer.tag_names.lock().map_err(|_| ())?;
    *stored = names;
    let mut table = layer.tag_rows.lock().map_err(|_| ())?;
    // SAFETY: both live in the layer until the next call replaces them.
    *table = stored
        .iter()
        .map(|n| SiftStr::new(unsafe { extend(n) }))
        .collect();
    Ok(SiftRows::new(unsafe { extend_rows(&table) }))
}
