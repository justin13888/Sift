//! A text query's leading rows in D-79's order, read without visiting every match (#340).
//!
//! # Why not one statement
//!
//! D-79's order inside one account is the field credit, then received time. A statement that
//! joins every full-text match to its message row and sorts them reads one `message` row per
//! match before it can cut — and that row is wide, so nearly every one is its own page,
//! decrypted (D-42) after an L-42 cache miss. Profiled at 500,000 messages, that seek was most
//! of a keystroke: a common prefix matches a third of a mailbox, and ordering it read tens of
//! thousands of pages to return 200 rows. The cost grew with the population, which NFR-5
//! cannot afford.
//!
//! # What is read instead
//!
//! The index answers which documents match and in which fields, as sorted lists of its own
//! identities — one list per field group, read straight off the index, with no message row
//! touched. The field credit is computed from those lists here, which splits the matches into
//! at most eight tiers of equal weight, taken from the heaviest down:
//!
//! - **A small tier** is looked up directly: its rows, and only those, joined to their messages
//!   and sorted. Its cost is its size.
//! - **From the first large tier down**, one walk of D-55's order index, newest first, serves
//!   every remaining tier at once. That index holds the received time and identity itself, so a
//!   step reads an index entry and a hash lookup, never a message row. It stops as soon as the
//!   heavier tiers are complete and the lighter ones fill the cut — and a large tier is a dense
//!   one, so that is early.
//!
//! Where the operators name their candidates from an index of their own, a tier is small or
//! large by what is left of it once they have narrowed it, not by its matches (#353) — see
//! [`looked_up`].
//!
//! The structured operators are the same predicates as anywhere else. The walk asks them of a
//! member only once its tier is the one being filled, so a row that could never be shown is
//! never read for them.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::Connection;
use rusqlite::types::Value;
use sift_foundation::identity::LocalId;
use sift_index::merge::Features;
use sift_index::query::{Column, TextScope};

use super::Position;

/// A tier at most this large, before the walk begins, is looked up row by row. A lookup costs a
/// message row; a walk, once begun, costs an index entry per message it passes. A small tier
/// is cheap to look up and dear to walk for, since completing it means walking to its oldest
/// member. A hypothesis, measured on the development machine against the scale corpus rather
/// than the reference environment (#69).
///
/// A handful under test, so the search tests' small mailboxes reach both ways and hold each to
/// the same order.
const DIRECT_TIER: usize = if cfg!(test) { 5 } else { 256 };

/// The field groups D-79 credits, and the rest: a match anywhere is a match, but only these
/// three earn weight.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Group {
    Subject,
    Sender,
    /// The preview and the body are both the text of the message.
    Body,
    /// Recipients and attachment names: they find a message, and earn it nothing.
    Other,
}

impl Group {
    const ALL: [Self; 4] = [Self::Subject, Self::Sender, Self::Body, Self::Other];

    fn of(column: Column) -> Self {
        match column {
            Column::Subject => Self::Subject,
            Column::Sender => Self::Sender,
            Column::Snippet | Column::Body => Self::Body,
            Column::Recipients | Column::Attachments => Self::Other,
        }
    }

    /// The credit this group earns: `Position`'s weight, subject 4, sender 2, body 1.
    const fn weight(self) -> u8 {
        match self {
            Self::Subject => 4,
            Self::Sender => 2,
            Self::Body => 1,
            Self::Other => 0,
        }
    }
}

/// The predicates every row must also satisfy, as `matching` writes them: clauses over the
/// message aliased `m`, and their positional values in order.
pub(super) struct Predicates<'a> {
    pub clauses: &'a [String],
    pub values: &'a [Value],
}

/// The candidates the operators name from their own indexes, and what each must still satisfy:
/// the predicates without the clauses the candidates already answer.
pub(super) struct Narrowing<'a> {
    pub set: Option<&'a HashSet<[u8; 16]>>,
    pub asked: &'a Predicates<'a>,
}

/// One tier of equal weight, as the walk fills it.
struct Tier {
    weight: u8,
    /// How many of the query's matches it holds.
    size: usize,
    /// How many of them the walk has passed, shown or not.
    passed: usize,
    /// Passed, after the place to continue from, and not yet asked the predicates — in order.
    unasked: VecDeque<(LocalId, u64)>,
    /// Passed and satisfying every predicate — in order.
    rows: Vec<(LocalId, u64)>,
}

impl Tier {
    fn complete(&self) -> bool {
        self.passed == self.size && self.unasked.is_empty()
    }
}

/// One account's leading `cut` rows that satisfy every text scope and every predicate, in
/// D-79's order, after `after` where it is given. `relevance` is whether the field credit
/// orders them at all; without it every match weighs the same and the order is D-55's.
///
/// `narrowing` is what the structured operators name from indexes of their own, where they
/// name few enough to be worth it ([`super::narrow`]); a match outside it is passed over
/// without being read.
pub(super) fn ranked(
    store: &Connection,
    scopes: &[(TextScope<'_>, bool)],
    relevance: bool,
    predicates: &Predicates<'_>,
    narrowing: &Narrowing<'_>,
    cut: i64,
    after: Option<Position>,
) -> Result<Vec<(LocalId, Features)>, String> {
    let want = usize::try_from(cut).unwrap_or(usize::MAX);
    if want == 0 {
        return Ok(Vec::new());
    }
    let weighted = weigh(store, scopes, relevance)?;

    // The tiers, heaviest first. One wholly before the place to continue from has been shown.
    let mut by_weight: [Vec<i64>; 8] = Default::default();
    for &(doc, weight) in &weighted {
        if after.is_none_or(|place| weight <= place.weight) {
            by_weight[usize::from(weight)].push(doc);
        }
    }
    let mut found: Vec<(LocalId, u8, u64)> = Vec::new();
    let mut walked: Vec<Tier> = Vec::new();
    for weight in (0..8u8).rev() {
        let docs = &by_weight[usize::from(weight)];
        if docs.is_empty() {
            continue;
        }
        let need = want - found.len();
        if need == 0 {
            break;
        }
        if walked.is_empty() && docs.len() <= DIRECT_TIER {
            let from = after.filter(|place| place.weight == weight);
            for (id, received) in direct(store, Members::Documents(docs), predicates, from, need)? {
                found.push((id, weight, received));
            }
        } else {
            walked.push(Tier {
                weight,
                size: docs.len(),
                passed: 0,
                unasked: VecDeque::new(),
                rows: Vec::new(),
            });
        }
    }
    if !walked.is_empty() {
        let need = want - found.len();
        let members: Vec<(i64, usize)> = weighted
            .iter()
            .filter_map(|&(doc, weight)| {
                walked
                    .iter()
                    .position(|t| t.weight == weight)
                    .map(|tier| (doc, tier))
            })
            .collect();
        let narrow = narrowing.set;
        let mut tier_of = keyed(store, &members, narrow, &mut walked)?;
        let asked = if narrow.is_some() {
            narrowing.asked
        } else {
            predicates
        };
        if narrow.is_some() {
            looked_up(store, &mut tier_of, &mut walked, asked, after, need)?;
        }
        walk(store, &tier_of, &mut walked, asked, after, need)?;
        let mut need = need;
        for tier in walked {
            let take = tier.rows.len().min(need);
            need -= take;
            for &(id, received) in &tier.rows[..take] {
                found.push((id, tier.weight, received));
            }
        }
    }
    Ok(featured(found))
}

/// A structured query's leading `cut` rows in D-55's order, when its operators name few
/// enough candidates from an index of their own — `narrow` — to walk the order index for
/// them rather than read a message row per step (#340). `after` continues past a place.
pub(super) fn listed(
    store: &Connection,
    predicates: &Predicates<'_>,
    narrow: &HashSet<[u8; 16]>,
    cut: i64,
    after: Option<Position>,
) -> Result<Vec<(LocalId, Features)>, String> {
    let want = usize::try_from(cut).unwrap_or(usize::MAX);
    if want == 0 || narrow.is_empty() {
        return Ok(Vec::new());
    }
    let mut tiers = [Tier {
        weight: 0,
        size: narrow.len(),
        passed: 0,
        unasked: VecDeque::new(),
        rows: Vec::new(),
    }];
    let tier_of: HashMap<[u8; 16], usize> = narrow.iter().map(|id| (*id, 0)).collect();
    walk(store, &tier_of, &mut tiers, predicates, after, want)?;
    let [tier] = tiers;
    Ok(featured(
        tier.rows
            .into_iter()
            .take(want)
            .map(|(id, received)| (id, 0, received))
            .collect(),
    ))
}

/// Each row with D-79's features its weight stands for.
fn featured(found: Vec<(LocalId, u8, u64)>) -> Vec<(LocalId, Features)> {
    found
        .into_iter()
        .map(|(id, weight, received)| {
            (
                id,
                Features {
                    matched_subject: weight & 4 != 0,
                    matched_sender: weight & 2 != 0,
                    matched_body: weight & 1 != 0,
                    // Filled by the caller, which knows the query's terms.
                    matched_phrase: false,
                    terms_present: 0,
                    terms_total: 0,
                    received_millis: received,
                },
            )
        })
        .collect()
}

/// Every document matching every scope, ascending, with its weight.
fn weigh(
    store: &Connection,
    scopes: &[(TextScope<'_>, bool)],
    relevance: bool,
) -> Result<Vec<(i64, u8)>, String> {
    let mut matched: Option<Vec<i64>> = None;
    // Per credited group, every document any scope matched there.
    let mut credit: [Vec<i64>; 3] = Default::default();
    for (scope, _) in scopes {
        let mut found: Vec<i64> = Vec::new();
        if relevance {
            for group in Group::ALL {
                let columns: Vec<Column> = scope
                    .columns
                    .iter()
                    .copied()
                    .filter(|c| Group::of(*c) == group)
                    .collect();
                if columns.is_empty() {
                    continue;
                }
                let list = documents(store, &scope.expression(&columns))?;
                found = union(&found, &list);
                if let Some(slot) = slot(group) {
                    credit[slot] = union(&credit[slot], &list);
                }
            }
        } else {
            found = documents(store, &scope.expression(scope.columns))?;
        }
        let so_far = match matched {
            None => found,
            Some(so_far) => intersection(&so_far, &found),
        };
        if so_far.is_empty() {
            return Ok(Vec::new());
        }
        matched = Some(so_far);
    }
    let mut cursors = [0usize; 3];
    Ok(matched
        .unwrap_or_default()
        .into_iter()
        .map(|doc| {
            // Each list is ascending, as `matched` is, so one cursor apiece walks them.
            let mut weight = 0;
            for group in [Group::Subject, Group::Sender, Group::Body] {
                let Some(slot) = slot(group) else { continue };
                let list = &credit[slot];
                let at = &mut cursors[slot];
                while *at < list.len() && list[*at] < doc {
                    *at += 1;
                }
                if list.get(*at) == Some(&doc) {
                    weight += group.weight();
                }
            }
            (doc, weight)
        })
        .collect())
}

const fn slot(group: Group) -> Option<usize> {
    match group {
        Group::Subject => Some(0),
        Group::Sender => Some(1),
        Group::Body => Some(2),
        Group::Other => None,
    }
}

/// The index's own identities of the documents `expression` matches, ascending.
fn documents(store: &Connection, expression: &str) -> Result<Vec<i64>, String> {
    let mut stmt = store
        .prepare_cached("SELECT rowid FROM message_text WHERE message_text MATCH ?1 ORDER BY rowid")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([expression], |r| r.get::<_, i64>(0))
        .map_err(|e| e.to_string())?;
    rows.collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())
}

/// The members of a tier [`direct`] looks up.
enum Members<'a> {
    /// By the index's own identities, before anything narrowed them.
    Documents(&'a [i64]),
    /// By their messages' identities, once [`keyed`] has named them.
    Messages(&'a [[u8; 16]]),
}

/// A small tier's rows, looked up one by one and sorted — its cost is its size.
fn direct(
    store: &Connection,
    members: Members<'_>,
    predicates: &Predicates<'_>,
    from: Option<Position>,
    want: usize,
) -> Result<Vec<(LocalId, u64)>, String> {
    // Identities of ours rather than the user's text, so literals rather than one parameter
    // each — as `matching` writes the overlay's.
    let mut sql = match members {
        Members::Documents(docs) => format!(
            "SELECT m.id, m.received_at_millis
             FROM message_text_key k JOIN message m ON m.id = k.message_id
             WHERE k.docid IN ({})",
            docs.iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        Members::Messages(ids) => format!(
            "SELECT m.id, m.received_at_millis FROM message m WHERE m.id IN ({})",
            ids.iter()
                .map(|id| {
                    let hex: String = id.iter().map(|b| format!("{b:02X}")).collect();
                    format!("X'{hex}'")
                })
                .collect::<Vec<_>>()
                .join(", ")
        ),
    };
    let mut values = predicates.values.to_vec();
    for clause in predicates.clauses {
        sql.push_str(" AND ");
        sql.push_str(clause);
    }
    if let Some(from) = from {
        sql.push_str(" AND (m.received_at_millis, m.id) < (?, ?)");
        values.push(
            i64::try_from(from.received_millis)
                .unwrap_or(i64::MAX)
                .into(),
        );
        values.push(from.message.to_bytes().to_vec().into());
    }
    sql.push_str(" ORDER BY m.received_at_millis DESC, m.id DESC LIMIT ?");
    values.push(i64::try_from(want).unwrap_or(i64::MAX).into());
    let mut stmt = store.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values), |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut kept = Vec::new();
    for row in rows {
        let (key, received) = row.map_err(|e| e.to_string())?;
        kept.push((identity(key)?, u64::try_from(received).unwrap_or(0)));
    }
    Ok(kept)
}

/// Which message each member is, and the tier it is in: the key table, read across the
/// members' range in its own order — sequential pages rather than a probe each. A member
/// outside `narrow` is left out, and each tier's size is what is left.
fn keyed(
    store: &Connection,
    members: &[(i64, usize)],
    narrow: Option<&HashSet<[u8; 16]>>,
    tiers: &mut [Tier],
) -> Result<HashMap<[u8; 16], usize>, String> {
    let mut tier_of: HashMap<[u8; 16], usize> = HashMap::with_capacity(members.len());
    for tier in tiers.iter_mut() {
        tier.size = 0;
    }
    if let (Some(first), Some(last)) = (members.first(), members.last()) {
        let mut stmt = store
            .prepare_cached(
                "SELECT docid, message_id FROM message_text_key
                 WHERE docid BETWEEN ?1 AND ?2 ORDER BY docid",
            )
            .map_err(|e| e.to_string())?;
        let mut rows = stmt.query([first.0, last.0]).map_err(|e| e.to_string())?;
        let mut at = 0;
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let doc: i64 = row.get(0).map_err(|e| e.to_string())?;
            while at < members.len() && members[at].0 < doc {
                at += 1;
            }
            if let Some(&(_, tier)) = members.get(at).filter(|m| m.0 == doc) {
                let key: Vec<u8> = row.get(1).map_err(|e| e.to_string())?;
                let id = identity(key)?.to_bytes();
                if narrow.is_none_or(|n| n.contains(&id)) {
                    tier_of.insert(id, tier);
                    tiers[tier].size += 1;
                }
            }
        }
    }
    Ok(tier_of)
}

/// Look up, rather than walk for, each leading tier that narrowing left small (#353).
///
/// Whether a tier is walked is first decided on its size among every match, before the
/// operators' candidates are known. A narrowed tier keeps only the matches the operators also
/// name, so a heavy tier large enough to walk can come out of [`keyed`] with a few hundred
/// members spread over the whole mailbox — and completing it walks most of D-55's order index
/// to reach its oldest. Measured at the full scale corpus, that walk was most of what an
/// operator combined with a word read beyond the word alone. Decided again on the narrowed
/// size, such a tier costs what a small tier costs anywhere: its members' rows.
///
/// Only the leading tiers can be: once one is walked, the same walk serves every lighter one.
/// A tier looked up is complete, and its members leave `tier_of` so the walk passes over them.
fn looked_up(
    store: &Connection,
    tier_of: &mut HashMap<[u8; 16], usize>,
    tiers: &mut [Tier],
    predicates: &Predicates<'_>,
    after: Option<Position>,
    want: usize,
) -> Result<(), String> {
    let mut need = want;
    for (at, tier) in tiers.iter_mut().enumerate() {
        if need == 0 || tier.size > DIRECT_TIER {
            break;
        }
        let ids: Vec<[u8; 16]> = tier_of
            .iter()
            .filter(|&(_, &t)| t == at)
            .map(|(id, _)| *id)
            .collect();
        tier_of.retain(|_, t| *t != at);
        if !ids.is_empty() {
            let from = after.filter(|place| place.weight == tier.weight);
            tier.rows = direct(store, Members::Messages(&ids), predicates, from, need)?;
        }
        tier.passed = tier.size;
        need -= tier.rows.len();
    }
    Ok(())
}

/// Fill `tiers` from one walk of D-55's order index, newest first, until the first `want`
/// rows across them in D-79's order are known. `tier_of` is every message in a walked tier,
/// with the index of its tier.
fn walk(
    store: &Connection,
    tier_of: &HashMap<[u8; 16], usize>,
    tiers: &mut [Tier],
    predicates: &Predicates<'_>,
    after: Option<Position>,
    want: usize,
) -> Result<(), String> {
    let mut ask = Asker::new(store, predicates)?;
    let mut stmt = store
        .prepare_cached(
            "SELECT id, received_at_millis FROM message INDEXED BY message_order
             ORDER BY received_at_millis DESC, id DESC",
        )
        .map_err(|e| e.to_string())?;
    let mut rows = stmt.query([]).map_err(|e| e.to_string())?;
    if settle(tiers, want, &mut ask)? {
        return Ok(());
    }
    while let Some(row) = rows.next().map_err(|e| e.to_string())? {
        let key: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
        let id = identity(key)?;
        let Some(&tier) = tier_of.get(&id.to_bytes()) else {
            continue;
        };
        let received = u64::try_from(row.get::<_, i64>(1).map_err(|e| e.to_string())?).unwrap_or(0);
        let t = &mut tiers[tier];
        t.passed += 1;
        // The place's own tier continues after it; a lighter one from its top.
        // Compared as the store compares them: received time, then identity's bytes.
        let shown = after.is_some_and(|place| {
            place.weight == t.weight
                && (received, id.to_bytes()) >= (place.received_millis, place.message.to_bytes())
        });
        if !shown {
            t.unasked.push_back((id, received));
        }
        if settle(tiers, want, &mut ask)? {
            return Ok(());
        }
    }
    // The walk ran out: everything left is complete. Ask what has not been asked.
    for tier in tiers.iter_mut() {
        tier.passed = tier.size;
    }
    settle(tiers, want, &mut ask)?;
    Ok(())
}

/// Whether the first `want` rows across `tiers` in D-79's order are known — every heavier
/// tier complete, and enough of the one being filled. The predicates are asked of a tier's
/// passed members here, and only of the tier being filled, in order, until it has enough.
fn settle(tiers: &mut [Tier], want: usize, ask: &mut Asker<'_>) -> Result<bool, String> {
    let mut need = want;
    for tier in tiers.iter_mut() {
        while tier.rows.len() < need {
            let Some((id, received)) = tier.unasked.pop_front() else {
                break;
            };
            if ask.passes(id)? {
                tier.rows.push((id, received));
            }
        }
        if tier.rows.len() >= need {
            return Ok(true);
        }
        if !tier.complete() {
            return Ok(false);
        }
        need -= tier.rows.len();
    }
    Ok(true)
}

/// The predicates, asked of one message at a time.
struct Asker<'a> {
    stmt: Option<rusqlite::CachedStatement<'a>>,
    values: &'a [Value],
}

impl<'a> Asker<'a> {
    fn new(store: &'a Connection, predicates: &Predicates<'a>) -> Result<Self, String> {
        if predicates.clauses.is_empty() {
            return Ok(Self {
                stmt: None,
                values: predicates.values,
            });
        }
        let mut sql = "SELECT 1 FROM message m WHERE m.id = ?".to_owned();
        for clause in predicates.clauses {
            sql.push_str(" AND ");
            sql.push_str(clause);
        }
        Ok(Self {
            stmt: Some(store.prepare_cached(&sql).map_err(|e| e.to_string())?),
            values: predicates.values,
        })
    }

    fn passes(&mut self, id: LocalId) -> Result<bool, String> {
        let Some(stmt) = self.stmt.as_mut() else {
            return Ok(true);
        };
        let mut values: Vec<Value> = Vec::with_capacity(self.values.len() + 1);
        values.push(id.to_bytes().to_vec().into());
        values.extend_from_slice(self.values);
        stmt.exists(rusqlite::params_from_iter(values))
            .map_err(|e| e.to_string())
    }
}

fn identity(key: Vec<u8>) -> Result<LocalId, String> {
    let bytes: [u8; 16] = key
        .try_into()
        .map_err(|_| "identity is not 16 bytes".to_owned())?;
    Ok(LocalId::from_bytes(bytes))
}

/// Two ascending lists, merged without repeats.
fn union(a: &[i64], b: &[i64]) -> Vec<i64> {
    let mut out = Vec::with_capacity(a.len() + b.len());
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            core::cmp::Ordering::Less => {
                out.push(a[i]);
                i += 1;
            }
            core::cmp::Ordering::Greater => {
                out.push(b[j]);
                j += 1;
            }
            core::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out.extend_from_slice(&a[i..]);
    out.extend_from_slice(&b[j..]);
    out
}

/// What two ascending lists share.
fn intersection(a: &[i64], b: &[i64]) -> Vec<i64> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        match a[i].cmp(&b[j]) {
            core::cmp::Ordering::Less => i += 1,
            core::cmp::Ordering::Greater => j += 1,
            core::cmp::Ordering::Equal => {
                out.push(a[i]);
                i += 1;
                j += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_merge_and_meet_in_order() {
        assert_eq!(union(&[1, 3, 5], &[2, 3, 6]), vec![1, 2, 3, 5, 6]);
        assert_eq!(union(&[], &[4]), vec![4]);
        assert_eq!(intersection(&[1, 3, 5, 7], &[3, 4, 7]), vec![3, 7]);
        assert_eq!(intersection(&[1], &[]), Vec::<i64>::new());
    }
}
