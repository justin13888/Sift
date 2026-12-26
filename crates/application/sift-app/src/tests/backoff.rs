//! #369, D-137 — an account no server answers for is polled less and less often, to L-24's cap.

use super::*;
use core::time::Duration;
use sift_foundation::limits::{L24_BACKOFF_CAP, L30_SYNC_POLL, L46_MINIMAL_POLL};
use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
use sift_net::tier::Tier;
use sift_provider::adapter::{Failure, Reason};
use sift_provider::transport::Stage;
use std::sync::{Arc, Mutex};

mod answers;

/// A server that answers with no folders, or fails every exchange as the test says, and counts
/// how often it was asked.
#[derive(Clone)]
struct Server {
    capabilities: Capabilities,
    failing: Arc<Mutex<Option<Reason>>>,
    asked: Arc<Mutex<usize>>,
}

mod server {
    use super::{Failure, Server};
    use sift_provider::adapter as wire;
    use sift_provider::erased::ProviderError;

    impl wire::Adapter for Server {
        type Error = ProviderError;

        fn capabilities(&self) -> &sift_provider::capability::Capabilities {
            &self.capabilities
        }
        fn enumerate_folders(&self) -> Result<Vec<wire::RemoteFolder>, Self::Error> {
            *self.asked.lock().expect("asked") += 1;
            match *self.failing.lock().expect("failing") {
                Some(reason) => Err(ProviderError {
                    failure: Failure::Transient,
                    reason,
                    detail: "failed".to_owned(),
                }),
                None => Ok(Vec::new()),
            }
        }
        fn delta(
            &self,
            _: &wire::RemoteFolderId,
            _: Option<&wire::Cursor>,
        ) -> Result<wire::Delta, Self::Error> {
            unreachable!("there is no folder to walk")
        }
        fn fetch_envelopes(
            &self,
            _: &[wire::RemoteMessageId],
        ) -> Result<Vec<wire::Envelope>, Self::Error> {
            unreachable!("there is nothing to fetch")
        }
        fn structure(
            &self,
            _: &wire::RemoteMessageId,
        ) -> Result<Vec<wire::PartDescriptor>, Self::Error> {
            unreachable!("a poll opens nothing")
        }
        fn fetch_part(&self, _: &wire::RemoteMessageId, _: &str) -> Result<Vec<u8>, Self::Error> {
            unreachable!("a poll opens nothing")
        }
        fn apply(
            &self,
            _: &[wire::WireMutation],
        ) -> Result<Vec<wire::MutationOutcome>, Self::Error> {
            unreachable!("nothing is queued")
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
        fn classify(&self, error: &Self::Error) -> wire::Failure {
            error.failure
        }
        fn reason(&self, error: &Self::Error) -> wire::Reason {
            error.reason
        }
    }
}

impl Server {
    fn new() -> Self {
        Self {
            capabilities: authorize::replayed().capabilities().clone(),
            failing: Arc::default(),
            asked: Arc::default(),
        }
    }

    fn fail_as(&self, reason: Option<Reason>) {
        *self.failing.lock().expect("failing") = reason;
    }

    fn asked(&self) -> usize {
        *self.asked.lock().expect("asked")
    }
}

fn path(link: LinkClass) -> Conditions {
    Conditions {
        reachability: Reachability::Online,
        link,
        metered: Metered::No,
        constrained: false,
        network_identity: None,
    }
}

/// `names`, each with its own server, on a wheel at an aligned instant and a usable path.
fn polling<const N: usize>(names: [&str; N]) -> (App, Hand, [Server; N]) {
    let hand = Hand::default();
    hand.advance(L46_MINIMAL_POLL * 1000);
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.credentials = Credentials(Arc::new(Keys::default()));
    app.observe_network(path(LinkClass::Wifi));
    let servers = names.map(|name| {
        let server = Server::new();
        app.add_account_of_kind(name, Box::new(server.clone()), REPLAYED_KIND)
            .expect("added");
        server
    });
    app.arm_periodic();
    (app, hand, servers)
}

/// Take the wheel's next fire. Never more than one L-30 instant away, whatever waits.
fn fire(app: &mut App, hand: &Hand) {
    let next = app.next_wake().expect("armed");
    assert!(next <= L30_SYNC_POLL + sift_foundation::limits::L31_WHEEL_SLACK);
    hand.advance(next);
    app.tick();
}

/// How many fires it takes for `server` to be asked again.
fn fires_until_asked(app: &mut App, hand: &Hand, server: &Server) -> u32 {
    let before = server.asked();
    for fires in 1..=60 {
        fire(app, hand);
        if server.asked() > before {
            return fires;
        }
    }
    panic!("never asked again");
}

/// Fail the wheel's polls until the wait is at its cap.
fn back_off(app: &mut App, hand: &Hand, server: &Server) {
    server.fail_as(Some(Reason::Unreachable));
    for _ in 0..7 {
        fires_until_asked(app, hand, server);
    }
}

#[test]
fn each_unanswered_poll_puts_the_next_one_further_off_to_the_cap() {
    let (mut app, hand, [server]) = polling(["home"]);
    server.fail_as(Some(Reason::Unreachable));
    assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
    // L-37's two failures are counted in two polls, an ordinary interval apart.
    assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
    assert_eq!(
        app.condition_of("home"),
        Ok(AccountCondition::ServerUnreachable)
    );
    // Two, four and eight minutes and then the cap, each give or take a quarter.
    for expected in [2..=3, 3..=5, 6..=10, 11..=19, 11..=19] {
        let fires = fires_until_asked(&mut app, &hand, &server);
        assert!(expected.contains(&fires), "{fires} not in {expected:?}");
    }
    assert_eq!(L24_BACKOFF_CAP, L30_SYNC_POLL * 15, "the figures above");
}

#[test]
fn a_waiting_account_moves_no_other_accounts_poll_and_adds_no_fire() {
    let (mut app, hand, [failing, well]) = polling(["failing", "well"]);
    back_off(&mut app, &hand, &failing);
    let (before, waiting) = (well.asked(), failing.asked());
    let start = sift_scheduler::clock::Clock::wall_millis(&hand);
    for _ in 0..10 {
        fire(&mut app, &hand);
    }
    assert_eq!(
        well.asked() - before,
        10,
        "another account's poll was moved"
    );
    assert_eq!(failing.asked(), waiting, "the wait was cut short");
    let took = sift_scheduler::clock::Clock::wall_millis(&hand) - start;
    assert!(
        u128::from(took) + 5_000 >= (L30_SYNC_POLL * 10).as_millis(),
        "ten fires in {took} ms"
    );
}

#[test]
fn a_wait_beginning_leaves_work_already_due_where_it_is() {
    // The failing account's round trip ran past the next instant, so the other account's work
    // is due by the time the wait is recorded.
    let (mut app, hand, [failing, _well]) = polling(["failing", "well"]);
    failing.fail_as(Some(Reason::Unreachable));
    fires_until_asked(&mut app, &hand, &failing);
    let well = app.account("well").expect("open").id;
    let id = app.account("failing").expect("open").id;
    hand.advance(app.next_wake().expect("armed"));
    let _ = app.begin_fire();
    hand.advance(L30_SYNC_POLL * 3 / 2);
    app.poll_unanswered(id);
    let due = app.begin_fire();
    assert!(due.contains(&Due::Sync(well)) && due.contains(&Due::Flush(well)));
    assert!(!due.contains(&Due::Sync(id)), "{due:?}");
}

#[test]
fn any_answer_ends_the_wait_a_refusal_included() {
    for answer in [None, Some(Reason::Status(503)), Some(Reason::Throttled)] {
        let (mut app, hand, [server]) = polling(["home"]);
        back_off(&mut app, &hand, &server);
        server.fail_as(answer);
        fires_until_asked(&mut app, &hand, &server);
        for _ in 0..3 {
            assert_eq!(
                fires_until_asked(&mut app, &hand, &server),
                1,
                "{answer:?} did not end the wait"
            );
        }
        // And the curve starts again from its beginning.
        server.fail_as(Some(Reason::Unreachable));
        assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
        assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
        assert!(fires_until_asked(&mut app, &hand, &server) <= 3);
    }
}

#[test]
fn a_person_asking_reaches_the_server_at_once_and_never_lengthens_the_wait() {
    let (mut app, hand, [server]) = polling(["home"]);
    server.fail_as(Some(Reason::Unreachable));
    let before = server.asked();
    for _ in 0..6 {
        app.sync("home", 1).expect_err("unreachable");
    }
    assert_eq!(server.asked() - before, 6, "a wait held back a person");
    assert_eq!(
        fires_until_asked(&mut app, &hand, &server),
        1,
        "asking put the wheel's own poll off"
    );

    back_off(&mut app, &hand, &server);
    server.fail_as(None);
    app.sync("home", 1).expect("answered");
    assert_eq!(
        fires_until_asked(&mut app, &hand, &server),
        1,
        "the answer a person got did not end the wait"
    );
}

#[test]
fn a_path_change_ends_the_wait_and_a_change_of_price_does_not() {
    let (mut app, hand, [server]) = polling(["home"]);
    back_off(&mut app, &hand, &server);
    let mut dearer = path(LinkClass::Wifi);
    dearer.metered = Metered::Unknown;
    app.observe_network(dearer);
    assert!(fires_until_asked(&mut app, &hand, &server) > 1);

    app.observe_network(path(LinkClass::Wired));
    assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
    assert_eq!(
        fires_until_asked(&mut app, &hand, &server),
        1,
        "the last path's failures were counted on this one"
    );
}

#[test]
fn behind_a_captive_portal_a_failing_account_is_reattempted_every_minute() {
    use sift_foundation::limits::L28_PORTAL_REATTEMPT;
    assert_eq!(L28_PORTAL_REATTEMPT, L30_SYNC_POLL, "one fire is one L-28");
    let (mut app, hand, [server]) = polling(["home"]);
    server.fail_as(Some(Reason::CertificateUntrusted));
    let mut portal = path(LinkClass::Wifi);
    portal.reachability = Reachability::CaptivePortal;
    app.observe_network(portal);
    assert_eq!(app.network_tier(), Tier::OfflinePortal);
    for _ in 0..20 {
        assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
    }

    // Signed in to it: what failed behind the portal is not held against the server.
    app.observe_network(path(LinkClass::Wifi));
    assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
    assert_eq!(fires_until_asked(&mut app, &hand, &server), 1);
}

#[test]
fn a_path_change_within_minimal_polls_a_failed_account_at_the_next_fire_and_no_other() {
    let metered = |link| {
        let mut conditions = path(link);
        conditions.metered = Metered::Yes;
        conditions
    };
    // After one failure, which holds nothing back, and after five, whose wait is still running.
    // No more: a wait past L-46 can end in the last minute of an interval, where the next fire
    // is the other account's ordinary poll.
    for failures in [1, 5] {
        let (mut app, hand, [failing, well]) = polling(["failing", "well"]);
        app.observe_network(metered(LinkClass::Wifi));
        assert_eq!(app.network_tier(), Tier::Minimal);
        failing.fail_as(Some(Reason::Unreachable));
        for _ in 0..failures {
            fires_until_asked(&mut app, &hand, &failing);
        }
        // Into an interval both have been polled in.
        while well.asked() < failing.asked() {
            fire(&mut app, &hand);
        }
        let before = well.asked();
        app.observe_network(metered(LinkClass::Cellular));
        assert_eq!(app.network_tier(), Tier::Minimal);
        assert_eq!(
            fires_until_asked(&mut app, &hand, &failing),
            1,
            "after {failures} failures the new path waited out the interval"
        );
        assert_eq!(well.asked(), before, "an answered account was polled again");
    }
}

#[test]
fn a_refused_handshake_and_an_untrusted_certificate_follow_the_same_curve() {
    for reason in [
        Reason::NoAnswer(Stage::Tls),
        Reason::CertificateUntrusted,
        Reason::NameUnresolved,
        Reason::TransportRefused,
        Reason::Retryable,
    ] {
        let (mut app, hand, [server]) = polling(["home"]);
        server.fail_as(Some(reason));
        let fires: Vec<u32> = (0..6)
            .map(|_| fires_until_asked(&mut app, &hand, &server))
            .collect();
        assert_eq!(fires[..2], [1, 1], "{reason:?}: {fires:?}");
        assert!((2..=3).contains(&fires[2]), "{reason:?}: {fires:?}");
        assert!(fires[5] >= 11, "{reason:?}: {fires:?}");
    }
}

#[test]
fn a_wait_slept_through_is_over_and_a_clock_set_back_does_not_extend_it() {
    for moved in [
        i64::try_from((L24_BACKOFF_CAP * 2).as_millis()).expect("fits"),
        -i64::try_from((L24_BACKOFF_CAP * 2).as_millis()).expect("fits"),
    ] {
        let (mut app, hand, [server]) = polling(["home"]);
        back_off(&mut app, &hand, &server);
        // The wall clock alone: the monotonic one stops in sleep, and no correction reaches it.
        {
            let mut clock = hand.0.lock().expect("clock");
            clock.1 = clock.1.saturating_add_signed(moved);
        }
        // The first fire finds the clock moved and re-arms; the poll is the one after it.
        assert!(
            fires_until_asked(&mut app, &hand, &server) <= 2,
            "moved by {moved}"
        );
    }
}

#[test]
fn in_minimal_the_wait_never_brings_a_poll_forward() {
    let (mut app, hand, [server]) = polling(["home"]);
    app.set_network_tier(Tier::Minimal);
    server.fail_as(Some(Reason::Unreachable));
    fires_until_asked(&mut app, &hand, &server);
    // The first failures wait less than L-46, so the tier's own interval decides.
    // The first poll was one instant into its quarter of an hour, and the rest begin one.
    for expected in [14, 15, 15] {
        assert_eq!(fires_until_asked(&mut app, &hand, &server), expected);
    }
    let start = server.asked();
    let mut span = Duration::ZERO;
    while span < L46_MINIMAL_POLL * 8 {
        fire(&mut app, &hand);
        span += L30_SYNC_POLL;
    }
    assert!((4..=8).contains(&(server.asked() - start)));
}

#[test]
fn a_sign_in_server_that_does_not_answer_puts_the_poll_off_too() {
    // A restored token account asks the token endpoint before it can sync at all.
    let it = Installation::new("backoff");
    it.sign_in();
    let mut app = it.launch(&it.configured(), 503, "busy");
    app.arm_periodic();
    let mut asked = Vec::new();
    for fires in 1..=12 {
        let before = it.refreshes.load(std::sync::atomic::Ordering::Relaxed);
        fire(&mut app, &it.hand);
        if it.refreshes.load(std::sync::atomic::Ordering::Relaxed) > before {
            asked.push(fires);
        }
    }
    assert_eq!(asked[..2], [1, 2], "{asked:?}");
    assert!(asked.len() <= 5, "polled at full cadence: {asked:?}");
}
