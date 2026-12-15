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
    let descriptor = sift_registry::KINDS
        .iter()
        .find(|d| d.authentication == sift_registry::Authentication::Password)
        .expect("the register has a kind added with a password");
    let hand = Hand::default();
    hand.advance(core::time::Duration::from_secs(1_000_000));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.credentials = Credentials(std::sync::Arc::new(Keys::default()));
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
