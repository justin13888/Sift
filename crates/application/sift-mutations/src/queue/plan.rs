//! What enqueuing a batch of intents would do, decided before any of it is done.
//!
//! **So the journal can go first.** FR-14 has an intent durably enqueued before it is applied
//! locally, and the queue in memory is what applies it — the overlay is drawn from it, and the
//! flush sends it. A caller that enqueued first had nothing to take back when the journal then
//! refused the row, and was left applying and sending a gesture it had reported refused, which
//! no restart would remember (#351). Planning first means a refusal, of one row or of a
//! thousand (#469), leaves the queue exactly as it was: a [`Plan`] that is dropped changed
//! nothing.
//!
//! A plan borrows the queue until it is applied or dropped, so nothing can change what it was
//! decided against.

use super::{Coalesced, Enqueued, Queue, coalesce};
use crate::intent::{Intent, Queued, State, expiry_from};
use sift_foundation::identity::LocalId;
use std::collections::{HashMap, HashSet};

/// Where each message's last pending entry is.
///
/// An index over the queue's entries and never more than one place for each, kept from one plan
/// to the next: searching the queue for every message of a gesture made the cost of each grow
/// with the gesture (#469). It is right only for the state of the entries it was made at, and
/// is made again where anything but a plan has changed them.
#[derive(Debug, Default)]
pub(super) struct Latest {
    /// The state of the entries it describes. Zero is entries nothing has changed, which are
    /// none.
    at: u64,
    places: HashMap<LocalId, usize>,
    /// How many entries were gone through to make it, over the queue's life.
    #[cfg(test)]
    pub(super) examined: usize,
}

/// One intent of a batch, and what the queue will do with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    /// The identifier it was given. Its entry's only where the outcome is [`Enqueued::Kept`].
    pub id: u128,
    pub message: LocalId,
    pub intent: Intent,
    pub outcome: Enqueued,
    /// The entry a coalesce changes. `Some` exactly where the outcome is one.
    place: Option<usize>,
}

/// A batch decided and not yet enqueued.
#[derive(Debug)]
#[must_use = "a plan that is not applied enqueues nothing"]
pub struct Plan<'a> {
    queue: &'a mut Queue,
    planned: Vec<Planned>,
}

impl Queue {
    /// Decide what enqueuing each of `batch` — an identifier, a message and an intent — would
    /// do, changing nothing.
    ///
    /// Coalescing runs against the last unresolved intent for the same message, because
    /// that is the only one it can be adjacent to at the server.
    ///
    /// **Only against one never issued.** An intent back in `Pending` after a request carried
    /// it — an unanswered one reconciled, or a failed batch an adapter split across requests —
    /// may already have applied, so the server is not where it started: collapsing it with a
    /// later opposite intent (read, then unread) would send nothing, and the later gesture
    /// would be lost whenever the first had taken. Such an intent keeps its place, and the
    /// later one queues behind it.
    ///
    /// **A pair that would cancel does so only where nothing need be sent** (#483, D-86). The
    /// first of the two was made of a state that may have changed since, by a sync or by an
    /// earlier change that is out. `as_asked` is asked whether the message is known to be as the
    /// later intent wants it, given its other changes that a request has carried or still may.
    /// Where it is not, the later intent takes the earlier one's place and is sent. It is not
    /// asked, and the later one is sent, between a [`restore`](Self::restore) and the first
    /// [`retire_confirmed`](Self::retire_confirmed) after it: what was applied before the restart
    /// and not yet synced is in no record.
    ///
    /// **A batch says one thing about each message.** A message named again is planned once,
    /// for the first intent it was named with, and appears once in the plan.
    pub fn plan(
        &mut self,
        batch: impl IntoIterator<Item = (u128, LocalId, Intent)>,
        as_asked: impl Fn(LocalId, &Intent, &[&Intent]) -> bool,
    ) -> Plan<'_> {
        self.index();
        let mut named = HashSet::new();
        let batch: Vec<(u128, LocalId, Intent)> = batch
            .into_iter()
            .filter(|(_, message, _)| named.insert(*message))
            .collect();
        // Gone through once for the whole batch, and only where a pair in it would cancel.
        let mut others = None;
        let planned = batch
            .into_iter()
            .map(|(id, message, intent)| {
                let (mut outcome, place) = self.decide(id, message, &intent);
                if let Enqueued::Annihilated { earlier } = outcome {
                    let others = others.get_or_insert_with(|| self.in_play(&named));
                    let others: Vec<&Intent> = others
                        .get(&message)
                        .into_iter()
                        .flatten()
                        .filter(|other| other.id != earlier)
                        .map(|other| &other.intent)
                        .collect();
                    if self.behind || !as_asked(message, &intent, &others) {
                        outcome = Enqueued::Replaced { survivor: earlier };
                    }
                }
                Planned {
                    id,
                    message,
                    intent,
                    outcome,
                    place,
                }
            })
            .collect();
        Plan {
            queue: self,
            planned,
        }
    }

    /// Every change to one of `messages` that the server may have taken or may still be sent:
    /// queued, applied and not yet synced, or stopped after a request had carried it.
    fn in_play(&self, messages: &HashSet<LocalId>) -> HashMap<LocalId, Vec<&Queued>> {
        let mut found: HashMap<LocalId, Vec<&Queued>> = HashMap::new();
        for entry in self.entries.iter().chain(self.confirming.iter()) {
            let counts = entry.state.contributes_overlay()
                || entry.state == State::Settled
                || entry.attempts > 0;
            if counts && entry.recognised && messages.contains(&entry.message) {
                found.entry(entry.message).or_default().push(entry);
            }
        }
        found
    }

    /// Make the index again, if anything has changed the entries since it was made.
    fn index(&mut self) {
        if self.latest.at == self.entries.at() {
            return;
        }
        self.latest.places.clear();
        for (place, entry) in self.entries.iter().enumerate() {
            if entry.state == State::Pending {
                self.latest.places.insert(entry.message, place);
            }
        }
        #[cfg(test)]
        {
            self.latest.examined += self.entries.len();
        }
        self.latest.at = self.entries.at();
    }

    /// What becomes of one intent, with the place of the entry a coalesce changes. The index
    /// must be current.
    fn decide(&self, id: u128, message: LocalId, intent: &Intent) -> (Enqueued, Option<usize>) {
        if let Some(place) = self.latest.places.get(&message).copied()
            && let Some(last) = self.entries.get(place)
            && last.attempts == 0
        {
            match coalesce(&last.intent, intent) {
                Coalesced::Annihilate => {
                    return (Enqueued::Annihilated { earlier: last.id }, Some(place));
                }
                Coalesced::LaterWins => {
                    return (Enqueued::Replaced { survivor: last.id }, Some(place));
                }
                Coalesced::Keep => {}
            }
        }
        let sequence = self.next_sequence.get(&message).copied().unwrap_or(0);
        (Enqueued::Kept { id, sequence }, None)
    }

    /// Let the index go once there is nothing in the queue for it to be an index of.
    pub(super) fn forget_index_if_empty(&mut self) {
        if self.entries.is_empty() {
            self.latest.places = HashMap::new();
            self.latest.at = self.entries.at();
        }
    }
}

impl Plan<'_> {
    /// What the queue will do with each intent, in the order they were given — what the journal
    /// has to be made to agree with (#349): a coalesce rewrites or removes an entry already
    /// journalled, and [`Queue::restore`] deliberately does not coalesce again.
    #[must_use]
    pub fn planned(&self) -> &[Planned] {
        &self.planned
    }

    /// Do what [`planned`](Self::planned) says.
    pub fn apply(self, now_millis: u64) {
        let Self { queue, planned } = self;
        if planned.is_empty() {
            return;
        }
        let expires_millis = expiry_from(now_millis);
        let entries = &mut *queue.entries;
        let mut gone = HashSet::new();
        for Planned {
            message,
            intent,
            outcome,
            place,
            ..
        } in planned
        {
            match outcome {
                Enqueued::Annihilated { .. } => gone.extend(place),
                Enqueued::Replaced { .. } => {
                    if let Some(entry) = place.and_then(|at| entries.get_mut(at)) {
                        entry.intent = intent;
                        // The entry is the earlier one's; the gesture it now carries is this
                        // one, and gets the whole of L-17.
                        entry.expires_millis = expires_millis;
                    }
                }
                Enqueued::Kept { id, sequence } => {
                    queue.next_sequence.insert(message, sequence + 1);
                    queue.latest.places.insert(message, entries.len());
                    entries.push(Queued {
                        id,
                        undo_group: None,
                        message,
                        intent,
                        recognised: true,
                        state: State::Pending,
                        attempts: 0,
                        created_millis: now_millis,
                        expires_millis,
                        sequence,
                    });
                }
            }
        }
        if gone.is_empty() {
            // Nothing moved, so the index still describes the entries as they now are.
            queue.latest.at = queue.entries.at();
        } else {
            // One pass whatever the batch held. Every place after the first has moved, and a
            // message whose last entry went may have an earlier one, so the index is made again
            // by the next plan.
            let mut place = 0;
            entries.retain(|_| {
                place += 1;
                !gone.contains(&(place - 1))
            });
            queue.forget_index_if_empty();
        }
    }
}

#[cfg(test)]
mod tests;
