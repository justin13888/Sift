//! The wheel's flush: one account's queue sent in back-to-back batches within one fire (#317).

use crate::{App, Locked, sync::Asked};

impl App {
    /// Send what is queued for one account, one capability-sized batch after another.
    ///
    /// **Within the fire that is already being taken.** One batch per fire made a bulk
    /// gesture wait a wheel interval per batch: five hundred archives at twenty a batch were
    /// twenty-five minutes from the gesture to the last request. Draining here costs no wakeup
    /// of its own and adds no loop the scheduler does not own — nothing sleeps, and the next
    /// batch goes out the moment the last one is answered.
    ///
    /// Each batch is [`App::flush_held`]'s three steps, so the application is let go of across
    /// every round trip (D-122), D-85's durable marker precedes every request, and a person can
    /// triage between batches.
    ///
    /// It stops at the first batch that:
    /// - sends nothing and settles nothing — the queue is empty of anything sendable, writes are
    ///   withheld, the account is paused, a stated delay has not run out (D-87), or the wait
    ///   after earlier flushes nothing answered has not (D-137);
    /// - fails, a throttle included: the batch's own stated delay becomes the floor the next
    ///   fire honours, the throttled batch returns to `Pending`, and everything not yet
    ///   issued stays there;
    /// - had an intent the provider answered as transient, which another batch now would only
    ///   send again.
    ///
    /// So every batch it goes on from took at least one intent out of what can be sent, and it
    /// ends.
    pub fn drain_held<L: Locked + ?Sized>(lock: &mut L, name: &str) -> Drained {
        let mut drained = Drained::default();
        loop {
            let (flushed, sent_back) = match Self::flush_step(lock, name, Asked::ByTheWheel) {
                Ok(step) => step,
                Err(why) => {
                    drained.failure = Some(why);
                    return drained;
                }
            };
            let report = flushed.report;
            let progressed = report.issued > 0 || report.quarantined > 0 || !report.gone.is_empty();
            let go_on = progressed && !sent_back && flushed.error.is_none() && flushed.queued > 0;
            drained.notices.extend(flushed.notices);
            drained.batches.push(report);
            if !go_on {
                return drained;
            }
        }
    }
}

/// What one fire's flush of one account came to: every batch it sent, in order.
#[derive(Debug, Default, Clone)]
pub struct Drained {
    /// Each batch's report, the last one included whether or not it sent anything.
    pub batches: Vec<sift_mutations::flush::FlushReport>,
    /// D-38's reconciliation notices from every batch.
    pub notices: Vec<sift_foundation::state::State>,
    /// The account could not be flushed at all: removed, busy, or unreachable.
    pub failure: Option<String>,
}
