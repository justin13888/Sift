//! FR-34's flush: the panel's *send now*, asked for on the shell's loop and made on the worker.

use crate::announce::hold_notices;
use crate::bodies::serve_waiting;
use crate::layer::{Held, Layer};
use crate::post::{Task, post};
use crate::work::{FlushSink, Job};
use crate::{Failed, count};

/// What one flush did.
///
/// **A flush that is not authorized sends nothing and says so.** Writes are off until the user
/// turns them on for an account, and "the queue is held" is a different fact from "the queue is
/// empty".
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flushed {
    /// Whether the account may change its provider at all.
    pub authorized: bool,
    /// What the overlay holds because writes are off.
    pub held: u32,
    pub issued: u32,
    pub applied: u32,
    pub refused: u32,
    pub deferred: u32,
    pub reconciling: u32,
    pub quarantined: u32,
    /// What is still queued.
    pub queued: u32,
    /// Whether the round trip itself failed. What it says about the account arrives as its
    /// condition.
    pub failed: bool,
}

/// How a flush ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushAnswer {
    /// It ran, and this is what it did.
    Flushed(Flushed),
    /// Another job had the account's adapter out — D-122. The host is told when it is back.
    Busy,
    /// No account is under that label, or the store refused.
    Failed,
}

impl Layer {
    /// Send `label`'s queued changes now — FR-34. `answer` is called once, on the shell's loop,
    /// with the ticket returned here.
    ///
    /// # Errors
    /// The layer is shutting down, and `answer` is never called.
    pub fn request_flush(
        &self,
        label: &str,
        answer: impl FnOnce(u64, FlushAnswer) + Send + 'static,
    ) -> Result<u64, Failed> {
        let issued = {
            let mut flushes = self.flushes.lock()?;
            flushes.next += 1;
            let issued = flushes.next;
            flushes
                .waiting
                .insert(issued, (label.to_owned(), Box::new(answer)));
            issued
        };
        if self.dispatch(Job::Flush(label.to_owned())) {
            Ok(issued)
        } else {
            // Nothing will run it, which happens only once the layer is shutting down.
            if let Ok(mut flushes) = self.flushes.lock() {
                flushes.waiting.remove(&issued);
            }
            Err(Failed)
        }
    }

    /// Whether `label`'s changes may be sent to its provider at all.
    ///
    /// # Errors
    /// No account is under that label, or the choice could not be recorded.
    pub fn set_writes_enabled(&self, label: &str, enabled: bool) -> Result<(), Failed> {
        Ok(self
            .locked()?
            .app_mut()
            .set_writes_enabled(label, enabled)?)
    }

    /// Try a stopped change again — D-85. `confirmed` says the person was asked, where the
    /// change is a permanent delete.
    ///
    /// It goes back over its message at once, which arrives as a delivery, and is sent by the
    /// account's next flush.
    ///
    /// # Errors
    /// No account is under that label, the change is not one [`Queued::can_retry`] named, it
    /// needed a confirmation it was not given, or the journal refused.
    ///
    /// [`Queued::can_retry`]: crate::settings::Queued::can_retry
    pub fn retry_intent(&self, label: &str, intent: u128, confirmed: bool) -> Result<(), Failed> {
        self.locked()?
            .app_mut()
            .retry_intent(label, intent, confirmed)?;
        post(self, Task::Deliver);
        Ok(())
    }

    /// Let a stopped change go, unsent — D-85.
    ///
    /// # Errors
    /// No account is under that label, the change has not stopped, or the journal refused.
    pub fn dismiss_intent(&self, label: &str, intent: u128) -> Result<(), Failed> {
        self.locked()?.app_mut().dismiss_intent(label, intent)?;
        post(self, Task::Deliver);
        Ok(())
    }
}

/// FR-34's flush, on the worker: send, answer the tickets that were waiting, and hop.
///
/// **Through the refusing hold**: another job with the account's adapter out — which a pool
/// of one cannot produce today, and a wider one could — ends this one as busy rather than
/// queueing a second conversation behind the first (D-122), and the shell is told when the
/// account is back. Otherwise the session is held only across the queue work; a body request
/// waiting for the account is served between the round trip and the settle, as a sync serves
/// one.
pub(crate) fn flush_now(layer: &Layer, name: &str) {
    let answering: Vec<(u64, FlushSink)> = {
        let Ok(mut flushes) = layer.flushes.lock() else {
            return;
        };
        let tickets: Vec<u64> = flushes
            .waiting
            .iter()
            .filter(|(_, (n, _))| n == name)
            .map(|(t, _)| *t)
            .collect();
        tickets
            .into_iter()
            .filter_map(|t| flushes.waiting.remove(&t).map(|(_, sink)| (t, sink)))
            .collect()
    };
    // Every ticket for this account was answered by a flush already run: nothing asked for
    // this one, and it sends nothing.
    if answering.is_empty() {
        return;
    }
    let mut held = Held::refusing_lent(layer, name);
    let flushed = sift_app::App::flush_held(&mut held, name);
    let answer = match flushed {
        Ok(mut flushed) => {
            // D-38 — announced on the hop like the wheel's, so a refusal the panel's flush met
            // reaches the shell the same way whichever flush sent it.
            hold_notices(layer, core::mem::take(&mut flushed.notices));
            let report = &flushed.report;
            FlushAnswer::Flushed(Flushed {
                authorized: flushed.authorized,
                held: count(flushed.held),
                issued: count(report.issued),
                applied: count(report.applied),
                refused: count(report.refused),
                deferred: count(report.deferred),
                reconciling: count(report.reconciling),
                quarantined: count(report.quarantined),
                queued: count(flushed.queued),
                failed: flushed.error.is_some(),
            })
        }
        Err(_) if held.busy => FlushAnswer::Busy,
        Err(_) => FlushAnswer::Failed,
    };
    if let Ok(mut flushes) = layer.flushes.lock() {
        for (ticket, sink) in answering {
            flushes.done.push((ticket, sink, answer));
        }
    }
    // A ticket asked for while this flush was out is answered by another, which sends what was
    // queued after this one began.
    let again = layer
        .flushes
        .lock()
        .is_ok_and(|f| f.waiting.values().any(|(n, _)| n == name));
    if again {
        let _ = layer.dispatch(Job::Flush(name.to_owned()));
    }
    // The list is an observation, and a settled intent removes the overlay row that was
    // hiding a message — so the hop delivers before it answers.
    serve_waiting(layer);
    layer.while_live(|| {
        post(layer, Task::Flushed);
    });
}

/// Hand every finished flush to the panel that asked — on the shell's loop, every lock let go
/// of first, for the reason [`deliver`](crate::announce::deliver) gives.
pub(crate) fn deliver_flushes(layer: &Layer) {
    let done = match layer.flushes.lock() {
        Ok(mut flushes) => core::mem::take(&mut flushes.done),
        Err(_) => return,
    };
    for (ticket, sink, answer) in done {
        sink(ticket, answer);
    }
}
