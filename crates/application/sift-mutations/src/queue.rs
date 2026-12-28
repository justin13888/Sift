//! The durable queue: ordering, coalescing, batching, and D-51's overlay.

use crate::intent::{Intent, Queued, State, expiry_from};
use sift_foundation::identity::LocalId;
use std::collections::BTreeMap;

mod revised;
use revised::Revised;
pub use revised::Revision;

/// What happens when two intents against one message meet in the queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Coalesced {
    /// Both survive. The default, and the only safe answer when in doubt.
    Keep,
    /// Both disappear. Permitted only where the collapsed sequence has **the same effect at
    /// the server** — which for a pair that cancels out means no request at all.
    Annihilate,
    /// The later one subsumes the earlier.
    LaterWins,
}

/// Whether two consecutive intents against one message may collapse.
///
/// > "Coalescing is permitted only where the collapsed sequence has the same effect **at
/// > the server**."
///
/// The saving D-86 relies on arrives here for free: an archive and its compensation inside
/// one flush interval have no net server effect and collapse to nothing, **with no
/// mechanism that knows what an undo window is**. That is why the undo window withholds
/// nothing.
#[must_use]
pub fn coalesce(earlier: &Intent, later: &Intent) -> Coalesced {
    use Intent as I;
    match (earlier, later) {
        // Flag state is a final state: the server ends up somewhere, and a pair that returns
        // it to where it started is a pair the server never needed to hear about.
        (I::MarkRead, I::MarkUnread) | (I::MarkUnread, I::MarkRead) => Coalesced::Annihilate,
        (I::Flag, I::Unflag) | (I::Unflag, I::Flag) => Coalesced::Annihilate,
        (I::AddTag { name: a }, I::RemoveTag { name: b })
        | (I::RemoveTag { name: a }, I::AddTag { name: b })
            if a == b =>
        {
            Coalesced::Annihilate
        }

        // Repeats and overwrites of a final state.
        (I::MarkRead, I::MarkRead)
        | (I::MarkUnread, I::MarkUnread)
        | (I::Flag, I::Flag)
        | (I::Unflag, I::Unflag) => Coalesced::LaterWins,
        (I::MoveTo { .. }, I::MoveTo { .. }) => Coalesced::LaterWins,
        // Archive is a move, so a later move subsumes it.
        (I::Archive, I::MoveTo { .. }) => Coalesced::LaterWins,

        // **A report has a durable remote effect and no final state to reason about.**
        // Reporting junk trains a classifier; reporting not-junk trains it back. The two
        // together are not "nothing happened at the server" — they are two things that
        // happened. This is the pair the rule exists to exclude.
        (I::ReportJunk, I::ReportNotJunk) | (I::ReportNotJunk, I::ReportJunk) => Coalesced::Keep,

        // Permanent delete is never optimistic and never coalesced with anything: there is
        // no state to collapse toward.
        (_, I::PermanentlyDelete) | (I::PermanentlyDelete, _) => Coalesced::Keep,

        _ => Coalesced::Keep,
    }
}

/// D-51 — the pending overlay.
///
/// Local state is **base**, written by the authoritative delta, plus an overlay contributed
/// by enqueued unresolved intents. Everything the user sees reads *through* the overlay,
/// and **the delta never writes through it**.
///
/// The failure this prevents, stated concretely: a user archives a message, the row leaves
/// the list, a stale delta lands still describing the message as in the inbox, D-38
/// classifies that as concurrent change and corrects it silently — **and the archive
/// silently undoes itself**.
///
/// It is also what makes D-38 implementable at all: if an *unsettled* intent still overlays
/// the message when the server reports a conflicting state, *Sift's own intent failed*; if
/// its intent was already applied, or its overlay already retired, the change was made
/// elsewhere. Those are the two cases D-38 treats differently.
///
/// # An applied intent outlives its settle until the delta that confirms it (#329)
///
/// The provider applying an intent is not the base learning of it: only the next delta writes
/// the base. An intent retired at its settle would show the server's old state again for the
/// whole gap — a message the user read reads unread, an archived row returns to the list — so
/// an applied intent leaves the queue into [`Queue::confirming`] and keeps overlaying its
/// message until [`Queue::retire_confirmed`] runs after a sync that has walked the delta.
#[derive(Debug, Default, Clone)]
pub struct Overlay {
    per_message: BTreeMap<LocalId, Vec<Intent>>,
    /// The same intents less those the provider already applied — what is still in play.
    unsettled: BTreeMap<LocalId, Vec<Intent>>,
}

impl Overlay {
    /// Rebuild from the queue.
    ///
    /// This is what startup does. The overlay is written to the journal only so it survives
    /// termination; on the message path it is read from memory, and it is **derived from
    /// the queue** — which is what makes D-74's crash window self-correcting.
    #[must_use]
    pub fn rebuild(queue: &[Queued]) -> Self {
        Self::rebuild_with(queue, &[])
    }

    /// Rebuild from the queue and the intents applied and awaiting their confirming delta.
    ///
    /// The two are ordered together by per-message sequence, so an applied intent stands where
    /// it was issued: before anything enqueued against the message after it.
    #[must_use]
    pub fn rebuild_with(queue: &[Queued], confirming: &[Queued]) -> Self {
        let mut per_message: BTreeMap<LocalId, Vec<Intent>> = BTreeMap::new();
        let mut unsettled: BTreeMap<LocalId, Vec<Intent>> = BTreeMap::new();
        let mut ordered: Vec<(&Queued, bool)> = queue
            .iter()
            .filter(|q| q.state.contributes_overlay())
            .map(|q| (q, false))
            .chain(confirming.iter().map(|q| (q, true)))
            .collect();
        ordered.sort_by_key(|(q, _)| (q.message, q.sequence));
        for (q, applied) in ordered {
            per_message
                .entry(q.message)
                .or_default()
                .push(q.intent.clone());
            if !applied {
                unsettled
                    .entry(q.message)
                    .or_default()
                    .push(q.intent.clone());
            }
        }
        Self {
            per_message,
            unsettled,
        }
    }

    /// The intents overlaying a message, in issue order — applied ones awaiting their delta
    /// included, because what the user sees is what they did.
    #[must_use]
    pub fn for_message(&self, message: LocalId) -> &[Intent] {
        self.per_message.get(&message).map_or(&[], Vec::as_slice)
    }

    /// The intents overlaying a message that the provider has not yet applied, in issue order.
    ///
    /// D-38 reads this rather than [`for_message`](Self::for_message): an applied intent that
    /// still overlays its message has landed, so a conflicting state the delta reports for it
    /// is a change made elsewhere, never Sift's own operation failing.
    #[must_use]
    pub fn unsettled(&self, message: LocalId) -> &[Intent] {
        self.unsettled.get(&message).map_or(&[], Vec::as_slice)
    }

    /// Whether a message is hidden from the current view by an unresolved intent.
    ///
    /// D-102 uses this: **eviction MUST NOT evict what the queue still refers to**, because
    /// the queue is the one thing in an account that outlives the cache.
    #[must_use]
    pub fn covers(&self, message: LocalId) -> bool {
        self.per_message.contains_key(&message)
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.per_message.is_empty()
    }

    /// Every message the overlay covers, each with its intents in issue order — for a reader
    /// that totals over messages rather than asking about one, such as a folder's unread count.
    pub fn iter(&self) -> impl Iterator<Item = (LocalId, &[Intent])> {
        self.per_message.iter().map(|(m, i)| (*m, i.as_slice()))
    }
}

/// One intent as the journal holds it, on the way back into the queue.
///
/// A struct rather than a tuple because six of its ten fields are integers and a caller
/// swapping two of them would compile.
#[derive(Debug, Clone)]
pub struct Restored {
    pub id: u128,
    pub undo_group: Option<u128>,
    pub message: LocalId,
    pub intent: Intent,
    /// See [`Queued::recognised`].
    pub recognised: bool,
    pub state: State,
    pub attempts: u32,
    pub created_millis: u64,
    pub expires_millis: u64,
    pub sequence: u64,
}

/// What [`Queue::enqueue`] did with an intent — what the journal has to do to agree with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Enqueued {
    /// Queued as an entry of its own, under the identifier it was given, at this per-message
    /// sequence.
    Kept { id: u128, sequence: u64 },
    /// It cancelled the pending intent `earlier`, and neither is queued.
    Annihilated { earlier: u128 },
    /// It replaced the pending intent `survivor`, which now carries it and keeps its
    /// identifier and sequence.
    Replaced { survivor: u128 },
}

/// The durable queue, in memory. Persistence is the journal's.
#[derive(Debug, Default)]
pub struct Queue {
    entries: Revised<Vec<Queued>>,
    /// Intents the provider applied, out of the queue and still overlaying their messages
    /// until the delta that reports them has been walked (#329). Never issued, never
    /// journalled, and emptied by every [`retire_confirmed`](Self::retire_confirmed).
    confirming: Revised<Vec<Queued>>,
    next_sequence: BTreeMap<LocalId, u64>,
}

impl Queue {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Rebuild the queue from what the journal holds.
    ///
    /// # This is the whole reason the journal is the file that may not be discarded
    ///
    /// D-74 gives an account a store that may be thrown away and a journal that may not, and
    /// the difference is exactly this: the store can be resynced from the provider, and a
    /// queued gesture cannot be recovered from anywhere. **Until this existed, `Queue::new()`
    /// started empty and nothing ever read an intent back** — which was harmless only for as
    /// long as nothing persisted, and became silent loss of every queued-but-unissued gesture
    /// on the first restart of a durable container.
    ///
    /// Restoration is not enqueueing. It does **not** coalesce, does not reassign sequences,
    /// and does not re-derive identifiers: every one of those is a decision that was already
    /// made when the gesture happened, and remaking it would change what the user asked for.
    /// The per-message sequence counter resumes above the highest it finds, so an intent
    /// enqueued after a restart still sorts after the ones that survived it.
    ///
    /// An intent whose operation this build does not recognise arrives here already
    /// [`Quarantined`](State::Quarantined) — held, shown, and executable by a later build,
    /// per NFR-48. Restoring it as anything else would either drop it or guess at it.
    pub fn restore(&mut self, rows: impl IntoIterator<Item = Restored>) {
        for row in rows {
            let sequence = row.sequence;
            let seq = self.next_sequence.entry(row.message).or_insert(0);
            *seq = (*seq).max(sequence + 1);
            self.entries.push(Queued {
                id: row.id,
                undo_group: row.undo_group,
                message: row.message,
                intent: row.intent,
                recognised: row.recognised,
                state: row.state,
                attempts: row.attempts,
                created_millis: row.created_millis,
                expires_millis: row.expires_millis,
                sequence,
            });
        }
        // The journal is a table, and a table has no order. Intents against one message apply
        // strictly in sequence — always, including across a restart — so the order is restored
        // from the sequence rather than from whatever the rows arrived in.
        self.entries.sort_by_key(|q| (q.message, q.sequence));
    }

    /// Enqueue an intent, assigning its per-message sequence.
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
    /// Returns what became of the intent, so the journal can be made to agree in the same step
    /// (#349): a coalesce rewrites or removes an entry already journalled, and
    /// [`restore`](Self::restore) deliberately does not coalesce again. What it returns is
    /// exactly what [`preview`](Self::preview) said it would.
    pub fn enqueue(
        &mut self,
        id: u128,
        message: LocalId,
        intent: Intent,
        now_millis: u64,
    ) -> Enqueued {
        let (outcome, at) = self.decide(id, message, &intent);
        // `at` is `Some` exactly when the intent coalesced: it is the entry that did.
        match outcome {
            Enqueued::Annihilated { .. } => {
                if let Some(at) = at {
                    self.entries.remove(at);
                }
            }
            Enqueued::Replaced { .. } => {
                if let Some(at) = at {
                    self.entries[at].intent = intent;
                    // The entry is the earlier one's; the gesture it now carries is this one,
                    // and gets the whole of L-17.
                    self.entries[at].expires_millis = expiry_from(now_millis);
                }
            }
            Enqueued::Kept { id, sequence } => {
                self.next_sequence.insert(message, sequence + 1);
                self.entries.push(Queued {
                    id,
                    undo_group: None,
                    message,
                    intent,
                    recognised: true,
                    state: State::Pending,
                    attempts: 0,
                    created_millis: now_millis,
                    expires_millis: expiry_from(now_millis),
                    sequence,
                });
            }
        }
        outcome
    }

    /// What [`enqueue`](Self::enqueue) would do with this intent, changing nothing (#351).
    ///
    /// **So the journal can go first.** FR-14 has an intent durably enqueued before it is
    /// applied locally, and the queue in memory is what applies it — the overlay is drawn from
    /// it, and the flush sends it. A caller that enqueued first had nothing to take back when
    /// the journal then refused the row, and was left applying and sending a gesture it had
    /// reported refused, which no restart would remember. Asking first means a refusal leaves
    /// the queue exactly as it was.
    #[must_use]
    pub fn preview(&self, id: u128, message: LocalId, intent: &Intent) -> Enqueued {
        self.decide(id, message, intent).0
    }

    /// The one decision [`preview`](Self::preview) reports and [`enqueue`](Self::enqueue)
    /// applies, with the position of the entry a coalesce changes.
    fn decide(&self, id: u128, message: LocalId, intent: &Intent) -> (Enqueued, Option<usize>) {
        if let Some(last) = self
            .entries
            .iter()
            .rposition(|q| q.message == message && q.state == State::Pending)
            .filter(|at| self.entries[*at].attempts == 0)
        {
            let earlier = self.entries[last].id;
            match coalesce(&self.entries[last].intent, intent) {
                Coalesced::Annihilate => return (Enqueued::Annihilated { earlier }, Some(last)),
                Coalesced::LaterWins => {
                    return (Enqueued::Replaced { survivor: earlier }, Some(last));
                }
                Coalesced::Keep => {}
            }
        }
        let sequence = self.next_sequence.get(&message).copied().unwrap_or(0);
        (Enqueued::Kept { id, sequence }, None)
    }

    /// The next batch to issue.
    ///
    /// Two rules, and they pull against each other, which is why they are stated together:
    ///
    /// - **Intents against one message are issued strictly in sequence, and a batch MUST NOT
    ///   contain two intents for the same message.** Archive-then-move and move-then-archive
    ///   are different outcomes.
    /// - **Intents against different messages are unordered**, which is exactly what makes
    ///   batching possible at all.
    ///
    /// The first rule reaches past the batch: a message with an intent `Issued` or
    /// `Reconciling` contributes nothing, because its later intent would otherwise overtake one
    /// whose outcome is not yet known (#335) — an undo's compensation sent before the archive
    /// it compensates.
    #[must_use]
    pub fn next_batch(&self, limit: u32) -> Vec<&Queued> {
        let mut seen: std::collections::BTreeSet<LocalId> = self
            .entries
            .iter()
            .filter(|q| matches!(q.state, State::Issued | State::Reconciling))
            .map(|q| q.message)
            .collect();
        let mut batch = Vec::new();
        let mut pending: Vec<&Queued> = self
            .entries
            .iter()
            .filter(|q| q.state == State::Pending)
            .collect();
        pending.sort_by_key(|q| (q.message, q.sequence));
        for q in pending {
            if batch.len() >= limit as usize {
                break;
            }
            if seen.insert(q.message) {
                batch.push(q);
            }
        }
        batch
    }

    /// Move everything that was in flight when the process died into `Reconciling`.
    ///
    /// D-85: restart moves `Issued` to `Reconciling`, because a request that went out and
    /// whose answer never came back is exactly that situation — and inferring
    /// sent-versus-unsent at startup cannot be done correctly, which is why the transition
    /// into `Issued` is durable in the first place.
    pub fn recover_after_restart(&mut self) {
        for q in self.entries.iter_mut() {
            if q.state == State::Issued {
                q.state = State::Reconciling;
            }
        }
    }

    /// Resolve every `Reconciling` intent against the server state a completed sync has read:
    /// back to `Pending`, so the next flush issues it again (D-85, #335).
    ///
    /// Called once a sync of the whole account has walked its delta after the intent went
    /// unanswered, so the request is re-issued against current server state rather than
    /// replayed blind: the walk has carried any identifier a move changed, and every operation
    /// sets a value, so an intent that did apply is asked for again as a no-op. Returns how many
    /// were resolved.
    pub fn reconcile(&mut self) -> usize {
        let mut resolved = 0;
        for q in self.entries.iter_mut() {
            if q.state == State::Reconciling {
                q.state = State::Pending;
                resolved += 1;
            }
        }
        resolved
    }

    /// Expire anything past L-17, and retire its overlay.
    ///
    /// Returns what expired, so the account can enter *attention* and the user can be told
    /// which intent stopped. **Neither dropped nor retried forever**: the row stays in the
    /// queue and stays visible under FR-34.
    ///
    /// **Not one that is `Issued`.** Its request is out and the answer will settle it or put it
    /// back; expiring it first would say it failed while the provider may be applying it.
    ///
    /// # Not to be called for an account whose writes are held
    ///
    /// An intent held because writes are not authorized, or because the account is paused, has
    /// not failed and is not being retried: it is waiting for a person. A user triaging for a
    /// week before authorizing writes would otherwise watch every gesture they made silently
    /// expire — which is the one failure the durable queue exists to prevent, arriving
    /// through the door that was meant to bound it. The caller skips such an account, and
    /// calls [`restart_expiry`](Self::restart_expiry) when it may write again. An account whose
    /// sign-in the provider refused is not held in this sense, and does expire.
    pub fn expire(&mut self, now_millis: u64) -> Vec<u128> {
        let mut expired = Vec::new();
        for q in self.entries.iter_mut() {
            if matches!(q.state, State::Pending | State::Reconciling) && q.is_expired(now_millis) {
                q.state = State::Expired;
                expired.push(q.id);
            }
        }
        expired
    }

    /// Start L-17 again for every intent still in play: the account that held them may write
    /// from now. One already expired stays so until a person [retries](Self::retry) it.
    pub fn restart_expiry(&mut self, now_millis: u64) {
        for q in self.entries.iter_mut() {
            if q.state.contributes_overlay() {
                q.expires_millis = expiry_from(now_millis);
            }
        }
    }

    /// What [`retry`](Self::retry) would make of a stopped intent, changing nothing — so the
    /// journal can go first, as [`preview`](Self::preview) lets it for a gesture.
    ///
    /// `None` where the intent is not one that stopped, or is one this build cannot read.
    ///
    /// **A gesture made now, under the identifier it always had.** It takes the whole of L-17,
    /// and the message's next sequence rather than its old one: a person who tries an archive
    /// again after undoing it is asking for the archive, and its old place would send it first
    /// and the undo after. The overlay is ordered by the same sequence, so what the list shows
    /// is what the server ends up with. **It counts as carried** even where no request ever
    /// left: the server may have changed under it since, so cancelling it against a later
    /// opposite gesture would leave the server wherever it is rather than where that gesture
    /// asked for.
    #[must_use]
    pub fn retried(&self, id: u128, now_millis: u64) -> Option<Queued> {
        let stopped = self
            .entries
            .iter()
            .find(|q| q.id == id && q.recognised && q.state.needs_attention())?;
        Some(Queued {
            state: State::Pending,
            attempts: stopped.attempts.max(1),
            expires_millis: expiry_from(now_millis),
            sequence: self
                .next_sequence
                .get(&stopped.message)
                .copied()
                .unwrap_or(0),
            ..stopped.clone()
        })
    }

    /// Put a stopped intent back in play, because a person asked. Returns whether it was one
    /// that can be; what it becomes is exactly what [`retried`](Self::retried) said.
    pub fn retry(&mut self, id: u128, now_millis: u64) -> bool {
        let Some(again) = self.retried(id, now_millis) else {
            return false;
        };
        self.next_sequence.insert(again.message, again.sequence + 1);
        // Last, because an entry's position is what `decide` reads a message's latest by.
        self.entries.retain(|q| q.id != id);
        self.entries.push(again);
        true
    }

    /// Let a stopped intent go: settled, and never sent. Returns whether it was one that had
    /// stopped — an intent still in play is reversed by its compensation, never by this.
    pub fn dismiss(&mut self, id: u128) -> bool {
        let before = self.entries.len();
        self.entries
            .retain(|q| q.id != id || !q.state.needs_attention());
        self.entries.len() != before
    }

    /// Quarantine an intent whose gating capability has gone away.
    ///
    /// Recognised, legal when enqueued, and no longer permitted. **Never executed and never
    /// discarded** — surfaced under NFR-48 so a later build or a restored capability can
    /// run it.
    pub fn quarantine(&mut self, id: u128) -> bool {
        for q in self.entries.iter_mut() {
            if q.id == id {
                q.state = State::Quarantined;
                return true;
            }
        }
        false
    }

    /// Move an intent to `Issued` and count the attempt — the count is what marks it as one a
    /// request has carried, which [`enqueue`](Self::enqueue) never coalesces with. Returns
    /// whether the intent was found.
    pub fn mark_issued(&mut self, id: u128) -> bool {
        for q in self.entries.iter_mut() {
            if q.id == id {
                q.state = State::Issued;
                q.attempts = q.attempts.saturating_add(1);
                return true;
            }
        }
        false
    }

    pub fn set_state(&mut self, id: u128, state: State) -> bool {
        for q in self.entries.iter_mut() {
            if q.id == id {
                q.state = state;
                return true;
            }
        }
        false
    }

    /// Remove settled rows.
    pub fn collect_settled(&mut self) {
        self.entries.retain(|q| q.state != State::Settled);
    }

    /// Settle an intent the provider applied, keeping its overlay until the confirming delta.
    ///
    /// The intent leaves the queue — it is `Settled`, nothing will issue it again, and
    /// [`len`](Self::len) no longer counts it — and joins [`confirming`](Self::confirming),
    /// which [`overlay`](Self::overlay) still reads. Without this the row reads the base again
    /// between the flush and the next delta, and the base is still the server's old opinion
    /// (#329). Returns whether the intent was found.
    pub fn confirm(&mut self, id: u128) -> bool {
        let Some(at) = self.entries.iter().position(|q| q.id == id) else {
            return false;
        };
        let mut applied = self.entries.remove(at);
        applied.state = State::Settled;
        self.confirming.push(applied);
        true
    }

    /// Retire every applied intent's overlay: a delta walked after they were applied has
    /// written the base, so the base is now the truth about them.
    ///
    /// Called once a sync of the whole account has walked its delta. Whatever that delta
    /// reported is what the row shows from here, and where it disagrees with what Sift applied
    /// the change was made elsewhere — D-38's concurrent change, not a failed intent.
    ///
    /// Returns how many were retired.
    pub fn retire_confirmed(&mut self) -> usize {
        let retired = self.confirming.len();
        self.confirming.clear();
        retired
    }

    /// The applied intents still awaiting their confirming delta, in the order they settled.
    #[must_use]
    pub fn confirming(&self) -> &[Queued] {
        &self.confirming
    }

    #[must_use]
    pub fn entries(&self) -> &[Queued] {
        &self.entries
    }

    #[must_use]
    pub fn overlay(&self) -> Overlay {
        Overlay::rebuild_with(&self.entries, &self.confirming)
    }

    /// Which state of the queue this is. An overlay taken at one is right for as long as this
    /// answers the same, so a reader that asks many times need not derive it as many (D-152).
    #[must_use]
    pub fn revision(&self) -> Revision {
        Revision::of(&self.entries, &self.confirming)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests;
