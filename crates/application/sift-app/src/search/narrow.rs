//! The candidates a structured operator names from an index of its own (#340).
//!
//! `is:unread`, `in:` and a folder scope each have an index that lists their messages without
//! reading one: the unread messages' partial index, and the location table's folder index.
//! Where one of them names few messages, the search walks D-55's order index for those and no
//! others, rather than reading a message row per step to ask each one — which, for a rare
//! combination such as the unread mail of a small folder, meant reading the whole mailbox to
//! fill a page. Where it names many, it is no help: a common predicate is met early by the
//! plain walk, so the set is not built at all.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::{BuildHasherDefault, Hasher};

use rusqlite::Connection;
use sift_foundation::identity::LocalId;

use crate::budget::Passing;

/// A source naming more messages than this is too common to be worth listing: the plain walk
/// meets its rows early. Listing costs sealed blocks in proportion to the source, about one per
/// hundred messages; asking costs about two per member the walk passes, which a common source
/// keeps few. Counted in blocks at the full scale corpus (#355), listing read fewer for every
/// source up to 57,000 messages and more for one of 68,000; for a source half its account's
/// mail, the two met near this figure. A count of blocks, not a time, on the development
/// machine — a hypothesis like every other figure.
///
/// Only folder sources were counted. The unread listing is held to the same figure because it
/// reads only its partial index, where a folder's listing also reads each location row, and
/// asking it reads each passed message's own row, where asking a folder reads two index
/// entries: its crossover lies no earlier, so this figure never lists it where asking was
/// cheaper.
///
/// What a keystroke holds while it narrows grows with this figure: a listing of up to
/// `SELECTIVE + 1` identities is a table of 131,072 buckets of 17 bytes, about 2.2 MB, and
/// [`Listing`] holds the set so far beside the listing being read, which while it grows
/// past 57,344 entries also holds its previous table of 1.1 MB — about 5.6 MB at the peak,
/// freed when the keystroke is answered or a newer one takes its place. It is not a cache, so no
/// budget of L- or NFR- rows counts it.
const SELECTIVE: usize = 60_000;

/// Messages, by their identity's bytes.
pub(super) type Ids = HashSet<[u8; 16], BuildHasherDefault<ByIdentity>>;

/// What is known of each message, by its identity's bytes.
pub(super) type ById<T> = HashMap<[u8; 16], T, BuildHasherDefault<ByIdentity>>;

/// Hashes an identity by folding it. A search keeps hundreds of thousands of them for one
/// keystroke, and hashing them as if a stranger had chosen them was a tenth of it (#380).
/// Nobody did: an identity is minted here, from the clock (D-78).
#[derive(Default)]
pub(super) struct ByIdentity(u64);

impl Hasher for ByIdentity {
    fn write(&mut self, bytes: &[u8]) {
        for part in bytes.chunks(8) {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            self.write_u64(u64::from_le_bytes(word));
        }
    }

    fn write_u64(&mut self, word: u64) {
        let folded = u128::from(self.0 ^ word) * u128::from(0x9E37_79B9_7F4A_7C15_u64);
        self.0 = (folded as u64) ^ ((folded >> 64) as u64);
    }

    /// An identity's length, which is the same for them all.
    fn write_usize(&mut self, _: usize) {}

    fn finish(&self) -> u64 {
        self.0
    }
}

/// What a [`Listing`] found: the messages every selective source names, or `None` where none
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

/// The sources, being listed a step at a time (D-158). What they name is [`Narrowed`].
pub(super) struct Listing {
    sources: Vec<Source>,
    /// The messages the overlay names, which the unread listing takes in.
    pending: BTreeSet<LocalId>,
    /// The source being listed.
    at: usize,
    /// How far into it, and what it has named so far.
    from: Reached,
    listed: Ids,
    found: Narrowed,
}

/// The last entry taken from the source being listed: the next step starts after it.
#[derive(Default)]
struct Reached {
    /// Which of its folders, and the row of that folder's last location.
    folder: usize,
    location: i64,
    /// The last unread message.
    unread: Vec<u8>,
}

impl Listing {
    pub(super) fn new(sources: Vec<Source>, pending: BTreeSet<LocalId>) -> Self {
        let applied = vec![false; sources.len()];
        Self {
            sources,
            pending,
            at: 0,
            from: Reached::default(),
            listed: Ids::default(),
            found: Narrowed { set: None, applied },
        }
    }

    /// List some more, and answer whether every source is done with.
    ///
    /// # Errors
    /// The store refused.
    pub(super) fn step(
        &mut self,
        store: &Connection,
        passing: &mut Passing,
    ) -> Result<bool, String> {
        while let Some(source) = self.sources.get(self.at) {
            match list(store, source, &mut self.from, &mut self.listed, passing)? {
                Listed::Paused => return Ok(false),
                Listed::TooMany => {}
                Listed::Whole => {
                    let mut listed = core::mem::take(&mut self.listed);
                    self.found.applied[self.at] = true;
                    if *source == Source::Unread {
                        listed.extend(self.pending.iter().map(|id| id.to_bytes()));
                    }
                    // Narrowed in place, so a keystroke holds two listings at most and never a
                    // third set for their intersection — see [`SELECTIVE`].
                    self.found.set = Some(match self.found.set.take() {
                        None => listed,
                        Some(mut so_far) => {
                            so_far.retain(|id| listed.contains(id));
                            so_far
                        }
                    });
                }
            }
            self.at += 1;
            self.from = Reached::default();
            self.listed = Ids::default();
        }
        Ok(true)
    }

    pub(super) fn into_narrowed(self) -> Narrowed {
        self.found
    }
}

/// How one step of listing a source ended.
enum Listed {
    /// The step is over and the source is not.
    Paused,
    /// It names more than [`SELECTIVE`].
    TooMany,
    /// It is listed whole.
    Whole,
}

/// List `source` on from `from`, into `ids`.
fn list(
    store: &Connection,
    source: &Source,
    from: &mut Reached,
    ids: &mut Ids,
    passing: &mut Passing,
) -> Result<Listed, String> {
    let mut take = |key: Vec<u8>| -> Result<Option<Listed>, String> {
        ids.insert(
            key.try_into()
                .map_err(|_| "identity is not 16 bytes".to_owned())?,
        );
        Ok(if ids.len() > SELECTIVE {
            Some(Listed::TooMany)
        } else {
            passing.entry().then_some(Listed::Paused)
        })
    };
    match source {
        Source::Unread => {
            // The unread condition is spelled exactly as the partial index states it, which is
            // what lets the planner use it.
            let mut stmt = store
                .prepare_cached(
                    "SELECT id FROM message WHERE (flags & 1) = 0 AND id > ?1 ORDER BY id",
                )
                .map_err(|e| e.to_string())?;
            let mut rows = stmt.query([&from.unread]).map_err(|e| e.to_string())?;
            while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                let key: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
                from.unread.clone_from(&key);
                if let Some(ended) = take(key)? {
                    return Ok(ended);
                }
            }
        }
        Source::Folders(folders) => {
            let mut stmt = store
                .prepare_cached(
                    "SELECT rowid, message_id FROM message_location
                     WHERE folder_id = ?1 AND rowid > ?2 ORDER BY rowid",
                )
                .map_err(|e| e.to_string())?;
            while let Some(folder) = folders.get(from.folder) {
                let mut rows = stmt
                    .query([*folder, from.location])
                    .map_err(|e| e.to_string())?;
                while let Some(row) = rows.next().map_err(|e| e.to_string())? {
                    from.location = row.get(0).map_err(|e| e.to_string())?;
                    let key: Vec<u8> = row.get(1).map_err(|e| e.to_string())?;
                    if let Some(ended) = take(key)? {
                        return Ok(ended);
                    }
                }
                from.folder += 1;
                from.location = 0;
            }
        }
    }
    Ok(Listed::Whole)
}
