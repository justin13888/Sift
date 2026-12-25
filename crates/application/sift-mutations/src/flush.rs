//! Issuing the queue — D-85's six states against a real provider.
//!
//! # The two orderings that make this correct, and the crash each one costs
//!
//! **The transition into `Issued` is durable and happens before the request leaves.** That
//! costs one durable write per intent, forever, and D-85 records the trade as its own weakest
//! point. What it buys is that a crash in the window is *recoverable*: on restart every
//! `Issued` intent moves to `Reconciling`, because a request that went out and whose answer
//! never came back is exactly that situation. The alternative — infer sent-versus-unsent at
//! startup — cannot be done correctly, and getting it wrong in the safe-looking direction
//! means re-issuing a delete.
//!
//! **A batch never contains two intents for the same message.** Intents against one message
//! apply in the order they were issued — always, including through batching and retry — and
//! two in one batch would apply in whatever order the provider chose. Intents against
//! *different* messages are unordered, which is the whole reason batching is possible at all.
//! [`Queue::next_batch`] holds that rule; this module relies on it and asserts it.
//!
//! # What this module does not decide
//!
//! When to run, and how long to wait after a failure. D-87 puts a stated delay on D-25's
//! wheel, and a flush that slept would be a per-account sleep loop.

use crate::intent::{Intent, State};
use crate::queue::Queue;
use sift_foundation::identity::LocalId;
use sift_provider::adapter::{
    Adapter, Failure, MutationOutcome, Operation, Reason, RemoteFolderId, RemoteMessageId,
    WireMutation,
};

/// What a flush did.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlushReport {
    pub issued: usize,
    pub applied: usize,
    /// The provider refused, in its own terms. Settled: retrying changes nothing.
    pub refused: usize,
    /// What each refusal was: the message, and the intent that did not take effect on it —
    /// what D-38's notice names, since settling retires the overlay and the row returns.
    pub refusals: Vec<(LocalId, Intent)>,
    /// Left for the scheduler to try again.
    pub deferred: usize,
    /// The request went out and no answer came back — D-85's `Reconciling`.
    pub reconciling: usize,
    /// Held rather than executed: unrecognised, or its gating capability has gone away.
    pub quarantined: usize,
    /// Which those were, so the caller can record each one's state in the journal.
    pub withdrawn: Vec<u128>,
    /// Settled unsent, because the store no longer holds the message: the account's sync
    /// deleted it, so nothing is left to act on. The identifiers, so the caller can take each
    /// out of the journal.
    pub gone: Vec<u128>,
    /// A stated delay the wheel should honour, where the provider gave one.
    pub retry_after_millis: Option<u64>,
}

/// What went wrong.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlushError {
    /// A message in the batch has no remote identifier, so nothing can be sent for it.
    ///
    /// Ordinary rather than exceptional: a mutation can be enqueued against a message the
    /// account has only just discovered, and the flush that follows the sync will find it.
    NotYetSynced(LocalId),
    /// The provider failed, classified by the adapter that produced it.
    Provider {
        failure: Failure,
        /// The kind, by name, for NFR-55's log. Nothing here branches on it.
        reason: Reason,
        said: String,
    },
}

/// A failure, **with what the flush had already done when it happened**.
///
/// The report is not discarded on the error path, and that is not tidiness: a batch that
/// went out and was not answered has moved to `Reconciling`, and a throttle carries a number
/// the wheel needs. Returning a bare error would throw both away at the one moment they
/// matter, leaving the caller to rediscover the queue's state by reading it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlushFailure {
    /// Boxed, so a failure stays small beside the report it carries.
    pub report: Box<FlushReport>,
    pub error: FlushError,
}

impl core::fmt::Display for FlushFailure {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{}", self.error)
    }
}

impl std::error::Error for FlushFailure {}

impl core::fmt::Display for FlushError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NotYetSynced(id) => write!(f, "{id} has no remote identifier yet"),
            Self::Provider { failure, said, .. } => write!(f, "{said} ({failure:?})"),
        }
    }
}

/// What the caller's store says about a message an intent names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Located {
    /// The provider's identifier for it.
    Known(RemoteMessageId),
    /// Held, and with no identifier yet: a sync that has not finished will give it one or
    /// delete it. Also what a store that could not be read answers, because an intent is not
    /// settled on the strength of a failed read.
    Unidentified,
    /// No longer held. A message that comes back is given a new local identity, so nothing
    /// can make an intent naming this one sendable again.
    Gone,
}

/// What the caller must supply to turn a local intent into a wire mutation.
///
/// The mapping needs the store — a message's remote identifier, a folder's — and this crate
/// must not reach it, so the lookup crosses as a function. It is a closure rather than a
/// trait because there is exactly one implementation and it lives at the call site.
pub trait Resolve {
    /// Where a message an intent names stands in the store.
    fn message(&self, local: LocalId) -> Located;
    /// The provider's identifier for a folder Sift knows locally.
    fn folder(&self, local: i64) -> Option<RemoteFolderId>;
}

/// Translate an intent into the operation the wire takes.
///
/// **The intent set and the operation set are the same set**, which is what makes this
/// exhaustive rather than a lookup that can miss. D-98 states the same rule from the other
/// side: the action register must not contain a mutation that is not an intent.
///
/// # Errors
/// [`FlushError::NotYetSynced`] where a folder the intent names has no remote identifier.
pub fn operation_for(intent: &Intent, resolve: &impl Resolve) -> Result<Operation, FlushError> {
    Ok(match intent {
        Intent::Archive => Operation::Archive,
        Intent::DeleteToTrash => Operation::DeleteToTrash,
        Intent::PermanentlyDelete => Operation::PermanentlyDelete,
        Intent::MoveTo { folder } => Operation::MoveTo(
            resolve
                .folder(*folder)
                .ok_or(FlushError::NotYetSynced(LocalId::from_u128(0)))?,
        ),
        Intent::MarkRead => Operation::SetRead(true),
        Intent::MarkUnread => Operation::SetRead(false),
        Intent::Flag => Operation::SetFlagged(true),
        Intent::Unflag => Operation::SetFlagged(false),
        Intent::AddTag { name } => Operation::AddTag(name.clone()),
        Intent::RemoveTag { name } => Operation::RemoveTag(name.clone()),
        Intent::ReportJunk => Operation::ReportJunk,
        Intent::ReportNotJunk => Operation::ReportNotJunk,
    })
}

/// Issue one batch.
///
/// `mark_issued` is called **before the request leaves** and must make the transition
/// durable. It is a callback rather than something this function does because the durable
/// half lives in the journal, and this crate cannot reach it — the same reason [`Resolve`] is
/// a trait.
///
/// # Errors
/// See [`FlushError`]. No failure leaves the batch `Issued`: an unanswered request leaves it
/// `Reconciling`, a permanent one settles it as refused, and any other answer puts it back to
/// `Pending` (#335).
pub fn flush_once<A: Adapter + ?Sized>(
    adapter: &A,
    queue: &mut Queue,
    resolve: &impl Resolve,
    mark_issued: &mut impl FnMut(&[u128]) -> Result<(), String>,
) -> Result<FlushReport, FlushFailure>
where
    A::Error: core::fmt::Display,
{
    let issued = issue(adapter.capabilities(), queue, resolve, mark_issued)?;
    if issued.is_empty() {
        return Ok(issued.report);
    }
    let answer = send(adapter, &issued);
    settle(queue, issued, answer)
}

/// A batch that has been made durable as `Issued` and has not yet been sent.
///
/// The three halves of [`flush_once`] are separate so that a caller holding the queue behind a
/// lock can let go of it for the round trip — D-122. [`issue`] and [`settle`] touch the queue
/// and are held; [`send`] touches only the provider and is not.
#[derive(Debug)]
pub struct Issued {
    report: FlushReport,
    ids: Vec<u128>,
    batch: Vec<WireMutation>,
}

impl Issued {
    /// Nothing to send: every candidate was quarantined, deferred, or there were none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.batch.is_empty()
    }

    /// What the flush has done so far.
    #[must_use]
    pub fn report(&self) -> &FlushReport {
        &self.report
    }

    /// The intents in the batch, in the order they were sent — what a caller reads back after
    /// [`settle`] to make each one's outcome durable.
    #[must_use]
    pub fn ids(&self) -> &[u128] {
        &self.ids
    }
}

/// The first half: choose a batch, and make it durable as `Issued` before anything is sent.
///
/// # Errors
/// See [`FlushError`]. Nothing has been sent when this fails.
pub fn issue(
    capabilities: &sift_provider::capability::Capabilities,
    queue: &mut Queue,
    resolve: &impl Resolve,
    mark_issued: &mut impl FnMut(&[u128]) -> Result<(), String>,
) -> Result<Issued, FlushFailure> {
    let limit = capabilities.mutation_batch_size();
    let candidates: Vec<(u128, LocalId, Intent)> = queue
        .next_batch(limit)
        .iter()
        .map(|q| (q.id, q.message, q.intent.clone()))
        .collect();

    let mut report = FlushReport::default();
    let mut batch = Vec::with_capacity(candidates.len());
    let mut ids = Vec::with_capacity(candidates.len());

    for (id, message, intent) in candidates {
        // A capability that has gone away since the intent was enqueued — a provider whose
        // declared table changed, or an account re-added against a different one.
        // **Quarantined, never executed and never discarded**: held, shown in the queue
        // under FR-34, and executable by a later build or a restored capability.
        if !intent.permitted_by(capabilities) {
            queue.quarantine(id);
            report.quarantined += 1;
            report.withdrawn.push(id);
            continue;
        }
        let remote = match resolve.message(message) {
            Located::Known(remote) => remote,
            // Not an error for the batch: the sync that gives this message a remote
            // identifier has simply not run yet, and the next flush will find it.
            Located::Unidentified => {
                report.deferred += 1;
                continue;
            }
            // FR-16, silently: deleted elsewhere is a change made elsewhere, and there is
            // nothing left for the intent to be right or wrong about. Left pending it would
            // hold a place in every batch, ahead of intents that can go.
            Located::Gone => {
                queue.set_state(id, State::Settled);
                queue.collect_settled();
                report.gone.push(id);
                continue;
            }
        };
        let operation = operation_for(&intent, resolve).map_err(|error| FlushFailure {
            report: Box::new(report.clone()),
            error,
        })?;
        batch.push(WireMutation {
            message: remote,
            // The client-assigned identifier, sent as an idempotency key where the provider
            // accepts one.
            intent_id: id,
            operation,
        });
        ids.push(id);
    }

    if batch.is_empty() {
        return Ok(Issued { report, ids, batch });
    }

    // A batch must not contain two intents for the same message. `next_batch` holds that
    // rule; this is where a change to it would be caught rather than shipped.
    let mut messages: Vec<&RemoteMessageId> = batch.iter().map(|m| &m.message).collect();
    messages.sort();
    let before = messages.len();
    messages.dedup();
    debug_assert_eq!(
        before,
        messages.len(),
        "a batch carried two intents for one message, so their order became the provider's"
    );

    // Durable, and before the request leaves.
    mark_issued(&ids).map_err(|said| FlushFailure {
        report: Box::new(report.clone()),
        error: FlushError::Provider {
            failure: Failure::Transient,
            // Not the provider's: the queue's own write. Named as nothing rather than as a
            // provider kind it is not.
            reason: Reason::Unstated,
            said,
        },
    })?;
    for id in &ids {
        queue.mark_issued(*id);
    }
    report.issued = ids.len();
    Ok(Issued { report, ids, batch })
}

/// The second half: the round trip, and nothing else. It takes no queue, so a caller that
/// holds one behind a lock has nothing to hold while this runs.
///
/// # Errors
/// The provider failed, classified by the adapter that produced it.
pub fn send<A: Adapter + ?Sized>(
    adapter: &A,
    issued: &Issued,
) -> Result<Vec<MutationOutcome>, FlushError>
where
    A::Error: core::fmt::Display,
{
    adapter
        .apply(&issued.batch)
        .map_err(|e| FlushError::Provider {
            failure: adapter.classify(&e),
            reason: adapter.reason(&e),
            said: e.to_string(),
        })
}

/// The third half: record what the provider answered.
///
/// **The queue may have moved since [`issue`]**, because a caller that let go of it for the
/// round trip let a person triage in between. Nothing here depends on it having stood still:
/// every transition is addressed by the intent's own identifier, an intent enqueued meanwhile
/// against the same message sits behind the issued one rather than coalescing with it — only
/// a pending intent coalesces — and an intent no longer in the queue is simply not found.
///
/// # Errors
/// The provider failed; the report carries what had already been done.
pub fn settle(
    queue: &mut Queue,
    issued: Issued,
    answer: Result<Vec<MutationOutcome>, FlushError>,
) -> Result<FlushReport, FlushFailure> {
    let Issued {
        mut report, ids, ..
    } = issued;
    let outcomes = match answer {
        Ok(outcomes) => outcomes,
        Err(error) => {
            let failure = match &error {
                FlushError::Provider { failure, .. } => *failure,
                FlushError::NotYetSynced(_) => Failure::Transient,
            };
            // No failure leaves the batch `Issued` (#335): nothing at runtime resolves that
            // state, so a batch left there would go unsent for the life of the process.
            match failure {
                // The request left. Whether the server applied it is unknown, and D-85's
                // answer is to establish server state before trying again rather than
                // replaying blindly — which is what NFR-17 means by exactly-once *observable*.
                Failure::Unknown => {
                    for id in &ids {
                        queue.set_state(*id, State::Reconciling);
                    }
                    report.reconciling = ids.len();
                }
                // Settled: retrying changes nothing. Every intent the call carried is refused,
                // so D-38's notice names each and its overlay retires.
                Failure::Permanent => {
                    for id in &ids {
                        if let Some(q) = queue.entries().iter().find(|q| q.id == *id) {
                            report.refusals.push((q.message, q.intent.clone()));
                        }
                        if queue.set_state(*id, State::Settled) {
                            report.refused += 1;
                        }
                    }
                    queue.collect_settled();
                }
                // Answered, and not processed: a throttle, the provider's own trouble, a
                // credential refused before the request was read. Pending again, so the next
                // flush re-issues it — after the stated delay, where there is one (D-87).
                // Where an adapter sent the batch as several requests and an earlier one took,
                // re-issuing it is safe because an adapter that splits a batch sends only
                // operations that set a value (NFR-17).
                Failure::Throttled { .. }
                | Failure::Transient
                | Failure::CredentialRefused
                | Failure::CursorInvalidated => {
                    let back = |id: &&u128| queue.set_state(**id, State::Pending);
                    report.deferred += ids.iter().filter(back).count();
                    if let Failure::Throttled { retry_after_millis } = failure {
                        report.retry_after_millis = Some(retry_after_millis);
                    }
                }
            }
            return Err(FlushFailure {
                report: Box::new(report),
                error,
            });
        }
    };

    for (id, outcome) in ids.iter().zip(outcomes.iter()) {
        match outcome {
            MutationOutcome::Applied => {
                queue.confirm(*id);
                report.applied += 1;
            }
            // Settled rather than retried: the provider said no in its own terms, and a
            // hundred more attempts get the same answer.
            MutationOutcome::Refused => {
                if let Some(q) = queue.entries().iter().find(|q| q.id == *id) {
                    report.refusals.push((q.message, q.intent.clone()));
                }
                queue.set_state(*id, State::Settled);
                report.refused += 1;
            }
            MutationOutcome::Transient => {
                // Back to pending. The request was answered, so it did *not* leave in the
                // sense `Reconciling` means.
                queue.set_state(*id, State::Pending);
                report.deferred += 1;
            }
            MutationOutcome::Unknown => {
                queue.set_state(*id, State::Reconciling);
                report.reconciling += 1;
            }
        }
    }
    // A provider that answered a batch with fewer outcomes than it had elements has told us
    // nothing about the tail, which is the unknown case rather than the applied one.
    for id in ids.iter().skip(outcomes.len()) {
        queue.set_state(*id, State::Reconciling);
        report.reconciling += 1;
    }
    queue.collect_settled();
    Ok(report)
}

#[cfg(test)]
mod tests;
