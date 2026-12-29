//! What the provider has once it has applied a change to a message no sync reads (#498, D-51).
//!
//! An applied change is shown over the store until a sync has walked the delta after it, which has
//! then written what the provider has. A message in no folder a sync walks has no such delta, so
//! the state from before the change came back at the next sync, as if it were the provider's
//! latest. Such a message is asked for by its identifier instead, before its batch is settled, and
//! the answer is written underneath the change.
//!
//! **What is written is the answer and never the change.** A provider may accept a change and keep
//! something else, and another device may have made one since. A read that fails, or that says
//! nothing of a message, writes nothing and removes nothing: the list then goes back to the old
//! state at the next sync, and a gesture is sent all the same, because the state is not known.
//!
//! It is made while the batch is still `Issued`, so a crash before it is over has the change sent
//! and read back again (D-85). The adapter is lent to this flush, so no sync can be walking and
//! have its newer answer written over.

use std::collections::BTreeSet;

use sift_foundation::identity::AccountId;
use sift_mutations::flush::{Located, Resolve};
use sift_provider::adapter::{Failure, MutationOutcome, RemoteMessageId};
use sift_provider::erased::ErasedAdapter;

use crate::{App, Locked, Remote, rows};

/// Read back what became of the read, flag and tag changes among `ids` that `outcomes` says were
/// applied, with the application let go of for each request (D-122).
pub(super) fn applied<L: Locked + ?Sized>(
    lock: &mut L,
    id: AccountId,
    adapter: &dyn ErasedAdapter,
    ids: &[u128],
    outcomes: &[MutationOutcome],
) {
    let applied: BTreeSet<u128> = ids
        .iter()
        .zip(outcomes)
        .filter(|(_, outcome)| **outcome == MutationOutcome::Applied)
        .map(|(id, _)| *id)
        .collect();
    let Some((ask, batch)) = lock.with(|app| app.owed_a_read(id, &applied)).flatten() else {
        return;
    };
    for chunk in ask.chunks(batch.max(1)) {
        // A panic is no answer, as for a body asked for in the same place: the change was applied,
        // and the settle that says so is still to come.
        let answered = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            ErasedAdapter::fetch_envelopes(adapter, chunk)
        }));
        let answered = match answered {
            Ok(Ok(answered)) => answered,
            Ok(Err(why)) => {
                // D-87: a delay the server states holds the next batch, whichever request heard it.
                if let Failure::Throttled { retry_after_millis } = why.failure {
                    lock.with(|app| app.hold_flush(id, retry_after_millis));
                }
                return;
            }
            Err(_) => return,
        };
        let written = lock.with(|app| {
            let account = app.by_id(id)?;
            sift_sync::ingest::write_states(&mut account.store.store, &answered).ok()
        });
        if written.flatten().is_none() {
            return;
        }
    }
}

impl App {
    fn hold_flush(&mut self, id: AccountId, millis: u64) {
        let now = self.clock.monotonic();
        if let Some(account) = self.by_id(id) {
            account.flush_not_before = Some(super::floor(now, millis));
        }
    }

    /// The messages of those `applied` that no sync will read back, and how many to ask for at
    /// once. `None` where there are none.
    fn owed_a_read(
        &mut self,
        id: AccountId,
        applied: &BTreeSet<u128>,
    ) -> Option<(Vec<RemoteMessageId>, usize)> {
        let account = self.by_id(id)?;
        let changed: Vec<_> = account
            .queue
            .entries()
            .iter()
            .filter(|q| applied.contains(&q.id) && rows::wanted(&q.intent).is_some())
            .map(|q| q.message)
            .collect();
        if changed.is_empty() {
            return None;
        }
        let store = &account.store.store;
        let folders = rows::Folders::of(account)?;
        let ask: Vec<RemoteMessageId> = changed
            .into_iter()
            .filter(|message| !folders.is_walked(store, *message))
            .filter_map(|message| match Remote(store).message(message) {
                Located::Known(remote) => Some(remote),
                Located::Unidentified | Located::Gone => None,
            })
            .collect();
        let batch = usize::try_from(account.capabilities.fetch_batch_size()).unwrap_or(1);
        (!ask.is_empty()).then_some((ask, batch))
    }
}
