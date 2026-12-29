//! Which documents match a query's text, and what D-79 credits each: the index's own lists, read
//! one statement at a time (#340, D-158).
//!
//! # The one statement a step does not bound
//!
//! Each list is taken whole. The index merges every word a prefix could begin before it gives up
//! the first document, so asking it for a page at a time would do that merge once per page. What a
//! step is held to is one of these statements, which reads nothing but numbers.

use std::collections::VecDeque;

use rusqlite::Connection;
use sift_index::query::{Column, TextScope};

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

    const fn slot(self) -> Option<usize> {
        match self {
            Self::Subject => Some(0),
            Self::Sender => Some(1),
            Self::Body => Some(2),
            Self::Other => None,
        }
    }
}

/// One statement still to be asked of the index.
struct Ask {
    expression: String,
    /// The credited group it is of, where the credit orders anything.
    credit: Option<usize>,
    /// Whether it is its term's last, after which a document must have matched one of them.
    last: bool,
}

/// Every document matching every scope, being found.
pub(super) struct Weighing {
    asks: VecDeque<Ask>,
    /// The documents matching every term finished with. `None` before the first.
    matched: Option<Vec<i64>>,
    /// Those matching the term being asked, in any group so far.
    found: Vec<i64>,
    /// Per credited group, every document any scope matched there.
    credit: [Vec<i64>; 3],
}

impl Weighing {
    /// `relevance` is whether the field credit orders the matches at all; without it a term is
    /// one statement, and every match weighs the same.
    pub(super) fn new(scopes: &[(TextScope<'_>, bool)], relevance: bool) -> Self {
        let mut asks = VecDeque::new();
        for (scope, _) in scopes {
            if relevance {
                for group in Group::ALL {
                    let columns: Vec<Column> = scope
                        .columns
                        .iter()
                        .copied()
                        .filter(|c| Group::of(*c) == group)
                        .collect();
                    if !columns.is_empty() {
                        asks.push_back(Ask {
                            expression: scope.expression(&columns),
                            credit: group.slot(),
                            last: false,
                        });
                    }
                }
            } else {
                asks.push_back(Ask {
                    expression: scope.expression(scope.columns),
                    credit: None,
                    last: false,
                });
            }
            if let Some(ask) = asks.back_mut() {
                ask.last = true;
            }
        }
        Self {
            asks,
            matched: None,
            found: Vec::new(),
            credit: Default::default(),
        }
    }

    /// Ask the index one more thing. Once there is nothing left to ask, every document matching
    /// every scope, ascending, with its weight.
    ///
    /// # Errors
    /// The store refused.
    pub(super) fn step(&mut self, store: &Connection) -> Result<Option<Vec<(i64, u8)>>, String> {
        if let Some(ask) = self.asks.pop_front() {
            let list = documents(store, &ask.expression)?;
            if let Some(slot) = ask.credit {
                self.credit[slot] = union(&self.credit[slot], &list);
            }
            self.found = if self.found.is_empty() {
                list
            } else {
                union(&self.found, &list)
            };
            if ask.last {
                let found = core::mem::take(&mut self.found);
                let so_far = match self.matched.take() {
                    None => found,
                    Some(so_far) => intersection(&so_far, &found),
                };
                if so_far.is_empty() {
                    // Terms are conjunctive, so no later one can bring a document back.
                    self.asks.clear();
                }
                self.matched = Some(so_far);
            }
        }
        Ok(self.asks.is_empty().then(|| self.weighed()))
    }

    fn weighed(&mut self) -> Vec<(i64, u8)> {
        let mut cursors = [0usize; 3];
        self.matched
            .take()
            .unwrap_or_default()
            .into_iter()
            .map(|doc| {
                // Each list is ascending, as `matched` is, so one cursor apiece walks them.
                let mut weight = 0;
                for group in Group::ALL {
                    let Some(slot) = group.slot() else { continue };
                    let list = &self.credit[slot];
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
            .collect()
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
