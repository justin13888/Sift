//! D-129 (#130) — a server-search hit held in no folder, re-checked over D-65's recorded
//! Gmail corpus.

use super::*;
use sift_foundation::limits::L41_LOCATIONLESS_RECHECK;
use sift_scheduler::clock::{Clock, Monotonic};
use std::sync::{Arc, Mutex};

/// A clock the test moves.
#[derive(Clone, Default)]
struct Hand(Arc<Mutex<u64>>);

impl Clock for Hand {
    fn monotonic(&self) -> Monotonic {
        Monotonic(*self.0.lock().expect("clock"))
    }
    fn wall_millis(&self) -> u64 {
        *self.0.lock().expect("clock") / 1_000_000
    }
}

impl Hand {
    fn advance(&self, by: core::time::Duration) {
        *self.0.lock().expect("clock") += u64::try_from(by.as_nanos()).expect("fits");
    }
}

fn holds(app: &mut App, remote: &str) -> bool {
    app.account("mail")
        .unwrap()
        .store
        .store
        .query_row(
            "SELECT count(*) FROM message WHERE remote_id = ?1",
            [remote],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        == 1
}

#[test]
fn an_archived_hit_the_server_deleted_leaves_the_store_and_local_search() {
    let hand = Hand::default();
    hand.advance(core::time::Duration::from_secs(1_000_000));
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();

    // The archived m5 is in no folder, so only the provider's search finds it, and it is held
    // in no location from then on.
    app.search_with_server("quokka", None, 20).unwrap();
    assert!(holds(&mut app, "m5"), "the archived hit was not held");
    let subject = "statement";
    assert_eq!(app.search(subject, None, 20).unwrap().hits.len(), 1);

    // Deleted in the web client. No delta will ever say so: no folder held it.
    app.account("mail").unwrap().adapter = sift_registry::replayed("archived-hit-deleted");

    // Inside L-41 of the launch's first pass, a sync does not ask again.
    app.sync("mail", 10).unwrap();
    assert!(
        holds(&mut app, "m5"),
        "the re-check ran again inside L-41 of the last"
    );

    // Past it, the sync that follows asks, hears nothing back for m5, and lets it go.
    hand.advance(L41_LOCATIONLESS_RECHECK);
    app.sync("mail", 10).unwrap();
    assert!(
        !holds(&mut app, "m5"),
        "a hit the provider no longer has outlived the re-check"
    );
    assert!(
        app.search(subject, None, 20).unwrap().hits.is_empty(),
        "local search still finds a message the server deleted"
    );
    // Everything the provider still answers for, and everything with a location, is kept.
    for remote in ["m1", "m3", "m4"] {
        assert!(holds(&mut app, remote), "{remote} went with it");
    }
}

#[test]
fn a_hit_the_server_still_holds_is_kept_by_the_recheck() {
    let mut app = App::new();
    app.add_replayed_account("mail").unwrap();
    app.sync("mail", 10).unwrap();
    app.search_with_server("quokka", None, 20).unwrap();
    // A launch's first sync re-checks, and the recorded corpus still answers for m5.
    app.account("mail").unwrap().rechecked = None;
    app.sync("mail", 10).unwrap();
    assert!(
        holds(&mut app, "m5"),
        "a hit the server still has was deleted"
    );
}
