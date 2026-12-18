//! FR-13's read state, by D-52's dwell and by hand, on a replayed Gmail and a replayed JMAP
//! account — #309.
//!
//! The dwell is driven the way a shell drives it: a reader reports the render through
//! [`App::reader_attention`], the clock passes L-21, and the wheel's cheap half fires. The flush
//! is the account's own, against the recorded corpus, so a patch the adapter builds wrong is
//! answered by nothing and the flush does not settle.

use core::time::Duration;
use sift_app::App;
use sift_app::attention::Signal;
use sift_foundation::identity::LocalId;
use sift_foundation::limits::{L21_READ_DWELL, L31_WHEEL_SLACK};
use sift_mutations::intent::Intent;
use sift_observe::log::{CURRENT, DIRECTORY, line_is_permitted};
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
}

/// The two alpha providers' corpora. `None` is the first kind registered, as the harness's
/// `account add-replayed` takes it.
const CORPORA: [Option<&str>; 2] = [None, Some("jmap")];

/// The message both corpora answer a read-state write for: the delta's one arrival.
const ARRIVAL: &str = "Something new";

const NAME: &str = "mail";

/// An account over `corpus`, synced until the delta's arrival is held, writes allowed, on a
/// clock the test drives. Returns the arrival.
fn account(corpus: Option<&str>, prefix: &str) -> (App, Arc<Hand>, LocalId) {
    let hand = Arc::new(Hand::default());
    hand.advance(Duration::from_secs(1_000_000_000));
    let mut app = App::with_clock(Box::new(Shared(Arc::clone(&hand))));
    app.open_scratch(prefix).expect("scratch");
    match corpus {
        Some(corpus) => {
            let adapter = sift_app::authorize::replayed_from(corpus).expect("a corpus");
            app.add_account_of_kind(NAME, adapter, sift_app::REPLAYED_KIND)
                .expect("added");
        }
        None => {
            app.add_replayed_account(NAME).expect("added");
        }
    }
    // The walk, then the delta that brings the arrival: two syncs for either corpus, and a
    // third is quiet.
    for _ in 0..3 {
        app.sync(NAME, 10).expect("sync");
    }
    app.set_writes_enabled(NAME, true).expect("authorized");
    let message = sift_app::list_messages(app.account(NAME).expect("open"))
        .expect("list")
        .into_iter()
        .find(|(_, subject)| subject.contains(ARRIVAL))
        .unwrap_or_else(|| panic!("{corpus:?}: the arrival was never synced"))
        .0;
    assert!(
        unread(&app, message),
        "{corpus:?}: the arrival is not unread"
    );
    (app, hand, message)
}

fn unread(app: &App, message: LocalId) -> bool {
    app.message_row(message).expect("row").expect("held").unread
}

/// What is queued against `message`, by intent name.
fn queued(app: &mut App, message: LocalId) -> Vec<&'static str> {
    app.account(NAME)
        .expect("open")
        .queue
        .overlay()
        .for_message(message)
        .iter()
        .map(Intent::name)
        .collect()
}

/// A reader renders `message` in a focused window and stays past the dwell; the wheel's cheap
/// half fires.
fn dwell(app: &mut App, hand: &Hand, message: LocalId) {
    app.reader_attention(message, Signal::Rendered);
    hand.advance(L21_READ_DWELL + L31_WHEEL_SLACK);
    let _ = app.begin_fire();
}

/// The manual action's intent, as `message.mark-unread` builds it.
fn mark_unread(app: &mut App, hand: &Hand, message: LocalId) {
    let group = app.next_intent_id();
    let now = hand.0.lock().expect("clock").1;
    app.enqueue_intent(NAME, message, &Intent::MarkUnread, group, now)
        .expect("queued");
}

#[test]
fn a_dwell_marks_read_and_a_manual_mark_unread_undoes_it_on_both_providers() {
    for corpus in CORPORA {
        let (mut app, hand, message) = account(corpus, "sift-mark-read");

        dwell(&mut app, &hand, message);
        assert_eq!(queued(&mut app, message), ["mark-read"], "{corpus:?}");
        assert!(
            !unread(&app, message),
            "{corpus:?}: the overlay shows it unread"
        );
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(
            (flushed.report.issued, flushed.report.applied),
            (1, 1),
            "{corpus:?}: the mark-read did not settle: {flushed:?}"
        );
        // Applied, and still overlaying the row until a delta is walked after it (#329).
        assert_eq!(queued(&mut app, message), ["mark-read"], "{corpus:?}");
        assert!(!unread(&app, message), "{corpus:?}");

        mark_unread(&mut app, &hand, message);
        assert_eq!(
            queued(&mut app, message),
            ["mark-read", "mark-unread"],
            "{corpus:?}"
        );
        assert!(
            unread(&app, message),
            "{corpus:?}: the overlay shows it read"
        );
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(
            (flushed.report.issued, flushed.report.applied),
            (1, 1),
            "{corpus:?}: the mark-unread did not settle: {flushed:?}"
        );
        assert!(unread(&app, message), "{corpus:?}");
        assert_eq!(flushed.queued, 0, "{corpus:?}");
    }
}

#[test]
fn leaving_the_reader_or_its_window_before_the_dwell_marks_nothing_on_both_providers() {
    for corpus in CORPORA {
        let (mut app, hand, message) = account(corpus, "sift-mark-read-unfocused");
        app.reader_attention(message, Signal::Rendered);
        hand.advance(L21_READ_DWELL / 2);
        app.reader_attention(message, Signal::Unfocused);
        hand.advance(L21_READ_DWELL * 10 + L31_WHEEL_SLACK);
        let _ = app.begin_fire();
        assert!(queued(&mut app, message).is_empty(), "{corpus:?}");
        assert!(unread(&app, message), "{corpus:?}");
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(flushed.report.issued, 0, "{corpus:?}: {flushed:?}");
    }
}

#[test]
fn a_mark_unread_before_the_flush_coalesces_the_dwell_away_on_both_providers() {
    for corpus in CORPORA {
        let (mut app, hand, message) = account(corpus, "sift-mark-read-coalesce");
        dwell(&mut app, &hand, message);
        assert_eq!(queued(&mut app, message), ["mark-read"], "{corpus:?}");
        mark_unread(&mut app, &hand, message);
        assert!(
            queued(&mut app, message).is_empty(),
            "{corpus:?}: the pair did not coalesce: {:?}",
            queued(&mut app, message)
        );
        assert!(unread(&app, message), "{corpus:?}");
        // Nothing reaches the provider: a corpus asked for a write it does not answer would
        // leave the flush unsettled.
        let flushed = app.flush(NAME).expect("flushed");
        assert_eq!(flushed.report.issued, 0, "{corpus:?}: {flushed:?}");
    }
}

#[test]
fn a_dwell_the_journal_refuses_is_logged_by_account_and_refusal() {
    let (mut app, hand, message) = account(None, "sift-mark-read-refused");
    app.open_diagnostic_log(true).expect("the log opens");
    let id = app.account(NAME).expect("open").id;
    // A journal that refuses every new intent row.
    app.account(NAME)
        .expect("open")
        .store
        .journal
        .execute_batch(
            "CREATE TRIGGER refuse BEFORE INSERT ON intent
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");

    dwell(&mut app, &hand, message);

    let root = app.root.as_deref().expect("a root is open");
    let text = std::fs::read_to_string(root.join(DIRECTORY).join(CURRENT)).expect("the log");
    let expected = format!(
        " mutations dwell_refused account={:032x} intent=mark_read refused_by=journal",
        id.as_u128()
    );
    assert!(
        text.lines().any(|l| l.ends_with(&expected)),
        "no line for the refusal:\n{text}"
    );
    assert!(text.lines().all(|l| line_is_permitted(&format!("{l}\n"))));
    // FR-14 (#351): the journal is asked first, so a refused row queues nothing — no overlay
    // shows the message read, and no flush sends a mark the next launch would not remember.
    assert!(queued(&mut app, message).is_empty());
    assert!(unread(&app, message));
}
