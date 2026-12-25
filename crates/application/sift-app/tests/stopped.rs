//! #406: an intent that expired is tried again or let go by a person, and settles by itself once
//! its message is gone.

use core::time::Duration;
use sift_app::App;
use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::LocalId;
use sift_foundation::limits::L17_INTENT_EXPIRY;
use sift_mutations::intent::{Intent, State};
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::{Arc, Mutex};

const NAME: &str = "mail";

/// A clock the test advances itself.
#[derive(Debug, Clone, Default)]
struct Hand(Arc<Mutex<Duration>>);

impl Clock for Hand {
    fn monotonic(&self) -> Monotonic {
        Monotonic(u64::try_from(self.0.lock().expect("clock").as_nanos()).expect("fits"))
    }

    fn wall_millis(&self) -> u64 {
        u64::try_from(self.0.lock().expect("clock").as_millis()).expect("fits")
    }
}

impl Hand {
    fn advance(&self, by: Duration) {
        *self.0.lock().expect("clock") += by;
    }
}

/// An account in *attention* with one expired flag in its queue, and the flag's message.
fn expired() -> (App, Hand, LocalId, u128) {
    let hand = Hand::default();
    hand.advance(Duration::from_secs(1_000_000_000));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.open_scratch("sift-stopped").expect("scratch");
    app.add_replayed_account(NAME).expect("added");
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    let message = sift_app::list_messages(app.account(NAME).expect("open")).expect("list")[0].0;
    app.enqueue_intent(NAME, message, &Intent::Flag, 1, hand.wall_millis())
        .expect("queued");
    // Held while it waited, and authorized without the flush that would have sent it, so the
    // first flush is the one that finds L-17 has run out.
    app.set_writes_enabled(NAME, true).expect("authorized");
    hand.advance(L17_INTENT_EXPIRY);
    app.flush(NAME).expect("flushed");
    let [stopped] = app.account(NAME).expect("open").queue.entries() else {
        panic!("one intent");
    };
    assert_eq!(stopped.state, State::Expired);
    let id = stopped.id;
    assert_eq!(condition(&mut app), AccountCondition::Attention);
    (app, hand, message, id)
}

fn condition(app: &mut App) -> AccountCondition {
    app.condition_of(NAME).expect("open")
}

/// The journal's rows: state, attempts, deadline and sequence.
fn journalled(app: &mut App) -> Vec<(String, u32, u64, u64)> {
    let account = app.account(NAME).expect("open");
    let mut statement = account
        .store
        .journal
        .prepare("SELECT state, attempt_count, expires_millis, per_message_seq FROM intent")
        .expect("prepare");
    let rows = statement
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get::<_, i64>(2)?.cast_unsigned(),
                r.get::<_, i64>(3)?.cast_unsigned(),
            ))
        })
        .expect("query");
    rows.collect::<Result<_, _>>().expect("rows")
}

/// Have the journal refuse every `statement` ("UPDATE", "DELETE") against an intent from now on.
fn refuse(app: &mut App, statement: &str) {
    app.account(NAME)
        .expect("open")
        .store
        .journal
        .execute_batch(&format!(
            "CREATE TEMP TRIGGER refuse BEFORE {statement} ON intent
             BEGIN SELECT RAISE(ABORT, 'refused'); END;"
        ))
        .expect("trigger");
}

fn on_the_store(app: &mut App, statement: &str) {
    app.account(NAME)
        .expect("open")
        .store
        .store
        .execute_batch(statement)
        .expect("the store took it");
}

#[test]
fn an_expired_intent_tried_again_has_the_whole_of_l17_and_is_sent() {
    let (mut app, hand, message, id) = expired();
    app.retry_intent(NAME, id, false).expect("retried");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    let deadline = hand.wall_millis() + u64::try_from(L17_INTENT_EXPIRY.as_millis()).expect("fits");
    assert_eq!(
        journalled(&mut app),
        [("Pending".to_owned(), 1, deadline, 1)],
        "a restart would restore something else"
    );
    assert!(
        app.account(NAME)
            .expect("open")
            .queue
            .overlay()
            .covers(message),
        "the change is not shown"
    );
    app.retry_intent(NAME, id, false)
        .expect_err("it is no longer stopped");
    app.dismiss_intent(NAME, id)
        .expect_err("it is no longer stopped");

    let flushed = app.flush(NAME).expect("flushed");
    assert_eq!(flushed.report.applied, 1, "{flushed:?}");
    assert!(journalled(&mut app).is_empty());
}

#[test]
fn an_expired_intent_let_go_is_never_sent_and_ends_the_attention() {
    let (mut app, _, _, id) = expired();
    app.dismiss_intent(NAME, id).expect("let go");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    assert!(
        journalled(&mut app).is_empty(),
        "a restart would restore it"
    );
    let flushed = app.flush(NAME).expect("flushed");
    assert_eq!((flushed.report.issued, flushed.queued), (0, 0));
}

#[test]
fn what_the_journal_refuses_leaves_the_intent_stopped() {
    let (mut app, _, _, id) = expired();
    let before = journalled(&mut app);
    refuse(&mut app, "UPDATE");
    app.retry_intent(NAME, id, false).expect_err("refused");
    on_the_journal_again(&mut app);
    refuse(&mut app, "DELETE");
    app.dismiss_intent(NAME, id).expect_err("refused");
    assert_eq!(journalled(&mut app), before);
    let account = app.account(NAME).expect("open");
    assert_eq!(account.queue.entries()[0].state, State::Expired);
}

fn on_the_journal_again(app: &mut App) {
    app.account(NAME)
        .expect("open")
        .store
        .journal
        .execute_batch("DROP TRIGGER refuse")
        .expect("dropped");
}

#[test]
fn an_expired_intent_settles_once_a_sync_finds_its_message_gone() {
    let (mut app, _, _, _) = expired();
    app.sync(NAME, 10).expect("sync");
    assert_eq!(condition(&mut app), AccountCondition::Attention);
    on_the_store(&mut app, "DELETE FROM message");
    app.sync(NAME, 10).expect("sync");
    assert!(app.account(NAME).expect("open").queue.is_empty());
    assert!(
        journalled(&mut app).is_empty(),
        "a restart would restore it"
    );
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
}

#[test]
fn a_store_that_cannot_be_read_does_not_say_the_message_is_gone() {
    let (mut app, _, _, _) = expired();
    on_the_store(
        &mut app,
        "PRAGMA legacy_alter_table = ON; ALTER TABLE message RENAME TO unreadable;",
    );
    let _ = app.sync(NAME, 10);
    let account = app.account(NAME).expect("open");
    assert_eq!(account.queue.entries()[0].state, State::Expired);
    assert_eq!(journalled(&mut app).len(), 1);
}
