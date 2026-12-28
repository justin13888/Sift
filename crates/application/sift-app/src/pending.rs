//! What is pending on an account, kept from one step of a long read to the next (D-51, D-152).
//!
//! The overlay is derived from the whole queue, and a person can mark a whole mailbox read. A
//! step that made it again would cost what is pending rather than what it reads, and so would
//! every step after it. So a read that takes many steps makes it once, and again only where
//! what is pending has changed since. It goes with the read: nothing holds one between reads.

use sift_foundation::identity::AccountId;
use sift_mutations::queue::{Overlay, Revision};

use crate::OpenAccount;

/// One account's overlay, as current as the last time it was asked for.
#[derive(Debug, Default)]
pub struct Pending {
    /// Whose it is and of which state of their queue. `None` before the first.
    of: Option<(AccountId, Revision)>,
    overlay: Overlay,
    made: usize,
}

impl Pending {
    /// `account`'s overlay as it stands now.
    pub(crate) fn overlay(&mut self, account: &OpenAccount) -> &Overlay {
        let now = Some((account.id, account.queue.revision()));
        if self.of != now {
            self.overlay = account.queue.overlay();
            self.of = now;
            self.made += 1;
        }
        &self.overlay
    }

    /// How many times it was made: once for a read, and once more for each change to what is
    /// pending that the read met. What a test holds down.
    #[must_use]
    pub const fn made(&self) -> usize {
        self.made
    }
}
