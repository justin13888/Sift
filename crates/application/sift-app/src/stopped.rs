//! What a person can do about an intent that has stopped (#406): try it again, or let it go. And
//! the one case where nobody has to — its message is gone.

use crate::{App, OpenAccount, Remote, journal, open_account::AnswerWait};
use sift_mutations::flush::{Located, Resolve};
use sift_mutations::intent::State;

impl App {
    /// Put an expired or quarantined intent back in play, with the whole of L-17 — D-85.
    ///
    /// The journal first, as FR-14 has a gesture: a refusal leaves the intent stopped. Nothing
    /// is sent here. The account's flush sends it, under the write-permission gate
    /// ([`App::may_issue`]) every other intent waits behind.
    ///
    /// `confirmed` answers FR-14's single exception. A permanent delete was confirmed when it
    /// was made, up to L-17 or longer ago, and sending it is as final now as it was then.
    ///
    /// # Errors
    /// No such account; the intent is not one that can be tried again
    /// ([`Queued::retryable`](sift_mutations::intent::Queued::retryable)); it needs a
    /// confirmation it was not given; or the journal refused.
    pub fn retry_intent(&mut self, name: &str, id: u128, confirmed: bool) -> Result<(), String> {
        let now = self.clock.wall_millis();
        let account = self.account(name)?;
        let again = account
            .queue
            .entries()
            .iter()
            .find(|q| q.id == id && q.retryable(&account.capabilities))
            .and_then(|q| account.queue.retried(q.id, now))
            .ok_or("that change is not one that can be tried again")?;
        if again.intent.requires_confirmation() && !confirmed {
            return Err(format!("`{}` must be confirmed first", again.operation()));
        }
        journal::record_retried(&account.store.journal, &again)
            .map_err(|why| format!("the journal refused the retry: {why}"))?;
        account.queue.retry(id, now);
        // Asked for now, as a new change is: D-137's wait is for what the wheel repeats.
        account.flush_wait = AnswerWait::default();
        Ok(())
    }

    /// Let an expired or quarantined intent go: out of the journal, then out of the queue,
    /// and never sent — D-85. One this build does not recognise included, because the person
    /// letting go of it is not Sift dropping it.
    ///
    /// # Errors
    /// No such account; the intent has not stopped, where its reversal is FR-15's
    /// compensation; or the journal refused, and it is still queued.
    pub fn dismiss_intent(&mut self, name: &str, id: u128) -> Result<(), String> {
        let account = self.account(name)?;
        if !account
            .queue
            .entries()
            .iter()
            .any(|q| q.id == id && q.state.needs_attention())
        {
            return Err("that change has not stopped, so it cannot be dismissed".to_owned());
        }
        journal::forget(&account.store.journal, id)
            .map_err(|why| format!("the journal refused to let the change go: {why}"))?;
        account.queue.dismiss(id);
        Ok(())
    }
}

impl OpenAccount {
    /// Settle every stopped intent whose message the store no longer holds, as a flush settles
    /// a pending one (#374). Run after a sync walk, which is what deletes messages.
    ///
    /// Only a message known to be gone counts: a store that could not be read answers
    /// [`Located::Unidentified`]. **Not an intent this build does not recognise**, which
    /// NFR-48 never drops: a later build decides it, or the person does.
    ///
    /// One the journal refuses to drop stays queued, and the next walk tries again.
    pub(crate) fn settle_stopped_gone(&mut self) {
        let resolve = Remote(&self.store.store);
        let gone: Vec<u128> = self
            .queue
            .entries()
            .iter()
            .filter(|q| q.recognised && q.state.needs_attention())
            .filter(|q| resolve.message(q.message) == Located::Gone)
            .map(|q| q.id)
            .collect();
        for id in gone {
            if journal::forget(&self.store.journal, id).is_ok() {
                self.queue.set_state(id, State::Settled);
            }
        }
        self.queue.collect_settled();
    }
}
