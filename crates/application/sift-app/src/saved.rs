//! FR-44 — saved searches, which a shell draws as smart folders.
//!
//! # A kept query is the user's act, and the one exception to not keeping queries
//!
//! Privacy's rule is that queries are not retained. A saved search is retained because the
//! person named it and asked for it to be kept: the query text, its name, and its scope, in
//! the installation's sealed registry and nowhere else — never a credential-store item, never a
//! line of the diagnostic log, and never sent anywhere. What a person merely typed is still
//! forgotten.
//!
//! # Running one is typing it
//!
//! [`App::run_saved_search`] is [`App::search_in`] over the kept query and scope: FR-20's
//! grammar, FR-21's provenance and D-79's order are the search's own, so a smart folder cannot
//! drift from the search it was made from. A shell that runs the query through its ordinary
//! search path, with the scope beside it, gets the same answer.
//!
//! # Counts ride a refresh that already happens (D-130)
//!
//! A count is local and bounded by L-43, and nothing else: no timer, no wheel entry, no
//! server. A shell asks for it on the refresh that already redraws its folders' unread counts,
//! which a wheel fire or a gesture causes — so a saved search adds no wakeup, and with no
//! window open nothing counts at all. It is taken in steps ([`App::begin_saved_count`]), so
//! what it reads never holds the application for longer than one of them (D-152). The counts
//! are not kept here.

use sift_foundation::identity::AccountId;
use sift_foundation::limits::L59_READ_STEP_ROWS;

use crate::App;
use crate::container::{self, Saved};
use crate::search::{Counting, Report};

/// How many messages a saved search matches, as the sidebar shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    /// At most L-43.
    pub matches: u32,
    /// Whether more match past `matches` — L-43 reached, and the count is a floor.
    pub more: bool,
}

/// Why a saved search has no count to give.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Uncounted {
    /// The account or the folder it is narrowed to is gone. It has no count, and counting it
    /// again finds none.
    Gone(String),
    /// A store could not be read. Whatever it was last counted at still stands.
    Refused(String),
}

impl From<Uncounted> for String {
    fn from(why: Uncounted) -> Self {
        match why {
            Uncounted::Gone(why) | Uncounted::Refused(why) => why,
        }
    }
}

impl App {
    /// Every saved search, in the user's order. None in scratch mode, which keeps nothing.
    ///
    /// # Errors
    /// The registry could not be read.
    pub fn saved_searches(&self) -> Result<Vec<Saved>, String> {
        self.container
            .as_ref()
            .map_or_else(|| Ok(Vec::new()), container::Container::saved_searches)
    }

    /// Keep a search under `name`, scoped as a search is: every account, one, or one folder
    /// of one. Last in the order. Returns its identity.
    ///
    /// # Errors
    /// The name or the query is blank, the scope names an account or folder this installation
    /// does not hold, or there is no container — scratch mode keeps nothing, and saying so is
    /// better than accepting a search that will not survive the process.
    pub fn save_search(
        &mut self,
        name: &str,
        query: &str,
        account: Option<&str>,
        folder: Option<i64>,
    ) -> Result<i64, String> {
        let (name, query, account) = self.checked(name, query, account, folder)?;
        self.container_mut()?
            .save_search(name, query, account, folder)
    }

    /// Rename a saved search, change its query, or change its scope. It keeps its place.
    ///
    /// # Errors
    /// As [`App::save_search`], or there is no such search.
    pub fn edit_saved_search(
        &mut self,
        id: i64,
        name: &str,
        query: &str,
        account: Option<&str>,
        folder: Option<i64>,
    ) -> Result<(), String> {
        let (name, query, account) = self.checked(name, query, account, folder)?;
        let saved = Saved {
            id,
            name: name.to_owned(),
            query: query.to_owned(),
            account,
            folder,
        };
        self.container_mut()?.edit_saved_search(&saved)
    }

    /// Forget a saved search. Nothing in any mailbox changes.
    ///
    /// # Errors
    /// The registry refused, or there is no container.
    pub fn remove_saved_search(&mut self, id: i64) -> Result<(), String> {
        self.container_mut()?.remove_saved_search(id)
    }

    /// Move a saved search to place `to` in the order; past the end is the end.
    ///
    /// # Errors
    /// The registry refused, there is no such search, or there is no container.
    pub fn move_saved_search(&mut self, id: i64, to: usize) -> Result<(), String> {
        self.container_mut()?.move_saved_search(id, to)
    }

    /// Run a saved search: [`App::search_in`] over its query and scope.
    ///
    /// # Errors
    /// There is no such search, its account or folder is gone, or the store refused.
    pub fn run_saved_search(&mut self, id: i64, limit: u32) -> Result<Report, String> {
        let saved = self.saved(id)?;
        let account = self.scope_name(&saved)?;
        self.search_in(&saved.query, account.as_deref(), saved.folder, limit)
    }

    /// How many messages `saved` matches locally, read up to L-43 — what the sidebar draws
    /// beside it. The server is never asked: a count is not a search anyone ran.
    ///
    /// Counted to the end without letting go of anything, for a caller that shares the
    /// application with nobody.
    ///
    /// # Errors
    /// Its account or folder is gone, or the store refused.
    pub fn saved_search_count(&self, saved: &Saved) -> Result<Count, String> {
        let rows = u32::try_from(L59_READ_STEP_ROWS).unwrap_or(u32::MAX);
        let mut counting = self.begin_saved_count(saved)?;
        loop {
            if let Some(count) = counting.step(self, rows)? {
                return Ok(count);
            }
        }
    }

    /// Start [`App::saved_search_count`], for a caller that takes it a step at a time and lets
    /// go of the application in between.
    ///
    /// # Errors
    /// Its account or folder is gone, or the store refused to say.
    pub fn begin_saved_count(&self, saved: &Saved) -> Result<Counting, Uncounted> {
        let account = self.scope_name(saved).map_err(Uncounted::Gone)?;
        self.begin_count(&saved.query, account.as_deref(), saved.folder)
    }

    fn saved(&self, id: i64) -> Result<Saved, String> {
        self.saved_searches()?
            .into_iter()
            .find(|s| s.id == id)
            .ok_or_else(|| format!("no saved search {id}"))
    }

    /// The label of the account `saved` is scoped to, or `None` for every account.
    fn scope_name(&self, saved: &Saved) -> Result<Option<String>, String> {
        saved
            .account
            .map(|id| {
                self.accounts
                    .iter()
                    .find(|(_, a)| a.id == id)
                    .map(|(name, _)| name.clone())
                    .ok_or_else(|| format!("no account {id}"))
            })
            .transpose()
    }

    /// The name and query trimmed and not blank, and the scope one this installation holds,
    /// by identity — a label is not kept, because a rename would retarget it.
    fn checked<'t>(
        &self,
        name: &'t str,
        query: &'t str,
        account: Option<&str>,
        folder: Option<i64>,
    ) -> Result<(&'t str, &'t str, Option<AccountId>), String> {
        let (name, query) = (name.trim(), query.trim());
        if name.is_empty() {
            return Err("a saved search needs a name".into());
        }
        if query.is_empty() {
            return Err("a saved search needs a query".into());
        }
        self.check_folder(account, folder)?;
        let account = account
            .map(|name| {
                self.accounts
                    .get(name)
                    .map(|a| a.id)
                    .ok_or_else(|| format!("no account `{name}`"))
            })
            .transpose()?;
        Ok((name, query, account))
    }

    fn container_mut(&mut self) -> Result<&mut container::Container, String> {
        self.container.as_mut().ok_or_else(|| {
            "this session has no container, so a saved search would not survive it".into()
        })
    }
}

#[cfg(test)]
mod tests;
