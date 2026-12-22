//! NFR-52 — the envelope-and-index budget, as one account's store measures and keeps it (#290).
//!
//! # What is measured
//!
//! **The account database's live pages, less what the body cache holds.** Live is every page
//! not on the free list, so a page an eviction freed stops counting at once even though the
//! file keeps its size for reuse. What is left is the message rows with their locations, tags
//! and threads, and the content-storing full-text index (D-80) with its trigrams (D-81) —
//! NFR-52's envelopes *and their index entries*, which is the thing L-20 bounds. The body
//! cache is NFR-14's and has its own budget, so its recorded bytes are taken out.
//!
//! Read from the database's own page counts rather than summed row by row: a sum over half a
//! million rows and their indexed text is a read of the whole store, and this is asked on
//! every backfill page.
//!
//! **Not acted on while D-81's rebuild is under way.** The rebuild fills a second index beside
//! the live one, so for its duration the pages count the index twice; the second copy goes the
//! moment it is swapped in. Evicting held history, or latching a backfill, to make room for it
//! would trade mail that is never walked again for space that is about to come back, so
//! neither the pass nor the latch acts until the rebuild is done. Its pages cannot be told
//! apart from the live index's without walking every page of the file.
//!
//! # Where the budget binds
//!
//! **D-53's backfill stops at it.** A backfill walks newest-first, so once the store is at its
//! budget everything the walk has still to reach is older than everything held — exactly what
//! eviction would take first. The walk is not abandoned, because the folder's cursor is the
//! one the delta resumes from afterwards and a walk that never ends never goes live; it goes
//! on listing, and the envelopes it would have fetched for mail it does not hold are not
//! asked for. That is latched on the folder, so an eviction that frees room does not restart
//! the walk into the mail it has just evicted. A cursor recovery is never latched: it is the
//! walk that finds what arrived while the cursor was dead, and it marks everything it finds
//! discovered (D-84), so passing over unheld mail there could pass over new mail.
//!
//! **Later ingest is evicted oldest-first**, a batch down to [`LOW_WATER`] of the budget, the
//! row and everything hanging off it in one transaction: its index entry by the store's own
//! trigger (D-5), and its locations, tags, cached body and authentication result by cascade.
//! Whatever the queue still names, and the message open in a reader, is spared (D-102).

use crate::ingest::IngestError;
use rusqlite::{Connection, OptionalExtension, params};
use sift_foundation::identity::LocalId;
use sift_provider::adapter::Cursor;
use std::collections::BTreeSet;

/// The fraction of the budget a pass evicts down to — D-102's hysteresis, the same mark the
/// body cache uses, and a hypothesis like every number here.
pub const LOW_WATER: f64 = 0.9;

/// One account's envelope-and-index bytes, as described above.
///
/// # Errors
/// The store refused a read.
pub fn envelope_bytes(store: &Connection) -> Result<u64, IngestError> {
    let number = |sql: &str| store.query_row(sql, [], |r| r.get::<_, i64>(0));
    let pages = number("PRAGMA page_count")?;
    let free = number("PRAGMA freelist_count")?;
    let size = number("PRAGMA page_size")?;
    let bodies = number("SELECT coalesce(sum(bytes), 0) FROM body_cache")?;
    let live = pages.saturating_sub(free).saturating_mul(size);
    Ok(live.saturating_sub(bodies).max(0).unsigned_abs())
}

/// How many messages one account holds — the entries its report counts.
///
/// # Errors
/// The store refused a read.
pub fn messages_held(store: &Connection) -> Result<u64, IngestError> {
    let n: i64 = store.query_row("SELECT count(*) FROM message", [], |r| r.get(0))?;
    Ok(n.max(0).unsigned_abs())
}

/// Whether this folder's backfill has reached `budget` — and, where it has only now, latch it.
///
/// Latched in `backfill_position`, D-53's record of where the walk stands, as the cursor the
/// budget stopped it at. Cleared when the walk reaches the end of history and by a cursor
/// recovery, which this never latches.
///
/// # Errors
/// The store refused a read or the write.
pub fn backfill_bound(
    store: &Connection,
    folder: i64,
    cursor: Option<&Cursor>,
    budget: u64,
) -> Result<bool, IngestError> {
    let row: Option<(String, Option<Vec<u8>>)> = store
        .query_row(
            "SELECT state, backfill_position FROM folder_sync_state WHERE folder_id = ?1",
            params![folder],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    match &row {
        Some((_, Some(_))) => return Ok(true),
        // Only a first walk, which is one with no state yet or one still backfilling.
        Some((state, None)) if !matches!(state.as_str(), "Unsynced" | "Backfilling") => {
            return Ok(false);
        }
        _ => {}
    }
    // Not while D-81's rebuild holds the index twice: the latch is never undone, so a walk
    // stopped by the transient second copy would never hold that history (module docs).
    if sift_store::text::rebuilding(store)? || envelope_bytes(store)? < budget {
        return Ok(false);
    }
    let at = cursor.map(|c| c.0.clone()).unwrap_or_default();
    store.execute(
        "INSERT INTO folder_sync_state (folder_id, state, backfill_position)
         VALUES (?1, 'Backfilling', ?2)
         ON CONFLICT(folder_id) DO UPDATE SET backfill_position = excluded.backfill_position",
        params![folder, at],
    )?;
    Ok(true)
}

/// What one eviction pass did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Evicted {
    pub messages: usize,
    /// Threads left holding nothing, retired with their last message (D-102).
    pub threads: usize,
    /// How far the store still is over its budget, where the spared set kept it there.
    /// Reported, never hidden.
    pub over_budget_by: u64,
}

/// How many messages a pass takes: enough, at the store's mean cost per message, to bring
/// `live` down to [`LOW_WATER`] of `budget`. None at or under the budget.
#[must_use]
pub fn batch(live: u64, held: u64, budget: u64) -> u64 {
    if live <= budget || held == 0 {
        return 0;
    }
    let target = (budget as f64 * LOW_WATER) as u64;
    let per_message = (live / held).max(1);
    live.saturating_sub(target).div_ceil(per_message).min(held)
}

/// NFR-52's pass over one account: over `budget`, evict the oldest messages — by D-55's
/// received time — down to [`LOW_WATER`], sparing `spared`.
///
/// # Errors
/// The store refused; nothing is evicted then, because the deletes are one transaction.
pub fn evict_oldest(
    store: &mut Connection,
    budget: u64,
    spared: &BTreeSet<LocalId>,
) -> Result<Evicted, IngestError> {
    if sift_store::text::rebuilding(store)? {
        return Ok(Evicted::default());
    }
    let live = envelope_bytes(store)?;
    // Counted only once over: a count is a walk of the table, and this runs after every sync.
    if live <= budget {
        return Ok(Evicted::default());
    }
    let take = batch(live, messages_held(store)?, budget);
    if take == 0 {
        return Ok(Evicted::default());
    }
    let oldest = oldest(store, take, spared)?;

    let tx = store.transaction()?;
    // FTS5's secure delete removes an entry's tokens when its row goes, rather than leaving a
    // delete marker for a later merge to drop — without it the index would grow on eviction
    // until a merge ran, and the measurement would not see the room the pass made. Stored
    // with the index, so setting it again is a no-op.
    tx.execute(
        "INSERT INTO message_text (message_text, rank) VALUES ('secure-delete', 1)",
        [],
    )?;
    let mut threads: BTreeSet<Vec<u8>> = BTreeSet::new();
    for (id, thread) in &oldest {
        tx.execute("DELETE FROM message WHERE id = ?1", params![id])?;
        if let Some(thread) = thread {
            tx.execute(
                "UPDATE thread SET message_count = max(message_count - 1, 0) WHERE id = ?1",
                params![thread],
            )?;
            threads.insert(thread.clone());
        }
    }
    let mut retired = 0;
    for thread in &threads {
        retired += tx.execute(
            "DELETE FROM thread WHERE id = ?1
               AND NOT EXISTS (SELECT 1 FROM message WHERE thread_id = ?1)",
            params![thread],
        )?;
    }
    tx.commit()?;

    Ok(Evicted {
        messages: oldest.len(),
        threads: retired,
        over_budget_by: envelope_bytes(store)?.saturating_sub(budget),
    })
}

/// A message's key and its thread's, as the store holds them.
type Row = (Vec<u8>, Option<Vec<u8>>);

/// Up to `take` of the oldest messages not spared, with their threads, read in D-55's order
/// through the index that already serves it.
fn oldest(
    store: &Connection,
    take: u64,
    spared: &BTreeSet<LocalId>,
) -> Result<Vec<Row>, IngestError> {
    let mut stmt = store.prepare(
        "SELECT id, thread_id FROM message ORDER BY received_at_millis ASC, id ASC LIMIT ?1",
    )?;
    let limit = i64::try_from(take.saturating_add(spared.len() as u64)).unwrap_or(i64::MAX);
    let rows = stmt.query_map(params![limit], |r| {
        Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (id, thread) = row?;
        let is_spared = <[u8; 16]>::try_from(id.as_slice())
            .is_ok_and(|k| spared.contains(&LocalId::from_bytes(k)));
        if !is_spared {
            out.push((id, thread));
        }
        if out.len() as u64 >= take {
            break;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_batch_is_none_at_or_under_the_budget() {
        assert_eq!(batch(1000, 10, 1000), 0);
        assert_eq!(batch(10, 10, 1000), 0);
        assert_eq!(batch(2000, 0, 1000), 0, "nothing held, nothing to take");
    }

    #[test]
    fn a_batch_reaches_the_low_water_mark_at_the_mean_cost() {
        // 100 bytes a message, 1,200 over a budget of 1,000: down to 900 is three messages.
        assert_eq!(batch(1200, 12, 1000), 3);
        // Rounded up, so the pass lands at or under the mark rather than just above it.
        assert_eq!(batch(1150, 10, 1000), 3);
        // Never more than is held.
        assert_eq!(batch(u64::MAX, 4, 1), 4);
    }
}
