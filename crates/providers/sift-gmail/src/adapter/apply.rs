//! FR-13's writes on this provider: one batch, with the mutations that make the same label
//! change sent as one label-change call (#317).

use super::{Gmail, GmailError, LabelChange};
use crate::wire::{self, Refusal};
use sift_provider::adapter::{Denial, MutationOutcome, Operation, RemoteMessageId, WireMutation};
use sift_provider::transport::Transport;

/// How many identifiers the label-change call accepts in one request — the provider's
/// published limit. A batch never reaches it at the declared mutation size; this is the bound
/// that holds whatever the declared size becomes.
const MODIFY_IDS: usize = 1_000;

impl<T: Transport> Gmail<T> {
    /// Apply one batch, answering one outcome per mutation in the batch's order.
    ///
    /// **One request per distinct label change, not one per message.** A batch of fifty
    /// archives is one call naming fifty identifiers, which is what the provider's request
    /// budget asks of a client; a group of one goes as the single-message call, which the
    /// provider charges a tenth as much. A batch is never two intents for one message, so the
    /// order the groups go out in is not an order anything depends on.
    ///
    /// Trashing has no batch form and stays one request per message. Permanent deletion stays
    /// no request at all.
    ///
    /// **D-85's per-intent outcome survives the grouping.** A call naming several messages
    /// that the provider refuses says only that one of them could not take the change — a
    /// message deleted in the web client a moment ago is enough — so a refused group is asked
    /// again one message at a time, which every operation here tolerates because each is
    /// idempotent: a label set to a value it holds is not an error.
    ///
    /// The provider does not publish which way it answers a call naming a message that is gone
    /// (#328), so this holds for either: refused as a whole, the group fans out as above;
    /// answered as success with the gone identifier ignored, that intent settles as applied,
    /// which is FR-16's silent resolution — the delta that removes the message is on its way.
    ///
    /// # Errors
    /// The wire failed or the provider limited the rate: the whole batch is the flush's to
    /// classify, as it was when every intent was its own request.
    pub(super) fn apply_batch(
        &self,
        batch: &[WireMutation],
    ) -> Result<Vec<MutationOutcome>, GmailError> {
        let mut outcomes: Vec<Option<MutationOutcome>> = vec![None; batch.len()];
        let mut groups: Vec<(LabelChange, Vec<usize>)> = Vec::new();
        for (at, mutation) in batch.iter().enumerate() {
            match &mutation.operation {
                Operation::DeleteToTrash => {
                    let response = self.post(
                        &wire::trash_target(&mutation.message),
                        "application/json",
                        b"{}",
                    )?;
                    outcomes[at] = Some(outcome_of(response.status, &response.body)?);
                }
                // The scope Sift asks for cannot do this, and the scope that can also authorizes
                // sending. Refused rather than approximated: `docs/mail/mutations.md` requires an
                // unsupported operation be *absent*, and the capability table already says so —
                // reaching here at all means a caller ignored it.
                Operation::PermanentlyDelete => outcomes[at] = Some(MutationOutcome::Refused),
                operation => {
                    let change = self.resolve(operation)?;
                    // The tag is already not there: nothing to send, and the intent has
                    // succeeded — which is what "exactly once observable" means.
                    if change.add.is_empty() && change.remove.is_empty() {
                        outcomes[at] = Some(MutationOutcome::Applied);
                        continue;
                    }
                    match groups.iter_mut().find(|(c, _)| *c == change) {
                        Some((_, members)) => members.push(at),
                        None => groups.push((change, vec![at])),
                    }
                }
            }
        }
        for (change, members) in &groups {
            for chunk in members.chunks(MODIFY_IDS) {
                let ids: Vec<RemoteMessageId> =
                    chunk.iter().map(|&at| batch[at].message.clone()).collect();
                let outcome = self.modify(&ids, change)?;
                if outcome == MutationOutcome::Refused && chunk.len() > 1 {
                    for &at in chunk {
                        let one = core::slice::from_ref(&batch[at].message);
                        outcomes[at] = Some(self.modify(one, change)?);
                    }
                } else {
                    for &at in chunk {
                        outcomes[at] = Some(outcome.clone());
                    }
                }
            }
        }
        // Every position was answered above; one that was not is unknown rather than applied.
        Ok(outcomes
            .into_iter()
            .map(|o| o.unwrap_or(MutationOutcome::Unknown))
            .collect())
    }

    /// One label-change call: `change` on every message `ids` names.
    ///
    /// **A change naming one message goes as the single-message call** (#346). The provider's
    /// published quota table charges the batched call fifty units whatever it names and the
    /// single-message call five, so a lone archive or read toggle — the common case — and each
    /// call of a refused group's per-message fan-out cost a tenth of what the batched form would.
    /// Two or more identifiers stay one batched call, which is cheaper from the second message on.
    fn modify(
        &self,
        ids: &[RemoteMessageId],
        change: &LabelChange,
    ) -> Result<MutationOutcome, GmailError> {
        let response = match ids {
            [one] => self.post(
                &wire::modify_target(one),
                "application/json",
                &wire::modify_body(&change.add, &change.remove),
            )?,
            _ => self.post(
                &wire::batch_modify_target(),
                "application/json",
                &wire::batch_modify_body(ids, &change.add, &change.remove),
            )?,
        };
        outcome_of(response.status, &response.body)
    }
}

/// What a write's answer means for the intents it carried.
///
/// Every mutation this provider accepts is naturally idempotent — a label set to a value it
/// already holds is not an error, and neither is trashing what is already trashed. There is no
/// idempotency key to send, and D-85's *Reconciling* therefore resolves by re-issuing rather
/// than by first establishing server state. That is a property of the operations rather than a
/// convenience, and it is why FR-13's one non-idempotent intent is also the one this provider
/// will not do.
///
/// # Errors
/// A rate limit the provider states as a refusal. It passes on its own, so it is the flush's
/// failure to schedule rather than a settled refusal of every intent in the call — and asking
/// again message by message would answer a rate limit with more requests.
fn outcome_of(status: u16, body: &[u8]) -> Result<MutationOutcome, GmailError> {
    Ok(match status {
        s if (200..300).contains(&s) => MutationOutcome::Applied,
        403 | 404 => {
            let refusal = wire::refusal(status, body);
            if let Refusal::Denied {
                denial: Some(Denial::RateLimited),
                ..
            } = refusal
            {
                return Err(refusal.into());
            }
            // The message is gone, or the change is not one the provider will make on it. The
            // intent cannot apply and never will, which is settled rather than retryable.
            MutationOutcome::Refused
        }
        _ => MutationOutcome::Transient,
    })
}
