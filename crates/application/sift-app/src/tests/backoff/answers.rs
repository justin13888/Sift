//! #404, D-137 — the wheel's flush backs off as its poll does, a change made since is not held
//! by it, and an answer outside a sync ends both waits and *server unreachable*.

use super::*;
use crate::body::{Kind, Request};
use sift_foundation::limits::{L17_INTENT_EXPIRY, L37_UNREACHABLE_AFTER};
use sift_mutations::intent::{Intent, State};

/// The recorded corpus, whose server takes every change, or fails every exchange as the test
/// says. Counts the changes it was sent and the polls it was asked for.
#[derive(Clone)]
struct Recorded {
    inner: Arc<Mutex<Live>>,
    capabilities: Capabilities,
    failing: Arc<Mutex<Option<(Failure, Reason)>>>,
    sent: Arc<Mutex<usize>>,
    polled: Arc<Mutex<usize>>,
}

mod recorded {
    use super::{Live, Recorded};
    use sift_provider::adapter as wire;
    use sift_provider::adapter::Adapter;
    use sift_provider::erased::ProviderError;

    impl Recorded {
        fn answer<T>(
            &self,
            ask: impl FnOnce(&Live) -> Result<T, ProviderError>,
        ) -> Result<T, ProviderError> {
            match *self.failing.lock().expect("failing") {
                Some((failure, reason)) => Err(ProviderError {
                    failure,
                    reason,
                    detail: "failed".to_owned(),
                }),
                None => ask(&self.inner.lock().expect("inner")),
            }
        }
    }

    impl wire::Adapter for Recorded {
        type Error = ProviderError;

        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
            *self.polled.lock().expect("polled") += 1;
            self.answer(Adapter::enumerate_folders)
        }
        fn delta(
            &self,
            folder: &wire::RemoteFolderId,
            cursor: Option<&wire::Cursor>,
        ) -> Result<wire::Delta, Self::Error> {
            self.answer(|inner| Adapter::delta(inner, folder, cursor))
        }
        fn fetch_envelopes(
            &self,
            ids: &[wire::RemoteMessageId],
        ) -> Result<Vec<wire::Envelope>, Self::Error> {
            self.answer(|inner| Adapter::fetch_envelopes(inner, ids))
        }
        fn structure(
            &self,
            id: &wire::RemoteMessageId,
        ) -> Result<Vec<wire::PartDescriptor>, Self::Error> {
            self.answer(|inner| Adapter::structure(inner, id))
        }
        fn fetch_part(
            &self,
            id: &wire::RemoteMessageId,
            part: &str,
        ) -> Result<Vec<u8>, Self::Error> {
            self.answer(|inner| Adapter::fetch_part(inner, id, part))
        }
        fn fetch_source(&self, _: &wire::RemoteMessageId) -> Result<Option<Vec<u8>>, Self::Error> {
            self.answer(|_| Ok(Some(b"Subject: hello\r\n\r\nhello".to_vec())))
        }
        fn apply(
            &self,
            batch: &[wire::WireMutation],
        ) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
            *self.sent.lock().expect("sent") += 1;
            self.answer(|_| Ok(vec![wire::MutationOutcome::Applied; batch.len()]))
        }
        fn watch(&self, _: &[wire::RemoteFolderId]) -> Result<(), Self::Error> {
            Ok(())
        }
        fn search(
            &self,
            terms: &[wire::SearchTerm],
            limit: usize,
        ) -> Result<Vec<wire::RemoteMessageId>, Self::Error> {
            self.answer(|inner| Adapter::search(inner, terms, limit))
        }
        fn classify(&self, error: &Self::Error) -> wire::Failure {
            error.failure
        }
        fn reason(&self, error: &Self::Error) -> wire::Reason {
            error.reason
        }
    }
}

const NOT_REACHED: (Failure, Reason) = (Failure::Transient, Reason::Unreachable);

impl Recorded {
    fn fails(&self, how: Option<(Failure, Reason)>) {
        *self.failing.lock().expect("failing") = how;
    }

    fn sent(&self) -> usize {
        *self.sent.lock().expect("sent")
    }

    fn polled(&self) -> usize {
        *self.polled.lock().expect("polled")
    }
}

struct Mailbox {
    app: App,
    hand: Hand,
    server: Recorded,
    messages: Vec<LocalId>,
}

impl Mailbox {
    /// `mail`, synced and allowed to write, on the wheel at an aligned instant.
    fn new() -> Self {
        let hand = Hand::default();
        // Past L-17, so a change can be dated from before the test began.
        hand.advance(L46_MINIMAL_POLL * 1000);
        let mut app = App::with_clock(Box::new(hand.clone()));
        app.credentials = Credentials(Arc::new(Keys::default()));
        let inner = authorize::replayed();
        let server = Recorded {
            capabilities: inner.capabilities().clone(),
            inner: Arc::new(Mutex::new(inner)),
            failing: Arc::default(),
            sent: Arc::default(),
            polled: Arc::default(),
        };
        app.add_account_of_kind("mail", Box::new(server.clone()), REPLAYED_KIND)
            .expect("added");
        for _ in 0..3 {
            app.sync("mail", 10).expect("synced");
        }
        app.set_writes_enabled("mail", true).expect("authorized");
        // Reported only now, so no sync fetched ahead the body a test opens.
        app.observe_network(path(LinkClass::Wifi));
        let messages = crate::list_messages(app.account("mail").expect("open"))
            .expect("listed")
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        app.arm_periodic();
        Self {
            app,
            hand,
            server,
            messages,
        }
    }

    fn now(&self) -> u64 {
        sift_scheduler::clock::Clock::wall_millis(&self.hand)
    }

    fn change(&mut self, at: usize, intent: &Intent) {
        let now = self.now();
        self.app
            .enqueue_intent("mail", self.messages[at], intent, 1, now)
            .expect("queued");
    }

    /// How many fires it takes for the server to be sent a change.
    fn fires_until_sent(&mut self) -> u32 {
        let before = self.server.sent();
        for fires in 1..=60 {
            fire(&mut self.app, &self.hand);
            if self.server.sent() > before {
                return fires;
            }
        }
        panic!("never sent again");
    }

    /// A queued change, a server out of reach, and both waits at their cap.
    fn backed_off() -> Self {
        let mut it = Self::new();
        it.change(0, &Intent::Flag);
        it.server.fails(Some(NOT_REACHED));
        for _ in 0..7 {
            it.fires_until_sent();
        }
        // The two waits have jitter of their own, so whichever ended first is running again.
        assert!(it.server.polled() > usize::try_from(L37_UNREACHABLE_AFTER).expect("fits"));
        it.waits(true, "backed off");
        it
    }

    fn account(&mut self) -> &mut OpenAccount {
        self.app.account("mail").expect("open")
    }

    #[track_caller]
    fn waits(&mut self, waits: bool, after: &str) {
        let unreachable = self.app.condition_of("mail") == Ok(AccountCondition::ServerUnreachable);
        let account = self.account();
        assert_eq!(
            (
                unreachable,
                account.server_unreachable.is_some(),
                account.transport_failures > 0,
                account.poll_wait.holds(),
                account.flush_wait.holds(),
            ),
            (waits, waits, waits, waits, waits),
            "{after}: the condition, its cause, L-37's count, the poll's wait and the flush's"
        );
    }

    fn ask(&mut self, kind: Kind) {
        let request = Request {
            ticket: 1,
            message: self.messages[0],
            kind,
        };
        assert!(self.app.request_body(request), "nothing asked the server");
        App::serve_bodies_held(&mut self.app, None);
        assert_eq!(self.app.take_answered().len(), 1);
    }

    fn open(&mut self) {
        self.ask(Kind::Document {
            dark: false,
            increased_contrast: false,
        });
    }

    fn show_source(&mut self) {
        self.ask(Kind::Source);
    }

    fn list_attachments(&mut self) {
        self.ask(Kind::Attachments);
    }

    fn search(&mut self) {
        let _ = self
            .app
            .search_with_server("quokka", None, 20)
            .expect("searched");
    }

    fn send_now(&mut self) {
        let _ = self.app.flush("mail").expect("flushed");
    }
}

/// One exchange with an account's server, and what to call it.
type Exchange = (&'static str, fn(&mut Mailbox));

/// Everything outside a sync that asks an account's server something.
const EXCHANGES: [Exchange; 5] = [
    ("flush", Mailbox::send_now),
    ("body", Mailbox::open),
    ("source", Mailbox::show_source),
    ("attachments", Mailbox::list_attachments),
    ("search", Mailbox::search),
];

#[test]
fn each_unanswered_flush_puts_the_wheels_next_one_further_off_to_the_cap() {
    let mut it = Mailbox::new();
    it.change(0, &Intent::Flag);
    it.server.fails(Some(NOT_REACHED));
    for expected in [1..=1, 1..=1, 2..=3, 3..=5, 6..=10, 11..=19, 11..=19] {
        let fires = it.fires_until_sent();
        assert!(expected.contains(&fires), "{fires} not in {expected:?}");
    }
}

#[test]
fn a_new_change_goes_out_at_the_next_fire_and_starts_the_curve_again() {
    let mut it = Mailbox::backed_off();
    it.change(1, &Intent::Flag);
    assert_eq!(it.fires_until_sent(), 1, "a new change waited");
    assert_eq!(it.fires_until_sent(), 1);
    assert!((2..=3).contains(&it.fires_until_sent()));

    // One that only cancels a queued one leaves nothing new to send.
    it.change(1, &Intent::MarkUnread);
    it.server.fails(Some(NOT_REACHED));
    for _ in 0..3 {
        it.fires_until_sent();
    }
    let (held, queued) = (it.account().flush_wait, it.account().queue.len());
    assert!(held.holds());
    it.change(2, &Intent::Flag);
    it.account().flush_wait = held;
    it.change(2, &Intent::Unflag);
    assert_eq!(it.account().queue.len(), queued, "the pair did not cancel");
    assert_eq!(it.account().flush_wait, held);
}

#[test]
fn a_person_sending_is_never_held_back_and_never_lengthens_the_wait() {
    let mut it = Mailbox::backed_off();
    let held = it.account().flush_wait;
    let before = it.server.sent();
    for _ in 0..3 {
        it.send_now();
    }
    assert_eq!(it.server.sent() - before, 3, "a wait held back a person");
    assert_eq!(it.account().flush_wait, held, "asking moved the wheel's");
}

#[test]
fn an_answer_outside_a_sync_ends_the_condition_and_both_waits_and_nothing_else() {
    for (what, exchange) in EXCHANGES {
        let mut it = Mailbox::backed_off();
        let refusal = Some(crate::AccessRefusal::ServiceDisabled);
        it.server.fails(None);
        exchange(&mut it);
        it.waits(false, what);
        let polled = it.server.polled();
        fire(&mut it.app, &it.hand);
        assert_eq!(it.server.polled(), polled + 1, "{what}: the poll waited");

        // What only a sync settles is left to one.
        let mut it = Mailbox::backed_off();
        it.account().credentials_unavailable = true;
        it.account().access_refused = refusal;
        let synced = it.account().last_synced;
        it.server.fails(None);
        exchange(&mut it);
        let account = it.account();
        assert_eq!(account.server_unreachable, None, "{what}");
        assert!(
            account.credentials_unavailable,
            "{what}: storage unavailable"
        );
        assert_eq!(account.access_refused, refusal, "{what}");
        assert_eq!(account.last_synced, synced, "{what}: no sync ran");
        assert_eq!(
            it.app.condition_of("mail"),
            Ok(AccountCondition::StorageUnavailable),
            "{what}"
        );
    }
}

#[test]
fn a_refusal_is_an_answer_and_a_refused_credential_or_a_lost_exchange_is_not() {
    for (what, exchange) in EXCHANGES {
        for how in [
            (Failure::Transient, Reason::Status(503)),
            (Failure::Permanent, Reason::Status(404)),
        ] {
            let mut it = Mailbox::backed_off();
            it.server.fails(Some(how));
            exchange(&mut it);
            it.waits(false, what);
        }
        for how in [
            NOT_REACHED,
            (Failure::CredentialRefused, Reason::Status(401)),
        ] {
            let mut it = Mailbox::backed_off();
            it.server.fails(Some(how));
            let failures = it.account().transport_failures;
            exchange(&mut it);
            it.waits(true, what);
            assert_eq!(
                it.account().transport_failures,
                failures,
                "L-37 counts syncs"
            );
        }
    }
}

#[test]
fn a_synced_answer_and_a_path_change_end_the_flushs_wait_too() {
    let mut it = Mailbox::backed_off();
    it.server.fails(None);
    it.app.sync("mail", 1).expect("answered");
    assert_eq!(it.fires_until_sent(), 1);

    let mut it = Mailbox::backed_off();
    it.app.observe_network(path(LinkClass::Wired));
    assert_eq!(it.fires_until_sent(), 1);
}

#[test]
fn behind_a_captive_portal_the_flush_is_reattempted_every_minute() {
    let mut it = Mailbox::new();
    it.change(0, &Intent::Flag);
    it.server.fails(Some(NOT_REACHED));
    let mut portal = path(LinkClass::Wifi);
    portal.reachability = Reachability::CaptivePortal;
    it.app.observe_network(portal);
    for _ in 0..20 {
        assert_eq!(it.fires_until_sent(), 1);
    }
}

#[test]
fn a_change_expires_on_time_while_the_flush_waits() {
    let mut it = Mailbox::new();
    it.server.fails(Some(NOT_REACHED));
    let left = 26;
    let expiry = u64::try_from(L17_INTENT_EXPIRY.as_millis()).expect("fits");
    let minute = u64::try_from(L30_SYNC_POLL.as_millis()).expect("fits");
    let made = it.now() + left * minute - expiry;
    it.app
        .enqueue_intent("mail", it.messages[0], &Intent::Flag, 1, made)
        .expect("queued");
    for _ in 0..left - 1 {
        fire(&mut it.app, &it.hand);
        assert_eq!(it.account().queue.entries()[0].state, State::Pending);
    }
    // Whatever the curve drew, the wait is put past this fire.
    let now = it.now();
    for _ in 0..8 {
        it.account().flush_wait.failed(now, 1000);
    }
    fire(&mut it.app, &it.hand);
    fire(&mut it.app, &it.hand);
    assert_eq!(it.account().queue.entries()[0].state, State::Expired);
}

#[test]
fn a_flush_stopped_at_the_sign_in_server_waits_and_what_that_server_says_counts() {
    // A restored token account asks the token endpoint before it can send anything.
    let i = Installation::new("flush-sign-in");
    let id = i.sign_in();
    let mut app = i.launch(&i.configured(), 503, "busy");
    app.observe_network(path(LinkClass::Wifi));
    let name = app.name_of(id).expect("open");
    app.set_writes_enabled(&name, true).expect("authorized");
    let unreachable = |app: &mut App| {
        let account = app.account(&name).expect("open");
        account.server_unreachable = Some(OutOfReach::NameUnresolved);
        account.transport_failures = L37_UNREACHABLE_AFTER;
    };
    let mut report = TickReport::default();
    let asked = || i.refreshes.load(std::sync::atomic::Ordering::Relaxed);
    let before = asked();
    unreachable(&mut app);
    for _ in 0..5 {
        App::perform_held(&mut app, &Due::Flush(id), &mut report);
    }
    assert_eq!(asked() - before, 2, "the wheel's flush did not wait");
    // It answered, unhelpfully, so it was reached (#413).
    let account = app.account(&name).expect("open");
    assert_eq!(
        (account.server_unreachable, account.transport_failures),
        (None, 0)
    );
    assert!(account.flush_wait.holds());
    // A person's is let through, and says the same without moving the wait.
    let held = account.flush_wait;
    unreachable(&mut app);
    app.flush(&name).expect_err("not signed in");
    assert_eq!(asked() - before, 3);
    let account = app.account(&name).expect("open");
    assert_eq!(account.server_unreachable, None);
    assert_eq!(account.flush_wait, held);
}

#[test]
fn a_body_and_a_search_stopped_at_the_sign_in_server_are_read_as_a_sync_reads_them() {
    let i = Installation::new("read-sign-in");
    let id = i.sign_in();
    let mut app = i.launch(&i.configured(), 503, "busy");
    app.observe_network(path(LinkClass::Wifi));
    let name = app.name_of(id).expect("open");
    let message = LocalId::from_u128(7);
    app.account(&name)
        .expect("open")
        .store
        .store
        .execute(
            "INSERT INTO message (id, fallback_digest, digest_rule_version, received_at_millis,
                                  sender, recipients, subject, provenance)
             VALUES (?1, zeroblob(32), 1, 0, 'a@example.test', '', 'hello', 'Delivered')",
            [message.to_bytes().to_vec()],
        )
        .expect("held");
    let body = |app: &mut App| {
        let request = Request {
            ticket: 1,
            message,
            kind: Kind::Source,
        };
        assert!(app.request_body(request));
        App::serve_bodies_held(app, None);
    };
    let search = |app: &mut App| {
        let _ = app.search_with_server("quokka", None, 20);
    };
    for ask in [&body as &dyn Fn(&mut App), &search] {
        let account = app.account(&name).expect("open");
        account.server_unreachable = Some(OutOfReach::NameUnresolved);
        account.transport_failures = L37_UNREACHABLE_AFTER;
        let asked = i.refreshes.load(std::sync::atomic::Ordering::Relaxed);
        ask(&mut app);
        assert_eq!(
            i.refreshes.load(std::sync::atomic::Ordering::Relaxed),
            asked + 1
        );
        let account = app.account(&name).expect("open");
        assert_eq!(
            (account.server_unreachable, account.transport_failures),
            (None, 0)
        );
    }
}

#[test]
fn a_change_tried_again_and_writes_let_go_each_end_the_flushs_wait() {
    let mut it = Mailbox::new();
    let expiry = u64::try_from(L17_INTENT_EXPIRY.as_millis()).expect("fits");
    let made = it.now() - expiry;
    it.app
        .enqueue_intent("mail", it.messages[0], &Intent::Flag, 1, made)
        .expect("queued");
    it.send_now();
    let stopped = &it.account().queue.entries()[0];
    assert_eq!(stopped.state, State::Expired);
    let stopped = stopped.id;
    let now = it.now();
    let put_off = |it: &mut Mailbox| {
        for _ in 0..5 {
            it.account().flush_wait.failed(now, 1000);
        }
        assert!(it.account().flush_wait.holds());
    };

    put_off(&mut it);
    it.app
        .retry_intent("mail", stopped, false)
        .expect("tried again");
    assert!(!it.account().flush_wait.holds());

    put_off(&mut it);
    it.app.set_writes_enabled("mail", false).expect("withdrawn");
    it.app.set_writes_enabled("mail", true).expect("authorized");
    assert!(!it.account().flush_wait.holds());
}
