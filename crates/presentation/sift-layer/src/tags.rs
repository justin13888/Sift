//! FR-37's tags, as a shell offers them.

use sift_foundation::identity::AccountId;
use sift_session::{Tag, TagNode};

use crate::Failed;
use crate::layer::Layer;

impl Layer {
    /// Every tag a message in the selection carries, once each (#312).
    ///
    /// # Errors
    /// The store could not be read.
    pub fn selection_tags(&self) -> Result<Vec<Tag>, Failed> {
        Ok(self.locked()?.selection_tags()?)
    }

    /// Every tag one account's messages carry, once each (#312) — as last read, by the refresh
    /// [`Layer::request_counts`] asks for, and `None` where it has not been, as
    /// [`Layer::folders`] is (D-152).
    #[must_use]
    pub fn account_tags(&self, account: AccountId) -> Option<Vec<Tag>> {
        self.published_flat_tags(account)
    }

    /// The same as a tree, by the separator the names use, read at the same moment.
    #[must_use]
    pub fn account_tag_tree(&self, account: AccountId) -> Option<Vec<TagNode>> {
        self.published_tags(account)
    }
}
