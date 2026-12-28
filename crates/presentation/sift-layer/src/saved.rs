//! FR-44's saved searches.

use sift_app::saved::Count;
use sift_foundation::identity::AccountId;

use crate::Failed;
use crate::accounts::{folder_scope, label_of};
use crate::layer::Layer;

/// One saved search, and how many messages it matches now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CountedSearch {
    /// Assigned once and never reused.
    pub id: i64,
    pub name: String,
    /// The query exactly as the user wrote it.
    pub query: String,
    /// The account it is narrowed to, or `None` for every account.
    pub account: Option<AccountId>,
    /// The folder of that account it is narrowed to, or `None` for all of them.
    pub folder: Option<i64>,
    /// `None` where it has not been counted since it was made or changed, and where its account
    /// or folder is gone. A store that refused a later count leaves the last one here.
    pub count: Option<Count>,
}

impl Layer {
    /// Every saved search, in the user's order, each with how many messages it matched when it
    /// was last counted (L-43) — by the refresh [`Layer::request_saved_search_counts`] asks for.
    ///
    /// The searches themselves are read here, from the registry: a row for each one a person
    /// made, and the call that follows making, renaming or moving one has to show it. **No mail
    /// is read** (D-152).
    ///
    /// # Errors
    /// The registry could not be read.
    pub fn saved_searches(&self) -> Result<Vec<CountedSearch>, Failed> {
        let saved = self.locked()?.app().saved_searches()?;
        Ok(saved
            .into_iter()
            .map(|saved| CountedSearch {
                count: self.published_count(&saved),
                id: saved.id,
                name: saved.name,
                query: saved.query,
                account: saved.account,
                folder: saved.folder,
            })
            .collect())
    }

    /// Keep a search, and answer its identity.
    ///
    /// # Errors
    /// The name or the query is empty, the scope names nothing held, or the registry could not
    /// be written.
    pub fn save_search(
        &self,
        name: &str,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
    ) -> Result<i64, Failed> {
        let folder = folder_scope(account, folder)?;
        let mut session = self.locked()?;
        let named = scope_label(session.app(), account)?;
        Ok(session
            .app_mut()
            .save_search(name, query, named.as_deref(), folder)?)
    }

    /// Replace a saved search's name, query and scope.
    ///
    /// # Errors
    /// As [`Layer::save_search`], or there is no such search.
    pub fn edit_saved_search(
        &self,
        id: i64,
        name: &str,
        query: &str,
        account: Option<AccountId>,
        folder: Option<i64>,
    ) -> Result<(), Failed> {
        let folder = folder_scope(account, folder)?;
        let mut session = self.locked()?;
        let named = scope_label(session.app(), account)?;
        Ok(session
            .app_mut()
            .edit_saved_search(id, name, query, named.as_deref(), folder)?)
    }

    /// Forget a saved search. The mail it found is untouched.
    ///
    /// # Errors
    /// There is no such search, or the registry could not be written.
    pub fn remove_saved_search(&self, id: i64) -> Result<(), Failed> {
        Ok(self.locked()?.app_mut().remove_saved_search(id)?)
    }

    /// Move a saved search to a place in the list.
    ///
    /// # Errors
    /// As [`Layer::remove_saved_search`].
    pub fn move_saved_search(&self, id: i64, to: usize) -> Result<(), Failed> {
        Ok(self.locked()?.app_mut().move_saved_search(id, to)?)
    }
}

/// The label of the account a saved search is narrowed to. An account that is not held is
/// refused rather than read as every account.
fn scope_label(app: &sift_app::App, account: Option<AccountId>) -> Result<Option<String>, Failed> {
    account
        .map(|account| label_of(app, account).ok_or(Failed))
        .transpose()
}
