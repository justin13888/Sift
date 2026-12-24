//! D-134 — holding a document's allowed fetches for one delay drawn for all of them.
//!
//! The broker holds and lets go; it neither draws the delay nor times it. The application
//! draws one number for the document, arms the wheel for it, and calls [`Broker::release`]
//! when that fires. A held grant waits where a grant already waits for a slot, so revoking the
//! document wakes and answers it the same way, and nothing has been asked of the network.
//!
//! **The wait has a bound of its own**, given with the hold. The wheel's fire runs behind
//! whatever the application's worker is doing, and a reader is told a longest wait; a hold
//! that outlived it would make that sentence false and leave the images waiting on nothing.

use super::{Broker, Grant, Unavailable};
use std::sync::PoisonError;
use std::time::{Duration, Instant};

/// Whether a document's allowed fetches may leave yet.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Hold {
    /// Nothing has been allowed under this document yet, so nothing was decided.
    #[default]
    Undecided,
    /// Held until released, and until this at the latest.
    Until(Instant),
    /// Free to leave: released, or never held.
    Free,
}

impl Broker {
    /// Whether this live document's delay is still to be decided. Asked at its first allowed
    /// request, so a document whose images are all refused draws nothing and arms nothing.
    #[must_use]
    pub fn awaits_delay(&self, token: &str) -> bool {
        self.documents
            .get(token)
            .is_some_and(|d| d.slots.lock().hold == Hold::Undecided)
    }

    /// Decide this document's delay, once: held for `at_most`, or not at all.
    ///
    /// Every fetch the document is ever granted shares the one decision. A second call changes
    /// nothing, so turning the setting on or off is the next document's business.
    pub fn delay(&self, token: &str, at_most: Option<Duration>) {
        if let Some(document) = self.documents.get(token) {
            let mut state = document.slots.lock();
            if state.hold == Hold::Undecided {
                state.hold = at_most.map_or(Hold::Free, |d| Hold::Until(Instant::now() + d));
            }
        }
    }

    /// Let a document's held fetches leave. Returns whether any hold was in place.
    pub fn release(&self, token: &str) -> bool {
        let Some(document) = self.documents.get(token) else {
            return false;
        };
        let mut state = document.slots.lock();
        let held = matches!(state.hold, Hold::Until(_));
        state.hold = Hold::Free;
        drop(state);
        document.slots.changed.notify_all();
        held
    }

    /// Whether `token` names a live document.
    #[must_use]
    pub fn is_live(&self, token: &str) -> bool {
        self.documents.contains_key(token)
    }
}

impl Grant {
    /// Whether this grant's document is held by D-134's delay right now.
    #[must_use]
    pub fn is_held(&self) -> bool {
        matches!(self.slots.lock().hold, Hold::Until(_))
    }

    /// Wait until the document's delay is over.
    ///
    /// # Errors
    /// [`Unavailable::Revoked`] where the document went while it was held. Never
    /// [`Unavailable::Deadline`]: the load's own time has not started.
    pub(crate) fn released(&self) -> Result<(), Unavailable> {
        let mut state = self.slots.lock();
        loop {
            if state.revoked {
                return Err(Unavailable::Revoked);
            }
            let Hold::Until(latest) = state.hold else {
                return Ok(());
            };
            let left = latest.saturating_duration_since(Instant::now());
            if left.is_zero() {
                state.hold = Hold::Free;
                self.slots.changed.notify_all();
                return Ok(());
            }
            state = self
                .slots
                .changed
                .wait_timeout(state, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}
