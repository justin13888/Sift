//! Which documents match a query's text, and what D-79 credits each: the index's own list, read
//! in one statement (#340, #380, D-158).
//!
//! # The one statement a step does not bound
//!
//! The list is taken whole. The index merges every word a prefix could begin before it gives up
//! the first document, so asking it for a page at a time would do that merge once per page.
//!
//! It is one statement for all of a query's terms and all of the fields credited. The index
//! passes over a document that lacks any term without giving it up, so the matches of a common
//! word beside a rare one are never handed over to be thrown away here, and each entry is read
//! once whatever it is credited for ([`sift_store::text::credited`]).

use rusqlite::Connection;
use sift_index::query::{Column, TextScope};
use sift_store::text::{COLUMNS, credited};

/// The credit a match in `column` earns: `Position`'s weight, subject 4, sender 2, body 1.
///
/// The preview and the body are both the text of the message. Recipients and attachment names
/// find a message, and earn it nothing.
const fn credit(column: Column) -> u8 {
    match column {
        Column::Subject => 4,
        Column::Sender => 2,
        Column::Snippet | Column::Body => 1,
        Column::Recipients | Column::Attachments => 0,
    }
}

/// What a query asks the index for.
pub(super) struct Weighing {
    /// Every term, each in every column it searches.
    expression: String,
    /// What a match in each of the table's columns earns.
    credits: [u8; COLUMNS],
}

impl Weighing {
    /// `relevance` is whether the field credit orders the matches at all; without it every match
    /// weighs the same.
    pub(super) fn new(scopes: &[(TextScope<'_>, bool)], relevance: bool) -> Self {
        let mut credits = [0; COLUMNS];
        if relevance {
            for (credited, column) in credits.iter_mut().zip(Column::ALL) {
                *credited = credit(*column);
            }
        }
        Self {
            expression: super::matching::every_scope(scopes),
            credits,
        }
    }

    /// Every document matching every term, ascending, with its weight: the credit of every field
    /// any of them matched in.
    ///
    /// # Errors
    /// The store refused.
    pub(super) fn weighed(&self, store: &Connection) -> Result<Vec<(i64, u8)>, String> {
        credited(store, &self.expression, self.credits).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_match_earns_by_its_field() {
        assert_eq!(COLUMNS, Column::ALL.len());
        let earned: Vec<u8> = Column::ALL.iter().map(|c| credit(*c)).collect();
        assert_eq!(earned, [4, 2, 0, 1, 1, 0]);
    }
}
