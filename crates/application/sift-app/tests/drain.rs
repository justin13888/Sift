//! FR-17's bulk triage drained in one wheel fire (#317): a hundred and twenty archives on a
//! replayed Gmail and a replayed JMAP account go out as back-to-back batches of the declared
//! mutation size, and a throttle partway through stops the drain, leaves the throttled batch
//! and what was not issued `Pending`, and holds the next batch until the stated delay has run
//! out (D-87).

use core::time::Duration;
use sift_app::{App, Due, TickReport};
use sift_mutations::intent::{Intent, State};
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::{Arc, Mutex};

/// A clock the test advances itself: monotonic nanoseconds and wall milliseconds.
#[derive(Debug, Default)]
struct Hand(Mutex<(u64, u64)>);

#[derive(Debug)]
struct Shared(Arc<Hand>);

impl Clock for Shared {
    fn monotonic(&self) -> Monotonic {
        Monotonic(self.0.0.lock().expect("clock").0)
    }

    fn wall_millis(&self) -> u64 {
        self.0.0.lock().expect("clock").1
    }
}

impl Hand {
    fn advance(&self, by: Duration) {
        let mut state = self.0.lock().expect("clock");
        state.0 += u64::try_from(by.as_nanos()).expect("fits");
        state.1 += u64::try_from(by.as_millis()).expect("fits");
    }

    fn wall(&self) -> u64 {
        self.0.lock().expect("clock").1
    }
}

const NAME: &str = "mail";

/// An account over `corpus`, synced, writes allowed, with every message archived in one
/// gesture.
fn archived(corpus: &str) -> (App, Arc<Hand>) {
    let hand = Arc::new(Hand::default());
    hand.advance(Duration::from_secs(1_000_000_000));
    let mut app = App::with_clock(Box::new(Shared(Arc::clone(&hand))));
    app.open_scratch("sift-drain").expect("scratch");
    let adapter = sift_app::authorize::replayed_from(corpus).expect("a corpus");
    app.add_account_of_kind(NAME, adapter, sift_app::REPLAYED_KIND)
        .expect("added");
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    app.set_writes_enabled(NAME, true).expect("authorized");
    let messages: Vec<_> = sift_app::list_messages(app.account(NAME).expect("open"))
        .expect("list")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(messages.len(), 120, "{corpus}: the bulk inbox did not sync");
    let group = app.next_intent_id();
    for message in messages {
        app.enqueue_intent(NAME, message, &Intent::Archive, group, hand.wall())
            .expect("queued");
    }
    (app, hand)
}

fn fire(app: &mut App) -> TickReport {
    let id = app.account(NAME).expect("open").id;
    let mut report = TickReport::default();
    app.perform(&Due::Flush(id), &mut report);
    report
}

fn count(app: &mut App, state: State) -> usize {
    app.account(NAME)
        .expect("open")
        .queue
        .entries()
        .iter()
        .filter(|q| q.state == state)
        .count()
}

#[test]
fn one_fire_drains_a_bulk_archive_in_back_to_back_batches() {
    for corpus in ["gmail-bulk", "jmap-bulk"] {
        let (mut app, _) = archived(corpus);
        let report = fire(&mut app);
        assert_eq!(report.batches, [50, 50, 20], "{corpus}");
        assert_eq!(report.flushed, [NAME], "{corpus}");
        assert!(
            report.failures.is_empty(),
            "{corpus}: {:?}",
            report.failures
        );
        assert!(
            app.account(NAME).expect("open").queue.is_empty(),
            "{corpus}: something was left queued"
        );
    }
}

#[test]
fn a_throttle_partway_stops_the_drain_and_the_stated_delay_holds_the_next_batch() {
    for corpus in ["gmail-bulk-throttled", "jmap-bulk-throttled"] {
        let (mut app, hand) = archived(corpus);
        let report = fire(&mut app);
        // The first batch settled; the second was throttled and went no further. The
        // throttled fifty are pending again beside the twenty never issued: the server
        // answered and applied none of them, and nothing would ever send an `Issued` one.
        assert_eq!(report.batches, [50, 50], "{corpus}");
        assert!(
            report.failures.is_empty(),
            "{corpus}: {:?}",
            report.failures
        );
        assert_eq!(count(&mut app, State::Pending), 70, "{corpus}");
        assert_eq!(count(&mut app, State::Issued), 0, "{corpus}");

        // A fire inside the delay sends nothing.
        hand.advance(Duration::from_secs(60));
        assert!(fire(&mut app).batches.is_empty(), "{corpus}");
        let held = app.flush(NAME).expect("a held flush");
        assert_eq!(held.report.issued, 0, "{corpus}");
        assert!(held.report.retry_after_millis.is_some(), "{corpus}");
        assert_eq!(count(&mut app, State::Pending), 70, "{corpus}");

        // The first fire at or after it sends the rest, throttled fifty included, and the
        // queue ends empty: every one of the hundred and twenty reached the server.
        hand.advance(Duration::from_secs(3_600));
        assert_eq!(fire(&mut app).batches, [50, 20], "{corpus}");
        assert!(
            app.account(NAME).expect("open").queue.is_empty(),
            "{corpus}: something was left queued"
        );
    }
}
