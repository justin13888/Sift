//! FR-37's tags, as a shell offers them.

use sift_foundation::identity::AccountId;
use sift_session::{Session, Tag, TagNode};

use crate::Failed;
use crate::accounts::label_of;
use crate::layer::Layer;

impl Layer {
    /// Every tag a message in the selection carries, once each (#312).
    ///
    /// # Errors
    /// The store could not be read.
    pub fn selection_tags(&self) -> Result<Vec<Tag>, Failed> {
        Ok(self.locked()?.selection_tags()?)
    }

    /// Every tag one account's messages carry, once each (#312).
    ///
    /// # Errors
    /// No such account is held, or its store could not be read.
    pub fn account_tags(&self, account: AccountId) -> Result<Vec<Tag>, Failed> {
        self.of_account(account, Session::account_tags)
    }

    /// The same as a tree, by the separator the names use — as last read, and `None` where it
    /// has not been, as [`Layer::folders`] is.
    #[must_use]
    pub fn account_tag_tree(&self, account: AccountId) -> Option<Vec<TagNode>> {
        self.published_tags(account)
    }

    fn of_account<T>(
        &self,
        account: AccountId,
        read: impl FnOnce(&Session, &str) -> Result<T, String>,
    ) -> Result<T, Failed> {
        let session = self.locked()?;
        let label = label_of(session.app(), account).ok_or(Failed)?;
        Ok(read(&session, &label)?)
    }
}
