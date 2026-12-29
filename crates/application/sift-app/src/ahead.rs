//! D-73's second prefetch: the messages either side of the one being read, so that moving to one
//! finds its body here (#492).
//!
//! # A set the reader replaces, not a queue it adds to
//!
//! Every message chosen replaces the set, and choosing none empties it, so what is fetched is
//! what is beside the reader **now**: running down a list leaves nothing behind it to fetch. It
//! holds at most [`L62_FETCHED_AHEAD`].
//!
//! # A person's open comes first
//!
//! Nothing is fetched ahead while any request waits for a provider or a render, or is out with
//! one, and this is asked again before each message. So an open waits for at most the message
//! being fetched when it was made — and where that is the message it wants, it is drawn from what
//! that fetch brings rather than from a second one.
//!
//! # Prefetch's rules, and nothing of an open
//!
//! The gate is [`crate::prefetch`]'s, asked before each message, and what is fetched is kept as
//! its bodies are: unopened, so first to go under the budget. **No document is opened, no remote
//! image or attachment is asked for, and nothing is marked read**, here or on a server.
//!
//! An account whose adapter another job has, or that has not been connected yet, is passed over
//! rather than waited for: the open itself will do as well. A throttled account is asked nothing
//! more ahead until the delay it named has passed; any other failure of the provider ends the
//! set. The next message chosen is the retry.

use std::collections::{BTreeMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};

use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::limits::L62_FETCHED_AHEAD;
use sift_provider::adapter::Failure;

use crate::document::BodyTarget;
use crate::prefetch::{Brought, bring};
use crate::{App, Live, Locked};

/// What is still to be fetched ahead, and who asked not to be asked.
#[derive(Debug, Default)]
pub(crate) struct Ahead {
    /// The set as it was asked for. A list redrawn around the same message asks for the same
    /// one, and what could not be fetched is not asked for again because of it.
    asked: Vec<LocalId>,
    wanted: VecDeque<LocalId>,
    /// When each throttled account may be asked again, in wall time. One entry an account, and
    /// none once it has passed.
    throttled: BTreeMap<AccountId, u64>,
}

/// One message to fetch, with its account lent for it.
struct Step {
    message: LocalId,
    target: BodyTarget,
    adapter: Live,
}

impl App {
    /// Replace what is fetched ahead with `messages`, nearest first and at most
    /// [`L62_FETCHED_AHEAD`] of them. Whether there is something to fetch now.
    pub fn fetch_ahead(&mut self, messages: &[LocalId]) -> bool {
        let most = usize::try_from(L62_FETCHED_AHEAD).unwrap_or(usize::MAX);
        let messages = &messages[..messages.len().min(most)];
        if self.ahead.asked != messages {
            self.ahead.asked = messages.to_vec();
            self.ahead.wanted = messages.iter().copied().collect();
        }
        self.ahead_waiting()
    }

    /// Whether anything is to be fetched ahead and nothing a person asked for is in its way.
    #[must_use]
    pub fn ahead_waiting(&self) -> bool {
        !self.ahead.wanted.is_empty() && !self.bodies_under_way()
    }

    /// Fetch what is wanted ahead, one message at a time, holding `lock` only for the store's
    /// part — D-122. Stops where a person's request arrives, with the rest still wanted.
    pub fn fetch_ahead_held<L: Locked + ?Sized>(lock: &mut L) {
        while let Some(Some(step)) = lock.with(Self::next_ahead) {
            let Step {
                message,
                target,
                adapter,
            } = step;
            let brought = catch_unwind(AssertUnwindSafe(|| {
                bring(adapter.as_ref(), &target.remote, target.headers)
            }));
            // Given back before anything is examined, a panic included.
            let arrived = lock.with(|app| {
                app.give_back(target.account, adapter);
                if let Ok(brought) = &brought {
                    app.keep_ahead(target.account, message, brought);
                }
                app.renders_pending()
            });
            if arrived == Some(true) && !lock.renders_elsewhere() {
                Self::serve_renders_held(lock);
                lock.answered();
            }
            if let Err(panic) = brought {
                resume_unwind(panic);
            }
        }
    }

    /// The next message to fetch, taken out of the set with its account lent. The ones that
    /// cannot be fetched now are dropped on the way.
    fn next_ahead(&mut self) -> Option<Step> {
        if self.bodies_under_way() {
            return None;
        }
        let now = self.clock.wall_millis();
        self.ahead.throttled.retain(|_, until| *until > now);
        while let Some(message) = self.ahead.wanted.pop_front() {
            let Ok(target) = self.body_target(message) else {
                continue;
            };
            let id = target.account;
            if self.ahead.throttled.contains_key(&id)
                || self.prefetch_gate(id).is_some()
                || self.prefetch_cached(id, message)
            {
                continue;
            }
            // Busy, or not connected: neither is worth a wait, or a credential read.
            if let Ok((_, adapter)) = self.lend(&target.owner) {
                return Some(Step {
                    message,
                    target,
                    adapter,
                });
            }
        }
        None
    }

    /// Keep what came back, and remember what the provider said.
    fn keep_ahead(&mut self, account: AccountId, message: LocalId, brought: &Brought) {
        if let Some(body) = &brought.body {
            self.keep_prefetched(account, message, body, brought.headers.as_ref());
        }
        match brought.failure {
            Some(Failure::Throttled { retry_after_millis }) => {
                let until = self.clock.wall_millis().saturating_add(retry_after_millis);
                self.ahead.throttled.insert(account, until);
            }
            Some(failure) if crate::prefetch::Stopped::of(failure).is_some() => {
                self.ahead.wanted.clear();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests;
