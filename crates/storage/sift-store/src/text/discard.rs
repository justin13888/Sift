//! Discarding an index the account no longer reads, in L-44's steps (#495).
//!
//! The engine drops an index by reading every page of it, so dropping the one a rebuild
//! replaced took longer than any other step and grew with the account. It is renamed out of the
//! way instead, which reads none of it, and what it holds is deleted a step at a time.
//!
//! What is left is the table's own existence: while [`LEFT`] is in the schema a discard is owed,
//! so one a quit, a crash or a full disk interrupts goes on from the rows still there. Nothing
//! asks it a question from the moment it is renamed, and nothing keeps it. A message deleted
//! meanwhile leaves the text it had there until the discard reaches it.

use super::REBUILD_STEP;
use rusqlite::Connection;

/// The name an index is discarded under.
const LEFT: &str = "message_text_old";

/// The engine's own tables under [`LEFT`] whose rows are deleted a step at a time: the text of
/// each entry, a row an entry, and the index of it, a row a page. The others hold a few bytes
/// for each of those rows and go with the table itself.
const ROWS: [&str; 2] = ["message_text_old_content", "message_text_old_data"];

/// Whether an index is still being discarded.
pub(super) fn left(conn: &Connection) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = ?1)",
        [LEFT],
        |r| r.get(0),
    )
}

/// Begin discarding `table`, inside the caller's transaction. The caller has seen that no other
/// is being discarded ([`left`]) and that no trigger names `table`.
///
/// One that a single step would empty is dropped here, so an account that holds next to nothing
/// is left owing nothing.
pub(super) fn begin(tx: &Connection, table: &str) -> rusqlite::Result<()> {
    tx.execute_batch(&format!("ALTER TABLE {table} RENAME TO {LEFT};"))?;
    let mut small = true;
    for rows in ROWS {
        small &= tx.query_row(
            &format!("SELECT count(*) <= ?1 FROM (SELECT 1 FROM {rows} LIMIT ?1 + 1)"),
            [bound()],
            |r| r.get::<_, bool>(0),
        )?;
    }
    if small { end(tx) } else { Ok(()) }
}

/// Delete at most [`REBUILD_STEP`] rows of what is left, inside the caller's transaction, and
/// the table with the last of them.
pub(super) fn step(tx: &Connection) -> rusqlite::Result<()> {
    let mut most = bound();
    for rows in ROWS {
        while most > 0 {
            let first: Option<i64> =
                tx.query_row(&format!("SELECT min(id) FROM {rows}"), [], |r| r.get(0))?;
            let Some(first) = first else { break };
            // By a range of numbers rather than by a count, which would read the rows to find
            // where to stop and again to delete them. Where numbers are missing the range holds
            // fewer rows than it could, and the loop takes the next one.
            let deleted = tx.execute(
                &format!("DELETE FROM {rows} WHERE id >= ?1 AND id < ?2"),
                [first, first.saturating_add(most)],
            )?;
            if deleted == 0 {
                break;
            }
            most -= i64::try_from(deleted).unwrap_or(most);
        }
    }
    if most > 0 { end(tx) } else { Ok(()) }
}

fn end(tx: &Connection) -> rusqlite::Result<()> {
    tx.execute_batch(&format!("DROP TABLE {LEFT};"))
}

fn bound() -> i64 {
    i64::try_from(REBUILD_STEP).unwrap_or(i64::MAX)
}
