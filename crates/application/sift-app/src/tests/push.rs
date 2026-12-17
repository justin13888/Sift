//! #176's change streams: which accounts hold one, and what a ring arms.

use super::*;
use sift_provider::adapter::Failure;
use sift_provider::capability::PushMechanism;

/// An adapter whose stream answers `ringing`, and counts its holds.
struct Doorbell {
    capabilities: Capabilities,
    ringing: Result<(), Failure>,
    held: std::sync::Arc<std::sync::atomic::AtomicUsize>,
}

#[derive(Debug)]
struct Said(Failure);

impl core::fmt::Display for Said {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{:?}", self.0)
    }
}

impl sift_provider::adapter::Adapter for Doorbell {
    type Error = Said;
    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<sift_provider::adapter::RemoteFolder>, Said> {
        Ok(Vec::new())
    }
    fn delta(
        &self,
        _: &sift_provider::adapter::RemoteFolderId,
        _: Option<&sift_provider::adapter::Cursor>,
    ) -> Result<sift_provider::adapter::Delta, Said> {
        Err(Said(Failure::Transient))
    }
    fn fetch_envelopes(
        &self,
        _: &[sift_provider::adapter::RemoteMessageId],
    ) -> Result<Vec<sift_provider::adapter::Envelope>, Said> {
        Ok(Vec::new())
    }
    fn structure(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
    ) -> Result<Vec<sift_provider::adapter::PartDescriptor>, Said> {
        Ok(Vec::new())
    }
    fn fetch_part(
        &self,
        _: &sift_provider::adapter::RemoteMessageId,
        _: &str,
    ) -> Result<Vec<u8>, Said> {
        Ok(Vec::new())
    }
    fn apply(
        &self,
        _: &[sift_provider::adapter::WireMutation],
    ) -> Result<Vec<sift_provider::adapter::MutationOutcome>, Said> {
        Ok(Vec::new())
    }
    fn watch(&self, _: &[sift_provider::adapter::RemoteFolderId]) -> Result<(), Said> {
        self.held.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // As the HTTPS transport does (#327): a hold on a line already hung up sends nothing.
        if sift_provider::transport::Hangup::current().is_some_and(|line| line.is_hung()) {
            return Err(Said(Failure::Transient));
        }
        self.ringing.map_err(Said)
    }
    fn search(
        &self,
        _: &[sift_provider::adapter::SearchTerm],
        _: usize,
    ) -> Result<Vec<sift_provider::adapter::RemoteMessageId>, Said> {
        Ok(Vec::new())
    }
    fn classify(&self, e: &Said) -> Failure {
        e.0
    }
    fn reason(&self, _: &Said) -> sift_provider::adapter::Reason {
        sift_provider::adapter::Reason::Retryable
    }
}

/// The application, a clock it runs on, and how many streams were held.
struct Pushed {
    app: App,
    hand: Hand,
    held: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    id: AccountId,
}

fn online(link: sift_net::condition::LinkClass) -> sift_net::condition::Conditions {
    use sift_net::condition::{Conditions, Metered, Reachability};
    Conditions {
        reachability: Reachability::Online,
        link,
        metered: Metered::No,
        constrained: false,
        network_identity: None,
    }
}

/// One password account declaring `push`, with a stored password, on Wi-Fi; its stream's
/// adapter answers `ringing`.
fn pushed(push: PushMechanism, ringing: Result<(), Failure>) -> Pushed {
    pushed_in(None, push, ringing)
}

/// [`pushed`], with a container under `root` where one is named — what a setting needs.
fn pushed_in(
    root: Option<&std::path::Path>,
    push: PushMechanism,
    ringing: Result<(), Failure>,
) -> Pushed {
    let descriptor = sift_registry::KINDS
        .iter()
        .find(|d| d.authentication == sift_registry::Authentication::Password)
        .expect("the register has a kind added with a password");
    let hand = Hand::default();
    hand.advance(core::time::Duration::from_secs(1_000_000));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.credentials = Credentials(std::sync::Arc::new(Keys::default()));
    if let Some(root) = root {
        app.open_container(root).expect("container");
    }
    let held = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut capabilities = descriptor.replayed().capabilities().clone();
    capabilities.push = push;
    let counted = held.clone();
    let declared = capabilities.clone();
    app.connect_servers_with(std::sync::Arc::new(move |_, _, _, _| {
        Ok(Box::new(Doorbell {
            capabilities: declared.clone(),
            ringing,
            held: counted.clone(),
        }) as Live)
    }));
    let adapter = Doorbell {
        capabilities,
        ringing,
        held: held.clone(),
    };
    let id = app
        .add_account_of_kind("home", Box::new(adapter), descriptor.kind.as_str())
        .expect("added");
    app.account("home").expect("account").server = Some(container::Server {
        address: "https://mail.example.test".into(),
        username: "someone".into(),
    });
    app.credentials
        .write(id, sift_credentials::store::Item::Password, "a-password")
        .expect("stored");
    app.observe_network(online(sift_net::condition::LinkClass::Wifi));
    Pushed {
        app,
        hand,
        held,
        id,
    }
}

/// One more account named `name`, of a kind signing in by `authentication`, declaring an
/// event stream, with a server and a stored password — so only the guard a test names can
/// keep its stream from opening.
fn another(p: &mut Pushed, name: &str, authentication: sift_registry::Authentication) -> AccountId {
    let descriptor = sift_registry::KINDS
        .iter()
        .find(|d| d.authentication == authentication)
        .expect("the register has a kind of each sign-in");
    let mut capabilities = descriptor.replayed().capabilities().clone();
    capabilities.push = PushMechanism::EventStream;
    let adapter = Doorbell {
        capabilities,
        ringing: Ok(()),
        held: p.held.clone(),
    };
    let id = p
        .app
        .add_account_of_kind(name, Box::new(adapter), descriptor.kind.as_str())
        .expect("added");
    p.app.account(name).expect("account").server = Some(container::Server {
        address: "https://mail.example.test".into(),
        username: "someone".into(),
    });
    p.app
        .credentials
        .write(id, sift_credentials::store::Item::Password, "a-password")
        .expect("stored");
    id
}

/// Open what there is to open, hold each, and hand each back: what a fire's tail does.
fn hold_all(app: &mut App) -> Vec<bool> {
    let openings = app.streams_to_open();
    openings
        .into_iter()
        .map(|opening| {
            let rang = opening.hold();
            app.stream_ended(rang)
        })
        .collect()
}

#[test]
fn a_ring_arms_the_accounts_ordinary_sync_on_the_wheel_now() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let openings = p.app.streams_to_open();
    assert_eq!(openings.len(), 1);
    assert_eq!(openings[0].account(), p.id);
    // Held: a second fire before it reports back opens nothing more.
    assert!(p.app.streams_to_open().is_empty());

    let rang = openings.into_iter().next().unwrap().hold();
    assert!(rang.rang());
    assert_eq!(p.held.load(std::sync::atomic::Ordering::Relaxed), 1);
    assert!(p.app.stream_ended(rang), "a ring brings the timer forward");
    // The wheel holds the account's sync, due within one coalescing window — not a minute
    // from now.
    let slack = sift_foundation::limits::L31_WHEEL_SLACK;
    assert!(p.app.next_wake().is_some_and(|wake| wake <= slack));
    p.hand.advance(slack);
    assert_eq!(p.app.begin_fire(), vec![Due::Sync(p.id)]);
}

#[test]
fn a_stream_is_opened_at_most_once_per_poll_interval() {
    // A server that rings at once on every hold rings at most once a minute (NFR-38).
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    assert_eq!(hold_all(&mut p.app), [true]);
    assert!(hold_all(&mut p.app).is_empty());
    p.hand.advance(sift_foundation::limits::L30_SYNC_POLL / 2);
    assert!(hold_all(&mut p.app).is_empty());
    p.hand.advance(sift_foundation::limits::L30_SYNC_POLL / 2);
    assert_eq!(hold_all(&mut p.app), [true]);
}

#[test]
fn a_stream_that_fails_at_once_backs_off_doubling_to_the_cap() {
    let mut p = pushed(PushMechanism::EventStream, Err(Failure::Unknown));
    let poll = sift_foundation::limits::L30_SYNC_POLL;
    // Each early failure doubles the wait: one poll, then two, then four.
    assert_eq!(hold_all(&mut p.app), [false]);
    for wait in [2, 4, 8] {
        p.hand.advance(poll * (wait - 1));
        assert!(
            hold_all(&mut p.app).is_empty(),
            "opened before {wait} polls"
        );
        p.hand.advance(poll);
        assert_eq!(hold_all(&mut p.app), [false]);
    }
    // Never longer than L-24's cap.
    p.hand.advance(sift_foundation::limits::L24_BACKOFF_CAP);
    assert_eq!(hold_all(&mut p.app), [false]);
}

#[test]
fn a_stream_held_through_its_wait_and_ended_quietly_is_not_a_failure() {
    let mut p = pushed(PushMechanism::EventStream, Err(Failure::Unknown));
    let openings = p.app.streams_to_open();
    let rang = openings.into_iter().next().unwrap().hold();
    // The hold ran a while before it ended: the next one is a poll away, not two.
    p.hand.advance(sift_foundation::limits::L30_SYNC_POLL);
    assert!(!p.app.stream_ended(rang));
    assert_eq!(hold_all(&mut p.app), [false]);
}

#[test]
fn a_server_that_settles_it_offers_no_stream_is_not_asked_again() {
    let mut p = pushed(PushMechanism::EventStream, Err(Failure::Permanent));
    assert_eq!(hold_all(&mut p.app), [false]);
    p.hand.advance(sift_foundation::limits::L24_BACKOFF_CAP * 2);
    assert!(hold_all(&mut p.app).is_empty());
}

#[test]
fn nothing_is_opened_without_a_path_on_cellular_or_for_a_poll_only_account() {
    let mut p = pushed(PushMechanism::PollOnly, Ok(()));
    assert!(p.app.streams_to_open().is_empty());

    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    p.app
        .observe_network(online(sift_net::condition::LinkClass::Cellular));
    assert!(
        p.app.streams_to_open().is_empty(),
        "on cellular, polling beats push"
    );
    let mut offline = online(sift_net::condition::LinkClass::Wifi);
    offline.reachability = sift_net::condition::Reachability::Offline;
    p.app.observe_network(offline);
    assert!(
        p.app.streams_to_open().is_empty(),
        "NFR-38: no attempt with no path"
    );
    assert_eq!(p.held.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn a_ring_for_an_account_removed_meanwhile_arms_nothing() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let opening = p.app.streams_to_open().into_iter().next().unwrap();
    p.app.forget_account("home").expect("removed");
    assert!(!p.app.stream_ended(opening.hold()));
    assert_eq!(p.app.next_wake(), None);
}

#[test]
fn a_ring_landing_beside_the_poll_is_one_sync() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    p.app.arm_periodic();
    // Rung just before the poll comes due: both land in the poll's fire.
    let poll = p.app.next_wake().expect("the poll is armed");
    p.hand
        .advance(poll.saturating_sub(sift_foundation::limits::L31_WHEEL_SLACK));
    assert_eq!(hold_all(&mut p.app), [true]);
    p.hand.advance(sift_foundation::limits::L31_WHEEL_SLACK * 2);
    let due = p.app.begin_fire();
    assert_eq!(
        due.iter().filter(|d| **d == Due::Sync(p.id)).count(),
        1,
        "{due:?}"
    );
}

#[test]
fn no_more_streams_open_than_l23_leaves_after_every_accounts_own_conversation() {
    // Each account's own conversation and one for on-demand work come first: with N accounts
    // the streams may use L-23 − (N + 1) connections and no more.
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let l23 = usize::try_from(sift_foundation::limits::L23_CONNECTIONS).expect("small");
    // Half the budget's worth of accounts, so some streams fit and some do not.
    let accounts = l23 / 2;
    for n in 1..accounts {
        another(
            &mut p,
            &format!("more-{n}"),
            sift_registry::Authentication::Password,
        );
    }
    let budget = l23 - (accounts + 1);
    assert!(budget < accounts, "the test must reach the cut-off");
    let openings = p.app.streams_to_open();
    assert_eq!(openings.len(), budget);
    // The cut-off holds across fires while those are out.
    p.hand.advance(sift_foundation::limits::L24_BACKOFF_CAP);
    assert!(p.app.streams_to_open().is_empty());
    // One reporting back frees one place, and only one.
    let first = openings.into_iter().next().expect("one");
    assert!(p.app.stream_ended(first.hold()));
    assert_eq!(p.app.streams_to_open().len(), 1);
}

#[test]
fn a_hold_that_never_happened_frees_its_accounts_place() {
    // What the boundary hands back for a thread it could not start, or a hold that panicked:
    // the account is no longer marked as holding a stream, and is opened again after the
    // backoff rather than never.
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    let account = opening.account();
    drop(opening);
    assert!(!p.app.stream_ended(Rang::not_held(account)));
    assert_eq!(p.app.next_wake(), None, "a hold that never happened rang");
    p.hand.advance(sift_foundation::limits::L30_SYNC_POLL * 2);
    assert_eq!(p.app.streams_to_open().len(), 1);
    assert_eq!(p.held.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn a_paused_account_opens_no_stream_and_a_ring_after_a_pause_arms_nothing() {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-push-paused-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&scratch.0);
    let mut p = pushed_in(Some(&scratch.0), PushMechanism::EventStream, Ok(()));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    p.app
        .set_account_setting("home", "sync.paused", "true")
        .expect("paused");
    // Paused while out: the stream is hung up (#327), and its end arms no sync.
    let rang = opening.hold();
    assert!(!rang.rang(), "a stream held through a pause");
    assert!(!p.app.stream_ended(rang));
    assert_eq!(p.app.next_wake(), None);
    // And nothing is opened while it stays paused.
    p.hand.advance(sift_foundation::limits::L24_BACKOFF_CAP);
    assert!(p.app.streams_to_open().is_empty());
    assert_eq!(p.held.load(std::sync::atomic::Ordering::Relaxed), 1);
}

#[test]
fn an_account_whose_password_stands_refused_opens_no_stream() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    p.app.account("home").expect("account").needs_authentication = true;
    assert!(p.app.streams_to_open().is_empty());
    assert_eq!(p.held.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn an_account_signed_in_by_a_token_opens_no_stream() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    p.app.forget_account("home").expect("removed");
    another(&mut p, "token", sift_registry::Authentication::OAuth);
    assert!(p.app.streams_to_open().is_empty());
    assert_eq!(p.held.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[test]
fn a_stated_retry_delay_is_a_floor_under_the_backoff() {
    // D-87: the provider's delay is never undercut by the backoff's shorter wait.
    let poll = sift_foundation::limits::L30_SYNC_POLL;
    let stated = poll * 5;
    let millis = u64::try_from(stated.as_millis()).expect("small");
    let mut p = pushed(
        PushMechanism::EventStream,
        Err(Failure::Throttled {
            retry_after_millis: millis,
        }),
    );
    assert_eq!(hold_all(&mut p.app), [false]);
    // The backoff alone would reopen after two polls; the stated delay holds it to five.
    p.hand.advance(stated - poll / 2);
    assert!(
        hold_all(&mut p.app).is_empty(),
        "opened inside the stated delay"
    );
    p.hand.advance(poll / 2);
    assert_eq!(hold_all(&mut p.app), [false]);
}

#[test]
fn a_stated_delay_too_large_to_count_does_not_wrap_into_an_early_reopening() {
    // The delay is the server's number: one past what nanoseconds hold must not come round
    // as a short wait.
    let mut p = pushed(
        PushMechanism::EventStream,
        Err(Failure::Throttled {
            retry_after_millis: u64::MAX,
        }),
    );
    assert_eq!(hold_all(&mut p.app), [false]);
    p.hand.advance(sift_foundation::limits::L24_BACKOFF_CAP * 4);
    assert!(hold_all(&mut p.app).is_empty());
}

#[test]
fn a_backoff_longer_than_the_stated_delay_still_governs() {
    let poll = sift_foundation::limits::L30_SYNC_POLL;
    let mut p = pushed(
        PushMechanism::EventStream,
        Err(Failure::Throttled {
            retry_after_millis: 1,
        }),
    );
    assert_eq!(hold_all(&mut p.app), [false]);
    // A one-millisecond delay does not shorten the doubled wait.
    p.hand.advance(poll);
    assert!(hold_all(&mut p.app).is_empty());
    p.hand.advance(poll);
    assert_eq!(hold_all(&mut p.app), [false]);
}

#[test]
fn a_path_change_hangs_up_a_held_stream_and_the_next_fire_opens_it_again() {
    // NFR-33, #327: the socket was dialled over the path before, so it is torn down rather
    // than waited out for L-40, and reopened without waiting out L-30.
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    p.app
        .observe_network(online(sift_net::condition::LinkClass::Wired));
    let rang = opening.hold();
    assert!(!rang.rang(), "a stream held across a path change");
    // Still held until its thread reports: L-23 counts the thread for as long as it runs.
    assert!(p.app.streams_to_open().is_empty());
    assert!(!p.app.stream_ended(rang));
    assert_eq!(p.app.next_wake(), None, "a hang-up rang");
    assert_eq!(
        hold_all(&mut p.app),
        [true],
        "not reopened at the next fire"
    );
}

#[test]
fn the_same_path_reported_again_hangs_nothing_up() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    p.app
        .observe_network(online(sift_net::condition::LinkClass::Wifi));
    let rang = opening.hold();
    assert!(
        rang.rang(),
        "a re-report of the same path tore the stream down"
    );
    assert!(p.app.stream_ended(rang));
}

#[test]
fn a_tier_that_no_longer_prefers_push_hangs_up_every_held_stream() {
    let mut p = pushed(PushMechanism::EventStream, Ok(()));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    p.app.set_network_tier(sift_net::tier::Tier::Paused);
    let rang = opening.hold();
    assert!(!rang.rang(), "a stream held through a paused tier");
    assert!(!p.app.stream_ended(rang));
    assert!(p.app.streams_to_open().is_empty(), "opened while paused");
    p.app.set_network_tier(sift_net::tier::Tier::Unrestricted);
    assert_eq!(hold_all(&mut p.app), [true]);
}

#[test]
fn pausing_one_account_hangs_up_its_stream_and_no_other() {
    let scratch =
        Scratch(std::env::temp_dir().join(format!("sift-app-push-hangup-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&scratch.0);
    let mut p = pushed_in(Some(&scratch.0), PushMechanism::EventStream, Ok(()));
    let other = another(&mut p, "work", sift_registry::Authentication::Password);
    let openings = p.app.streams_to_open();
    assert_eq!(openings.len(), 2);
    p.app
        .set_account_setting("home", "sync.paused", "true")
        .expect("paused");
    for opening in openings {
        let account = opening.account();
        let rang = opening.hold();
        assert_eq!(rang.rang(), account == other, "{account:?}");
        assert_eq!(p.app.stream_ended(rang), account == other);
    }
    // Resumed, the paused account's stream opens at the next fire, not a poll later.
    p.app
        .set_account_setting("home", "sync.paused", "false")
        .expect("resumed");
    let openings = p.app.streams_to_open();
    assert_eq!(
        openings.iter().map(Opening::account).collect::<Vec<_>>(),
        [p.id]
    );
}

#[test]
fn a_hang_up_is_not_counted_as_a_failure() {
    // A hang-up says nothing about the server: the first early failure after it waits two
    // polls, as the first in a row does, not four.
    let poll = sift_foundation::limits::L30_SYNC_POLL;
    let mut p = pushed(PushMechanism::EventStream, Err(Failure::Unknown));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    p.app
        .observe_network(online(sift_net::condition::LinkClass::Wired));
    assert!(!p.app.stream_ended(opening.hold()));
    assert_eq!(hold_all(&mut p.app), [false], "not reopened at once");
    p.hand.advance(poll * 2);
    assert_eq!(hold_all(&mut p.app), [false], "the hang-up was counted");
}

#[test]
fn a_hang_up_after_a_throttled_hold_still_honours_the_stated_delay() {
    // D-87: the server answered before the hang-up reached the line, so its delay stands
    // even though the opening is forgotten.
    let poll = sift_foundation::limits::L30_SYNC_POLL;
    let stated = poll * 5;
    let millis = u64::try_from(stated.as_millis()).expect("small");
    let mut p = pushed(
        PushMechanism::EventStream,
        Err(Failure::Throttled {
            retry_after_millis: millis,
        }),
    );
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    let rang = opening.hold();
    p.app
        .observe_network(online(sift_net::condition::LinkClass::Wired));
    assert!(!p.app.stream_ended(rang));
    assert!(
        hold_all(&mut p.app).is_empty(),
        "reopened at once inside the stated delay"
    );
    p.hand.advance(stated - poll / 2);
    assert!(
        hold_all(&mut p.app).is_empty(),
        "opened inside the stated delay"
    );
    p.hand.advance(poll / 2);
    assert_eq!(hold_all(&mut p.app), [false]);
}

#[test]
fn a_hang_up_after_a_settling_hold_still_settles_it() {
    let mut p = pushed(PushMechanism::EventStream, Err(Failure::Permanent));
    let opening = p.app.streams_to_open().into_iter().next().expect("opened");
    let rang = opening.hold();
    p.app
        .observe_network(online(sift_net::condition::LinkClass::Wired));
    assert!(!p.app.stream_ended(rang));
    p.hand.advance(sift_foundation::limits::L24_BACKOFF_CAP * 2);
    assert!(hold_all(&mut p.app).is_empty(), "asked again once settled");
}
