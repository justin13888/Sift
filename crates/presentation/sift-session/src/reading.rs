//! One observation's window, read a bounded step at a time (D-152).
//!
//! [`Session::poll`] recomputes everything watched in one hold of the application, which is
//! right for a caller that shares it with nobody. A shell's loop shares it, and there the read
//! is taken in steps: each examines a bounded number of rows under the caller's hold and
//! returns, and the caller lets go before it asks for the next.
//!
//! # What the last step does
//!
//! The steps before it find *which* messages the window holds, and read their rows once so
//! that they are in the page cache. The last reads those rows again, all of them together, and
//! that is the window delivered. A window assembled from what several holds saw would be a
//! moment that never was: a message archived between two of them would be in it, and the row a
//! person had just put away would come back until the next read. Reading a window that is
//! already cached costs a small share of finding it.

use std::collections::{BTreeMap, VecDeque};

use sift_app::budget::Budget;
use sift_app::pending::Pending;
use sift_app::rows::{Listed, MessageRow, Place, Walk, newest_first, rows_of};
use sift_foundation::identity::{AccountId, LocalId};
use sift_presentation::change::diff_by;

use super::{Delivery, Generation, ObservationId, Session, Watching};

/// One observation's window, being read.
#[derive(Debug)]
pub struct Reading {
    observation: ObservationId,
    /// What the observation was under when the read began. One that has moved on is not
    /// delivered to.
    generation: Generation,
    limit: usize,
    /// The accounts whose list is not yet walked, the one being walked first.
    walks: VecDeque<(AccountId, Walk)>,
    /// Every place found, and — once every walk has ended — in D-55's order across accounts.
    found: Vec<(Place, AccountId)>,
    listed: Listed,
    /// How many of `found` have had their row read, and how many of those are in view.
    read: usize,
    in_view: usize,
    /// What is pending on each account whose rows were read, kept from step to step.
    pending: BTreeMap<AccountId, Pending>,
}

#[cfg(test)]
impl Reading {
    /// How many times what is pending on `account` was gone through.
    pub(crate) fn times_pending_made(&self, account: AccountId) -> usize {
        self.pending.get(&account).map_or(0, Pending::made)
    }
}

/// What one step of a [`Reading`] came to.
#[derive(Debug)]
pub enum Step {
    /// There is more to read.
    More,
    /// The window is what the shell last saw, or the observation is no longer wanted.
    Nothing,
    /// The window changed, or this is the first time it was read — which is handed over even
    /// where it holds nothing.
    Changed(Delivery),
}

impl Session {
    /// Every live observation, the newest first: the list somebody just opened is the one
    /// they are waiting for.
    #[must_use]
    pub fn observed(&self) -> Vec<ObservationId> {
        self.observations
            .keys()
            .rev()
            .map(|id| ObservationId(*id))
            .collect()
    }

    /// Start reading an observation's window. `None` where it is no longer live.
    #[must_use]
    pub fn begin_read(&self, observation: ObservationId) -> Option<Reading> {
        let registration = self.observations.get(&observation.0)?;
        let (account, listed, limit) = match &registration.watching {
            Watching::Messages {
                account,
                folder,
                limit,
            } => (
                *account,
                folder
                    .filter(|_| account.is_some())
                    .map_or(Listed::All, Listed::Folder),
                *limit,
            ),
            Watching::Tagged {
                account,
                tag,
                limit,
            } => (Some(*account), Listed::Tag(tag.clone()), *limit),
        };
        // Where no account is named this is the unified inbox — D-4: every account's own
        // first places, merged below over the comparator each was read in.
        let walks = self
            .app
            .accounts()
            .map(|(_, open)| open.id)
            .filter(|id| account.is_none_or(|wanted| wanted == *id))
            .map(|id| (id, Walk::new(listed.clone(), limit)))
            .collect();
        Some(Reading {
            observation,
            generation: registration.generation,
            limit: limit as usize,
            walks,
            found: Vec::new(),
            listed,
            read: 0,
            in_view: 0,
            pending: BTreeMap::new(),
        })
    }

    /// Examine at most `rows` more, and fewer where they are slow to read. After
    /// [`Step::Nothing`] or [`Step::Changed`] the reading is spent.
    ///
    /// # Errors
    /// The store could not be read. The registration is left holding the window it had, so a
    /// transient failure is a delivery that did not happen rather than a window that was
    /// emptied.
    pub fn step(&mut self, reading: &mut Reading, rows: u32) -> Result<Step, String> {
        let live = self
            .observations
            .get(&reading.observation.0)
            .is_some_and(|r| r.generation == reading.generation);
        if !live {
            return Ok(Step::Nothing);
        }
        if let Some((id, walk)) = reading.walks.front_mut() {
            let done = match self.app.accounts().find(|(_, open)| open.id == *id) {
                Some((_, open)) => {
                    walk.step(open, rows)?;
                    walk.is_done()
                }
                // Removed since the read began. Its list is empty.
                None => true,
            };
            if done && let Some((id, walk)) = reading.walks.pop_front() {
                let places = walk.into_places();
                reading.found.extend(places.into_iter().map(|p| (p, id)));
            }
            if reading.walks.is_empty() {
                // D-55, applied across accounts as well as within one. Identity breaks ties so
                // the order is total — without that, two messages sharing a millisecond would
                // swap places between reads and the diff would report a move nobody caused.
                reading.found.sort_unstable_by(|a, b| b.cmp(a));
            }
            return Ok(Step::More);
        }
        let cold = |r: &Reading| r.read < r.found.len() && r.in_view < r.limit;
        if cold(reading) {
            let mut budget = Budget::of(rows);
            while cold(reading)
                && let Some(some) = budget.take()
            {
                let end = reading.read.saturating_add(some as usize);
                let next = &reading.found[reading.read..end.min(reading.found.len())];
                let rows = self.in_view(&reading.listed, &mut reading.pending, next)?;
                reading.in_view += rows.len();
                reading.read = end;
            }
            return Ok(Step::More);
        }
        let mut fresh = Vec::new();
        // Past the window only to replace what the overlay hides, so in most reads this is
        // one pass and the window's own rows.
        for some in reading.found.chunks(reading.limit.max(1)) {
            if fresh.len() >= reading.limit {
                break;
            }
            fresh.extend(self.in_view(&reading.listed, &mut reading.pending, some)?);
        }
        fresh.truncate(reading.limit);
        Ok(self
            .settle(reading.observation, fresh)
            .map_or(Step::Nothing, Step::Changed))
    }

    /// The rows at `places` that are in view, in the order of `places`.
    fn in_view(
        &self,
        listed: &Listed,
        pending: &mut BTreeMap<AccountId, Pending>,
        places: &[(Place, AccountId)],
    ) -> Result<Vec<MessageRow>, String> {
        let mut by_account: BTreeMap<AccountId, Vec<LocalId>> = BTreeMap::new();
        for (place, account) in places {
            by_account.entry(*account).or_default().push(place.id);
        }
        let mut rows = Vec::with_capacity(places.len());
        for (account, ids) in by_account {
            // An account removed since is one whose rows are gone.
            if let Some((_, open)) = self.app.accounts().find(|(_, open)| open.id == account) {
                rows.extend(rows_of(
                    open,
                    pending.entry(account).or_default(),
                    listed,
                    &ids,
                )?);
            }
        }
        rows.sort_by(newest_first);
        Ok(rows)
    }

    /// Hold `fresh` as what the shell will have seen, and return what changed, if anything did.
    fn settle(&mut self, observation: ObservationId, fresh: Vec<MessageRow>) -> Option<Delivery> {
        let registration = self.observations.get_mut(&observation.0)?;
        // The extractor form, because `MessageRow` is the application layer's type and
        // `Identified` is this layer's trait — no crate may implement one for the other.
        //
        // Content is the digest combined with the ordering key and the overlay's opinion,
        // so a row whose pending intents changed is an update even where nothing the
        // server holds moved. A shell that was not told would draw a stale badge.
        let batch = diff_by(
            &registration.window,
            &fresh,
            |r| r.id.as_u128(),
            |r| {
                let mut c = r.digest ^ r.received_millis;
                c ^= u64::from(r.unread) << 1;
                c ^= u64::from(r.flagged) << 2;
                c ^= u64::from(r.has_attachments) << 3;
                c ^= (r.pending.len() as u64) << 4;
                c ^= u64::from(r.thread_count) << 8;
                // Above the thread count's 32 bits: a correction mark coming or going is
                // an update to the row (#334).
                c ^= u64::from(r.corrected) << 40;
                c
            },
        );
        let first = !core::mem::replace(&mut registration.read, true);
        if batch.is_empty() && !first {
            return None;
        }
        registration.window = fresh;
        Some(Delivery {
            observation,
            generation: registration.generation,
            batch,
            window: registration.window.clone(),
        })
    }
}
