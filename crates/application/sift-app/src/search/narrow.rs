//! The candidates a structured operator names from an index of its own (#340).
//!
//! `is:unread`, `in:` and a folder scope each have an index that lists their messages without
//! reading one: the unread messages' partial index, and the location table's folder index.
//! Where one of them names few messages, the search walks D-55's order index for those and no
//! others, rather than reading a message row per step to ask each one — which, for a rare
//! combination such as the unread mail of a small folder, meant reading the whole mailbox to
//! fill a page. Where it names many, it is no help: a common predicate is met early by the
//! plain walk, so the set is not built at all.

use std::collections::{BTreeSet, HashSet};

use rusqlite::Connection;
use sift_foundation::identity::LocalId;

/// A source naming more messages than this is too common to be worth listing: the plain walk
/// meets its rows early. Listing costs sealed blocks in proportion to the source, about one per
/// hundred messages; asking costs about two per member the walk passes, which a common source
/// keeps few. Counted in blocks at the full scale corpus (#355), listing read fewer for every
/// source up to 57,000 messages and more for one of 68,000; for a source half its account's
/// mail, the two met near this figure. A count on the development machine, not the reference
/// environment (#69) — a hypothesis like every other figure.
///
/// Only folder sources were counted. The unread listing is held to the same figure because it
/// reads only its partial index, where a folder's listing also reads each location row, and
/// asking it reads each passed message's own row, where asking a folder reads two index
/// entries: its crossover lies no earlier, so this figure never lists it where asking was
/// cheaper.
///
/// What a keystroke holds while it narrows grows with this figure: a listing of up to
/// `SELECTIVE + 1` identities is a table of 131,072 buckets of 17 bytes, about 2.2 MB, and
/// [`narrowed`] holds the set so far beside the listing being read, which while it grows
/// past 57,344 entries also holds its previous table of 1.1 MB — about 5.6 MB at the peak,
/// freed when the keystroke returns. It is not a cache, so no budget of L- or NFR- rows
/// counts it.
const SELECTIVE: usize = 60_000;

/// Messages, by their identity's bytes.
pub(super) type Ids = HashSet<[u8; 16]>;

/// What [`narrowed`] found: the messages every selective source names, or `None` where none
/// is selective — and, per source, whether it was one of them.
pub(super) struct Narrowed {
    pub set: Option<Ids>,
    pub applied: Vec<bool>,
}

/// An index that lists the messages one operator names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Source {
    /// The unread messages (`is:unread`) — and every message the overlay names, whose read
    /// state is the user's rather than the store's (D-51).
    Unread,
    /// The messages in any of these folders (`in:`, or FR-20's folder scope).
    Folders(Vec<i64>),
}

/// The messages every selective source names — [`Narrowed`].
///
/// # Errors
/// The store refused.
pub(super) fn narrowed(
    store: &Connection,
    sources: &[Source],
    pending: &BTreeSet<LocalId>,
) -> Result<Narrowed, String> {
    let mut set: Option<Ids> = None;
    let mut applied = vec![false; sources.len()];
    for (source, applied) in sources.iter().zip(&mut applied) {
        let Some(mut listed) = list(store, source)? else {
            continue;
        };
        *applied = true;
        if *source == Source::Unread {
            listed.extend(pending.iter().map(|id| id.to_bytes()));
        }
        // Narrowed in place, so a keystroke holds two listings at most and never a third set
        // for their intersection — see [`SELECTIVE`].
        set = Some(match set {
            None => listed,
            Some(mut so_far) => {
                so_far.retain(|id| listed.contains(id));
                so_far
            }
        });
    }
    Ok(Narrowed { set, applied })
}

/// What `source` names, or `None` where it names more than [`SELECTIVE`].
fn list(store: &Connection, source: &Source) -> Result<Option<Ids>, String> {
    // The unread condition is spelled exactly as the partial index states it, which is what
    // lets the planner use it.
    let sql = match source {
        Source::Unread => "SELECT id FROM message WHERE (flags & 1) = 0 LIMIT ?1".to_owned(),
        // D-83's identities, integers of ours, so literals rather than parameters.
        Source::Folders(folders) => format!(
            "SELECT message_id FROM message_location WHERE folder_id IN ({}) LIMIT ?1",
            folders
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let mut stmt = store.prepare_cached(&sql).map_err(|e| e.to_string())?;
    let mut rows = stmt
        .query([i64::try_from(SELECTIVE + 1).unwrap_or(i64::MAX)])
        .map_err(|e| e.to_string())?;
    let mut ids = HashSet::new();
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let key: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
        let id: [u8; 16] = key
            .try_into()
            .map_err(|_| "identity is not 16 bytes".to_owned())?;
        ids.insert(id);
        if ids.len() > SELECTIVE {
            return Ok(None);
        }
    }
    Ok(Some(ids))
}
