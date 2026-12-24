use super::*;

/// One saved search, as a shell draws it as a smart folder — FR-44.
#[derive(Debug)]
#[repr(C)]
pub struct SiftSavedSearch<'a> {
    /// Its identity: never zero, and never issued twice.
    pub id: i64,
    /// What the user called it.
    pub name: SiftStr<'a>,
    /// The query as the user wrote it — what a shell puts in its search field and hands
    /// [`sift_search`] when the smart folder is selected.
    pub query: SiftStr<'a>,
    /// The account it is narrowed to, as [`sift_accounts`] lists it, or zero for every account
    /// — [`sift_search`]'s `account`.
    pub account: SiftId,
    /// The folder of that account it is narrowed to, as [`sift_folders`] lists it, or zero for
    /// all of them — [`sift_search`]'s `folder`.
    pub folder: i64,
    /// How many messages it matches locally, at most L-43.
    pub matches: u32,
    /// One where more match than `matches` says — L-43 reached, so a shell draws a floor.
    pub more: u8,
    /// One where it could not be counted: its account or folder is gone, or the store refused.
    /// `matches` and `more` are zero, and a shell draws no count rather than a zero.
    pub uncounted: u8,
}

/// FR-44 — every saved search, in the user's order, each with its count (D-130).
///
/// **The count is computed here, by this call**, as the local search alone read to L-43; the
/// server is never asked, nothing is kept between calls, and nothing is armed. A shell asks on
/// the refresh that already redraws its folders' unread counts — after a wheel fire, or a
/// gesture — so a smart folder costs no wakeup of its own.
///
/// The rows are borrowed like every other row array here, and the text behind them lives in
/// the layer until the next call replaces it.
///
/// # Safety
/// `app` and `out` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_saved_searches(
    app: *mut SiftApp,
    out: *mut SiftRows<'static, SiftSavedSearch<'static>>,
) -> SiftStatus {
    unsafe {
        guard_out(out, || {
            let layer = layer(app).ok_or(())?;
            let counted = {
                let mut session = layer.session.lock().map_err(|_| ())?;
                let app = session.app_mut();
                let saved = app.saved_searches().map_err(|_| ())?;
                saved
                    .into_iter()
                    .map(|s| {
                        let count = app.saved_search_count(&s).ok();
                        (s, count)
                    })
                    .collect::<Vec<_>>()
            };
            let mut stored = layer.saved_text.lock().map_err(|_| ())?;
            *stored = counted
                .iter()
                .map(|(s, _)| (s.name.clone(), s.query.clone()))
                .collect();
            let mut table = layer.saved_rows.lock().map_err(|_| ())?;
            *table = counted
                .iter()
                .zip(stored.iter())
                .map(|((s, count), (name, query))| SiftSavedSearch {
                    id: s.id,
                    name: SiftStr::new(extend(name)),
                    query: SiftStr::new(extend(query)),
                    account: SiftId::from_u128(s.account.map_or(0, |a| a.as_u128())),
                    folder: s.folder.unwrap_or(0),
                    matches: count.map_or(0, |c| c.matches),
                    more: u8::from(count.is_some_and(|c| c.more)),
                    uncounted: u8::from(count.is_none()),
                })
                .collect();
            Ok(SiftRows::new(extend_rows(&table)))
        })
    }
}

/// FR-44 — keep a search as a smart folder, last in the order, and write its identity.
///
/// The scope is [`sift_search`]'s: `account` zero is every account, and `folder` zero is every
/// folder of it. A blank name or query, an account the installation does not hold, a folder
/// without an account or not of it, and a store that refused are each an error, and nothing
/// is kept.
///
/// # Safety
/// `app` and `out_id` must be valid; both strings must point to their lengths in UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_save_search(
    app: *mut SiftApp,
    name: *const u8,
    name_len: usize,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
    out_id: *mut i64,
) -> SiftStatus {
    unsafe {
        guard_out(out_id, || {
            let (name, query) = (borrowed(name, name_len)?, borrowed(query, query_len)?);
            let folder = folder_scope(account, folder)?;
            let layer = layer(app).ok_or(())?;
            let mut session = layer.session.lock().map_err(|_| ())?;
            let named = scope_label(&session, account)?;
            session
                .app_mut()
                .save_search(name, query, named.as_deref(), folder)
                .map_err(|_| ())
        })
    }
}

/// FR-44 — rename a saved search, change its query, or change its scope. It keeps its place.
///
/// Refused as [`sift_save_search`] refuses, and where there is no such search.
///
/// # Safety
/// As [`sift_save_search`], with no out-parameter.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_edit_saved_search(
    app: *mut SiftApp,
    id: i64,
    name: *const u8,
    name_len: usize,
    query: *const u8,
    query_len: usize,
    account: SiftId,
    folder: i64,
) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let (name, query) = unsafe { (borrowed(name, name_len)?, borrowed(query, query_len)?) };
        let folder = folder_scope(account, folder)?;
        // SAFETY: as above.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        let named = scope_label(&session, account)?;
        session
            .app_mut()
            .edit_saved_search(id, name, query, named.as_deref(), folder)
            .map_err(|_| ())
    })
}

/// FR-44 — forget a saved search. Nothing in any mailbox changes, and one already gone is not
/// an error.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_remove_saved_search(app: *mut SiftApp, id: i64) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session.app_mut().remove_saved_search(id).map_err(|_| ())
    })
}

/// FR-44 — move a saved search to place `to` in the order, counted from zero, the others
/// closing up around it. A place past the end is the end.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_move_saved_search(app: *mut SiftApp, id: i64, to: u32) -> SiftStatus {
    guard(|| {
        // SAFETY: the caller's obligation.
        let layer = (unsafe { layer(app) }).ok_or(())?;
        let mut session = layer.session.lock().map_err(|_| ())?;
        session
            .app_mut()
            .move_saved_search(id, to as usize)
            .map_err(|_| ())
    })
}

/// The label of the account `account` names, or `None` for zero. An account the installation
/// does not hold is refused: keeping a search for every account when one was named would keep
/// a different search from the one asked for.
fn scope_label(session: &Session, account: SiftId) -> Result<Option<String>, ()> {
    if account == SiftId::from_u128(0) {
        return Ok(None);
    }
    session
        .app()
        .accounts()
        .find(|(_, a)| a.id.as_u128() == account.to_u128())
        .map(|(name, _)| Some(name.clone()))
        .ok_or(())
}
