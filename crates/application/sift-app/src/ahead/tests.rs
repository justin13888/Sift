//! What fetching ahead asks for, what it leaves alone, and what stops it (#492).

use super::*;
use crate::body::{Answer, Kind, Request};
use crate::prefetch::tests::{Fake, Pinned, cached, inbox};
use crate::tests::Hand;
use core::time::Duration;
use sift_net::tier::Tier;
use sift_provider::adapter::Reason;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// [`inbox`], with a provider behind it that answers `answers` parts and then throttles, and
/// the count of parts it was asked for.
fn reading(n: u64, answers: usize) -> (App, Vec<LocalId>, Arc<AtomicUsize>) {
    let (mut app, ids) = inbox(n);
    let fetched = Arc::new(AtomicUsize::new(0));
    let fake = Fake::new(Arc::clone(&fetched), answers);
    app.account("mail").expect("open").adapter = Some(Box::new(fake));
    (app, ids, fetched)
}

fn document(ticket: u64, message: LocalId) -> Request {
    Request {
        ticket,
        message,
        kind: Kind::Document {
            dark: false,
            increased_contrast: false,
        },
    }
}

fn kept(app: &mut App) -> Vec<LocalId> {
    cached(app)
        .into_iter()
        .map(|(message, _)| message)
        .collect()
}

#[test]
fn the_messages_either_side_are_fetched_and_nothing_of_an_open_is_done() {
    let (mut app, ids, fetched) = reading(4, usize::MAX);
    assert!(app.fetch_ahead(&ids[..3]));
    App::fetch_ahead_held(&mut app);

    // L-62 of them, nearest first.
    assert_eq!(fetched.load(Ordering::Relaxed), 2);
    assert_eq!(cached(&mut app), [(ids[0], 0), (ids[1], 0)], "opened");
    assert_eq!(app.resources.live_documents(), 0);
    assert_eq!(app.open_message, None);
    let account = app.account("mail").expect("open");
    assert!(!account.lent && account.adapter.is_some());
    assert!(account.queue.entries().is_empty(), "something was queued");
    let read: i64 = account
        .store
        .store
        .query_row(
            "SELECT count(*) FROM message WHERE (flags & ?1) != 0",
            [sift_store::flags::READ],
            |r| r.get(0),
        )
        .expect("count");
    assert_eq!(read, 0, "a message nobody opened is read");
    assert!(!app.ahead_waiting());

    // And what is here already is not asked for.
    app.fetch_ahead(&[ids[1], ids[0]]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 2);
}

/// Every delivery of a list restores its selection, which asks for the same neighbours again.
#[test]
fn the_same_set_asked_for_again_fetches_nothing_again() {
    let (mut app, ids, fetched) = reading(2, 0);
    app.fetch_ahead(&ids);
    App::fetch_ahead_held(&mut app);
    let now = app.clock.wall_millis();
    app.clock = Box::new(Pinned(now + 120_000));
    assert!(!app.fetch_ahead(&ids));
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 1);
}

#[test]
fn each_set_replaces_the_one_before_it() {
    let (mut app, ids, _) = reading(4, usize::MAX);
    app.fetch_ahead(&ids[..2]);
    app.fetch_ahead(&ids[3..]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(kept(&mut app), [ids[3]]);

    app.fetch_ahead(&ids[..2]);
    assert!(!app.fetch_ahead(&[]), "nothing chosen still fetches");
    App::fetch_ahead_held(&mut app);
    assert_eq!(kept(&mut app), [ids[3]]);
}

#[test]
fn nothing_is_fetched_ahead_of_a_message_a_person_opened() {
    let (mut app, ids, fetched) = reading(3, usize::MAX);
    assert!(app.request_body(document(1, ids[0])));
    assert!(!app.fetch_ahead(&ids[1..2]), "it went ahead of the open");
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 0);

    App::serve_bodies_held(&mut app, None);
    assert!(app.ahead_waiting(), "the open threw the set away");
    App::fetch_ahead_held(&mut app);
    assert!(kept(&mut app).contains(&ids[1]));
}

/// A hold that does something to the application just before its second held step — while the
/// first message is being fetched.
struct WhileFetching<'a, F> {
    app: &'a mut App,
    steps: usize,
    then: Option<F>,
}

impl<F: FnOnce(&mut App)> Locked for WhileFetching<'_, F> {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        self.steps += 1;
        if self.steps == 2
            && let Some(then) = self.then.take()
        {
            then(self.app);
        }
        Some(step(self.app))
    }
}

#[test]
fn an_open_of_the_message_being_fetched_is_drawn_from_that_fetch() {
    let (mut app, ids, fetched) = reading(3, usize::MAX);
    app.fetch_ahead(&ids[..2]);
    App::fetch_ahead_held(&mut WhileFetching {
        app: &mut app,
        steps: 0,
        then: Some(|app: &mut App| assert!(app.ask_drawing(document(1, ids[0])))),
    });
    let answered = app.take_answered();
    assert_eq!(answered.len(), 1);
    assert!(
        matches!(answered[0].result, Ok(Answer::Document(_))),
        "{:?}",
        answered[0].result
    );
    let asked = app
        .bodies
        .pending()
        .any(|r| r.message == ids[0] && r.kind != Kind::Verdict);
    assert!(!asked, "it still waits for a provider");
    // One fetch each, whichever of the two came first.
    assert!(fetched.load(Ordering::Relaxed) <= 2);
}

/// `app` on a clock the test moves, from the time it is now.
fn by_hand(app: &mut App) -> Hand {
    let clock = Hand::default();
    *clock.0.lock().expect("clock") = (app.clock.monotonic().0, app.clock.wall_millis());
    app.clock = Box::new(clock.clone());
    clock
}

#[test]
fn a_throttled_account_is_left_alone_until_the_delay_it_named_has_passed() {
    let (mut app, ids, fetched) = reading(4, 0);
    let clock = by_hand(&mut app);
    app.fetch_ahead(&ids[..2]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 1, "asked again at once");

    app.fetch_ahead(&ids[2..]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 1, "asked inside the delay");

    // Another message chosen since, or the set would be the one already asked for.
    clock.advance(Duration::from_secs(61));
    app.fetch_ahead(&ids[3..]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 2, "never asked again");
}

/// D-87 — the delay a server names to a reader's open is one its neighbours wait out too.
#[test]
fn an_open_that_is_throttled_leaves_its_neighbours_alone() {
    let (mut app, ids, fetched) = reading(4, 0);
    let clock = by_hand(&mut app);
    assert!(app.ask_drawing(document(1, ids[0])));
    app.fetch_ahead(&ids[1..3]);
    App::serve_bodies_held(&mut app, None);
    assert!(app.take_answered()[0].result.is_err());
    assert_eq!(fetched.load(Ordering::Relaxed), 1);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 1, "asked inside the delay");

    // A person's own ask is not held here (#454), and a shorter delay ends no longer one.
    let id = app.account("mail").expect("open").id;
    app.asked_to_wait(id, 1);
    clock.advance(Duration::from_secs(59));
    assert!(app.leaves_ahead(id));
    clock.advance(Duration::from_secs(2));
    app.fetch_ahead(&ids[3..]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 2, "never asked again");
}

/// [`reading`], with its walk failing as the test says.
fn walked(failure: Failure, reason: Reason) -> (App, Vec<LocalId>, Arc<AtomicUsize>, Walk) {
    let (mut app, ids) = inbox(3);
    let fetched = Arc::new(AtomicUsize::new(0));
    let fake = Fake::new(Arc::clone(&fetched), usize::MAX);
    let walk = Arc::clone(&fake.walk);
    *walk.lock().expect("walk") = Some((failure, reason));
    app.account("mail").expect("open").adapter = Some(Box::new(fake));
    (app, ids, fetched, walk)
}

type Walk = Arc<std::sync::Mutex<Option<(Failure, Reason)>>>;

#[test]
fn a_delay_named_to_a_sync_is_waited_out() {
    let throttled = Failure::Throttled {
        retry_after_millis: 60_000,
    };
    let (mut app, ids, fetched, _) = walked(throttled, Reason::Throttled);
    let clock = by_hand(&mut app);
    assert!(app.sync("mail", 1).is_err());
    app.fetch_ahead(&ids[..2]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 0, "asked inside the delay");

    clock.advance(Duration::from_secs(61));
    app.fetch_ahead(&ids[2..]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 1, "never asked again");
}

/// D-137 — nothing is fetched ahead from a server that is not answering, however long it is
/// since it was asked, until it has answered something.
#[test]
fn an_unreachable_server_is_asked_for_nothing_ahead_until_it_answers() {
    let (mut app, ids, fetched, walk) = walked(Failure::Transient, Reason::Unreachable);
    let clock = by_hand(&mut app);
    let id = app.account("mail").expect("open").id;
    assert!(app.sync("mail", 1).is_err());
    clock.advance(Duration::from_secs(60 * 60));
    app.fetch_ahead(&ids[..2]);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 0, "it was asked");
    assert!(app.leaves_ahead(id));

    *walk.lock().expect("walk") = None;
    app.sync("mail", 1).expect("it answers");
    assert!(!app.leaves_ahead(id), "left alone for good");
}

#[test]
fn a_metered_network_or_a_lent_account_fetches_nothing_ahead() {
    let (mut app, ids, fetched) = reading(2, usize::MAX);
    app.set_network_tier(Tier::Conservative);
    app.fetch_ahead(&ids);
    App::fetch_ahead_held(&mut app);
    app.set_network_tier(Tier::Unrestricted);
    app.account("mail").expect("open").lent = true;
    app.fetch_ahead(&ids);
    App::fetch_ahead_held(&mut app);
    assert_eq!(fetched.load(Ordering::Relaxed), 0);
    assert!(kept(&mut app).is_empty());
}
