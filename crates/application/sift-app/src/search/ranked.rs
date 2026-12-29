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
//! touched ([`super::weigh`]). The field credit is computed from those lists, which splits the
//! matches into at most eight tiers of equal weight, taken from the heaviest down:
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
//! [`LookingUp`].
//!
//! The structured operators are the same predicates as anywhere else. The walk asks them of a
//! member only once its tier is the one being filled, so a row that could never be shown is
//! never read for them.
//!
//! # A step at a time (D-158)
//!
//! [`Ranking`] holds everything it knows itself and borrows nothing, so the application is let go
//! of between any two of its steps. Each of the phases above resumes from a place of its own: a
//! document number, a member not yet looked up, or an entry of the order index. Whatever changes
//! in the meantime is met by its caller, which asks again of what a ranking names before any of it
//! is shown.

use std::collections::{HashMap, HashSet, VecDeque};

use rusqlite::Connection;
use rusqlite::types::Value;
use sift_foundation::identity::LocalId;
use sift_index::merge::Features;

use super::Position;
use super::weigh::Weighing;
use crate::budget::{Budget, Passing};
use crate::rows::literal;

/// A tier at most this large, before the walk begins, is looked up row by row. A lookup costs a
/// message row; a walk, once begun, costs an index entry per message it passes. A small tier
/// is cheap to look up and dear to walk for, since completing it means walking to its oldest
/// member. A hypothesis, measured on the development machine against the scale corpus.
///
/// A handful under test, so the search tests' small mailboxes reach both ways and hold each to
/// the same order.
const DIRECT_TIER: usize = if cfg!(test) { 5 } else { 256 };

/// The predicates every row must also satisfy, as `matching` writes them: clauses over the
/// message aliased `m`, and their positional values in order.
#[derive(Default)]
pub(super) struct Predicates {
    pub clauses: Vec<String>,
    pub values: Vec<Value>,
}

/// The candidates the operators name from their own indexes, and what each must still satisfy:
/// the predicates without the clauses the candidates already answer.
#[derive(Default)]
pub(super) struct Narrowing {
    pub set: Option<HashSet<[u8; 16]>>,
    pub asked: Predicates,
}

/// Where the walk of the order index starts: before every entry it holds.
pub(super) fn before_all() -> (i64, Vec<u8>) {
    (i64::MAX, vec![0xFF; 17])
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
    const fn new(weight: u8, size: usize) -> Self {
        Self {
            weight,
            size,
            passed: 0,
            unasked: VecDeque::new(),
            rows: Vec::new(),
        }
    }

    fn complete(&self) -> bool {
        self.passed >= self.size && self.unasked.is_empty()
    }
}

/// The tiers one walk serves, and every message in them with the index of its tier.
struct Walked {
    tiers: Vec<Tier>,
    tier_of: HashMap<[u8; 16], usize>,
}

/// One account's leading rows that satisfy every text scope and every predicate, in D-79's order,
/// being found.
pub(super) struct Ranking {
    predicates: Predicates,
    narrowing: Narrowing,
    /// How many rows are asked for.
    want: usize,
    /// The place in the order they come after.
    after: Option<Position>,
    found: Vec<(LocalId, u8, u64)>,
    stage: Stage,
}

enum Stage {
    /// Which documents match, and in which fields.
    Weighing(Weighing),
    /// A small tier, looked up by its documents.
    Direct {
        weighted: Vec<(i64, u8)>,
        weight: u8,
        left: Vec<i64>,
        rows: Vec<(LocalId, u64)>,
    },
    /// Which message each member of the walked tiers is.
    Keying {
        walked: Walked,
        members: Vec<(i64, usize)>,
        at: usize,
    },
    /// The leading tiers that narrowing left small.
    LookingUp(LookingUp),
    /// The walk of the order index, after the last entry it passed.
    Walking {
        walked: Walked,
        place: (i64, Vec<u8>),
        ended: bool,
    },
    Done,
}

/// The leading tiers that narrowing left small, looked up rather than walked for (#353).
///
/// Whether a tier is walked is first decided on its size among every match, before the
/// operators' candidates are known. A narrowed tier keeps only the matches the operators also
/// name, so a heavy tier large enough to walk can come out of keying with a few hundred
/// members spread over the whole mailbox — and completing it walks most of D-55's order index
/// to reach its oldest. Measured at the full scale corpus, that walk was most of what an
/// operator combined with a word read beyond the word alone. Decided again on the narrowed
/// size, such a tier costs what a small tier costs anywhere: its members' rows.
///
/// Only the leading tiers can be: once one is walked, the same walk serves every lighter one.
/// A tier looked up is complete, and its members leave `tier_of` so the walk passes over them.
struct LookingUp {
    walked: Walked,
    /// The tier being looked up, and its members still to read. `None` before it has been
    /// decided that it is small.
    at: usize,
    left: Option<Vec<LocalId>>,
}

impl Ranking {
    /// A text query's rows. `narrowing` is what the structured operators name from indexes of
    /// their own, where they name few enough to be worth it ([`super::narrow`]); a match outside
    /// it is passed over without being read.
    pub(super) fn new(
        weighing: Weighing,
        predicates: Predicates,
        narrowing: Narrowing,
        want: usize,
        after: Option<Position>,
    ) -> Self {
        Self {
            predicates,
            narrowing,
            want,
            after,
            found: Vec::new(),
            stage: if want == 0 {
                Stage::Done
            } else {
                Stage::Weighing(weighing)
            },
        }
    }

    /// A structured query's rows in D-55's order, when its operators name few enough candidates
    /// from an index of their own to walk the order index for them rather than read a message
    /// row per entry (#340).
    pub(super) fn listed(narrowing: Narrowing, want: usize, after: Option<Position>) -> Self {
        let named = narrowing.set.as_ref().map_or(0, HashSet::len);
        let tier_of = narrowing
            .set
            .iter()
            .flatten()
            .map(|id| (*id, 0))
            .collect::<HashMap<_, _>>();
        Self {
            predicates: Predicates::default(),
            narrowing,
            want,
            after,
            found: Vec::new(),
            stage: if want == 0 || named == 0 {
                Stage::Done
            } else {
                Stage::Walking {
                    walked: Walked {
                        tiers: vec![Tier::new(0, named)],
                        tier_of,
                    },
                    place: before_all(),
                    ended: false,
                }
            },
        }
    }

    /// Read some more, and answer whether the rows are known.
    ///
    /// # Errors
    /// The store refused.
    pub(super) fn step(&mut self, store: &Connection, rows: u32) -> Result<bool, String> {
        self.stage = match core::mem::replace(&mut self.stage, Stage::Done) {
            Stage::Weighing(mut weighing) => match weighing.step(store)? {
                None => Stage::Weighing(weighing),
                Some(mut weighted) => {
                    // A tier wholly before the place to continue from has been shown.
                    if let Some(place) = self.after {
                        weighted.retain(|&(_, weight)| weight <= place.weight);
                    }
                    self.next_tier(weighted, 8)
                }
            },
            Stage::Direct {
                weighted,
                weight,
                mut left,
                rows: mut kept,
            } => {
                let mut budget = Budget::of(rows);
                while !left.is_empty()
                    && let Some(some) = budget.take()
                {
                    let docs = left.split_off(left.len().saturating_sub(some as usize));
                    let from = self.after.filter(|place| place.weight == weight);
                    let members = Members::Documents(&docs);
                    kept.extend(looked_up(store, members, &self.predicates, from)?);
                }
                if left.is_empty() {
                    self.take(weight, kept);
                    self.next_tier(weighted, weight)
                } else {
                    Stage::Direct {
                        weighted,
                        weight,
                        left,
                        rows: kept,
                    }
                }
            }
            Stage::Keying {
                mut walked,
                members,
                at,
            } => {
                let mut passing = Passing::of(rows);
                let narrow = self.narrowing.set.as_ref();
                match keyed(store, &members, at, narrow, &mut walked, &mut passing)? {
                    Some(at) => Stage::Keying {
                        walked,
                        members,
                        at,
                    },
                    None if narrow.is_some() => Stage::LookingUp(LookingUp {
                        walked,
                        at: 0,
                        left: None,
                    }),
                    None => Stage::Walking {
                        walked,
                        place: before_all(),
                        ended: false,
                    },
                }
            }
            Stage::LookingUp(looking) => self.look_up(store, looking, rows)?,
            Stage::Walking {
                walked,
                place,
                ended,
            } => self.walk(store, walked, place, ended, rows)?,
            Stage::Done => Stage::Done,
        };
        Ok(matches!(self.stage, Stage::Done))
    }

    /// The rows, once [`step`](Self::step) has said they are known, with D-79's features their
    /// weight stands for.
    pub(super) fn into_rows(self) -> Vec<(LocalId, Features)> {
        self.found
            .into_iter()
            .map(|(id, weight, received)| (id, featured(weight, received)))
            .collect()
    }

    /// How many rows are still wanted.
    const fn need(&self) -> usize {
        self.want.saturating_sub(self.found.len())
    }

    /// A tier looked up whole, taken into the answer in D-55's order.
    fn take(&mut self, weight: u8, mut rows: Vec<(LocalId, u64)>) {
        newest_first(&mut rows);
        rows.truncate(self.need());
        self.found.extend(
            rows.into_iter()
                .map(|(id, received)| (id, weight, received)),
        );
    }

    /// What the heaviest tier lighter than `below` is read by. The tiers are taken heaviest
    /// first, and from the first large one down they are all walked for at once.
    fn next_tier(&self, weighted: Vec<(i64, u8)>, below: u8) -> Stage {
        if self.need() == 0 {
            return Stage::Done;
        }
        let mut sizes = [0_usize; 8];
        for &(_, weight) in &weighted {
            sizes[usize::from(weight)] += 1;
        }
        let left: Vec<(u8, usize)> = (0..below)
            .rev()
            .map(|weight| (weight, sizes[usize::from(weight)]))
            .filter(|&(_, size)| size > 0)
            .collect();
        let Some(&(weight, size)) = left.first() else {
            return Stage::Done;
        };
        if size <= DIRECT_TIER {
            let left = weighted
                .iter()
                .filter(|&&(_, w)| w == weight)
                .map(|&(doc, _)| doc)
                .collect();
            return Stage::Direct {
                weighted,
                weight,
                left,
                rows: Vec::new(),
            };
        }
        let members: Vec<(i64, usize)> = weighted
            .iter()
            .filter_map(|&(doc, weight)| {
                left.iter()
                    .position(|&(w, _)| w == weight)
                    .map(|tier| (doc, tier))
            })
            .collect();
        Stage::Keying {
            walked: Walked {
                // Their sizes are what keying leaves of them.
                tiers: left.iter().map(|&(w, _)| Tier::new(w, 0)).collect(),
                tier_of: HashMap::with_capacity(members.len()),
            },
            members,
            at: 0,
        }
    }

    /// Whether what the operators name was listed decides which predicates are left to ask.
    const fn asked(&self) -> &Predicates {
        if self.narrowing.set.is_some() {
            &self.narrowing.asked
        } else {
            &self.predicates
        }
    }

    fn look_up(
        &self,
        store: &Connection,
        mut looking: LookingUp,
        rows: u32,
    ) -> Result<Stage, String> {
        let taken: usize = looking.walked.tiers[..looking.at]
            .iter()
            .map(|tier| tier.rows.len())
            .sum();
        let need = self.need().saturating_sub(taken);
        let at = looking.at;
        let walked = &mut looking.walked;
        let small = |tier: &&mut Tier| need > 0 && tier.size <= DIRECT_TIER;
        let Some(tier) = walked.tiers.get_mut(at).filter(small) else {
            return Ok(Stage::Walking {
                walked: looking.walked,
                place: before_all(),
                ended: false,
            });
        };
        let left = looking.left.get_or_insert_with(|| {
            let mut left = Vec::with_capacity(tier.size);
            walked.tier_of.retain(|id, t| {
                if *t == at {
                    left.push(LocalId::from_bytes(*id));
                }
                *t != at
            });
            left
        });
        let from = self.after.filter(|place| place.weight == tier.weight);
        let mut budget = Budget::of(rows);
        while !left.is_empty()
            && let Some(some) = budget.take()
        {
            let ids = left.split_off(left.len().saturating_sub(some as usize));
            tier.rows.extend(looked_up(
                store,
                Members::Messages(&ids),
                self.asked(),
                from,
            )?);
        }
        if left.is_empty() {
            newest_first(&mut tier.rows);
            tier.rows.truncate(need);
            tier.passed = tier.size;
            looking.at += 1;
            looking.left = None;
        }
        Ok(Stage::LookingUp(looking))
    }

    /// Fill the walked tiers from D-55's order index, newest first, until the first rows across
    /// them in D-79's order are known.
    fn walk(
        &mut self,
        store: &Connection,
        mut walked: Walked,
        mut place: (i64, Vec<u8>),
        mut ended: bool,
        rows: u32,
    ) -> Result<Stage, String> {
        let want = self.need();
        let settled = {
            let mut ask = Asker::new(store, self.asked())?;
            let mut passing = Passing::of(rows);
            let mut settled = settle(&mut walked.tiers, want, &mut ask, &mut passing)?;
            if settled == Settled::Open && !ended {
                let mut stmt = store
                    .prepare_cached(
                        "SELECT id, received_at_millis FROM message INDEXED BY message_order
                         WHERE (received_at_millis, id) < (?1, ?2)
                         ORDER BY received_at_millis DESC, id DESC",
                    )
                    .map_err(|e| e.to_string())?;
                let mut entries = stmt
                    .query(rusqlite::params![place.0, place.1])
                    .map_err(|e| e.to_string())?;
                loop {
                    let Some(row) = entries.next().map_err(|e| e.to_string())? else {
                        // The walk ran out: everything left is complete. Ask what has not been
                        // asked.
                        ended = true;
                        for tier in &mut walked.tiers {
                            tier.passed = tier.size;
                        }
                        settled = settle(&mut walked.tiers, want, &mut ask, &mut passing)?;
                        break;
                    };
                    let key: Vec<u8> = row.get(0).map_err(|e| e.to_string())?;
                    let received: i64 = row.get(1).map_err(|e| e.to_string())?;
                    let id = crate::rows::identity(&key)?;
                    place = (received, key);
                    if let Some(&tier) = walked.tier_of.get(&id.to_bytes()) {
                        pass(&mut walked.tiers[tier], id, received, self.after);
                        settled = settle(&mut walked.tiers, want, &mut ask, &mut passing)?;
                        if settled != Settled::Open {
                            break;
                        }
                    }
                    if passing.entry() {
                        settled = Settled::Paused;
                        break;
                    }
                }
            }
            settled
        };
        if settled == Settled::Paused {
            return Ok(Stage::Walking {
                walked,
                place,
                ended,
            });
        }
        for tier in walked.tiers {
            let take = tier.rows.len().min(self.need());
            for &(id, received) in &tier.rows[..take] {
                self.found.push((id, tier.weight, received));
            }
        }
        Ok(Stage::Done)
    }
}

/// The walk has passed `id`, a member of `tier`.
fn pass(tier: &mut Tier, id: LocalId, received: i64, after: Option<Position>) {
    let received = u64::try_from(received).unwrap_or(0);
    tier.passed += 1;
    // The place's own tier continues after it; a lighter one from its top.
    // Compared as the store compares them: received time, then identity's bytes.
    let shown = after.is_some_and(|place| {
        place.weight == tier.weight
            && (received, id.to_bytes()) >= (place.received_millis, place.message.to_bytes())
    });
    if !shown {
        tier.unasked.push_back((id, received));
    }
}

/// D-55's order.
fn newest_first(rows: &mut [(LocalId, u64)]) {
    rows.sort_unstable_by_key(|&(id, received)| core::cmp::Reverse((received, id.to_bytes())));
}

/// D-79's features a weight stands for. The rest are the caller's, which knows the query's terms.
pub(super) fn featured(weight: u8, received_millis: u64) -> Features {
    Features {
        matched_subject: weight & 4 != 0,
        matched_sender: weight & 2 != 0,
        matched_body: weight & 1 != 0,
        received_millis,
        ..Features::default()
    }
}

/// The members of a tier that are looked up.
enum Members<'a> {
    /// By the index's own identities, before anything narrowed them.
    Documents(&'a [i64]),
    /// By their messages' identities, once [`keyed`] has named them.
    Messages(&'a [LocalId]),
}

/// Some of a small tier's rows, looked up one by one — its cost is its size.
fn looked_up(
    store: &Connection,
    members: Members<'_>,
    predicates: &Predicates,
    from: Option<Position>,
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
            ids.iter().map(literal).collect::<Vec<_>>().join(", ")
        ),
    };
    let mut values = predicates.values.clone();
    for clause in &predicates.clauses {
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
    let mut stmt = store.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params_from_iter(values), |r| {
            Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?))
        })
        .map_err(|e| e.to_string())?;
    let mut kept = Vec::new();
    for row in rows {
        let (key, received) = row.map_err(|e| e.to_string())?;
        kept.push((
            crate::rows::identity(&key)?,
            u64::try_from(received).unwrap_or(0),
        ));
    }
    Ok(kept)
}

/// Which message each member from `at` on is, and the tier it is in: the key table, read across
/// the members' range in its own order — sequential pages rather than a probe each. A member
/// outside `narrow` is left out, and each tier's size is what is left. Answers where it stopped,
/// where that is before the end.
fn keyed(
    store: &Connection,
    members: &[(i64, usize)],
    mut at: usize,
    narrow: Option<&HashSet<[u8; 16]>>,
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
                walked.tier_of.insert(id, tier);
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

/// What the walk knows of the rows it is filling.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Settled {
    /// The wanted rows are known.
    Known,
    /// More entries must be passed first.
    Open,
    /// The step is over before either could be said.
    Paused,
}

/// Whether the first `want` rows across `tiers` in D-79's order are known — every heavier
/// tier complete, and enough of the one being filled. The predicates are asked of a tier's
/// passed members here, and only of the tier being filled, in order, until it has enough.
fn settle(
    tiers: &mut [Tier],
    want: usize,
    ask: &mut Asker<'_>,
    passing: &mut Passing,
) -> Result<Settled, String> {
    let mut need = want;
    for tier in tiers.iter_mut() {
        while tier.rows.len() < need {
            let Some((id, received)) = tier.unasked.pop_front() else {
                break;
            };
            if ask.passes(id)? {
                tier.rows.push((id, received));
            }
            if ask.reads() && passing.row() {
                return Ok(Settled::Paused);
            }
        }
        if tier.rows.len() >= need {
            return Ok(Settled::Known);
        }
        if !tier.complete() {
            return Ok(Settled::Open);
        }
        need -= tier.rows.len();
    }
    Ok(Settled::Known)
}

/// The predicates, asked of one message at a time.
struct Asker<'a> {
    stmt: Option<rusqlite::CachedStatement<'a>>,
    values: &'a [Value],
}

impl<'a> Asker<'a> {
    fn new(store: &'a Connection, predicates: &'a Predicates) -> Result<Self, String> {
        if predicates.clauses.is_empty() {
            return Ok(Self {
                stmt: None,
                values: &predicates.values,
            });
        }
        let mut sql = "SELECT 1 FROM message m WHERE m.id = ?".to_owned();
        for clause in &predicates.clauses {
            sql.push_str(" AND ");
            sql.push_str(clause);
        }
        Ok(Self {
            stmt: Some(store.prepare_cached(&sql).map_err(|e| e.to_string())?),
            values: &predicates.values,
        })
    }

    /// Whether asking reads anything.
    const fn reads(&self) -> bool {
        self.stmt.is_some()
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
