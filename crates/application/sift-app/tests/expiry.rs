//! #374: L-17 is swept by the wheel's flush, for an account whose writes are not held; the
//! clock starts again when a hold is lifted; and an intent whose message a sync has deleted is
//! settled rather than left to hold a place in every batch.

use core::time::Duration;
use sift_app::{App, Due, TickReport};
use sift_foundation::condition::AccountCondition;
use sift_foundation::identity::LocalId;
use sift_foundation::limits::L17_INTENT_EXPIRY;
use sift_mutations::intent::{Intent, State};
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::{Arc, Mutex};

const NAME: &str = "mail";
const HOUR: Duration = Duration::from_secs(3_600);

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

/// A synced account over `corpus` whose writes are not yet allowed, and its messages.
fn watched(corpus: &str) -> (App, Hand, Vec<LocalId>) {
    let hand = Hand::default();
    hand.advance(Duration::from_secs(1_000_000_000));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.open_scratch("sift-expiry").expect("scratch");
    let adapter = sift_app::authorize::replayed_from(corpus).expect("a corpus");
    app.add_account_of_kind(NAME, adapter, sift_app::REPLAYED_KIND)
        .expect("added");
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    let messages = sift_app::list_messages(app.account(NAME).expect("open"))
        .expect("list")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    (app, hand, messages)
}

fn enqueue(app: &mut App, hand: &Hand, message: LocalId, intent: &Intent) {
    let group = app.next_intent_id();
    app.enqueue_intent(NAME, message, intent, group, hand.wall_millis())
        .expect("queued");
}

fn fire(app: &mut App) -> TickReport {
    let id = app.account(NAME).expect("open").id;
    let mut report = TickReport::default();
    app.perform(&Due::Flush(id), &mut report);
    report
}

fn states(app: &mut App) -> Vec<State> {
    let account = app.account(NAME).expect("open");
    account.queue.entries().iter().map(|q| q.state).collect()
}

fn journalled(app: &mut App) -> Vec<String> {
    let account = app.account(NAME).expect("open");
    let mut statement = account
        .store
        .journal
        .prepare("SELECT state FROM intent")
        .expect("prepare");
    let rows = statement.query_map([], |r| r.get(0)).expect("query");
    rows.collect::<Result<_, _>>().expect("rows")
}

/// Take the message's provider identifier away, as a departure D-44 holds loses it: the intent
/// cannot be sent, and the message is still held.
fn unidentify(app: &mut App, message: LocalId) {
    let changed = app
        .account(NAME)
        .expect("open")
        .store
        .store
        .execute(
            "UPDATE message SET remote_id = NULL WHERE id = ?1",
            [message.to_bytes().to_vec()],
        )
        .expect("cleared");
    assert_eq!(changed, 1);
}

#[test]
fn a_wheel_fire_expires_what_has_not_succeeded_within_l17() {
    let (mut app, hand, messages) = watched("gmail-bulk");
    app.set_writes_enabled(NAME, true).expect("authorized");
    enqueue(&mut app, &hand, messages[0], &Intent::Archive);
    unidentify(&mut app, messages[0]);

    hand.advance(L17_INTENT_EXPIRY - HOUR);
    fire(&mut app);
    assert_eq!(states(&mut app), [State::Pending]);
    assert_eq!(
        app.condition_of(NAME).expect("open"),
        AccountCondition::Healthy
    );

    hand.advance(HOUR);
    let report = fire(&mut app);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    // Still queued, so FR-34's list shows it; still in the journal, so a restart does too.
    assert_eq!(states(&mut app), [State::Expired]);
    assert_eq!(journalled(&mut app), ["Expired"]);
    assert_eq!(
        app.condition_of(NAME).expect("open"),
        AccountCondition::Attention
    );
    let overlay = app.account(NAME).expect("open").queue.overlay();
    assert!(!overlay.covers(messages[0]), "it still hides the message");
}

#[test]
fn an_intent_past_l17_expires_though_the_provider_is_holding_the_next_batch() {
    // The throttle ends the flush before a batch is chosen, and the sweep comes before it.
    let (mut app, hand, messages) = watched("gmail-bulk-throttled");
    app.set_writes_enabled(NAME, true).expect("authorized");
    for message in &messages {
        enqueue(&mut app, &hand, *message, &Intent::Archive);
    }
    hand.advance(L17_INTENT_EXPIRY - Duration::from_secs(1));
    assert_eq!(fire(&mut app).batches, [50, 50]);
    let left = states(&mut app).len();
    assert_eq!(left, 70, "the first batch settled and the second was held");
    hand.advance(Duration::from_secs(1));
    assert!(fire(&mut app).batches.is_empty());
    assert_eq!(states(&mut app), vec![State::Expired; left]);
}

#[test]
fn a_watched_accounts_queue_never_expires_and_its_clock_starts_at_authorization() {
    let (mut app, hand, messages) = watched("gmail-bulk");
    enqueue(&mut app, &hand, messages[0], &Intent::Archive);
    unidentify(&mut app, messages[0]);
    hand.advance(L17_INTENT_EXPIRY * 3);
    fire(&mut app);
    assert_eq!(states(&mut app), [State::Pending]);

    app.set_writes_enabled(NAME, true).expect("authorized");
    fire(&mut app);
    assert_eq!(
        states(&mut app),
        [State::Pending],
        "expired on the old clock"
    );
    let expires: i64 = app
        .account(NAME)
        .expect("open")
        .store
        .journal
        .query_row("SELECT expires_millis FROM intent", [], |r| r.get(0))
        .expect("the row");
    let full = u64::try_from(L17_INTENT_EXPIRY.as_millis()).expect("fits");
    assert_eq!(
        u64::try_from(expires).expect("positive"),
        hand.wall_millis() + full,
        "a restart would expire it on the old clock"
    );

    // Authorizing what is already authorized is not a second start.
    hand.advance(L17_INTENT_EXPIRY - HOUR);
    app.set_writes_enabled(NAME, true).expect("authorized");
    hand.advance(HOUR);
    fire(&mut app);
    assert_eq!(states(&mut app), [State::Expired]);
}

#[test]
fn a_hold_the_journal_cannot_restart_the_clock_for_is_not_lifted() {
    let (mut app, hand, messages) = watched("gmail-bulk");
    enqueue(&mut app, &hand, messages[0], &Intent::Archive);
    let journal = &app.account(NAME).expect("open").store.journal;
    journal
        .execute_batch(
            "CREATE TEMP TRIGGER refuse BEFORE UPDATE ON intent
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");
    app.set_writes_enabled(NAME, true)
        .expect_err("the journal refused");
    assert!(!app.may_issue(NAME));
}

#[test]
fn intents_whose_messages_are_gone_are_settled_and_the_rest_go_out_in_the_same_fire() {
    let (mut app, hand, messages) = watched("gmail-bulk");
    app.set_writes_enabled(NAME, true).expect("authorized");
    for message in &messages {
        enqueue(&mut app, &hand, *message, &Intent::Archive);
    }
    // More than one batch's worth, and first in the order the queue is read in: before #374
    // these filled every batch and nothing behind them was ever sent.
    let mut ordered = messages.clone();
    ordered.sort_unstable();
    let account = app.account(NAME).expect("open");
    for message in &ordered[..60] {
        account
            .store
            .store
            .execute(
                "DELETE FROM message WHERE id = ?1",
                [message.to_bytes().to_vec()],
            )
            .expect("deleted");
    }
    let report = fire(&mut app);
    assert_eq!(report.batches.iter().sum::<usize>(), 60, "{report:?}");
    assert!(report.notices.is_empty(), "{:?}", report.notices);
    assert!(report.failures.is_empty(), "{:?}", report.failures);
    assert!(states(&mut app).is_empty());
    assert!(
        journalled(&mut app).is_empty(),
        "a restart would restore them"
    );
}
