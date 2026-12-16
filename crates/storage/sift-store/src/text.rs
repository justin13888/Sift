//! D-5, D-81 — D-81's tokenizer, registered with the engine's full-text extension.
//!
//! # Why the engine runs Sift's tokenizer rather than its own
//!
//! D-5 puts the index inside the embedded database so it cannot drift from the messages. D-81
//! then fixes what tokenization means: Unicode word segmentation, diacritic folding, the
//! normalization form NFR-54 applies, and a trigram index **required** for the scripts word
//! segmentation cannot segment. The engine's built-in tokenizers each do part of that — and
//! none of them does the trigram half scoped to those scripts, which is the difference between
//! search working in Japanese and returning nothing.
//!
//! So the table is declared over a tokenizer named [`TOKENIZER`], and this registers
//! [`sift_index::ingest::tokenize_spanned`] under that name on every connection. The engine
//! then calls the same function for the text it stores and for every query it is asked, so
//! what was indexed and what is looked up are one reading of the text rather than two.
//!
//! A connection without the registration cannot read or write the table at all — the engine
//! refuses with "no such tokenizer" rather than guessing — which is why [`register`] runs
//! in the one place every account connection passes through, before the schema is touched.
//!
//! # When the reading changes (D-80)
//!
//! "One reading" holds only within a build. The engine stores the tokens each document produced
//! when it was written, so a build that reads text differently — [`TOKENIZER_VERSION`] moved —
//! asks the old entries its new questions, and a match that should exist does not, with no
//! error anywhere. The store records the version its index was built with ([`built_with`]); an
//! account whose record is behind is [`stale`], and [`rebuild`] re-reads every entry from the
//! text the index itself stores — D-80's reason for storing it — with no resynchronization
//! (NFR-18) and nothing derived dropped (D-32).
//!
//! A write to a stale index is harmless rather than safe: the engine removes an entry's tokens
//! by re-reading its stored text with the running tokenizer, so it may remove tokens the entry
//! never had and leave the ones it did. The rebuild discards the whole token index and reads
//! every entry again, which is what makes the writes made before it immaterial.

use rusqlite::{Connection, ffi};
pub use sift_index::ingest::TOKENIZER_VERSION;
use sift_index::ingest::Token;
use std::ffi::{c_char, c_int, c_void};
use std::ops::Range;

/// The name the full-text table is declared with.
pub const TOKENIZER: &str = "sift";

/// One reading of text: what the engine calls for every document and every query.
type Read = fn(&str) -> Vec<(Token, Range<usize>)>;

/// A registered reading. The engine holds a pointer to it as the tokenizer instance, so it
/// lives as long as the process.
pub(crate) struct Reader(pub(crate) Read);

/// D-81's reading, at [`TOKENIZER_VERSION`].
static CURRENT: Reader = Reader(sift_index::ingest::tokenize_spanned);

/// Register D-81's tokenizer on a connection.
///
/// # Errors
/// The engine was built without its full-text extension, or refused the registration.
pub fn register(conn: &Connection) -> rusqlite::Result<()> {
    register_reader(conn, &CURRENT)
}

/// The version of the reading the account's index was built with.
///
/// # Errors
/// The store refused, or it predates the record ([`crate::schema::STORE_MIGRATION_V7`]).
pub fn built_with(conn: &Connection) -> rusqlite::Result<u32> {
    conn.query_row(
        "SELECT tokenizer_version FROM text_index WHERE id = 0",
        [],
        |r| r.get(0),
    )
}

/// Whether the account's index was built by a reading other than the running one, and owes a
/// [`rebuild`] before a query can trust it.
///
/// # Errors
/// As [`built_with`].
pub fn stale(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(built_with(conn)? != TOKENIZER_VERSION)
}

/// Record that the index was built by the running reading — for an index this build created,
/// whose every entry it wrote itself.
///
/// # Errors
/// The store refused.
pub fn stamp(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "UPDATE text_index SET tokenizer_version = ?1 WHERE id = 0",
        [TOKENIZER_VERSION],
    )
    .map(drop)
}

/// Re-read every entry of the account's index with the running reading, from the text the
/// index stores, and record that it was.
///
/// One transaction: an interruption leaves the old index and the old record together, and the
/// next open owes the rebuild again rather than trusting half of one. Envelope fields, body
/// text and attachment names all survive, because they are the stored text being re-read.
///
/// **Unbounded in time.** Its length grows with the account's indexed text, and whoever holds
/// the connection holds it throughout. Nothing calls it while [`TOKENIZER_VERSION`] is the first
/// reading, and a test holds the version there until the cost is measured on the reference rig
/// or the rebuild is divided into steps.
///
/// # Errors
/// The store refused; nothing was changed.
pub fn rebuild(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO message_text (message_text) VALUES ('rebuild')",
        [],
    )?;
    stamp(&tx)?;
    tx.commit()
}

/// Register `reader` under [`TOKENIZER`] — the running reading, or in a test another one.
pub(crate) fn register_reader(conn: &Connection, reader: &'static Reader) -> rusqlite::Result<()> {
    let api = fts5_api(conn)?;
    let mut module = ffi::fts5_tokenizer {
        xCreate: Some(x_create),
        xDelete: Some(x_delete),
        xTokenize: Some(x_tokenize),
    };
    // SAFETY: `api` was handed out by the engine for this connection and lives as long as it.
    // `xCreateTokenizer` copies the module structure before returning, so a stack value is
    // enough; the name is a static C string. The context is a `'static` reader, which the
    // engine only hands back to `x_create`, and nothing ever writes through it.
    let rc = unsafe {
        let Some(create) = (*api).xCreateTokenizer else {
            return Err(refused(ffi::SQLITE_ERROR, "no tokenizer registration"));
        };
        create(
            api,
            c"sift".as_ptr(),
            core::ptr::from_ref(reader).cast_mut().cast::<c_void>(),
            &raw mut module,
            None,
        )
    };
    if rc == ffi::SQLITE_OK {
        Ok(())
    } else {
        Err(refused(rc, "the tokenizer was refused"))
    }
}

fn refused(code: c_int, message: &str) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some(message.to_owned()))
}

/// The extension's API pointer, which the engine hands out through a pointer-typed binding.
fn fts5_api(conn: &Connection) -> rusqlite::Result<*mut ffi::fts5_api> {
    let mut api: *mut ffi::fts5_api = std::ptr::null_mut();
    // SAFETY: the handle is the connection's own and outlives the statement, which is
    // finalized before this returns on every path. The pointer binding writes one pointer into
    // `api`, which is live for the whole step.
    unsafe {
        let db = conn.handle();
        let mut stmt: *mut ffi::sqlite3_stmt = std::ptr::null_mut();
        let sql = c"SELECT fts5(?1)";
        let rc = ffi::sqlite3_prepare_v2(db, sql.as_ptr(), -1, &raw mut stmt, std::ptr::null_mut());
        if rc != ffi::SQLITE_OK {
            return Err(refused(rc, "the full-text extension is absent"));
        }
        ffi::sqlite3_bind_pointer(
            stmt,
            1,
            (&raw mut api).cast::<c_void>(),
            c"fts5_api_ptr".as_ptr(),
            None,
        );
        ffi::sqlite3_step(stmt);
        ffi::sqlite3_finalize(stmt);
    }
    if api.is_null() {
        return Err(refused(
            ffi::SQLITE_ERROR,
            "the full-text extension is absent",
        ));
    }
    Ok(api)
}

/// The tokenizer holds no state of its own, so every instance is the registered [`Reader`]
/// itself — the context the registration passed.
unsafe extern "C" fn x_create(
    context: *mut c_void,
    _arguments: *mut *const c_char,
    _count: c_int,
    out: *mut *mut ffi::Fts5Tokenizer,
) -> c_int {
    if context.is_null() {
        return ffi::SQLITE_MISUSE;
    }
    // SAFETY: the engine passes a valid out-pointer, and `context` is the `'static` reader
    // `register_reader` passed.
    unsafe {
        *out = context.cast::<ffi::Fts5Tokenizer>();
    }
    ffi::SQLITE_OK
}

unsafe extern "C" fn x_delete(_tokenizer: *mut ffi::Fts5Tokenizer) {}

type Emit = unsafe extern "C" fn(
    context: *mut c_void,
    flags: c_int,
    token: *const c_char,
    length: c_int,
    start: c_int,
    end: c_int,
) -> c_int;

unsafe extern "C" fn x_tokenize(
    tokenizer: *mut ffi::Fts5Tokenizer,
    context: *mut c_void,
    _flags: c_int,
    text: *const c_char,
    length: c_int,
    emit: Option<Emit>,
) -> c_int {
    let Some(emit) = emit else {
        return ffi::SQLITE_MISUSE;
    };
    if tokenizer.is_null() {
        return ffi::SQLITE_MISUSE;
    }
    // SAFETY: every instance is the `'static` reader `x_create` handed out, read and never
    // written.
    let read = unsafe { (*tokenizer.cast::<Reader>()).0 };
    let bytes: &[u8] = match usize::try_from(length) {
        Ok(0) | Err(_) => &[],
        // SAFETY: the engine passes `length` readable bytes at `text`.
        Ok(n) if !text.is_null() => unsafe { std::slice::from_raw_parts(text.cast::<u8>(), n) },
        Ok(_) => &[],
    };
    // A panic must not unwind into C. The tokenizer is written not to panic on any input — its
    // own tests feed it hostile text — and this is what makes that a fault rather than
    // undefined behaviour if it ever does.
    let Ok(tokens) = std::panic::catch_unwind(|| read(&String::from_utf8_lossy(bytes))) else {
        return ffi::SQLITE_ERROR;
    };
    let clamp = |offset: usize| c_int::try_from(offset.min(bytes.len())).unwrap_or(length);
    for (token, span) in tokens {
        let Ok(size) = c_int::try_from(token.text.len()) else {
            continue;
        };
        // SAFETY: the callback and its context are the engine's own, and the token's bytes
        // are live for the duration of the call, which is all the engine asks.
        let rc = unsafe {
            emit(
                context,
                0,
                token.text.as_ptr().cast::<c_char>(),
                size,
                clamp(span.start),
                clamp(span.end),
            )
        };
        if rc != ffi::SQLITE_OK {
            return rc;
        }
    }
    ffi::SQLITE_OK
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> Connection {
        let conn = Connection::open_in_memory().expect("open");
        register(&conn).expect("register");
        conn.execute_batch(
            "CREATE VIRTUAL TABLE t USING fts5(body, tokenize = 'sift');
             INSERT INTO t (rowid, body) VALUES
                (1, 'Le café est fermé'),
                (2, '東京都の天気予報です'),
                (3, 'don''t stop');",
        )
        .expect("table");
        conn
    }

    fn hits(conn: &Connection, expression: &str) -> Vec<i64> {
        let mut stmt = conn
            .prepare("SELECT rowid FROM t WHERE t MATCH ?1 ORDER BY rowid")
            .expect("prepare");
        stmt.query_map([expression], |r| r.get(0))
            .expect("query")
            .collect::<Result<_, _>>()
            .expect("rows")
    }

    #[test]
    fn the_engine_reads_text_the_way_d81_does() {
        let conn = table();
        // Diacritic folding, both directions.
        assert_eq!(hits(&conn, "\"cafe\""), vec![1]);
        assert_eq!(hits(&conn, "\"FERME\""), vec![1]);
        // A substring of an unsegmentable run, by its trigrams.
        assert_eq!(hits(&conn, "\"天気予報\""), vec![2]);
        assert_eq!(hits(&conn, "\"京都\"*"), vec![2]);
        // An apostrophe is inside a word, not between two.
        assert_eq!(hits(&conn, "\"don't\""), vec![3]);
        assert!(hits(&conn, "\"stop don't\"").is_empty());
    }

    #[test]
    fn a_decomposed_query_finds_a_composed_document() {
        // NFR-54's form on both sides: the same string composed and decomposed is one word.
        let conn = table();
        assert_eq!(hits(&conn, "\"ferme\u{0301}\""), vec![1]);
    }

    #[test]
    fn the_reading_is_not_moved_until_its_rebuild_is_measured_or_bounded() {
        // A bump makes every account's next fire run [`rebuild`]: one statement, under the
        // application's lock that the shell's actions also take, for as long as it lasts. That
        // has been measured only on the interim rig (`account::tests::rebuild_cost`), which
        // passes no gate. Before the first bump, measure it on the reference rig (Q-10), or
        // divide it into steps that let go of the lock between them.
        assert_eq!(
            TOKENIZER_VERSION, 1,
            "a new reading rebuilds every index under the lock: measure or bound the rebuild first"
        );
    }

    #[test]
    fn a_connection_without_the_tokenizer_is_refused_rather_than_guessing() {
        let conn = Connection::open_in_memory().expect("open");
        assert!(
            conn.execute_batch("CREATE VIRTUAL TABLE t USING fts5(body, tokenize = 'sift')")
                .is_err()
        );
    }
}
