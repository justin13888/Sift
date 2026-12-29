use super::*;
use sift_net::tier::Tier;
use sift_provider::adapter as wire;
use sift_provider::erased::ProviderError;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A provider whose every message is one short plain-text part signed by `signer.test`,
/// which counts the parts and the verdicts it is asked for and throttles once it has
/// answered `answers` parts.
pub(crate) struct Fake {
    capabilities: sift_provider::capability::Capabilities,
    fetched: Arc<AtomicUsize>,
    answers: usize,
    verdicts: Arc<AtomicUsize>,
    /// What it answers when asked for a message's own meeting fields.
    event: Result<Option<wire::calendar::Invitation>, Failure>,
    /// How a walk of it fails, where it does.
    pub(crate) walk: Arc<std::sync::Mutex<Option<(Failure, wire::Reason)>>>,
}

impl Fake {
    /// One whose verdicts nobody counts and whose messages are no invitations.
    pub(crate) fn new(fetched: Arc<AtomicUsize>, answers: usize) -> Self {
        Self {
            capabilities: crate::shape_named("rich").expect("shape"),
            fetched,
            answers,
            verdicts: Arc::default(),
            event: Ok(None),
            walk: Arc::default(),
        }
    }
}

impl wire::Adapter for Fake {
    type Error = ProviderError;

    fn capabilities(&self) -> &sift_provider::capability::Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
        match *self.walk.lock().expect("walk") {
            Some((failure, reason)) => Err(ProviderError {
                failure,
                reason,
                detail: String::new(),
            }),
            None => Ok(Vec::new()),
        }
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
    fn structure(
        &self,
        _: &wire::RemoteMessageId,
    ) -> Result<Vec<wire::PartDescriptor>, Self::Error> {
        Ok(vec![wire::PartDescriptor {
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
    fn invitation(
        &self,
        _: &wire::RemoteMessageId,
    ) -> Result<Option<wire::calendar::Invitation>, Self::Error> {
        self.event.clone().map_err(|failure| ProviderError {
            failure,
            reason: wire::Reason::Unstated,
            detail: String::new(),
        })
    }
    fn opened_headers(
        &self,
        _: &wire::RemoteMessageId,
    ) -> Result<wire::OpenedHeaders, Self::Error> {
        self.verdicts.fetch_add(1, Ordering::Relaxed);
        Ok(
            wire::AuthenticationReport::Reported(Some(sift_provider::authres::Verdict {
                signing_domain: Some("signer.test".into()),
                sender_policy_pass: None,
                alignment_pass: None,
            }))
            .into(),
        )
    }
    fn apply(&self, _: &[wire::WireMutation]) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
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
    fn reason(&self, error: &Self::Error) -> wire::Reason {
        error.reason
    }
}

/// An account whose inbox holds `n` unread messages with remote identifiers, newest last,
/// on an unmetered network, received a second apart and ending a second ago — inside L-39.
pub(crate) fn inbox(n: u64) -> (App, Vec<LocalId>) {
    let mut app = App::new();
    app.add_account("mail", "rich").expect("add");
    app.set_network_tier(Tier::Unrestricted);
    let now = app.clock.wall_millis();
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
            crate::insert_message(account, id, "unread", now - (n + 1 - i) * 1_000)
                .expect("insert");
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
        verdicts: Arc::clone(&verdicts),
        ..Fake::new(Arc::clone(&fetched), answers)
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
    sift_sync::ingest::store_opened_headers(
        store,
        held,
        &wire::AuthenticationReport::Reported(None).into(),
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

    let queued = app.ask_drawing(crate::body::Request {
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

/// #376 — a message stored by a build that read only the verdict has one and no row for the
/// address its header declares. Prefetch asks for it once more, and then has both.
#[test]
fn prefetch_asks_again_where_the_unsubscribe_header_was_never_read() {
    let (mut app, ids) = inbox(2);
    let store = &app.account("mail").expect("open").store.store;
    for &id in &ids {
        sift_sync::ingest::store_opened_headers(
            store,
            id,
            &wire::AuthenticationReport::Reported(None).into(),
        )
        .expect("stored");
    }
    let earlier = ids[0];
    let removed = store
        .execute(
            "DELETE FROM unsubscribe_destination WHERE message_id = ?1",
            [earlier.to_bytes().to_vec()],
        )
        .expect("delete");
    assert_eq!(removed, 1);

    let (ran, _, asked) = run_counting(&mut app, usize::MAX);
    assert_eq!(ran.expect("it ran").bodies, 2);
    assert_eq!(asked, 1, "only the message missing the row is asked about");
    let store = &app.account("mail").expect("open").store.store;
    assert!(sift_sync::ingest::holds_opened_headers(store, earlier).expect("read"));
}

/// `(message, opened_millis)` for every entry, in message order.
pub(crate) fn cached(app: &mut App) -> Vec<(LocalId, i64)> {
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
    crate::body_cache::put(store, opened, &Body::default(), now).expect("cached");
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

/// #287 — unread mail older than L-39 is not a candidate, so once the recent mail is cached
/// a run finds nothing and does not begin, however large the unread backlog behind it.
#[test]
fn mail_older_than_l39_is_not_prefetched_and_a_cached_window_settles_at_nothing() {
    let (mut app, ids) = inbox(4);
    let now = app.clock.wall_millis();
    let window = u64::try_from(L39_PREFETCH_RECENCY.as_millis()).expect("fits");
    let account = app.account("mail").expect("open");
    // The two oldest moved to just past the window, the third to just inside it.
    for (id, at) in [
        (ids[0], now - window - 60_000),
        (ids[1], now - window - 1_000),
        (ids[2], now - window + 60_000),
    ] {
        account
            .store
            .store
            .execute(
                "UPDATE message SET received_at_millis = ?2 WHERE id = ?1",
                rusqlite::params![id.to_bytes().to_vec(), i64::try_from(at).expect("fits")],
            )
            .expect("received");
    }

    let (ran, fetched) = run(&mut app, usize::MAX);
    assert_eq!(ran.expect("it ran").stopped, Stopped::Done);
    assert_eq!(fetched, 2, "only the two inside the window");
    let kept: Vec<LocalId> = cached(&mut app).iter().map(|(m, _)| *m).collect();
    let mut recent = vec![ids[2], ids[3]];
    recent.sort();
    assert_eq!(kept, recent);

    // The window is cached: the next sync's prefetch does not begin, and asks for nothing.
    let (ran, fetched) = run(&mut app, usize::MAX);
    assert_eq!(ran, None, "a run began with nothing recent left to fetch");
    assert_eq!(fetched, 0);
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
    crate::body_cache::put(store, ids[0], &Body::default(), now).expect("cached");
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

/// The system clock's monotonic time, with the wall clock pinned to `.0` — the recorded
/// corpus was received long before today, which L-39 would leave out.
pub(crate) struct Pinned(pub(crate) u64);

impl sift_scheduler::clock::Clock for Pinned {
    fn monotonic(&self) -> sift_scheduler::clock::Monotonic {
        sift_scheduler::clock::SystemClock.monotonic()
    }
    fn wall_millis(&self) -> u64 {
        self.0
    }
}

/// Through a sync: the replayed corpus's unread inbox is prefetched where the tier allows,
/// and not where it does not.
#[test]
fn a_sync_prefetches_only_where_the_tier_allows() {
    let mut app = App::new();
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    assert!(cached(&mut app).is_empty(), "Conservative prefetched");
    // As though the sync ran the moment the corpus's newest message arrived.
    let newest: i64 = app
        .account("mail")
        .expect("open")
        .store
        .store
        .query_row("SELECT MAX(received_at_millis) FROM message", [], |r| {
            r.get(0)
        })
        .expect("newest");

    let mut app = App::with_clock(Box::new(Pinned(
        u64::try_from(newest).expect("after the epoch"),
    )));
    app.set_network_tier(Tier::Unrestricted);
    app.add_replayed_account("mail").expect("added");
    app.sync("mail", 5).expect("sync");
    let kept = cached(&mut app);
    assert!(!kept.is_empty(), "nothing was prefetched");
    assert!(kept.iter().all(|(_, opened)| *opened == 0), "{kept:?}");
    let account = app.account("mail").expect("open");
    assert!(account.adapter.is_some() && !account.lent);
}

/// FR-45: a prefetched body is kept with its event, a passing failure to read one keeps
/// nothing and ends the run, and a settled one is no event.
#[test]
fn prefetch_keeps_the_event_beside_the_body() {
    let event = wire::calendar::parse(
        b"BEGIN:VCALENDAR\nMETHOD:REQUEST\nBEGIN:VEVENT\nSUMMARY:Planning\nEND:VEVENT\nEND:VCALENDAR\n",
    );
    assert!(event.is_some());
    for (answer, stopped, kept) in [
        (Ok(event.clone()), Stopped::Done, Some(event)),
        (Err(Failure::Permanent), Stopped::Done, Some(None)),
        (Err(Failure::Transient), Stopped::Transport, None),
    ] {
        let (mut app, ids) = inbox(1);
        let fake = Fake {
            event: answer,
            ..Fake::new(Arc::default(), usize::MAX)
        };
        let account = app.account("mail").expect("open").id;
        let ran = after_sync(&mut app, account, &fake).expect("it ran");
        assert_eq!(ran.stopped, stopped);
        assert_eq!(app.cached_body(ids[0]).map(|b| b.invitation), kept);
    }
}
