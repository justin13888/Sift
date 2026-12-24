//! D-133 — one fetch, shared by every message that asked for the same address.
//!
//! # What is shared, and what is not
//!
//! The bytes, and nothing about the decision. Every request is decided under its own document's
//! token, sender and account before it reaches this window, and the only way in is a
//! [`Grant`]. So a message whose sender is not allowed learns nothing from another message
//! having fetched the same address: it is refused before the window is asked.
//!
//! The key is the address exactly as the position names it. Nothing is normalised: two
//! addresses that differ in one byte are two resources until a server says otherwise, and
//! guessing that they are one would hand a message bytes it did not ask for.
//!
//! # Who does the reading
//!
//! No thread of its own. Of the participants in one fetch, whichever needs bytes that have not
//! arrived, and finds nobody reading, takes the source, reads one block with nothing locked,
//! and puts it back. So the first participant may be torn down without the others noticing —
//! the next one to need bytes reads them — and when the last leaves an unfinished fetch, the
//! source goes with it, which is what cancels it.
//!
//! # The budget is a bound on memory, not on what can be fetched
//!
//! [`L48_SHARED_IMAGE_BYTES`] counts whole blocks as they are allocated. Where a block does not
//! fit, room is made in this order: finished fetches nobody is reading, oldest first; then the
//! bytes every live participant of a fetch has already read, which closes that fetch to
//! newcomers because its beginning is gone. What remains is unread by somebody, so the reader
//! waits for them. A resource larger than the budget with one reader is therefore streamed as
//! though nothing were shared.

use super::{Grant, Slots, Unavailable};
use crate::stream::{Fetch, Source};
use sift_foundation::limits::{L47_SHARE_WINDOW, L48_SHARED_IMAGE_BYTES};
use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// The unit the budget is counted in, and the most one read of a source asks for.
pub(crate) const BLOCK: usize = 16 * 1024;

/// What an entry costs beyond its blocks and its address, so that a fetch with an empty body
/// still counts against the budget and entries are bounded by it.
const ENTRY_COST: u64 = 256;

/// What the window holds, for FR-34's panel and the residual.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Shared {
    /// Bytes held now, allocated blocks rather than bytes received.
    pub live_bytes: u64,
    /// Fetches held, finished or not.
    pub entries: u64,
    /// Requests that joined a fetch already made.
    pub hits: u64,
    /// Requests that started one.
    pub misses: u64,
    /// Fetches given up before they expired.
    pub evictions: u64,
}

/// The window itself, shared by the broker and every grant it issued.
#[derive(Default)]
pub(crate) struct Window {
    state: Mutex<State>,
    /// Signalled on everything a participant can be waiting for: bytes, an end, the source
    /// being put back, room, and revocation.
    changed: Condvar,
}

/// Counts only. The addresses are what a reader's mail points at and are not for a log.
impl core::fmt::Debug for Window {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_tuple("Window").field(&self.counts()).finish()
    }
}

#[derive(Default)]
struct State {
    /// By identity, which increases, so the first is the oldest.
    entries: BTreeMap<u64, Entry>,
    next: u64,
    live_bytes: u64,
    hits: u64,
    misses: u64,
    evictions: u64,
}

struct Entry {
    url: String,
    started: Instant,
    /// Whether a new request may join. Closed by expiry, by a shed, by the budget dropping its
    /// first bytes, and by failing.
    open: bool,
    stage: Stage,
    /// Whether a participant has the source out, reading with nothing locked.
    reading: bool,
    declared: Option<u64>,
    /// Where the first held block begins, as an offset into the body.
    base: u64,
    blocks: VecDeque<Vec<u8>>,
    received: u64,
    seats: BTreeMap<u64, Seat>,
}

enum Stage {
    /// The first participant is opening it.
    Opening,
    Body(Box<dyn Source + Send>),
    /// The source is out with whoever is reading.
    Out,
    Ended,
    Failed(Unavailable),
}

/// One participant: where it has read to, and whether it still counts.
struct Seat {
    at: u64,
    slots: Arc<Slots>,
    deadline: Instant,
}

impl Seat {
    fn state(&self, now: Instant) -> Result<(), Unavailable> {
        if self.slots.lock().revoked {
            Err(Unavailable::Revoked)
        } else if now >= self.deadline {
            Err(Unavailable::Deadline)
        } else {
            Ok(())
        }
    }
}

impl Entry {
    fn cost(&self) -> u64 {
        ENTRY_COST + self.url.len() as u64 + (self.blocks.len() * BLOCK) as u64
    }

    const fn finished(&self) -> bool {
        matches!(self.stage, Stage::Ended | Stage::Failed(_))
    }

    /// The bytes held from `at`, as far as the end of the block they are in.
    fn held(&self, at: u64) -> &[u8] {
        let from = usize::try_from(at - self.base).unwrap_or(usize::MAX);
        self.blocks
            .get(from / BLOCK)
            .map_or(&[], |block| &block[from % BLOCK..])
    }

    /// Drop the full blocks every live participant has read. Returns the bytes given back.
    fn trim(&mut self, now: Instant) -> u64 {
        let read = self
            .seats
            .values()
            .filter(|seat| seat.state(now).is_ok())
            .map(|seat| seat.at)
            .min()
            .unwrap_or(self.received);
        let mut freed = 0;
        while self.blocks.front().is_some_and(|b| b.len() == BLOCK)
            && self.base + BLOCK as u64 <= read
        {
            self.blocks.pop_front();
            self.base += BLOCK as u64;
            freed += BLOCK as u64;
        }
        freed
    }
}

impl State {
    fn remove(&mut self, id: u64) {
        if let Some(entry) = self.entries.remove(&id) {
            self.live_bytes -= entry.cost();
        }
    }

    /// Close to newcomers every fetch the window has run out for, and drop the finished ones
    /// nobody is reading.
    fn expire(&mut self, now: Instant) {
        for entry in self.entries.values_mut() {
            if now.saturating_duration_since(entry.started) >= L47_SHARE_WINDOW {
                entry.open = false;
            }
        }
        self.sweep();
    }

    /// Drop every fetch that no request can join and none is reading.
    fn sweep(&mut self) {
        let gone: Vec<u64> = self
            .entries
            .iter()
            .filter(|(_, e)| !e.open && e.seats.is_empty())
            .map(|(id, _)| *id)
            .collect();
        for id in gone {
            self.remove(id);
        }
    }

    /// Make room for `wanted` more bytes, for the fetch `own` where it has one.
    fn make_room(&mut self, wanted: u64, own: Option<u64>, now: Instant) -> bool {
        let fits = |state: &Self| state.live_bytes + wanted <= L48_SHARED_IMAGE_BYTES;
        while !fits(self) {
            let idle = self
                .entries
                .iter()
                .find(|(_, e)| e.finished() && e.seats.is_empty())
                .map(|(id, _)| *id);
            let Some(id) = idle else { break };
            self.remove(id);
            self.evictions += 1;
        }
        let others: Vec<u64> = self.entries.keys().copied().collect();
        for id in own.into_iter().chain(others) {
            if fits(self) {
                break;
            }
            self.close(id, now);
        }
        fits(self)
    }

    /// Close one fetch to newcomers and give back what its participants have all read.
    fn close(&mut self, id: u64, now: Instant) {
        if let Some(entry) = self.entries.get_mut(&id) {
            if core::mem::replace(&mut entry.open, false) {
                self.evictions += 1;
            }
            self.live_bytes -= entry.trim(now);
        }
    }
}

impl Window {
    /// The state, whether or not a holder panicked: nothing is called under the lock that can
    /// leave it half-written, and refusing every later image for one panic would be a fault
    /// nobody could see the reason for.
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn wait<'a>(&self, state: MutexGuard<'a, State>, until: Instant) -> MutexGuard<'a, State> {
        self.changed
            .wait_timeout(state, until.saturating_duration_since(Instant::now()))
            .unwrap_or_else(PoisonError::into_inner)
            .0
    }

    /// Wake every participant to look again — a document's revocation, which the window does
    /// not otherwise hear of. The lock is taken first, so one that has looked and not yet
    /// waited cannot miss it.
    pub(super) fn wake(&self) {
        drop(self.lock());
        self.changed.notify_all();
    }

    pub(super) fn counts(&self) -> Shared {
        let state = self.lock();
        Shared {
            live_bytes: state.live_bytes,
            entries: state.entries.len() as u64,
            hits: state.hits,
            misses: state.misses,
            evictions: state.evictions,
        }
    }

    pub(super) fn expire(&self, now: Instant) {
        self.lock().expire(now);
    }

    /// Release what no reader is waiting for: every finished fetch nobody is reading, and the
    /// bytes already read of the rest. Fetches under way run on for their own participants.
    pub(super) fn shed(&self) {
        let now = Instant::now();
        let mut state = self.lock();
        let every: Vec<u64> = state.entries.keys().copied().collect();
        for id in every {
            state.close(id, now);
        }
        state.sweep();
        drop(state);
        self.changed.notify_all();
    }

    /// Take a seat at the fetch of a grant's address, opening it where nobody has.
    ///
    /// # Errors
    /// Why the resource did not arrive. A failure answers everybody waiting on that fetch and
    /// is not kept: the next request makes its own.
    pub(crate) fn join<F: Fetch>(
        self: &Arc<Self>,
        grant: &Grant,
        fetch: &mut F,
        deadline: Instant,
    ) -> Result<Reader, Unavailable> {
        // Past what any image host accepts, and an address is counted against the budget.
        if grant.url.len() > BLOCK {
            return Err(Unavailable::NotFetchable);
        }
        let cost = ENTRY_COST + grant.url.len() as u64;
        let mut state = self.lock();
        let (now, key, seat) = loop {
            let now = Instant::now();
            state.expire(now);
            let seat = Seat {
                at: 0,
                slots: Arc::clone(&grant.slots),
                deadline,
            };
            seat.state(now)?;
            let key = state.next;
            state.next += 1;
            let joined = state
                .entries
                .iter_mut()
                .find(|(_, e)| e.open && e.url == grant.url);
            if let Some((id, entry)) = joined {
                let entry_id = *id;
                entry.seats.insert(key, seat);
                state.hits += 1;
                drop(state);
                let reader = Reader {
                    window: Arc::clone(self),
                    entry: entry_id,
                    key,
                };
                reader.opened()?;
                return Ok(reader);
            }
            if state.make_room(cost, None, now) {
                break (now, key, seat);
            }
            state = self.wait(state, deadline);
        };

        state.misses += 1;
        let entry = Entry {
            url: grant.url.clone(),
            started: now,
            open: true,
            stage: Stage::Opening,
            reading: true,
            declared: None,
            base: 0,
            blocks: VecDeque::new(),
            received: 0,
            seats: BTreeMap::from([(key, seat)]),
        };
        state.live_bytes += cost;
        state.entries.insert(key, entry);
        drop(state);

        let reader = Reader {
            window: Arc::clone(self),
            entry: key,
            key,
        };
        let turn = Turn {
            window: self,
            entry: key,
            outcome: Err(Unavailable::NotFetchable),
        };
        turn.finish(fetch.open(&grant.url).map(|source| Arrived {
            declared: source.declared_length(),
            source: Box::new(source),
            bytes: None,
        }));
        reader.opened()?;
        Ok(reader)
    }
}

/// What a turn with the source came back with.
struct Arrived {
    declared: Option<u64>,
    source: Box<dyn Source + Send>,
    /// What was read, or `None` where the turn only opened it. Empty is the end.
    bytes: Option<Vec<u8>>,
}

/// One participant's turn with the source, off the lock. Dropped without finishing — a panic in
/// the transport — it fails the fetch rather than leaving the others waiting for a reader who
/// is gone.
struct Turn<'a> {
    window: &'a Window,
    entry: u64,
    outcome: Result<Arrived, Unavailable>,
}

impl Turn<'_> {
    fn finish(mut self, outcome: Result<Arrived, Unavailable>) {
        self.outcome = outcome;
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let outcome = core::mem::replace(&mut self.outcome, Err(Unavailable::NotFetchable));
        let mut state = self.window.lock();
        // The turn's own seat is still taken, so the entry is there.
        if let Some(entry) = state.entries.get_mut(&self.entry) {
            entry.reading = false;
            match outcome {
                Ok(arrived) => {
                    entry.declared = arrived.declared;
                    entry.stage = match arrived.bytes {
                        Some(bytes) if bytes.is_empty() => Stage::Ended,
                        Some(bytes) => {
                            entry.received += bytes.len() as u64;
                            if let Some(block) = entry.blocks.back_mut() {
                                block.extend_from_slice(&bytes);
                            }
                            Stage::Body(arrived.source)
                        }
                        None => Stage::Body(arrived.source),
                    };
                }
                Err(why) => {
                    entry.stage = Stage::Failed(why);
                    entry.open = false;
                }
            }
        }
        drop(state);
        self.window.changed.notify_all();
    }
}

/// A seat at one shared fetch, reading it from the beginning at its own pace.
#[derive(Debug)]
pub(crate) struct Reader {
    window: Arc<Window>,
    entry: u64,
    key: u64,
}

impl Reader {
    /// Wait until the fetch has been opened, and say whether it was.
    ///
    /// A fetch that failed answers with its own failure even where this load's time ran out as
    /// it did: connecting may take longer than a load is given, and *deadline* would hide that
    /// the proxy was why (D-135).
    fn opened(&self) -> Result<(), Unavailable> {
        let mut state = self.window.lock();
        loop {
            let (entry, seat) = match self.seat(&mut state) {
                Ok(seated) => seated,
                Err(Unavailable::Deadline) => {
                    return Err(match state.entries.get(&self.entry).map(|e| &e.stage) {
                        Some(Stage::Failed(why)) => *why,
                        _ => Unavailable::Deadline,
                    });
                }
                Err(why) => return Err(why),
            };
            match entry.stage {
                Stage::Failed(why) => return Err(why),
                Stage::Opening => {}
                _ => return Ok(()),
            }
            state = self.window.wait(state, seat);
        }
    }

    /// This reader's entry and deadline, where its document is live and its time is not up.
    fn seat<'s>(&self, state: &'s mut State) -> Result<(&'s mut Entry, Instant), Unavailable> {
        let entry = state
            .entries
            .get_mut(&self.entry)
            .ok_or(Unavailable::NotFetchable)?;
        let seat = entry.seats.get(&self.key).ok_or(Unavailable::Revoked)?;
        seat.state(Instant::now())?;
        let deadline = seat.deadline;
        Ok((entry, deadline))
    }

    /// The length the server declared, where it declared one.
    pub(crate) fn declared_length(&self) -> Option<u64> {
        self.window
            .lock()
            .entries
            .get(&self.entry)
            .and_then(|e| e.declared)
    }

    /// The next bytes, `Ok(0)` at the end: those already here, or the next to arrive.
    ///
    /// # Errors
    /// The document's revocation and this load's own deadline, whatever the other participants
    /// are doing; and the fetch's failure, which is everybody's.
    pub(crate) fn read(&self, buf: &mut [u8]) -> Result<usize, Unavailable> {
        if buf.is_empty() {
            return Ok(0);
        }
        let mut state = self.window.lock();
        loop {
            let (entry, deadline) = self.seat(&mut state)?;
            let at = entry.seats.get(&self.key).map_or(0, |seat| seat.at);
            if at < entry.base {
                // Trimmed past while this seat did not count, which it can only have done at
                // its deadline.
                return Err(Unavailable::Deadline);
            }
            if at < entry.received {
                let held = entry.held(at);
                let n = held.len().min(buf.len());
                buf[..n].copy_from_slice(&held[..n]);
                if let Some(seat) = entry.seats.get_mut(&self.key) {
                    seat.at += n as u64;
                }
                if !entry.open {
                    let freed = entry.trim(Instant::now());
                    state.live_bytes -= freed;
                    if freed > 0 {
                        drop(state);
                        self.window.changed.notify_all();
                    }
                }
                return Ok(n);
            }
            match entry.stage {
                Stage::Ended => return Ok(0),
                Stage::Failed(why) => return Err(why),
                _ if entry.reading => {
                    state = self.window.wait(state, deadline);
                    continue;
                }
                _ => {}
            }

            // Nobody is reading, and this reader needs what comes next.
            let spare = entry.blocks.back().map_or(0, |b| BLOCK - b.len());
            let room = if spare > 0 {
                spare
            } else if state.make_room(BLOCK as u64, Some(self.entry), Instant::now()) {
                if let Some(entry) = state.entries.get_mut(&self.entry) {
                    entry.blocks.push_back(Vec::with_capacity(BLOCK));
                    state.live_bytes += BLOCK as u64;
                }
                BLOCK
            } else {
                state = self.window.wait(state, deadline);
                continue;
            };
            let (entry, _) = self.seat(&mut state)?;
            let stage = core::mem::replace(&mut entry.stage, Stage::Out);
            let Stage::Body(mut source) = stage else {
                entry.stage = stage;
                return Err(Unavailable::NotFetchable);
            };
            entry.reading = true;
            let declared = entry.declared;
            drop(state);

            let turn = Turn {
                window: &self.window,
                entry: self.entry,
                outcome: Err(Unavailable::NotFetchable),
            };
            let mut bytes = vec![0; room];
            let outcome = source.read(&mut bytes).map(|n| {
                bytes.truncate(n);
                Arrived {
                    declared,
                    source,
                    bytes: Some(bytes),
                }
            });
            turn.finish(outcome);
            state = self.window.lock();
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        let mut state = self.window.lock();
        if let Some(entry) = state.entries.get_mut(&self.entry) {
            entry.seats.remove(&self.key);
            if entry.seats.is_empty() && !entry.finished() {
                // Nobody is left to read it: the connection goes with the entry.
                entry.open = false;
            }
            if !entry.open {
                let freed = entry.trim(Instant::now());
                state.live_bytes -= freed;
            }
        }
        state.sweep();
        drop(state);
        self.window.changed.notify_all();
    }
}

#[cfg(test)]
mod tests;
