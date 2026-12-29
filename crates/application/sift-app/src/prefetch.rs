//! D-73's opportunistic prefetch: after a sync, the newest unread inbox bodies, into the body
//! cache, while the sync still holds the account's adapter.
//!
//! # When it runs, and when it stops
//!
//! At the end of a sync whose walk succeeded, before the adapter goes back. Before **every**
//! fetch it asks again whether it may go on, because each of these can change while a round
//! trip is out:
//!
//! - the network tier permits body prefetch — Unrestricted alone; **NFR-32** forbids any in
//!   Conservative or Minimal, and pause and offline stop all fetching;
//! - the account is still there and not paused (D-95);
//! - the memory governor holds no shed tier (D-93): prefetch is the first work worth dropping;
//! - the body cache is under its eviction mark ([`crate::body_cache::LOW_WATER`] of NFR-14's
//!   budget), so what prefetch adds never makes a pass evict a body somebody opened.
//!
//! A throttle, a transport failure or a refused credential stops the run at once: the next
//! sync is the retry, on the schedule that already exists. A failure that is about one message
//! skips that message. At most [`L38_PREFETCH_BODIES_PER_SYNC`] are fetched per run, and only
//! of mail received within [`L39_PREFETCH_RECENCY`], so once that is cached runs stop beginning
//! rather than walking an unread backlog a poll at a time (#287).
//!
//! # What is kept
//!
//! The same structure and the same parts an open would fetch — [`crate::document`]'s stage 2
//! chooses them through the same fetch path — stored with **no last-opened time**
//! ([`crate::body_cache::put_unopened`]). A prefetched body is not a read: it ranks behind every
//! body somebody opened when the budget binds, and the open that reads it is what sets the
//! time. A message an open cached while the fetch was out is left as the open left it.
//!
//! **And FR-28's verdict, where it is still to be read** (#269): a cached body opens with no
//! provider asked, so a body kept without its verdict would open under a null origin and out
//! of reach of the sender's durable allowance. It is read as the first open of an uncached body
//! reads it — once, beside the body, through [`ErasedAdapter::opened_headers`] — and stored as
//! that open stores it.
//!
//! # What it writes to the log
//!
//! One NFR-55 line per run that began: how many bodies, how many bytes, and why it stopped, by
//! a fixed word. Never a subject, an address or an identifier the provider chose.
//!
//! # A person's open comes first
//!
//! Every fetch here is one held step and one round trip, with the application let go of
//! between them (D-122), so the shell's loop is never held across a fetch. The account's
//! adapter is lent for the run, as for the walk before it, and an open of an uncached message
//! in that time is queued rather than refused (#258): it is served before the next fetch in
//! [`after_sync`], through the adapter this run holds, so it waits for at most the fetch in
//! flight.

use sift_foundation::identity::{AccountId, LocalId};
use sift_foundation::limits::{L38_PREFETCH_BODIES_PER_SYNC, L39_PREFETCH_RECENCY};
use sift_observe::log::{Event, Value, Word};
use sift_provider::adapter::{Failure, RemoteMessageId, SpecialUse};
use sift_provider::erased::ErasedAdapter;
use sift_subsystem::Subsystem;

use crate::body_cache::Body;
use crate::{App, Locked};

/// Why a run ended — the word its log line carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stopped {
    /// Every candidate was fetched, skipped, or already cached.
    Done,
    /// The tier no longer permits body prefetch — NFR-32.
    Tier,
    /// The memory governor entered a shed tier.
    Pressure,
    /// The body cache reached its eviction mark.
    Budget,
    /// The person paused the account.
    Paused,
    /// The provider throttled a fetch.
    Throttled,
    /// A fetch failed in transport, or went out and nothing came back.
    Transport,
    /// The provider refused the credential.
    Refused,
    /// The account was removed, or the application could not be reached.
    Gone,
}

impl Stopped {
    const fn word(self) -> Word {
        Word::new(match self {
            Self::Done => "done",
            Self::Tier => "tier",
            Self::Pressure => "pressure",
            Self::Budget => "budget",
            Self::Paused => "paused",
            Self::Throttled => "throttled",
            Self::Transport => "transport",
            Self::Refused => "refused",
            Self::Gone => "gone",
        })
    }

    /// The failure that ends a run, or `None` for one that only skips its message.
    pub(crate) const fn of(failure: Failure) -> Option<Self> {
        match failure {
            Failure::Throttled { .. } => Some(Self::Throttled),
            Failure::Transient | Failure::Unknown => Some(Self::Transport),
            Failure::CredentialRefused => Some(Self::Refused),
            Failure::Permanent | Failure::CursorInvalidated => None,
        }
    }
}

/// What one run did. `None` from [`after_sync`] where it did not begin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Prefetched {
    pub(crate) bodies: u64,
    pub(crate) bytes: u64,
    pub(crate) stopped: Stopped,
}

/// Prefetch for one account after its sync, with `adapter` lent to the caller.
///
/// Begins only where the gate is open and there is something to fetch; a run that began
/// writes one log line.
pub(crate) fn after_sync<L: Locked + ?Sized>(
    lock: &mut L,
    id: AccountId,
    adapter: &dyn ErasedAdapter,
) -> Option<Prefetched> {
    let started = std::time::Instant::now();
    let candidates: Vec<Candidate> = lock
        .with(|app| match app.prefetch_gate(id) {
            Some(_) => Vec::new(),
            None => app.prefetch_candidates(id),
        })
        .unwrap_or_default();
    if candidates.is_empty() {
        return None;
    }

    let mut run = Prefetched {
        bodies: 0,
        bytes: 0,
        stopped: Stopped::Done,
    };
    for Candidate {
        message,
        remote,
        verdict,
    } in candidates
    {
        // **A person's open first** (#258): one waiting for this account — or any other — is
        // served before the next prefetch round trip, through the adapter this run holds, so a
        // click waits for at most the fetch in flight and never for the run.
        if lock.serves_bodies() && lock.with(|app| app.bodies_pending()).unwrap_or(false) {
            App::serve_bodies_held(lock, Some((id, adapter)));
        }
        // Asked again before each fetch: the tier, the governor, the cache and the account may
        // all have changed while the last one was out.
        let go = lock.with(|app| {
            app.prefetch_gate(id)
                .map_or_else(|| Ok(!app.prefetch_cached(id, message)), Err)
        });
        match go {
            None => {
                run.stopped = Stopped::Gone;
                break;
            }
            Some(Err(stopped)) => {
                run.stopped = stopped;
                break;
            }
            // Opened meanwhile, and cached by the open.
            Some(Ok(false)) => continue,
            Some(Ok(true)) => {}
        }
        let brought = bring(adapter, &RemoteMessageId(remote), verdict);
        if let Some(body) = &brought.body {
            let headers = brought.headers.as_ref();
            match lock.with(|app| app.keep_prefetched(id, message, body, headers)) {
                None => {
                    run.stopped = Stopped::Gone;
                    break;
                }
                Some(Some(bytes)) => {
                    run.bodies += 1;
                    run.bytes += bytes;
                }
                // The message went, or an open got there first: nothing to keep.
                Some(None) => {}
            }
        }
        // A failure that ends a run ends this one after the body it already has is kept.
        if let Some(stopped) = brought.failure.and_then(Stopped::of) {
            run.stopped = stopped;
            break;
        }
    }
    let elapsed = started.elapsed();
    lock.with(|app| app.diagnose(&event(id, &run, elapsed)));
    Some(run)
}

/// What was brought of one message nobody has opened.
pub(crate) struct Brought {
    /// `None` where nothing came, or the message has nothing worth keeping.
    pub(crate) body: Option<Body>,
    /// FR-28's verdict, where it was asked for and read.
    pub(crate) headers: Option<sift_provider::adapter::OpenedHeaders>,
    /// The first failure, of either read.
    pub(crate) failure: Option<Failure>,
}

/// Ask for one message's body and, where `verdict` says it is still to be read, its verdict —
/// everything an open of it would ask for, with nothing of the application held.
///
/// A verdict that could not be read leaves the body to be kept regardless: the cached open
/// reads it again.
pub(crate) fn bring(
    adapter: &dyn ErasedAdapter,
    remote: &RemoteMessageId,
    verdict: bool,
) -> Brought {
    let (body, failure) = match fetch(adapter, remote) {
        Ok(body) => (body, None),
        Err(failure) => (None, Some(failure)),
    };
    let mut brought = Brought {
        body,
        headers: None,
        failure,
    };
    // Only where the adapter declares the per-message read (#269): elsewhere the verdict came
    // with the envelope, or there is none, and asking would be a wasted request.
    if verdict && brought.body.is_some() && adapter.capabilities().reads_verdict_per_message() {
        match adapter.opened_headers(remote) {
            Ok(headers) => brought.headers = Some(headers),
            Err(e) => brought.failure = Some(e.failure),
        }
    }
    brought
}

/// The structure, the parts and the event an open of this message would fetch.
///
/// `Ok(None)` where the message has nothing an open could render, and so nothing worth
/// keeping. `Err` carries the class of the first provider failure, including one stage 2
/// absorbed into a sealed state — a part that could not be fetched is not a part to cache.
fn fetch(adapter: &dyn ErasedAdapter, remote: &RemoteMessageId) -> Result<Option<Body>, Failure> {
    let structure = adapter.structure(remote).map_err(|e| e.failure)?;
    let mut parts: Vec<(String, Vec<u8>)> = Vec::new();
    let mut failed = None;
    let selected = crate::document::select_or_seal(&structure, |part| {
        match adapter.fetch_part(remote, part) {
            Ok(bytes) => {
                parts.push((part.to_owned(), bytes.clone()));
                Ok(bytes)
            }
            Err(e) => {
                failed.get_or_insert(e.failure);
                Err(e.to_string())
            }
        }
    });
    if let Some(failure) = failed {
        return Err(failure);
    }
    let Ok((_, sealed)) = selected else {
        return Ok(None);
    };
    // As an open reads it: a failure the next run may not repeat leaves the message for that
    // run, and a settled one is no event.
    let invitation = match sealed {
        Some(_) => None,
        None => match crate::document::invitation::read(adapter, remote, &structure) {
            Ok(found) => found,
            Err(e) if crate::document::invitation::passing(e.failure) => return Err(e.failure),
            Err(_) => None,
        },
    };
    if invitation.is_none() && crate::document::nothing_but_an_event(&structure, sealed) {
        return Ok(None);
    }
    Ok(Some(Body {
        structure,
        parts,
        invitation,
    }))
}

/// One message prefetch may fetch: its identities, and whether its FR-28 verdict is still to be
/// read.
struct Candidate {
    message: LocalId,
    remote: String,
    verdict: bool,
}

fn event(id: AccountId, run: &Prefetched, elapsed: std::time::Duration) -> Event {
    Event::new(Subsystem::Sync, Word::new("prefetch"))
        .account(id.as_u128())
        .field(Word::new("bodies"), Value::Count(run.bodies))
        .field(Word::new("bytes"), Value::Count(run.bytes))
        .field(Word::new("stopped"), Value::Word(run.stopped.word()))
        .field(
            Word::new("elapsed"),
            Value::Millis(u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)),
        )
}

impl App {
    /// Why prefetch may not go on for this account now, or `None` where it may.
    pub(crate) fn prefetch_gate(&mut self, id: AccountId) -> Option<Stopped> {
        let Some(name) = self
            .accounts
            .iter()
            .find_map(|(name, a)| (a.id == id).then(|| name.clone()))
        else {
            return Some(Stopped::Gone);
        };
        if self.is_paused(&name) {
            return Some(Stopped::Paused);
        }
        if !self.network_tier().prefetch_bodies() {
            return Some(Stopped::Tier);
        }
        if self.governor.tier() > sift_governor::Tier::L0 {
            return Some(Stopped::Pressure);
        }
        if !self.body_cache_has_room() {
            return Some(Stopped::Budget);
        }
        // D-87: whoever the delay was named to, nobody is waiting for what would be asked.
        if self.told_to_wait(id) {
            return Some(Stopped::Throttled);
        }
        None
    }

    /// Up to L-38 of the account's newest unread inbox messages received within L-39 whose
    /// bodies are not cached, newest first, with their remote identifiers.
    ///
    /// A message a queued intent names is left out: the intent — a read, a move — is about to
    /// make it something prefetch would not choose. One older than L-39 is left out too, so
    /// that once recent mail is cached there is nothing and the run does not begin (#287).
    fn prefetch_candidates(&mut self, id: AccountId) -> Vec<Candidate> {
        let now = self.clock.wall_millis();
        let Some(account) = self.by_id(id) else {
            return Vec::new();
        };
        let queued: std::collections::BTreeSet<LocalId> = account
            .queue
            .entries()
            .iter()
            .filter(|q| q.state != sift_mutations::intent::State::Settled)
            .map(|q| q.message)
            .collect();
        let cap = usize::try_from(L38_PREFETCH_BODIES_PER_SYNC).unwrap_or(usize::MAX);
        let limit = i64::try_from(cap.saturating_add(queued.len())).unwrap_or(i64::MAX);
        let window = u64::try_from(L39_PREFETCH_RECENCY.as_millis()).unwrap_or(u64::MAX);
        let since = i64::try_from(now.saturating_sub(window)).unwrap_or(i64::MAX);
        let Ok(mut stmt) = account.store.store.prepare(
            "SELECT m.id, m.remote_id,
                    NOT EXISTS (SELECT 1 FROM authentication_result a
                                JOIN unsubscribe_destination u ON u.message_id = a.message_id
                                WHERE a.message_id = m.id)
             FROM message m
             WHERE m.remote_id IS NOT NULL
               AND (m.flags & ?1) = 0
               AND EXISTS (SELECT 1 FROM message_location l JOIN folder f ON f.id = l.folder_id
                           WHERE l.message_id = m.id AND f.special_use = ?2)
               AND NOT EXISTS (SELECT 1 FROM body_cache b WHERE b.message_id = m.id)
               AND m.received_at_millis >= ?4
             ORDER BY m.received_at_millis DESC
             LIMIT ?3",
        ) else {
            return Vec::new();
        };
        let inbox = sift_sync::ingest::special_use_name(SpecialUse::Inbox);
        let Ok(rows) = stmt.query_map(
            rusqlite::params![sift_store::flags::READ, inbox, limit, since],
            |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, bool>(2)?,
                ))
            },
        ) else {
            return Vec::new();
        };
        rows.filter_map(Result::ok)
            .filter_map(|(key, remote, verdict)| {
                let key = <[u8; 16]>::try_from(key.as_slice()).ok()?;
                Some(Candidate {
                    message: LocalId::from_bytes(key),
                    remote,
                    verdict,
                })
            })
            .filter(|c| !queued.contains(&c.message))
            .take(cap)
            .collect()
    }

    /// Whether the body cache already holds this message.
    pub(crate) fn prefetch_cached(&mut self, id: AccountId, message: LocalId) -> bool {
        self.by_id(id).is_some_and(|account| {
            account
                .store
                .store
                .query_row(
                    "SELECT 1 FROM body_cache WHERE message_id = ?1",
                    [message.to_bytes().to_vec()],
                    |_| Ok(()),
                )
                .is_ok()
        })
    }

    /// Keep what a prefetch fetched, unopened, and the verdict read beside it. `None` where
    /// there was no body to keep: the account or the message went, or an open cached it while
    /// the fetch was out.
    ///
    /// The verdict is stored as the open path stores it — a read that found nothing as a row
    /// attesting nothing, one the adapter does not offer as nothing — and **only where none is
    /// stored yet**, so an open or a sync that stored one while the read was out is not
    /// overwritten.
    ///
    /// A document waiting to ask a provider for this body is rendered from it instead (#492).
    pub(crate) fn keep_prefetched(
        &mut self,
        id: AccountId,
        message: LocalId,
        body: &Body,
        report: Option<&sift_provider::adapter::OpenedHeaders>,
    ) -> Option<u64> {
        if let Some(report) = report
            && let Some(account) = self.by_id(id)
            && !sift_sync::ingest::holds_opened_headers(&account.store.store, message)
                .unwrap_or(true)
        {
            let _ = sift_sync::ingest::store_opened_headers(&account.store.store, message, report);
        }
        if self.prefetch_cached(id, message) {
            return None;
        }
        let now = self.clock.wall_millis();
        let account = self.by_id(id)?;
        let kept =
            crate::body_cache::put_unopened(&account.store.store, message, body, now).ok()?;
        self.body_arrived(message);
        Some(kept)
    }
}

#[cfg(test)]
pub(crate) mod tests;
