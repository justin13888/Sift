//! FR-19, FR-20 and FR-21 — searching, and being honest about what was searched.
//!
//! # The interpretation is part of the result
//!
//! A structured query language nobody can see the parse of is one where a typo silently
//! becomes a free-text word and the user concludes their mail is missing. So a search returns
//! **what it understood** alongside what it found, and the shell shows it. That is a UX call
//! rather than a requirement, and it is the one that makes the operators usable: `form:alice`
//! is a plausible typo for `from:alice`, and the two produce very different result sets.
//!
//! An operator this build does not know stays free text rather than being dropped. `foo:bar`
//! in a subject line is something somebody might genuinely be searching for, and discarding it
//! would return the wrong results rather than none.
//!
//! # The whole mailbox, and then the limit
//!
//! Each account's own full-text index (D-5, D-80, one per account under D-6) is searched for
//! every message that satisfies every term, with FR-20's structured operators applied as
//! predicates on those same rows, and hands back its leading matches in D-79's order — as many
//! as could still be shown once the overlay has had its say, and no more, so a keystroke's cost
//! does not grow with the mailbox (NFR-5). The accounts' results are merged under D-79 — on features
//! that mean the same thing in every account, falling back to D-55's list order where the
//! query carries no relevance signal — and only **then** truncated to the number asked for.
//! Truncating first would search the newest page of each mailbox and report the rest as not
//! containing a match, which is indistinguishable from a mailbox with no such message in it.
//!
//! Rows are read **through the overlay** (D-51) as the merged order is walked, so a message the
//! user has just archived is not a result, and `is:unread` answers with the state the user
//! sees rather than the server's.
//!
//! # What is searched, and what is not, stated rather than implied
//!
//! Every message's sender, recipients, subject and preview are indexed at ingest. Body text
//! and attachment filenames are indexed when a body is **first fetched** (D-81), so the bodies
//! of messages nobody has opened are not in the local index — D-81's stated consequence, and
//! [`Report::caveats`] says so under every query it applies to. FR-21's server-side search is
//! how a query reaches those bodies, and a search that admits its scope is better than one that
//! quietly covers less than the user assumes.
//!
//! # FR-21 — two halves, and their labels
//!
//! [`App::search`] is the local half: no network, every keystroke, and a shell makes it in steps
//! off its main loop ([`App::begin_search`], D-158). It also plans the server half and reports how
//! many accounts it would ask ([`Report::delegable_accounts`]), and why any account the policy
//! tier holds back will not be asked. [`App::search_with_server`] is the second half, which a
//! shell runs after the first is on screen and off its main loop: each account whose declared
//! capability covers the query is asked for at most L-32 identifiers, what the store does not
//! hold arrives as envelopes and is ingested, and the result joins the local candidates under
//! D-79. Results are labelled by where they came from, because merging two sources without
//! saying which is which is the shape of the mistake FR-21 exists to prevent.

use std::collections::{BTreeSet, HashMap};

use rusqlite::OptionalExtension as _;
use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::limits::L32_SERVER_SEARCH_HITS;
use sift_index::merge::{self, Features, Result_};
use sift_index::query::{Column, Query, Term, TextScope};
use sift_provider::adapter::{Failure, SearchTerm};
use sift_provider::erased::ErasedAdapter;

use crate::rows::MessageRow;

use crate::{App, Locked, OpenAccount, UNREACHABLE};

mod counting;
mod matching;
mod narrow;
pub(crate) mod presence;
mod ranked;
pub(crate) mod reconcile;
mod report;
mod searching;
mod server;
mod weigh;

pub use counting::Counting;
use matching::{matching_only, seen_as_asked};
use report::{Coverage, caveats, describe, presence_known, rebuilding};
pub use searching::{Arrived, EveryHit, Searching};
use server::Plan;

/// A server search's loan of one account: whose, its adapter, and the hits it is owed.
type SearchLoan = (AccountId, crate::loan::Lent, usize);
/// FR-20's vocabulary and the per-token reading a shell shows as a query is typed, re-exported
/// so the boundary reaches the grammar through the application rather than around it.
pub use sift_index::query::{Field, OPERATORS, Operator, Reading, TokenCheck, Values, check};

/// Where a result came from — FR-21.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// Sift's own index found it.
    Local,
    /// The provider's search found it and Sift's own index did not — usually because the words
    /// matched are in a body nobody has opened. A message both found is labelled
    /// [`Source::Local`]: it is one row, and it was already in the local results.
    Server,
}

/// What a shell's list holds of a query, by the [`Source`] each row was labelled with. Selecting
/// every hit asks the two different things ([`App::every_hit`]).
#[derive(Debug, Clone, Default)]
pub struct Shown {
    pub local: Vec<LocalId>,
    pub server: Vec<LocalId>,
}

/// One result.
#[derive(Debug, Clone)]
pub struct Hit {
    pub row: MessageRow,
    pub source: Source,
    /// D-79's corpus-independent features of this message against this query — what placed
    /// it where it is in the merged order.
    pub features: Features,
}

/// A place in D-79's merged order: one local result, by what orders it (#293).
///
/// The order is total — weight, then received time, then local identity — and the same in
/// every account, so a place in it is a place in each account's own statement too, and the
/// next page is a range after it rather than an offset that a message arriving between pages
/// would shift into a duplicate or a gap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// The field credit the statement orders on: subject 4, sender 2, body 1, summed. Zero
    /// for a query with no relevance signal, which is ordered by received time alone.
    pub weight: u8,
    pub received_millis: u64,
    pub message: LocalId,
}

impl Position {
    /// Where `hit` stands. Only a local hit has a place in the local order.
    fn of(hit: &Hit) -> Self {
        Self::at(hit.row.id, &hit.features)
    }

    /// Where a local match of these features stands.
    fn at(message: LocalId, f: &Features) -> Self {
        Self {
            weight: 4 * u8::from(f.matched_subject)
                + 2 * u8::from(f.matched_sender)
                + u8::from(f.matched_body),
            received_millis: f.received_millis,
            message,
        }
    }

    /// Whether this place comes before `other`.
    fn precedes(&self, other: &Self) -> bool {
        (self.weight, self.received_millis, self.message)
            > (other.weight, other.received_millis, other.message)
    }
}

/// Where the next page of a search starts — [`Report::next`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    /// The last local result already shown. `None` where none was — a page filled entirely
    /// by the server half's results — so the local results start from the top.
    pub after: Option<Position>,
}

/// What a search found, and what it understood.
#[derive(Debug, Clone)]
pub struct Report {
    /// In D-79's merged order, truncated to the limit after the merge.
    pub hits: Vec<Hit>,
    /// How each term was read, in the order it was written. Shown to the user.
    pub interpretation: Vec<String>,
    /// What this query asked for that this build cannot answer, in the user's words.
    ///
    /// **Empty results and unsearched fields look identical**, and that is the failure this
    /// exists to prevent: a person who searches `has:attachment`, gets nothing, and concludes
    /// they have no attachments has been misled by a filter that was never evaluated. A search
    /// that admits its scope is better than one that quietly covers less than assumed.
    pub caveats: Vec<String>,
    /// Whether more local matches exist past [`Report::hits`], and where the next page starts
    /// if so (#293). `None` means these are all of them.
    ///
    /// A search cut at its limit and one that found exactly that many otherwise look the same,
    /// and "200 messages" read as complete is what makes the oldest matches unreachable and a
    /// later act on all of them an act on the first page only. [`App::search_after`] continues
    /// from it.
    pub next: Option<Cursor>,
    /// How many accounts could search server-side for this query and have not been asked.
    ///
    /// Non-zero from [`App::search`] exactly when [`App::search_with_server`] has something to
    /// add, which is how a shell knows to ask for the second half — and zero from the second
    /// half itself, which asked every one of them.
    pub delegable_accounts: usize,
    /// How many accounts' servers were asked and did not answer — a provider's failure, the
    /// connection dropping, a busy adapter. Always zero from [`App::search`].
    ///
    /// Counted apart from the caveats because it is the one thing a person can act on from
    /// the search itself: asking again may succeed, where an account that was held back by
    /// the network policy or a pause will be held back again.
    pub failed_accounts: usize,
    /// How many accounts in scope have a full-text index built by another reading of text,
    /// rebuilding from its own stored text on the next wheel fire (D-80).
    ///
    /// Until then their index is asked questions it was not written to answer, and a match
    /// that exists may be missed — so a search says so rather than returning a quietly partial
    /// answer. Its caveat is under every query with a text term.
    pub rebuilding_accounts: usize,
}

impl App {
    /// Search every account, or one.
    ///
    /// # Errors
    /// The named account does not exist, or the store refused.
    pub fn search(
        &mut self,
        input: &str,
        account: Option<&str>,
        limit: u32,
    ) -> Result<Report, String> {
        self.search_in(input, account, None, limit)
    }

    /// Search every account, or one, or **one folder of one** — FR-20's narrowing (#196).
    ///
    /// The folder is a scope rather than a query term, for the reason the account is: a shell
    /// that is looking at a folder already holds its identity, and spelling it as `in:` would
    /// mean matching a display name that two folders may share. It is D-83's local identity,
    /// so it means something only within the account named beside it.
    ///
    /// # Errors
    /// The named account does not exist, a folder was named without an account or is not one
    /// of that account's folders, or the store refused.
    pub fn search_in(
        &mut self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        limit: u32,
    ) -> Result<Report, String> {
        self.begin_search(input, account, folder, None, limit)?
            .finish(self)
    }

    /// The next page of a search — #293. The same query and scope as the search whose
    /// [`Report::next`] this is, and the local results that come after it in D-79's order.
    ///
    /// Local only: the server half is a first-page matter, capped at L-32 per account and
    /// already merged into the page it answered, so a continuation reports no delegable
    /// account. The interpretation and caveats are the query's, as on the first page.
    ///
    /// # Errors
    /// As [`App::search_in`].
    pub fn search_after(
        &mut self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        after: Cursor,
        limit: u32,
    ) -> Result<Report, String> {
        self.begin_search(input, account, folder, Some(after), limit)?
            .finish(self)
    }

    /// Every hit of a search, past any page's limit — FR-17's bulk form over search results
    /// (#294). In D-79's merged order, then each of `shown` this walk did not reach.
    ///
    /// `shown` is what the shell's list holds of this query: the server half's results, which
    /// the local index cannot find because what matched is in a body nobody opened, and which
    /// only exist for this query because the shell asked for them. A shown message is kept
    /// where it is still a result the user would see — the scope's, visible through the overlay
    /// (D-51), and answering the query's state terms as it reads now — so a hit archived since
    /// it was drawn is not acted on twice. Each message is in the answer once.
    ///
    /// **A shown message the local index found is asked the query's operators again (#484)**, so
    /// one drawn under `in:inbox` that has been moved since is not among them. Its text is not
    /// asked again: a message keeps the text it arrived with, and one whose body was evicted
    /// would stop matching while it is still what the user searched for. A message only the
    /// server found is asked neither, because it may match in ways this store does not know.
    ///
    /// The local results are read some at a time from the top, each time continuing after
    /// the last, until none is left. Nothing bounds the count: it is a query the user wrote
    /// and asked to act on whole, and each intent it becomes is a journal row like any
    /// selection's.
    ///
    /// # Errors
    /// As [`App::search_in`].
    pub fn every_hit(
        &mut self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        shown: &Shown,
    ) -> Result<Vec<LocalId>, String> {
        self.begin_every_hit(input, account, folder, shown.clone(), self.arrived())?
            .finish(self)
    }

    /// [`App::every_hit`], made the selection a gesture acts on, and marked as made over
    /// search results so FR-17's exclusion holds (#311). Returns how many it selected.
    ///
    /// # Errors
    /// As [`App::search_in`]. The selection is left as it was.
    pub fn select_every_hit(
        &mut self,
        input: &str,
        account: Option<&str>,
        folder: Option<i64>,
        shown: &Shown,
    ) -> Result<usize, String> {
        let every = self.every_hit(input, account, folder, shown)?;
        let count = every.len();
        self.selection = every;
        self.selection_from_search = true;
        Ok(count)
    }

    /// [`Report::rebuilding_accounts`] for the accounts in scope, and its caveat where the
    /// query asks the index anything.
    fn note_rebuilding(&self, names: &[String], query: &Query, report: &mut Report) {
        report.rebuilding_accounts = names
            .iter()
            .filter_map(|name| self.accounts.get(name))
            .filter(|a| self.index_stale(a.id))
            .count();
        report
            .caveats
            .extend(rebuilding(query, report.rebuilding_accounts));
    }

    /// The accounts a search covers: the one named, or every one.
    fn scope(&self, account: Option<&str>) -> Result<Vec<(AccountId, String)>, String> {
        Ok(match account {
            Some(name) => {
                let open = self
                    .accounts
                    .get(name)
                    .ok_or_else(|| format!("no account `{name}`"))?;
                vec![(open.id, name.to_owned())]
            }
            None => self
                .accounts()
                .map(|(name, open)| (open.id, name.clone()))
                .collect(),
        })
    }

    /// Whether `name` holds every message's attachment presence, so `has:attachment` is
    /// answered locally for mail nobody has opened: its ingest records it — a declared
    /// capability — and owes none to mail held from before it did (#288). A store that cannot
    /// say is not covered.
    fn records_attachments(&self, name: &str) -> bool {
        self.accounts.get(name).is_some_and(|a| {
            a.capabilities.records_attachments_at_ingest()
                && matches!(
                    sift_sync::ingest::attachment_presence_owed(&a.store.store),
                    Ok(false)
                )
        })
    }

    /// A folder scope names one folder of the one account in scope, or there is none.
    pub(crate) fn check_folder(
        &self,
        account: Option<&str>,
        folder: Option<i64>,
    ) -> Result<(), String> {
        let Some(folder) = folder else {
            return Ok(());
        };
        let name = account.ok_or("a folder is narrowed to within one account")?;
        let open = self
            .accounts
            .get(name)
            .ok_or_else(|| format!("no account `{name}`"))?;
        if crate::folder::holds(open, folder)? {
            Ok(())
        } else {
            Err(format!("`{name}` has no folder {folder}"))
        }
    }
}

impl Report {
    /// `hits` as `query`'s answer, before what is said about how it was searched.
    fn of(query: &Query, hits: Vec<Hit>, next: Option<Cursor>) -> Self {
        Self {
            hits,
            interpretation: query.terms.iter().map(describe).collect(),
            caveats: Vec::new(),
            next,
            delegable_accounts: 0,
            failed_accounts: 0,
            rebuilding_accounts: 0,
        }
    }
}

/// Whether `message` is in `folder` of `account` — a shown hit kept under a folder scope.
fn located_in(account: &OpenAccount, message: LocalId, folder: i64) -> Result<bool, String> {
    account
        .store
        .store
        .query_row(
            "SELECT 1 FROM message_location WHERE message_id = ?1 AND folder_id = ?2",
            rusqlite::params![message.to_bytes().to_vec(), folder],
            |_| Ok(()),
        )
        .optional()
        .map(|found| found.is_some())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests;
