//! Which tier each message of a mailbox is in, so a walk of the order knows a match as it passes
//! it.

use std::collections::VecDeque;

use rusqlite::Connection;
use sift_foundation::identity::LocalId;

use crate::budget::Passing;
use crate::search::narrow::{ById, Ids};

/// One tier of equal weight, as the walk fills it.
pub(super) struct Tier {
    pub weight: u8,
    /// How many of the query's matches it holds.
    pub size: usize,
    /// How many of them the walk has passed, shown or not.
    pub passed: usize,
    /// Passed, after the place to continue from, and not yet asked the predicates — in order.
    pub unasked: VecDeque<(LocalId, u64)>,
    /// Passed and satisfying every predicate — in order.
    pub rows: Vec<(LocalId, u64)>,
}

impl Tier {
    pub(super) const fn new(weight: u8, size: usize) -> Self {
        Self {
            weight,
            size,
            passed: 0,
            unasked: VecDeque::new(),
            rows: Vec::new(),
        }
    }

    pub(super) fn complete(&self) -> bool {
        self.passed >= self.size && self.unasked.is_empty()
    }
}

/// The tiers one walk serves, and how the walk knows which of them an entry is in.
pub(super) struct Walked {
    pub tiers: Vec<Tier>,
    pub placing: Placing,
}

/// Which tier each message the walk serves is in.
pub(super) enum Placing {
    /// Each by its identity, with the index of its tier.
    Named(ById<usize>),
    /// Each by its document: the walk passes entries that carry their documents, so no member is
    /// named before the walk passes it (#380).
    Documents(Documents),
}

/// The tier of each document from `first` on, by position: a byte for each number the index has
/// given out between the first match and the last. A walk asks of every entry it passes, and a
/// search of the matches for each would cost more than reading the entry.
pub(super) struct Documents {
    first: i64,
    tiers: Vec<u8>,
}

impl Documents {
    const NONE: u8 = u8::MAX;

    /// `weighted` ascending, as the index names them.
    pub(super) fn of(weighted: &[(i64, u8)], tiers: &[Tier]) -> Self {
        let first = weighted.first().map_or(0, |m| m.0);
        let mut placed = Self {
            first,
            tiers: Vec::new(),
        };
        let mut tier_of = [Self::NONE; 8];
        for (at, tier) in (0..).zip(tiers) {
            tier_of[usize::from(tier.weight)] = at;
        }
        let last = weighted.last().map_or(first, |m| m.0);
        placed
            .tiers
            .resize(placed.at(last).map_or(0, |at| at + 1), Self::NONE);
        for &(doc, weight) in weighted {
            if let Some(at) = placed.at(doc) {
                placed.tiers[at] = tier_of[usize::from(weight)];
            }
        }
        placed
    }

    fn at(&self, doc: i64) -> Option<usize> {
        usize::try_from(doc.checked_sub(self.first)?).ok()
    }

    pub(super) fn tier(&self, doc: i64) -> Option<usize> {
        let tier = *self.tiers.get(self.at(doc)?)?;
        (tier != Self::NONE).then_some(usize::from(tier))
    }
}

/// Which tier each of `ids` is in, by asking the key table for its document. Answers whether that
/// was the last of them.
pub(super) fn named(
    store: &Connection,
    placed: &Documents,
    ids: &mut Vec<[u8; 16]>,
    walked: &mut Walked,
    passing: &mut Passing,
) -> Result<bool, String> {
    let mut stmt = store
        .prepare_cached("SELECT docid FROM message_text_key WHERE message_id = ?1")
        .map_err(|e| e.to_string())?;
    while let Some(id) = ids.pop() {
        let mut rows = stmt.query([&id[..]]).map_err(|e| e.to_string())?;
        if let Some(row) = rows.next().map_err(|e| e.to_string())?
            && let Some(tier) = placed.tier(row.get(0).map_err(|e| e.to_string())?)
        {
            walked.tiers[tier].size += 1;
            if let Placing::Named(tier_of) = &mut walked.placing {
                tier_of.insert(id, tier);
            }
        }
        if passing.entry() {
            break;
        }
    }
    Ok(ids.is_empty())
}

/// Which message each member from `at` on is, and the tier it is in: the key table, read across
/// the members' range in its own order — sequential pages rather than a probe each. A member
/// outside `narrow` is left out, and each tier's size is what is left. Answers where it stopped,
/// where that is before the end.
pub(super) fn keyed(
    store: &Connection,
    members: &[(i64, usize)],
    mut at: usize,
    narrow: Option<&Ids>,
    walked: &mut Walked,
    passing: &mut Passing,
) -> Result<Option<usize>, String> {
    let (Some(first), Some(last)) = (members.get(at), members.last()) else {
        return Ok(None);
    };
    let mut stmt = store
        .prepare_cached(
            "SELECT docid, message_id FROM message_text_key
             WHERE docid BETWEEN ?1 AND ?2 ORDER BY docid",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([first.0, last.0]).map_err(|e| e.to_string())?;
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let doc: i64 = row.get(0).map_err(|e| e.to_string())?;
        while at < members.len() && members[at].0 < doc {
            at += 1;
        }
        if let Some(&(_, tier)) = members.get(at).filter(|m| m.0 == doc) {
            let key: Vec<u8> = row.get(1).map_err(|e| e.to_string())?;
            let id = crate::rows::identity(&key)?.to_bytes();
            if narrow.is_none_or(|n| n.contains(&id)) {
                if let Placing::Named(tier_of) = &mut walked.placing {
                    tier_of.insert(id, tier);
                }
                walked.tiers[tier].size += 1;
            }
            at += 1;
        }
        if passing.entry() {
            return Ok((at < members.len()).then_some(at));
        }
    }
    Ok(None)
}
