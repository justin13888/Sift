//! FR-20's attachment presence, asked for again for the mail an account held before its ingest
//! recorded it (#288).
//!
//! An account whose ingest begins recording presence — a build that learned to ask its
//! envelope, or a provider that began to say — owes it to every message it already holds, and
//! no delta names a held message again. Until that debt is paid, `has:attachment` keeps its
//! caveat for the account. This pays it, through the ordinary envelope fetch, a declared batch
//! at a time in identity order, recording each batch's place as it settles so a pass cut short
//! resumes where it stopped.
//!
//! # When it runs
//!
//! At the end of a sync whose walk succeeded, before the adapter goes back, beside D-129's
//! re-check — so it rides the poll D-25's wheel already fires and arms nothing of its own. Only
//! while something is owed, on an account whose ingest records presence, that is not paused,
//! where the network tier permits catch-up — the gate D-129's own bulk refetch of held
//! envelopes stands behind, and one Minimal does not pass (#169). A batch the provider fails ends the pass with its place
//! unmoved, and the next sync resumes from it.
//!
//! Every round trip is made with the application let go of, and every store step under it,
//! finding the account by identity (D-122).

use sift_foundation::identity::AccountId;
use sift_provider::erased::ErasedAdapter;
use sift_sync::ingest::{PresencePage, attachment_presence_page, settle_attachment_presence};

use crate::{App, Locked};

/// Pay down one account's attachment-presence debt after its sync, with `adapter` lent to the
/// caller. `None` where the pass did not begin; otherwise how many messages it asked about.
pub(crate) fn after_sync<L: Locked + ?Sized>(
    lock: &mut L,
    id: AccountId,
    adapter: &dyn ErasedAdapter,
) -> Option<usize> {
    let mut asked = 0;
    loop {
        let page = lock.with(|app| app.presence_due(id)).flatten();
        let Some(page) = page else {
            return (asked > 0).then_some(asked);
        };
        let answered = if page.ask.is_empty() {
            Vec::new()
        } else {
            match ErasedAdapter::fetch_envelopes(adapter, &page.ask) {
                Ok(answered) => answered,
                Err(_) => return Some(asked),
            }
        };
        asked += page.ask.len();
        let settled = lock
            .with(|app| {
                app.by_id(id).map(|account| {
                    settle_attachment_presence(&mut account.store.store, &page, &answered)
                })
            })
            .flatten();
        // The account went, or its store refused: nothing more to settle into.
        if !matches!(settled, Some(Ok(()))) || page.last {
            return Some(asked);
        }
    }
}

impl App {
    /// The next page this account owes, where a pass may run now — see the module's own
    /// description of when.
    fn presence_due(&mut self, id: AccountId) -> Option<PresencePage> {
        let name = self
            .accounts
            .iter()
            .find_map(|(name, a)| (a.id == id).then(|| name.clone()))?;
        if self.is_paused(&name) || !self.network_tier().permits_catch_up() {
            return None;
        }
        let account = self.by_id(id)?;
        if !account.capabilities.records_attachments_at_ingest() {
            return None;
        }
        let batch = usize::try_from(account.capabilities.fetch_batch_size()).unwrap_or(1);
        attachment_presence_page(&account.store.store, batch)
            .ok()
            .flatten()
    }
}
