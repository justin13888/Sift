//! How many messages a query matches, counted in bounded steps (D-152, FR-44).
//!
//! A search answers *which* rows come first, so it has to weigh every match before it can cut.
//! A count has no order to honour: it is met by the first L-43 matches found anywhere, and it
//! can stop between any two messages. So it is not a search with a small limit. It takes a
//! query's candidates from whichever index names them, a step's worth at a time, asks each the
//! search's own predicates ([`matching::asked`]) and the overlay's opinion, and lets go of the
//! application before the next.
//!
//! A step costs what it examines, whatever is pending. The overlay is made once and again only
//! where what is pending has changed ([`Pending`]), and a statement names only those of its own
//! candidates that the overlay has an opinion about.
//!
//! What it counts is what the search would list, and a test holds the two together.
//!
//! # The one statement a step does not bound
//!
//! A query with text is answered by the index as a list of its own document numbers, and that
//! list is taken in one statement per account. The index merges every word a prefix could begin
//! before it gives up the first, so asking it for a page at a time would do that merge once per
//! page. Nothing but numbers is read, and it is the part of a keystroke NFR-5 already bounds.

use std::collections::{BTreeSet, VecDeque};

use rusqlite::types::Value;
use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::limits::L43_SAVED_SEARCH_COUNT;
use sift_foundation::shell_loop::assert_off;
use sift_index::query::{Query, Term};
use sift_mutations::queue::Overlay;

use super::matching::{self, seen_as_asked};
use super::narrow::Source;
use crate::budget::Budget;
use crate::pending::Pending;
use crate::rows::{Listed, Place, identity, literal, overlay_read_state, rows_through};
use crate::saved::{Count, Uncounted};
use crate::{App, OpenAccount};

/// One query's count, being taken.
pub struct Counting {
    query: Query,
    folder: Option<i64>,
    /// The accounts not yet finished, the one being counted first.
    accounts: VecDeque<AccountId>,
    /// Whether the query was asked of one account, whose going away is then a failure rather
    /// than fewer matches.
    scoped: bool,
    /// Where the account being counted has its candidates from. `None` before its first step.
    from: Option<VecDeque<Candidates>>,
    /// The overlay of the account being counted. The next account's takes its place.
    pending: Pending,
    /// The matches so far. Never more than L-43 and one: the one past it is what says there
    /// are more. By identity, because a message in two of a query's folders is one match.
    matched: BTreeSet<LocalId>,
}

impl core::fmt::Debug for Counting {
    /// Without the query, which is a person's text and is not written anywhere.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Counting")
            .field("accounts", &self.accounts)
            .field("matched", &self.matched.len())
            .finish_non_exhaustive()
    }
}

/// One index a query's candidates are taken from, and how far into it the count has got.
enum Candidates {
    /// The messages the user marked unread, which the store may still hold as read.
    Named(Vec<LocalId>),
    /// The full-text index's matches, by its own document numbers.
    Documents(Vec<i64>),
    /// One folder's locations, by the row that records each.
    Folder { id: i64, after: i64 },
    /// The unread messages, by identity.
    Unread { after: Option<LocalId> },
    /// Every message, in D-55's order, between the query's dates.
    Order { after: Option<Place> },
}

/// How many matches end a count: L-43, and the one that says there are more.
const ENOUGH: usize = L43_SAVED_SEARCH_COUNT as usize + 1;

impl App {
    /// Start counting what `input` matches in `account`, or in every account.
    pub(crate) fn begin_count(
        &self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
    ) -> Result<Counting, Uncounted> {
        let gone = |what: String| Err(Uncounted::Gone(what));
        let accounts = match account {
            None if folder.is_some() => return gone("a folder is one account's".to_owned()),
            None => self.accounts.values().map(|open| open.id).collect(),
            Some(name) => {
                let Some(open) = self.accounts.get(name) else {
                    return gone(format!("no account `{name}`"));
                };
                if let Some(folder) = folder
                    && !crate::folder::holds(open, folder).map_err(Uncounted::Refused)?
                {
                    return gone(format!("`{name}` has no folder {folder}"));
                }
                VecDeque::from([open.id])
            }
        };
        Ok(Counting {
            query: Query::parse(input),
            folder,
            accounts,
            scoped: account.is_some(),
            from: None,
            pending: Pending::default(),
            matched: BTreeSet::new(),
        })
    }
}

impl Counting {
    /// Examine at most `rows` of what is left, and fewer where they are slow to read, and
    /// answer once the count is known.
    ///
    /// # Errors
    /// The one account it was asked of is gone, or a store could not be read.
    pub fn step(&mut self, app: &App, rows: u32) -> Result<Option<Count>, Uncounted> {
        assert_off("a smart folder's count");
        let Some(&id) = self.accounts.front() else {
            return Ok(Some(self.counted()));
        };
        match app.accounts.values().find(|a| a.id == id) {
            None if self.scoped => {
                return Err(Uncounted::Gone(format!("no account {id}")));
            }
            // Removed since the count began: its mail is not what the query matches now.
            None => self.next_account(),
            Some(account) => self
                .examine(account, rows.max(1))
                .map_err(Uncounted::Refused)?,
        }
        let known = self.matched.len() >= ENOUGH || self.accounts.is_empty();
        Ok(known.then(|| self.counted()))
    }

    fn counted(&self) -> Count {
        let found = self.matched.len();
        Count {
            matches: u32::try_from(found.min(ENOUGH - 1)).unwrap_or(u32::MAX),
            more: found >= ENOUGH,
        }
    }

    fn next_account(&mut self) {
        self.accounts.pop_front();
        self.from = None;
    }

    fn examine(&mut self, account: &OpenAccount, rows: u32) -> Result<(), String> {
        if self.from.is_none() {
            // Finding where to look is a step's work: the index's own list, or the overlay.
            return self.begin_account(account);
        }
        let mut budget = Budget::of(rows);
        while self.matched.len() < ENOUGH
            && let Some(some) = budget.take()
        {
            let Some(first) = self.from.as_mut().and_then(VecDeque::front_mut) else {
                break;
            };
            let (ids, more) = first.take(account, &self.query, some)?;
            if !more && let Some(from) = self.from.as_mut() {
                from.pop_front();
            }
            self.weigh(account, &ids)?;
        }
        if self.from.as_ref().is_some_and(VecDeque::is_empty) {
            self.next_account();
        }
        Ok(())
    }

    /// Find where the account's candidates are taken from, or that it can have none.
    fn begin_account(&mut self, account: &OpenAccount) -> Result<(), String> {
        let Some(asked) = matching::asked(account, &self.query, None, self.folder, "")? else {
            self.next_account();
            return Ok(());
        };
        let text = matching::scopes(&self.query);
        self.from = Some(if text.is_empty() {
            candidates(&asked.sources, self.pending.overlay(account))
        } else {
            let documents = documents(account, &matching::every_scope(&text))?;
            VecDeque::from([Candidates::Documents(documents)])
        });
        Ok(())
    }

    /// Ask each of `ids` what the query asks, and keep those that match.
    fn weigh(&mut self, account: &OpenAccount, ids: &[LocalId]) -> Result<(), String> {
        let overlay = self.pending.overlay(account);
        // Those the user has marked, whose stored read state is not the answer, are let past
        // the statement's own test of it. One marked against the query needs no reading at all.
        let (mut asking, mut marked) = (Vec::with_capacity(ids.len()), Vec::new());
        for id in ids {
            if let Some(unread) = overlay_read_state(overlay.for_message(*id)) {
                if !admits(&self.query, unread) {
                    continue;
                }
                marked.push(literal(id));
            }
            asking.push(literal(id));
        }
        if asking.is_empty() {
            return Ok(());
        }
        // Asked again rather than kept: what a person did since the last step is in it.
        let marked = marked.join(", ");
        let Some(asked) = matching::asked(account, &self.query, None, self.folder, &marked)? else {
            return Ok(());
        };
        let mut sql = format!(
            "SELECT m.id FROM message m WHERE m.id IN ({})",
            asking.join(", ")
        );
        for clause in &asked.clauses {
            sql.push_str(" AND ");
            sql.push_str(clause);
        }
        let mut stmt = account
            .store
            .store
            .prepare(&sql)
            .map_err(|e| e.to_string())?;
        let keys = stmt
            .query_map(rusqlite::params_from_iter(&asked.values), |r| {
                r.get::<_, Vec<u8>>(0)
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        let mut satisfying = Vec::with_capacity(keys.len());
        for key in keys {
            let id = identity(&key)?;
            if !self.matched.contains(&id) {
                satisfying.push(id);
            }
        }
        for row in rows_through(account, overlay, &Listed::All, &satisfying)? {
            if self.matched.len() < ENOUGH && seen_as_asked(&self.query, &row) {
                self.matched.insert(row.id);
            }
        }
        Ok(())
    }
}

/// Whether a message that reads as `unread` is one the query's read-state terms admit.
fn admits(query: &Query, unread: bool) -> bool {
    query
        .terms
        .iter()
        .all(|term| !matches!(term, Term::Unread(want) if *want != unread))
}

/// Where a query with no text finds its candidates: the smallest thing that names them all.
/// A folder where it names one, the unread mail where it asks for that, and every message
/// otherwise.
fn candidates(sources: &[Source], overlay: &Overlay) -> VecDeque<Candidates> {
    for source in sources {
        if let Source::Folders(folders) = source {
            return folders
                .iter()
                .map(|&id| Candidates::Folder { id, after: 0 })
                .collect();
        }
    }
    if sources.contains(&Source::Unread) {
        let marked = overlay
            .iter()
            .filter(|(_, intents)| overlay_read_state(intents) == Some(true))
            .map(|(id, _)| id)
            .collect();
        VecDeque::from([
            Candidates::Named(marked),
            Candidates::Unread { after: None },
        ])
    } else {
        VecDeque::from([Candidates::Order { after: None }])
    }
}

/// Every document `expression` matches, by the index's own number for it.
fn documents(account: &OpenAccount, expression: &str) -> Result<Vec<i64>, String> {
    account
        .store
        .store
        .prepare_cached("SELECT rowid FROM message_text WHERE message_text MATCH ?1")
        .map_err(|e| e.to_string())?
        .query_map([expression], |r| r.get(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<_, _>>()
        .map_err(|e| e.to_string())
}

impl Candidates {
    /// The next `rows` of them, and whether any may be left.
    fn take(
        &mut self,
        account: &OpenAccount,
        query: &Query,
        rows: u32,
    ) -> Result<(Vec<LocalId>, bool), String> {
        let store = &account.store.store;
        let want = rows as usize;
        let keyed = |sql: &str, values: &[Value]| -> Result<Vec<(i64, LocalId)>, String> {
            let mut stmt = store.prepare_cached(sql).map_err(|e| e.to_string())?;
            let found = stmt
                .query_map(rusqlite::params_from_iter(values), |r| {
                    Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            found
                .into_iter()
                .map(|(at, key)| Ok((at, identity(&key)?)))
                .collect()
        };
        let found = match self {
            Self::Named(ids) => {
                let taken = ids.split_off(ids.len().saturating_sub(want));
                return Ok((taken, !ids.is_empty()));
            }
            Self::Documents(documents) => {
                let taken = documents.split_off(documents.len().saturating_sub(want));
                let list = taken
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                let found = store
                    .prepare(&format!(
                        "SELECT docid, message_id FROM message_text_key WHERE docid IN ({list})"
                    ))
                    .map_err(|e| e.to_string())?
                    .query_map([], |r| r.get::<_, Vec<u8>>(1))
                    .map_err(|e| e.to_string())?
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|e| e.to_string())?;
                let ids = found
                    .iter()
                    .map(|key| identity(key))
                    .collect::<Result<_, _>>()?;
                return Ok((ids, !documents.is_empty()));
            }
            Self::Folder { id, after } => {
                let found = keyed(
                    "SELECT rowid, message_id FROM message_location
                     WHERE folder_id = ?1 AND rowid > ?2 ORDER BY rowid LIMIT ?3",
                    &[(*id).into(), (*after).into(), i64::from(rows).into()],
                )?;
                if let Some((at, _)) = found.last() {
                    *after = *at;
                }
                found
            }
            Self::Unread { after } => {
                // Spelled exactly as the partial index states it, which is what lets the
                // planner use it.
                let from = after.map_or_else(Vec::new, |id| id.to_bytes().to_vec());
                let found = keyed(
                    "SELECT 0, id FROM message
                     WHERE (flags & 1) = 0 AND id > ?1 ORDER BY id LIMIT ?2",
                    &[from.into(), i64::from(rows).into()],
                )?;
                *after = found.last().map(|(_, id)| *id).or(*after);
                found
            }
            Self::Order { after } => {
                let (over, under) = dates(query);
                // Past every identity at the latest moment the query admits, before the first.
                let (at, id) = after.map_or_else(
                    || (under, vec![0xFF_u8; 17]),
                    |place| (place.received_millis, place.id.to_bytes().to_vec()),
                );
                let found = keyed(
                    "SELECT received_at_millis, id FROM message
                     WHERE (received_at_millis, id) < (?1, ?2) AND received_at_millis > ?3
                     ORDER BY received_at_millis DESC, id DESC LIMIT ?4",
                    &[at.into(), id.into(), over.into(), i64::from(rows).into()],
                )?;
                *after = found
                    .last()
                    .map(|&(received_millis, id)| Place {
                        received_millis,
                        id,
                    })
                    .or(*after);
                found
            }
        };
        let more = found.len() >= want;
        Ok((found.into_iter().map(|(_, id)| id).collect(), more))
    }
}

/// The received times a query's dates leave: after the first, and no later than the second.
/// Only what bounds the walk; the predicates still ask each message.
fn dates(query: &Query) -> (i64, i64) {
    let millis = |m: u64| i64::try_from(m).unwrap_or(i64::MAX);
    query
        .terms
        .iter()
        .fold((i64::MIN, i64::MAX), |(over, under), term| match term {
            Term::After(m) => (over.max(millis(*m)), under),
            Term::Before(m) => (over, under.min(millis(*m))),
            _ => (over, under),
        })
}

#[cfg(test)]
mod tests;
