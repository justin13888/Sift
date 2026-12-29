//! What each entry of the full-text table matching an expression is credited, read off the index
//! in one pass (#380).
//!
//! D-79 credits a match by the field it is in. Asked as one statement per field, the index reads
//! and merges every entry a term names once for each field, and that reading is most of a
//! keystroke. The entries say which columns they are in, so one reading answers for every field.
//! The engine has no function that hands that over, so this adds one.
//!
//! The function takes the entries itself rather than answering a row for each: a common prefix
//! names most of a mailbox, and handing over each of those rows costs about what finding it did.
//! The statement therefore answers no rows at all, and what it found is in the list the caller
//! lent it.

use rusqlite::{Connection, ffi};
use std::ffi::{CStr, c_int, c_void};

/// The table's columns.
pub const COLUMNS: usize = 6;

/// What the statement is lent: the credit of each column, and the entries found so far.
struct Found {
    credits: [u8; COLUMNS],
    /// The credit of every entry, where it does not depend on the column.
    always: Option<u8>,
    entries: Vec<(i64, u8)>,
}

/// The type the engine holds the lent pointer under, so nothing else can be passed for it.
const FOUND: &CStr = c"sift_found";

/// Every entry matching `expression`, ascending, each with the credits of the columns it matched
/// in, joined bit by bit.
///
/// # Errors
/// The store refused, or the expression is not one the index can read.
pub fn credited(
    conn: &Connection,
    expression: &str,
    credits: [u8; COLUMNS],
) -> rusqlite::Result<Vec<(i64, u8)>> {
    let mut found = Found {
        credits,
        always: credits
            .iter()
            .all(|c| *c == credits[0])
            .then_some(credits[0]),
        entries: Vec::new(),
    };
    let length = c_int::try_from(expression.len())
        .map_err(|_| super::refused(ffi::SQLITE_TOOBIG, "the expression is too long"))?;
    // SAFETY: the handle is the connection's own and outlives the statement, which is finalized
    // before this returns on every path. The expression and `found` outlive the statement, so
    // binding both without a copy or a destructor is sound, and the function below is the only
    // reader of the pointer, while the statement is stepped and nothing else touches `found`.
    let (rc, message) = unsafe {
        let db = conn.handle();
        let mut stmt: *mut ffi::sqlite3_stmt = core::ptr::null_mut();
        let sql = c"SELECT 1 FROM message_text WHERE message_text MATCH ?1
                    AND sift_credit(message_text, ?2) ORDER BY rowid";
        let mut rc =
            ffi::sqlite3_prepare_v2(db, sql.as_ptr(), -1, &raw mut stmt, core::ptr::null_mut());
        if rc == ffi::SQLITE_OK {
            rc = ffi::sqlite3_bind_text(
                stmt,
                1,
                expression.as_ptr().cast(),
                length,
                ffi::SQLITE_STATIC(),
            );
        }
        if rc == ffi::SQLITE_OK {
            rc = ffi::sqlite3_bind_pointer(
                stmt,
                2,
                (&raw mut found).cast::<c_void>(),
                FOUND.as_ptr(),
                None,
            );
        }
        if rc == ffi::SQLITE_OK {
            rc = ffi::sqlite3_step(stmt);
        }
        let message = (rc != ffi::SQLITE_DONE).then(|| {
            CStr::from_ptr(ffi::sqlite3_errmsg(db))
                .to_string_lossy()
                .into_owned()
        });
        ffi::sqlite3_finalize(stmt);
        (rc, message)
    };
    match message {
        None => Ok(found.entries),
        Some(message) => Err(super::refused(rc, &message)),
    }
}

/// Register the function on the connection `api` was handed out for.
pub(super) fn register(api: *mut ffi::fts5_api) -> rusqlite::Result<()> {
    // SAFETY: `api` was handed out by the engine for a live connection. The name is a static C
    // string, and the function takes no context, so nothing needs to outlive this call.
    let rc = unsafe {
        let Some(create) = (*api).xCreateFunction else {
            return Err(super::refused(
                ffi::SQLITE_ERROR,
                "no full-text function registration",
            ));
        };
        create(
            api,
            c"sift_credit".as_ptr(),
            core::ptr::null_mut(),
            Some(credit),
            None,
        )
    };
    if rc == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(super::refused(rc, "the full-text function was refused"))
    }
}

/// Take the current row into the lent list, and answer that it is not wanted as a row.
unsafe extern "C" fn credit(
    api: *const ffi::Fts5ExtensionApi,
    row: *mut ffi::Fts5Context,
    out: *mut ffi::sqlite3_context,
    count: c_int,
    values: *mut *mut ffi::sqlite3_value,
) {
    // SAFETY: the engine passes its own live API, row, result context and `count` values. The
    // pointer is read back only under the type it was bound with, which only `credited` binds,
    // and `credited` holds what it points at for as long as the statement is stepped.
    unsafe {
        let found = if count == 1 {
            ffi::sqlite3_value_pointer(*values, FOUND.as_ptr()).cast::<Found>()
        } else {
            core::ptr::null_mut()
        };
        let (Some(rowid), Some(phrases), Some(first), Some(next)) = (
            (*api).xRowid,
            (*api).xPhraseCount,
            (*api).xPhraseFirstColumn,
            (*api).xPhraseNextColumn,
        ) else {
            ffi::sqlite3_result_error_code(out, ffi::SQLITE_ERROR);
            return;
        };
        let Some(found) = found.as_mut() else {
            ffi::sqlite3_result_error_code(out, ffi::SQLITE_MISUSE);
            return;
        };
        let mut earned = found.always.unwrap_or(0);
        if found.always.is_none() {
            for phrase in 0..phrases(row) {
                let mut at = ffi::Fts5PhraseIter {
                    a: core::ptr::null(),
                    b: core::ptr::null(),
                };
                let mut column: c_int = -1;
                let rc = first(row, phrase, &raw mut at, &raw mut column);
                if rc != ffi::SQLITE_OK {
                    ffi::sqlite3_result_error_code(out, rc);
                    return;
                }
                while let Ok(named) = usize::try_from(column) {
                    earned |= found.credits.get(named).copied().unwrap_or(0);
                    next(row, &raw mut at, &raw mut column);
                }
            }
        }
        found.entries.push((rowid(row), earned));
        ffi::sqlite3_result_int(out, 0);
    }
}
