//! D-129: the messages held in no location, asked of the provider again by identifier.
//!
//! FR-21 stores a server-search hit whose envelope names no folder the account enumerates —
//! every archived Gmail message is one — and no folder's delta ever names such a row, so
//! nothing else would remove it once the server deleted the message (#130). This asks for
//! each one again through the ordinary envelope fetch: what is answered for is refreshed,
//! and what is not is deleted from the store and so from local search.
//!
//! # When it runs
//!
//! At the end of a sync whose walk succeeded, before the adapter goes back, beside D-73's
//! prefetch — so it rides the poll D-25's wheel already fires and arms nothing of its own.
//! Only where [`L41_LOCATIONLESS_RECHECK`] has passed since this account's last pass in this
//! process, the network tier permits catch-up (not Minimal, which defers it — #169), and the
//! account is not paused. A batch the provider fails ends the pass with nothing deleted for it. A
//! message a queued intent names, or a reader holds open, is spared as D-102's eviction
//! spares it.
//!
//! Every round trip is made with the application let go of, and every store step under it,
//! finding the account by identity (D-122).

use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::limits::L41_LOCATIONLESS_RECHECK;
use sift_provider::adapter::RemoteMessageId;
use sift_provider::erased::ErasedAdapter;

use crate::{App, Locked};

/// Re-check one account's rows in no location after its sync, with `adapter` lent to the
/// caller. `None` where the pass did not begin; otherwise how many rows it deleted.
pub(crate) fn after_sync<L: Locked + ?Sized>(
    lock: &mut L,
    id: AccountId,
    adapter: &dyn ErasedAdapter,
) -> Option<usize> {
    let (rows, batch) = lock.with(|app| app.recheck_due(id)).flatten()?;
    let mut removed = 0;
    for chunk in rows.chunks(batch.max(1)) {
        let Ok(answered) = ErasedAdapter::fetch_envelopes(adapter, chunk) else {
            break;
        };
        let settled = lock
            .with(|app| {
                let open = app.open_message;
                app.by_id(id).map(|account| {
                    // D-102's spared set, read at the settle rather than at the listing: an
                    // intent queued during the round trip is as binding as one queued before.
                    let spared: Vec<LocalId> = account
                        .queue
                        .entries()
                        .iter()
                        .filter(|q| q.state != sift_mutations::intent::State::Settled)
                        .map(|q| q.message)
                        .chain(open)
                        .collect();
                    sift_sync::ingest::reconcile_locationless(
                        &mut account.store.store,
                        chunk,
                        &answered,
                        &spared,
                        &account.ids,
                    )
                })
            })
            .flatten();
        match settled {
            Some(Ok(n)) => removed += n,
            // The account went, or its store refused: nothing more to settle into.
            Some(Err(_)) | None => break,
        }
    }
    Some(removed)
}

impl App {
    /// Whether this account's re-check is due, and if it is, its rows in no location and its
    /// declared batch size — marking the pass begun, so that a pass the provider fails waits
    /// L-41 like one that succeeded rather than repeating on every poll.
    fn recheck_due(&mut self, id: AccountId) -> Option<(Vec<RemoteMessageId>, usize)> {
        let name = self
            .accounts
            .iter()
            .find_map(|(name, a)| (a.id == id).then(|| name.clone()))?;
        if self.is_paused(&name) || !self.network_tier().permits_catch_up() {
            return None;
        }
        let now = self.clock.monotonic();
        let account = self.by_id(id)?;
        if account
            .rechecked
            .is_some_and(|at| now.since(at) < L41_LOCATIONLESS_RECHECK)
        {
            return None;
        }
        account.rechecked = Some(now);
        let rows = sift_sync::ingest::locationless(&account.store.store).ok()?;
        if rows.is_empty() {
            return None;
        }
        let batch = usize::try_from(account.capabilities.fetch_batch_size()).unwrap_or(1);
        Some((rows, batch))
    }
}
