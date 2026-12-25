//! The journal's intent rows: read back at open, and brought into line with each settle.

use sift_foundation::identity::LocalId;
use sift_mutations::intent::{Intent, State};
use sift_mutations::queue::Queue;

/// Make what became of these intents durable: each the queue no longer holds — the provider
/// applied it or refused it, or its message is gone — leaves the journal, and each it still
/// holds is written with the state it now has (#335).
///
/// Without this an intent stays `Issued` in the journal however it ended, and a restart moves
/// it to `Reconciling` and sends it again: every write ever applied, asked for once more on
/// every launch, over whatever changed at the server since.
///
/// # Errors
/// The journal refused the transaction. The queue in memory is already right, and the rows
/// left `Issued` are answered at the next open as D-85 answers a crash.
pub(crate) fn record_settled(
    journal: &rusqlite::Connection,
    ids: &[u128],
    queue: &Queue,
) -> Result<(), String> {
    let transaction = journal.unchecked_transaction().map_err(|e| e.to_string())?;
    for id in ids {
        let key = id.to_be_bytes().to_vec();
        match queue.entries().iter().find(|q| q.id == *id) {
            Some(q) => transaction.execute(
                "UPDATE intent SET state = ?2 WHERE id = ?1",
                rusqlite::params![key, q.state.name()],
            ),
            None => transaction.execute("DELETE FROM intent WHERE id = ?1", [key]),
        }
        .map_err(|e| e.to_string())?;
    }
    transaction.commit().map_err(|e| e.to_string())
}

/// Record a stopped intent a person asked to be tried again — D-85.
///
/// # Errors
/// The journal refused, or does not hold the row.
pub(crate) fn record_retried(
    journal: &rusqlite::Connection,
    again: &sift_mutations::intent::Queued,
) -> Result<(), String> {
    let changed = journal
        .execute(
            "UPDATE intent SET state = ?2, attempt_count = ?3, expires_millis = ?4,
                               per_message_seq = ?5
             WHERE id = ?1",
            rusqlite::params![
                again.id.to_be_bytes().to_vec(),
                again.state.name(),
                again.attempts,
                i64::try_from(again.expires_millis).unwrap_or(i64::MAX),
                i64::try_from(again.sequence).unwrap_or(i64::MAX),
            ],
        )
        .map_err(|e| e.to_string())?;
    if changed == 1 {
        Ok(())
    } else {
        Err("the journal does not hold it".to_owned())
    }
}

/// Take an intent's row out — before the queue lets go of it, so a refusal leaves both.
///
/// # Errors
/// The journal refused.
pub(crate) fn forget(journal: &rusqlite::Connection, id: u128) -> Result<(), String> {
    journal
        .execute(
            "DELETE FROM intent WHERE id = ?1",
            [id.to_be_bytes().to_vec()],
        )
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Read a journal's intents back, for [`Queue::restore`].
///
/// **The only place in the product that reads an intent back from disk.** Before this the two
/// `SELECT … FROM intent` statements in the workspace were both inside a `#[cfg(test)]` block,
/// which is why nothing failed: the queue was never rebuilt, and no test asked it to be.
pub(crate) fn read_intents(
    journal: &rusqlite::Connection,
) -> Result<Vec<sift_mutations::queue::Restored>, String> {
    let mut statement = journal
        .prepare(
            "SELECT id, undo_group, message_id, operation, parameter, state,
                    attempt_count, created_millis, per_message_seq, expires_millis
             FROM intent WHERE state != 'Settled' ORDER BY message_id, per_message_seq",
        )
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| {
            let id: Vec<u8> = r.get(0)?;
            let undo_group: Option<Vec<u8>> = r.get(1)?;
            let message: Vec<u8> = r.get(2)?;
            let operation: String = r.get(3)?;
            let parameter: Option<String> = r.get(4)?;
            let state: String = r.get(5)?;
            Ok((
                id,
                undo_group,
                message,
                operation,
                parameter,
                state,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })
        .map_err(|e| e.to_string())?;

    let mut out = Vec::new();
    for row in rows {
        let (
            id,
            undo_group,
            message,
            operation,
            parameter,
            state,
            attempts,
            created,
            sequence,
            expires,
        ) = row.map_err(|e| e.to_string())?;
        let bytes: [u8; 16] = message
            .as_slice()
            .try_into()
            .map_err(|_| "a message identity is not 16 bytes".to_owned())?;

        // NFR-48: an operation this build does not recognise is **quarantined** — held, shown,
        // and executable by a later build. Dropping it would lose a gesture; guessing at it
        // would perform one the user did not ask for. A state it does not know is the same:
        // what happened to the intent is unread, so nothing may put it back in play.
        let known = State::from_name(&state);
        let (intent, recognised, state) = match Intent::from_parts(&operation, parameter.as_deref())
        {
            Some(intent) => (intent, known.name() == state, known),
            None => (Intent::Archive, false, State::Quarantined),
        };

        out.push(sift_mutations::queue::Restored {
            id: be_u128(&id),
            undo_group: undo_group.as_deref().map(be_u128),
            message: LocalId::from_bytes(bytes),
            intent,
            recognised,
            state,
            attempts: u32::try_from(attempts).unwrap_or(u32::MAX),
            created_millis: u64::try_from(created).unwrap_or(0),
            expires_millis: u64::try_from(expires).unwrap_or(u64::MAX),
            sequence: u64::try_from(sequence).unwrap_or(0),
        });
    }
    Ok(out)
}

/// The highest identifier a journal holds, as an intent or as an undo group — what the
/// application's counter must start past (#351).
///
/// **Every row, settled ones included.** A settled row is not restored, but it is still a row,
/// and an identifier it holds is one the `intent.id` key would refuse a second time. Read in
/// Rust rather than as SQL's `max`, which orders blobs by their bytes and so is right only for
/// as long as every row was written at full width.
///
/// # Errors
/// The journal refused the read.
pub(crate) fn highest_identifier(journal: &rusqlite::Connection) -> Result<u128, String> {
    let mut statement = journal
        .prepare("SELECT id, undo_group FROM intent")
        .map_err(|e| e.to_string())?;
    let rows = statement
        .query_map([], |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut highest = 0;
    for row in rows {
        let (id, group) = row.map_err(|e| e.to_string())?;
        highest = highest
            .max(be_u128(&id))
            .max(group.as_deref().map_or(0, be_u128));
    }
    Ok(highest)
}

fn be_u128(bytes: &[u8]) -> u128 {
    let mut out = [0u8; 16];
    let n = bytes.len().min(16);
    out[16 - n..].copy_from_slice(&bytes[..n]);
    u128::from_be_bytes(out)
}
