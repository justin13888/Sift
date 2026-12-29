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
//! account whose record is behind is [`stale`], and [`rebuild_step`] re-reads every entry from
//! the text the index itself stores — D-80's reason for storing it — with no resynchronization
//! (NFR-18) and nothing derived dropped (D-32).
//!
//! **The same rebuild declares the index as the running build does (#380).** What the engine
//! keeps beside the entries — here, the lists for short prefixes — is fixed when the table is
//! created, so an index created another way is filled again under the running declaration. That
//! one is [`owed`] a rebuild without being stale: it reads text as this build does, and answers
//! every query as fully and more slowly. The steps also enter each message in
//! `message_text_order`, which a search walks once the index is [`declared`] this way.
//!
//! # Why the rebuild is a second index filled in steps (#339)
//!
//! Whoever holds the connection holds it for as long as a statement runs, and the application
//! holds its lock across every store call — so a rebuild in one statement stalls every shell
//! action for as long as the account's text takes to read. The rebuild is therefore divided
//! into steps of at most [`REBUILD_STEP`] entries (L-44), each its own transaction, which a
//! caller takes one hold at a time.
//!
//! It cannot be done to the live index piecewise. The engine removes an entry's tokens by
//! re-reading its stored text with the running tokenizer, so rewriting an entry written by
//! another reading removes tokens it never had and leaves the ones it did. Instead a second
//! index, `message_text_next`, is filled from the live one's stored text in rowid order, and
//! swapped in for it in the step that copies the last entry. Until then the live index answers
//! every query and the record stays behind, so search keeps saying a stale index is being
//! rebuilt.
//!
//! **The writes made meanwhile are carried into the second index**, so the swap loses none:
//! triggers that exist only while a rebuild is under way copy an entry's insertion, envelope
//! update and deletion into it, and [`write_body`] copies the body written at first fetch. Only
//! entries the rebuild has already passed are carried; the rest are read from the live index
//! when the rebuild reaches them, by which time they hold the write.
//!
//! **Resumable across restarts**, because the second index, its triggers and the rowid the
//! rebuild has reached are all in the store: the next step carries on from there. A rebuild
//! begun for a reading that is no longer the running one is discarded and begun again.
//!
//! **What is replaced is discarded in steps too (#495)**, the old index after the swap and an
//! abandoned second one before the rebuild begins again: dropping an index reads all of it, which
//! was by far the longest step. A rebuild is [`owed`] until nothing of either is left, and no
//! third index is ever begun beside two.

use rusqlite::{Connection, ffi};
pub use sift_index::ingest::TOKENIZER_VERSION;
use sift_index::ingest::Token;
use std::ffi::{c_char, c_int, c_void};
use std::ops::Range;

mod credited;
mod discard;

pub use credited::{COLUMNS, credited};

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

/// How the running build declares the full-text table beyond its columns and tokenizer.
///
/// `prefix`: a list of its own for each first character and first two, which a keystroke of one
/// or two characters reads instead of merging every word under it (#380). `columnsize`: no
/// table of field lengths, which only the engine's own scoring reads and D-79 does not use.
const DECLARED: &str = "prefix = '1 2', columnsize = 0";

/// Whether the full-text table is declared as the running build would declare it. One that is
/// not answers every query as well, more slowly.
///
/// # Errors
/// The store refused.
pub fn declared(conn: &Connection) -> rusqlite::Result<bool> {
    declares(conn, "message_text")
}

fn declares(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT instr(sql, ?2) > 0 FROM sqlite_schema WHERE type = 'table' AND name = ?1",
        [table, DECLARED],
        |r| r.get(0),
    )
}

/// Whether the account's index owes a [`rebuild_step`]: built by another reading, declared
/// another way, or rebuilt with the one it replaced not yet wholly discarded.
///
/// # Errors
/// As [`built_with`].
pub fn owed(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(stale(conn)? || !declared(conn)? || discard::left(conn)?)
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

/// L-44: the most index entries one [`rebuild_step`] re-reads, or rows of a replaced index it
/// discards, in its one hold of the application's lock.
pub const REBUILD_STEP: usize = sift_foundation::limits::L44_REBUILD_STEP_ENTRIES as usize;

/// What one [`rebuild_step`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rebuild {
    /// Nothing was owed.
    Current,
    /// `copied` entries were re-read into the second index, or part of a replaced index was
    /// discarded, and more remains to do. [`stale`] says which reading answers meanwhile.
    Stepped { copied: usize },
    /// Nothing more is owed: the index is the running build's, and the one it replaced is gone.
    Finished { copied: usize },
}

/// The second index, where the rebuild has reached, and the triggers that carry the writes made
/// meanwhile into the entries it has passed. Idempotent, so a resumed rebuild runs it again.
///
/// The insertion and deletion triggers are on the key table rather than on the message row,
/// so they never depend on the order the engine runs two triggers on one table in: the key row
/// is written before the live entry and removed after it, and the envelope is read from the
/// message row itself.
const BEGIN: &str = r"
CREATE TABLE IF NOT EXISTS text_rebuild (
    id                  INTEGER PRIMARY KEY CHECK (id = 0),
    tokenizer_version   INTEGER NOT NULL,
    reached             INTEGER NOT NULL
) STRICT;

CREATE TRIGGER IF NOT EXISTS message_text_next_insert AFTER INSERT ON message_text_key
    WHEN new.docid <= (SELECT reached FROM text_rebuild WHERE id = 0)
BEGIN
    INSERT INTO message_text_next (rowid, subject, sender, recipients, snippet)
        SELECT new.docid, subject, sender, recipients, snippet
        FROM message WHERE id = new.message_id;
END;

CREATE TRIGGER IF NOT EXISTS message_text_next_envelope
    AFTER UPDATE OF subject, sender, recipients, snippet ON message
    WHEN old.subject IS NOT new.subject OR old.sender IS NOT new.sender
      OR old.recipients IS NOT new.recipients OR old.snippet IS NOT new.snippet
BEGIN
    UPDATE message_text_next
        SET subject = new.subject, sender = new.sender,
            recipients = new.recipients, snippet = new.snippet
        WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = new.id);
END;

CREATE TRIGGER IF NOT EXISTS message_text_next_delete AFTER DELETE ON message_text_key BEGIN
    DELETE FROM message_text_next WHERE rowid = old.docid;
END;
";

/// What a finished or abandoned rebuild leaves behind it, other than the second index.
const END: &str = r"
DROP TRIGGER IF EXISTS message_text_next_insert;
DROP TRIGGER IF EXISTS message_text_next_envelope;
DROP TRIGGER IF EXISTS message_text_next_delete;
DROP TABLE IF EXISTS text_rebuild;
";

/// Whether a rebuild is under way: begun, and the store still holding part of a second index
/// beside the live one, whichever of the two is to go. The room that takes is transient.
///
/// # Errors
/// The store refused.
pub fn rebuilding(conn: &Connection) -> rusqlite::Result<bool> {
    Ok(filling(conn)? || discard::left(conn)?)
}

/// Whether a second index is being filled: begun and not yet swapped in.
fn filling(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'text_rebuild')",
        [],
        |r| r.get(0),
    )
}

/// One step of re-reading the account's index with the running reading, from the text the
/// index stores: at most [`REBUILD_STEP`] entries, in one transaction.
///
/// The step that copies the last entry swaps the second index in for the live one and records
/// the running reading, in the same transaction, so a query reads either the old index whole or
/// the new one whole. The steps after it discard the one it replaced, at most as many rows at a
/// time ([`discard`]). An interruption anywhere leaves the rebuild where its last committed step
/// left it, still [`owed`], and the next step resumes there. Envelope fields, body text and
/// attachment names all survive, because they are the stored text being re-read.
///
/// # Errors
/// The store refused; the step changed nothing.
pub fn rebuild_step(conn: &Connection) -> rusqlite::Result<Rebuild> {
    let tx = conn.unchecked_transaction()?;
    if !owed(&tx)? {
        return Ok(Rebuild::Current);
    }
    let copied = if discard::left(&tx)? {
        // Before anything else is begun, so the store never holds three.
        discard::step(&tx)?;
        0
    } else if abandoned(&tx)? {
        tx.execute_batch(END)?;
        discard::begin(&tx, "message_text_next")?;
        0
    } else {
        copy(&tx)?
    };
    let outcome = if owed(&tx)? {
        Rebuild::Stepped { copied }
    } else {
        Rebuild::Finished { copied }
    };
    tx.commit()?;
    Ok(outcome)
}

/// Whether the second index under way was begun by a build that read text another way, or
/// declared the index another way.
fn abandoned(tx: &Connection) -> rusqlite::Result<bool> {
    if !filling(tx)? {
        return Ok(false);
    }
    let building: u32 = tx.query_row(
        "SELECT tokenizer_version FROM text_rebuild WHERE id = 0",
        [],
        |r| r.get(0),
    )?;
    Ok(building != TOKENIZER_VERSION || !declares(tx, "message_text_next")?)
}

/// Copy the next entries into the second index, begun here where none is under way, and swap it
/// in with the last of them. Answers how many were copied.
fn copy(tx: &Connection) -> rusqlite::Result<usize> {
    tx.execute_batch(&format!(
        "CREATE VIRTUAL TABLE IF NOT EXISTS message_text_next USING fts5(
             subject, sender, recipients, snippet, body, attachments,
             tokenize = 'sift', {DECLARED}
         );"
    ))?;
    tx.execute_batch(BEGIN)?;
    tx.execute(
        "INSERT OR IGNORE INTO text_rebuild (id, tokenizer_version, reached) VALUES (0, ?1, 0)",
        [TOKENIZER_VERSION],
    )?;
    let reached: i64 = tx.query_row("SELECT reached FROM text_rebuild WHERE id = 0", [], |r| {
        r.get(0)
    })?;
    // The last entry of this step, where at least a whole step remains after `reached`.
    let last: Option<i64> = tx
        .query_row(
            "SELECT rowid FROM message_text WHERE rowid > ?1 ORDER BY rowid LIMIT 1 OFFSET ?2",
            [reached, i64::try_from(REBUILD_STEP - 1).unwrap_or(i64::MAX)],
            |r| r.get(0),
        )
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })?;
    let copied = tx.execute(
        "INSERT INTO message_text_next (rowid, subject, sender, recipients, snippet, body, attachments)
         SELECT rowid, subject, sender, recipients, snippet, body, attachments
         FROM message_text WHERE rowid > ?1 AND rowid <= ?2",
        [reached, last.unwrap_or(i64::MAX)],
    )?;
    if !declared(tx)? {
        // What the account held before the order did (#380). Once the index is declared as this
        // build does, every entry is in it and the triggers keep it.
        tx.execute(
            "INSERT OR IGNORE INTO message_text_order (received_at_millis, message_id, docid)
             SELECT m.received_at_millis, k.message_id, k.docid
             FROM message_text_key k JOIN message m ON m.id = k.message_id
             WHERE k.docid > ?1 AND k.docid <= ?2",
            [reached, last.unwrap_or(i64::MAX)],
        )?;
    }
    if let Some(last) = last {
        tx.execute("UPDATE text_rebuild SET reached = ?1 WHERE id = 0", [last])?;
    } else {
        tx.execute_batch(END)?;
        swap(tx)?;
        stamp(tx)?;
    }
    Ok(copied)
}

/// The triggers that keep the live index ([`crate::schema::STORE_MIGRATION_V3`]).
const LIVE_TRIGGERS: [&str; 3] = [
    "message_text_insert",
    "message_text_envelope",
    "message_text_delete",
];

/// Put the second index in the live one's place and begin discarding that one, inside the
/// caller's transaction.
///
/// The engine refuses to rename a table while a trigger names one that does not exist, and the
/// live index's triggers name the table being replaced. So they are set aside, exactly as the
/// schema holds them, and written again once the second index has the name they use.
fn swap(tx: &Connection) -> rusqlite::Result<()> {
    let mut kept = Vec::with_capacity(LIVE_TRIGGERS.len());
    for name in LIVE_TRIGGERS {
        let sql: String = tx.query_row(
            "SELECT sql FROM sqlite_schema WHERE type = 'trigger' AND name = ?1",
            [name],
            |r| r.get(0),
        )?;
        tx.execute_batch(&format!("DROP TRIGGER {name};"))?;
        kept.push(sql);
    }
    discard::begin(tx, "message_text")?;
    tx.execute_batch("ALTER TABLE message_text_next RENAME TO message_text;")?;
    for sql in kept {
        tx.execute_batch(&sql)?;
    }
    Ok(())
}

/// Every [`rebuild_step`] at once, on one hold of the connection — for a test, which has no
/// lock to let go of.
#[cfg(test)]
pub(crate) fn rebuild(conn: &Connection) -> rusqlite::Result<()> {
    while let Rebuild::Stepped { .. } = rebuild_step(conn)? {}
    Ok(())
}

/// Write the text a message's first fetch extracts — its body and its attachments' names — into
/// its index entry, and into the second index where a rebuild under way has already passed the
/// entry ([`rebuild_step`]). `body` and `attachments` are already normalized for the index.
///
/// Answers how many entries of the live index changed: none where the entry already held the
/// text, or the message has none.
///
/// # Errors
/// The store refused; neither index was changed.
pub fn write_body(
    conn: &Connection,
    message: &[u8],
    body: &str,
    attachments: &str,
) -> rusqlite::Result<usize> {
    conn.execute_batch("SAVEPOINT write_body")?;
    let written = (|| {
        let written = conn.execute(
            "UPDATE message_text SET body = ?2, attachments = ?3
             WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)
               AND (body IS NOT ?2 OR attachments IS NOT ?3)",
            rusqlite::params![message, body, attachments],
        )?;
        if written > 0 && filling(conn)? {
            conn.execute(
                "UPDATE message_text_next SET body = ?2, attachments = ?3
                 WHERE rowid = (SELECT docid FROM message_text_key WHERE message_id = ?1)",
                rusqlite::params![message, body, attachments],
            )?;
        }
        Ok(written)
    })();
    if written.is_err() {
        conn.execute_batch("ROLLBACK TO write_body")?;
    }
    conn.execute_batch("RELEASE write_body")?;
    written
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
        credited::register(api)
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
mod rebuild_cost;
#[cfg(test)]
mod rebuild_tests;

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
    fn a_connection_without_the_tokenizer_is_refused_rather_than_guessing() {
        let conn = Connection::open_in_memory().expect("open");
        assert!(
            conn.execute_batch("CREATE VIRTUAL TABLE t USING fts5(body, tokenize = 'sift')")
                .is_err()
        );
    }
}
