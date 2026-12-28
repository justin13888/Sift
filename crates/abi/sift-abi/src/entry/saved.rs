use super::*;

use sift_layer::CountedSearch;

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
    /// One where there is no count: it has not been counted since it was made or changed, or its
    /// account or folder is gone. `matches` and `more` are zero, and a shell draws no count
    /// rather than a zero. A store that refused a later count is not one of these: the last
    /// count stands, and the refresh is answered `Failed`.
    pub uncounted: u8,
}

/// FR-44 — every saved search, in the user's order, each with its count (D-130).
///
/// The searches are read here, so the call after one is made, renamed or moved shows it. **The
/// counts are as last read**, by the refresh [`sift_request_saved_search_counts`] asks for
/// (D-152): this reads no mail.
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
            let handle = handle(app)?;
            handle
                .saved
                .lend(handle.layer.saved_searches()?, SiftSavedSearch::of)
        })
    }
}

/// Count every saved search again, off the shell's loop — what [`sift_saved_searches`] then
/// answers with (D-130, D-152).
///
/// [`sift_request_counts`] in every respect but what is read, and asked at the same moments. It
/// is a call of its own because the two do not take the same time: a folder's count is a row,
/// and a saved search can pass over a mailbox, so folders waiting for this would be drawn when
/// the slowest search ended.
///
/// `Failed` means a store refused at least one of them, which keeps the count it had, as
/// [`sift_request_counts`] says. A search whose account or folder is gone is not a failure: it is
/// read, and found to have nothing to count.
///
/// Each count is the local search alone, read to L-43. The server is never asked and nothing is
/// armed, so a smart folder costs no wakeup of its own.
///
/// # Safety
/// As [`sift_request_counts`].
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_request_saved_search_counts(
    app: *mut SiftApp,
    callback: SiftAnswerCallback,
    context: *mut c_void,
    ticket: *mut u64,
) -> SiftStatus {
    unsafe {
        guard_out(ticket, || {
            layer(app)?.request_saved_search_counts(super::accounts::counted(callback, context))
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
            layer(app)?.save_search(
                borrowed(name, name_len)?,
                borrowed(query, query_len)?,
                account.anchor(),
                folder_of(folder),
            )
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
    // SAFETY: the caller's obligation.
    guard(|| unsafe {
        layer(app)?.edit_saved_search(
            id,
            borrowed(name, name_len)?,
            borrowed(query, query_len)?,
            account.anchor(),
            folder_of(folder),
        )
    })
}

/// FR-44 — forget a saved search. Nothing in any mailbox changes, and one already gone is not
/// an error.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_remove_saved_search(app: *mut SiftApp, id: i64) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app) }?.remove_saved_search(id))
}

/// FR-44 — move a saved search to place `to` in the order, counted from zero, the others
/// closing up around it. A place past the end is the end.
///
/// # Safety
/// `app` must be valid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn sift_move_saved_search(app: *mut SiftApp, id: i64, to: u32) -> SiftStatus {
    // SAFETY: the caller's obligation.
    guard(|| unsafe { layer(app) }?.move_saved_search(id, to as usize))
}

impl SiftSavedSearch<'static> {
    fn of(s: &'static CountedSearch) -> Self {
        Self {
            id: s.id,
            name: SiftStr::new(&s.name),
            query: SiftStr::new(&s.query),
            account: SiftId::from_u128(s.account.map_or(0, |a| a.as_u128())),
            folder: s.folder.unwrap_or(0),
            matches: s.count.map_or(0, |c| c.matches),
            more: u8::from(s.count.is_some_and(|c| c.more)),
            uncounted: u8::from(s.count.is_none()),
        }
    }
}
