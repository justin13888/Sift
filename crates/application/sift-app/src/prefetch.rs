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
//! skips that message. At most [`L38_PREFETCH_BODIES_PER_SYNC`] are fetched per run.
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
//! reads it — once, beside the body, through [`ErasedAdapter::authentication`] — and stored as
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
use sift_foundation::limits::L38_PREFETCH_BODIES_PER_SYNC;
use sift_mime::select::PartDescriptor;
use sift_observe::log::{Event, Value, Word};
use sift_provider::adapter::{Failure, RemoteMessageId, SpecialUse};
use sift_provider::erased::ErasedAdapter;
use sift_subsystem::Subsystem;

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
    const fn of(failure: Failure) -> Option<Self> {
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
        let remote = RemoteMessageId(remote);
        let (structure, parts) = match fetch(adapter, &remote) {
            Ok(Some(body)) => body,
            Ok(None) => continue,
            Err(failure) => match Stopped::of(failure) {
                Some(stopped) => {
                    run.stopped = stopped;
                    break;
                }
                None => continue,
            },
        };
        // The verdict, as the open path reads it: a read that failed stores nothing and the
        // body is kept regardless — the cached open reads it again — but a failure that ends a
        // run ends this one, after the body it already has is kept.
        let mut after_keep = None;
        // Only where the adapter declares the per-message read (#269): elsewhere the verdict
        // came with the envelope, or there is none, and asking would be a wasted request.
        let report = if verdict && adapter.capabilities().reads_verdict_per_message() {
            match adapter.authentication(&remote) {
                Ok(report) => Some(report),
                Err(e) => {
                    after_keep = Stopped::of(e.failure);
                    None
                }
            }
        } else {
            None
        };
        match lock.with(|app| app.keep_prefetched(id, message, &structure, &parts, report.as_ref()))
        {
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
        if let Some(stopped) = after_keep {
            run.stopped = stopped;
            break;
        }
    }
    let elapsed = started.elapsed();
    lock.with(|app| app.diagnose(&event(id, &run, elapsed)));
    Some(run)
}

/// The structure and the parts an open of this message would fetch.
///
/// `Ok(None)` where the message has nothing an open could render, and so nothing worth
/// keeping. `Err` carries the class of the first provider failure, including one stage 2
/// absorbed into a sealed state — a part that could not be fetched is not a part to cache.
#[allow(clippy::type_complexity)]
fn fetch(
    adapter: &dyn ErasedAdapter,
    remote: &RemoteMessageId,
) -> Result<Option<(Vec<PartDescriptor>, Vec<(String, Vec<u8>)>)>, Failure> {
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
    Ok(selected.is_ok().then_some((structure, parts)))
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
    fn prefetch_gate(&mut self, id: AccountId) -> Option<Stopped> {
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
        None
    }

    /// Up to L-38 of the account's newest unread inbox messages whose bodies are not cached,
    /// newest first, with their remote identifiers.
    ///
    /// A message a queued intent names is left out: the intent — a read, a move — is about to
    /// make it something prefetch would not choose.
    fn prefetch_candidates(&mut self, id: AccountId) -> Vec<Candidate> {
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
        let Ok(mut stmt) = account.store.store.prepare(
            "SELECT m.id, m.remote_id,
                    NOT EXISTS (SELECT 1 FROM authentication_result a WHERE a.message_id = m.id)
             FROM message m
             WHERE m.remote_id IS NOT NULL
               AND (m.flags & ?1) = 0
               AND EXISTS (SELECT 1 FROM message_location l JOIN folder f ON f.id = l.folder_id
                           WHERE l.message_id = m.id AND f.special_use = ?2)
               AND NOT EXISTS (SELECT 1 FROM body_cache b WHERE b.message_id = m.id)
             ORDER BY m.received_at_millis DESC
             LIMIT ?3",
        ) else {
            return Vec::new();
        };
        let inbox = sift_sync::ingest::special_use_name(SpecialUse::Inbox);
        let Ok(rows) = stmt.query_map(
            rusqlite::params![sift_store::flags::READ, inbox, limit],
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
    fn prefetch_cached(&mut self, id: AccountId, message: LocalId) -> bool {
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
    fn keep_prefetched(
        &mut self,
        id: AccountId,
        message: LocalId,
        structure: &[PartDescriptor],
        parts: &[(String, Vec<u8>)],
        report: Option<&sift_provider::adapter::AuthenticationReport>,
    ) -> Option<u64> {
        if let Some(report) = report
            && let Some(account) = self.by_id(id)
            && !sift_sync::ingest::holds_authentication(&account.store.store, message)
                .unwrap_or(true)
        {
            let _ = sift_sync::ingest::store_opened_authentication(
                &account.store.store,
                message,
                report,
            );
        }
        if self.prefetch_cached(id, message) {
            return None;
        }
        let now = self.clock.wall_millis();
        let account = self.by_id(id)?;
        crate::body_cache::put_unopened(&account.store.store, message, structure, parts, now).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sift_net::tier::Tier;
    use sift_provider::adapter as wire;
    use sift_provider::erased::ProviderError;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A provider whose every message is one short plain-text part signed by `signer.test`,
    /// which counts the parts and the verdicts it is asked for and throttles once it has
    /// answered `answers` parts.
    struct Fake {
        capabilities: sift_provider::capability::Capabilities,
        fetched: Arc<AtomicUsize>,
        answers: usize,
        verdicts: Arc<AtomicUsize>,
    }

    impl wire::Adapter for Fake {
        type Error = ProviderError;

        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
            Ok(Vec::new())
        }
        fn delta(
            &self,
            _: &wire::RemoteFolderId,
            _: Option<&wire::Cursor>,
        ) -> Result<wire::Delta, Self::Error> {
            unreachable!("prefetch walks nothing")
        }
        fn fetch_envelopes(
            &self,
            _: &[wire::RemoteMessageId],
        ) -> Result<Vec<wire::Envelope>, Self::Error> {
            Ok(Vec::new())
        }
        fn structure(&self, _: &wire::RemoteMessageId) -> Result<Vec<PartDescriptor>, Self::Error> {
            Ok(vec![PartDescriptor {
                id: "1".to_owned(),
                media_type: "text/plain".to_owned(),
                filename: None,
                size: 5,
            }])
        }
        fn fetch_part(&self, _: &wire::RemoteMessageId, _: &str) -> Result<Vec<u8>, Self::Error> {
            if self.fetched.fetch_add(1, Ordering::Relaxed) >= self.answers {
                return Err(ProviderError {
                    failure: Failure::Throttled {
                        retry_after_millis: 60_000,
                    },
                    reason: wire::Reason::Unstated,
                    detail: String::new(),
                });
            }
            Ok(b"hello".to_vec())
        }
        fn authentication(
            &self,
            _: &wire::RemoteMessageId,
        ) -> Result<wire::AuthenticationReport, Self::Error> {
            self.verdicts.fetch_add(1, Ordering::Relaxed);
            Ok(wire::AuthenticationReport::Reported(Some(
                sift_provider::authres::Verdict {
                    signing_domain: Some("signer.test".into()),
                    sender_policy_pass: None,
                    alignment_pass: None,
                },
            )))
        }
        fn apply(
            &self,
            _: &[wire::WireMutation],
        ) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
            Ok(Vec::new())
        }
        fn watch(&self, _: &[wire::RemoteFolderId]) -> Result<(), Self::Error> {
            Ok(())
        }
        fn search(
            &self,
            _: &[wire::SearchTerm],
            _: usize,
        ) -> Result<Vec<wire::RemoteMessageId>, Self::Error> {
            Ok(Vec::new())
        }
        fn classify(&self, error: &Self::Error) -> Failure {
            error.failure
        }
    }

    /// An account whose inbox holds `n` unread messages with remote identifiers, newest last,
    /// on an unmetered network.
    fn inbox(n: u64) -> (App, Vec<LocalId>) {
        let mut app = App::new();
        app.add_account("mail", "rich").expect("add");
        app.set_network_tier(Tier::Unrestricted);
        let inbox = sift_sync::ingest::special_use_name(SpecialUse::Inbox);
        let account = app.account("mail").expect("open");
        account
            .store
            .store
            .execute(
                "INSERT OR REPLACE INTO folder (id, remote_id, special_use, display_name, watched)
                 VALUES (1, 'inbox', ?1, 'Inbox', 1)",
                [inbox],
            )
            .expect("folder");
        let ids: Vec<LocalId> = (1..=n)
            .map(|i| {
                let id = LocalId::from_u128(u128::from(i));
                crate::insert_message(account, id, "unread", i * 1_000).expect("insert");
                account
                    .store
                    .store
                    .execute(
                        "UPDATE message SET remote_id = ?2 WHERE id = ?1",
                        rusqlite::params![id.to_bytes().to_vec(), format!("r{i}")],
                    )
                    .expect("remote");
                id
            })
            .collect();
        (app, ids)
    }

    fn run(app: &mut App, answers: usize) -> (Option<Prefetched>, usize) {
        let (ran, fetched, _) = run_counting(app, answers);
        (ran, fetched)
    }

    /// As [`run`], with how many verdicts were asked for too.
    fn run_counting(app: &mut App, answers: usize) -> (Option<Prefetched>, usize, usize) {
        let fetched = Arc::new(AtomicUsize::new(0));
        let verdicts = Arc::new(AtomicUsize::new(0));
        let fake = Fake {
            capabilities: crate::shape_named("rich").expect("shape"),
            fetched: Arc::clone(&fetched),
            answers,
            verdicts: Arc::clone(&verdicts),
        };
        let id = app.account("mail").expect("open").id;
        let ran = after_sync(app, id, &fake);
        (
            ran,
            fetched.load(Ordering::Relaxed),
            verdicts.load(Ordering::Relaxed),
        )
    }

    /// #269 — prefetch reads FR-28's verdict beside each body where none is stored, and stores
    /// it as the first open would, so the cached open that follows is attested with nothing
    /// asked of anyone and no read queued. A message whose verdict is stored is not asked
    /// again, and its verdict is left as it was.
    #[test]
    fn prefetch_reads_and_stores_the_verdict_beside_the_body() {
        use sift_block::origin::{Confidence, Origin};
        let (mut app, ids) = inbox(3);
        let held = ids[0];
        let store = &app.account("mail").expect("open").store.store;
        sift_sync::ingest::store_opened_authentication(
            store,
            held,
            &wire::AuthenticationReport::Reported(None),
        )
        .expect("stored");

        let (ran, fetched, verdicts) = run_counting(&mut app, usize::MAX);
        assert_eq!(ran.expect("it ran").bodies, 3);
        assert_eq!(fetched, 3);
        assert_eq!(verdicts, 2, "a stored verdict was asked for again");
        assert_eq!(
            app.origin_of_stored(held),
            Origin::Null,
            "it was overwritten"
        );
        let attested = Origin::Synthetic {
            domain: "signer.test".to_owned(),
            confidence: Confidence::Attested,
        };
        for &id in &ids[1..] {
            assert_eq!(app.origin_of_stored(id), attested);
        }

        let queued = app.request_body(crate::body::Request {
            ticket: 1,
            message: ids[2],
            kind: crate::body::Kind::Document {
                dark: false,
                increased_contrast: false,
            },
        });
        assert!(!queued, "the prefetched body's open queued a read");
        let answered = app.take_answered();
        let Ok(crate::body::Answer::Document(document)) = &answered[0].result else {
            panic!("{:?}", answered[0].result);
        };
        assert!(document.may_always_allow && !document.verifying);
    }

    /// `(message, opened_millis)` for every entry, in message order.
    fn cached(app: &mut App) -> Vec<(LocalId, i64)> {
        let store = &app.account("mail").expect("open").store.store;
        let mut stmt = store
            .prepare("SELECT message_id, opened_millis FROM body_cache ORDER BY message_id")
            .expect("prepare");
        stmt.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?)))
            .expect("query")
            .map(|row| {
                let (key, opened) = row.expect("row");
                (
                    LocalId::from_bytes(key.try_into().expect("16 bytes")),
                    opened,
                )
            })
            .collect()
    }

    /// NFR-32: nothing speculative in Conservative or Minimal — nor paused, nor offline.
    #[test]
    fn no_body_is_prefetched_outside_the_unrestricted_tier() {
        for tier in [
            Tier::Conservative,
            Tier::Minimal,
            Tier::Paused,
            Tier::OfflinePortal,
            Tier::OfflineNoPath,
        ] {
            let (mut app, _) = inbox(3);
            app.set_network_tier(tier);
            let (ran, fetched) = run(&mut app, usize::MAX);
            assert_eq!(ran, None, "{tier:?}");
            assert_eq!(fetched, 0, "{tier:?} asked the provider");
            assert!(cached(&mut app).is_empty(), "{tier:?}");
        }
    }

    #[test]
    fn at_most_l38_bodies_are_fetched_newest_first_and_none_is_marked_opened() {
        let (mut app, ids) = inbox(L38_PREFETCH_BODIES_PER_SYNC + 5);
        let (ran, fetched) = run(&mut app, usize::MAX);
        let cap = usize::try_from(L38_PREFETCH_BODIES_PER_SYNC).expect("small");
        let ran = ran.expect("it ran");
        assert_eq!(ran.stopped, Stopped::Done);
        assert_eq!(ran.bodies, L38_PREFETCH_BODIES_PER_SYNC);
        assert!(ran.bytes > 0);
        assert_eq!(fetched, cap);
        let kept = cached(&mut app);
        let mut newest: Vec<LocalId> = ids[ids.len() - cap..].to_vec();
        newest.sort();
        assert_eq!(
            kept.iter().map(|(m, _)| *m).collect::<Vec<_>>(),
            newest,
            "not the newest"
        );
        // Not a read: no last-opened time until somebody opens it.
        assert!(kept.iter().all(|(_, opened)| *opened == 0), "{kept:?}");
        // And the open that reads it is what sets one.
        let first = newest[0];
        let body = app.cached_body(first).expect("a hit");
        assert_eq!(body.part("1"), Some(&b"hello"[..]));
        assert!(
            cached(&mut app)
                .iter()
                .any(|(m, opened)| *m == first && *opened > 0)
        );
    }

    /// #258 — a person's read queued while the run has the account is served before the next
    /// prefetch fetch, through the adapter the run holds: no second conversation, and the
    /// run's lend untouched.
    #[test]
    fn a_read_queued_behind_the_run_is_served_through_its_adapter_before_the_next_fetch() {
        let (mut app, ids) = inbox(2);
        // As a sync leaves it: the account's adapter is out with the run.
        let account = app.account("mail").expect("open");
        account.lent = true;
        let adapter = account.adapter.take();
        assert!(app.request_body(crate::body::Request {
            ticket: 7,
            message: ids[0],
            kind: crate::body::Kind::Attachments,
        }));

        let (ran, fetched) = run(&mut app, usize::MAX);
        assert_eq!(ran.expect("it ran").stopped, Stopped::Done);
        assert_eq!(fetched, 2, "the read cost a prefetch its fetch");
        assert!(!app.bodies_pending(), "the read was left waiting");
        let answered = app.take_answered();
        assert_eq!(answered.len(), 1);
        assert_eq!(answered[0].ticket, 7);
        assert!(
            matches!(answered[0].result, Ok(crate::body::Answer::Attachments(_))),
            "{:?}",
            answered[0].result
        );
        let account = app.account("mail").expect("open");
        assert!(
            account.lent && account.adapter.is_none(),
            "the run's lend was touched"
        );
        account.adapter = adapter;
        account.lent = false;
    }

    #[test]
    fn a_body_already_cached_read_or_queued_is_not_fetched() {
        let (mut app, ids) = inbox(4);
        let opened = ids[0];
        let read = ids[1];
        let queued = ids[2];
        let now = app.clock.wall_millis();
        let account = app.account("mail").expect("open");
        let store = &account.store.store;
        crate::body_cache::put(store, opened, &[], &[], now).expect("cached");
        store
            .execute(
                "UPDATE message SET flags = ?2 WHERE id = ?1",
                rusqlite::params![read.to_bytes().to_vec(), sift_store::flags::READ],
            )
            .expect("read");
        account
            .queue
            .enqueue(1, queued, sift_mutations::intent::Intent::Archive, 0);

        let (ran, fetched) = run(&mut app, usize::MAX);
        assert_eq!(ran.expect("it ran").bodies, 1);
        assert_eq!(
            fetched, 1,
            "only the one uncached, unread, unqueued message"
        );
        let kept = cached(&mut app);
        assert!(kept.contains(&(ids[3], 0)));
        assert!(
            kept.iter().any(|(m, at)| *m == opened && *at > 0),
            "the opened entry's last-opened time was overwritten: {kept:?}"
        );
    }

    #[test]
    fn a_throttle_stops_the_run_at_once() {
        let (mut app, _) = inbox(10);
        let (ran, fetched) = run(&mut app, 3);
        let ran = ran.expect("it ran");
        assert_eq!(ran.stopped, Stopped::Throttled);
        assert_eq!(ran.bodies, 3);
        assert_eq!(fetched, 4, "it asked again after the throttle");
        assert_eq!(cached(&mut app).len(), 3);
    }

    #[test]
    fn a_shed_tier_or_a_full_cache_stops_it_before_it_asks() {
        let (mut app, _) = inbox(3);
        app.memory_pressure(sift_governor::Pressure::Critical);
        let (ran, fetched) = run(&mut app, usize::MAX);
        assert_eq!((ran, fetched), (None, 0));

        // One opened entry claiming the whole of NFR-14's default budget.
        let (mut app, ids) = inbox(3);
        let now = app.clock.wall_millis();
        let store = &app.account("mail").expect("open").store.store;
        crate::body_cache::put(store, ids[0], &[], &[], now).expect("cached");
        store
            .execute("UPDATE body_cache SET bytes = ?1", [2_i64 << 30])
            .expect("weighed");
        let (ran, fetched) = run(&mut app, usize::MAX);
        assert_eq!((ran, fetched), (None, 0));
    }

    #[test]
    fn the_log_line_names_counts_and_a_reason_and_nothing_else() {
        let run = Prefetched {
            bodies: 3,
            bytes: 1_234,
            stopped: Stopped::Throttled,
        };
        let mut line = String::new();
        event(
            AccountId::from_u128(7),
            &run,
            std::time::Duration::from_millis(5),
        )
        .format(1, &mut line);
        assert!(sift_observe::log::line_is_permitted(&line), "{line}");
        assert!(
            line.contains("prefetch") && line.contains("bodies=3") && line.contains("bytes=1234"),
            "{line}"
        );
        assert!(line.contains("stopped=throttled"), "{line}");
    }

    /// Through a sync: the replayed corpus's unread inbox is prefetched where the tier allows,
    /// and not where it does not.
    #[test]
    fn a_sync_prefetches_only_where_the_tier_allows() {
        let mut app = App::new();
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        assert!(cached(&mut app).is_empty(), "Conservative prefetched");

        let mut app = App::new();
        app.set_network_tier(Tier::Unrestricted);
        app.add_replayed_account("mail").expect("added");
        app.sync("mail", 5).expect("sync");
        let kept = cached(&mut app);
        assert!(!kept.is_empty(), "nothing was prefetched");
        assert!(kept.iter().all(|(_, opened)| *opened == 0), "{kept:?}");
        let account = app.account("mail").expect("open");
        assert!(account.adapter.is_some() && !account.lent);
    }
}
