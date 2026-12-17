//! D-80's rebuild of an index another reading of text wrote: done by the wheel, and said by
//! search until it is.

use super::*;
use crate::{Due, TickReport};

/// One account holding one message, whose index the store records as written by a reading
/// older than the running one.
fn stale(hand: &Hand) -> (App, sift_foundation::identity::AccountId) {
    stale_holding(hand, 1)
}

/// [`stale`], holding `messages` messages.
fn stale_holding(hand: &Hand, messages: usize) -> (App, sift_foundation::identity::AccountId) {
    let mut app = App::with_clock(Box::new(hand.clone()));
    app.add_account("work", "rich").unwrap();
    let account = app.account("work").unwrap();
    let id = account.id;
    let store = &account.store.store;
    for _ in 0..messages {
        let message = account.ids.next().to_bytes().to_vec();
        store
            .execute(
                "INSERT INTO message (id, fallback_digest, digest_rule_version,
                                      received_at_millis, sender, recipients, subject, provenance)
                 VALUES (?1, X'00', 1, 1, 'someone@example.test', 'me@example.test',
                         'Café menu', 'Delivered')",
                [&message],
            )
            .unwrap();
        store
            .execute(
                "INSERT INTO message_location (message_id, folder_id) VALUES (?1, 1)",
                [&message],
            )
            .unwrap();
    }
    store
        .execute("UPDATE text_index SET tokenizer_version = 0", [])
        .unwrap();
    (app, id)
}

/// A hold that, after each of its steps — where a shell action waiting on the lock would get
/// in — asks how many accounts a search would say are rebuilding.
struct Between {
    app: App,
    seen: Vec<usize>,
}

impl Locked for Between {
    fn with<R>(&mut self, step: impl FnOnce(&mut App) -> R) -> Option<R> {
        let r = step(&mut self.app);
        let report = self.app.search("cafe", None, 10).unwrap();
        self.seen.push(report.rebuilding_accounts);
        Some(r)
    }
}

#[test]
fn a_rebuild_lets_go_of_the_application_between_its_steps_and_says_so_until_the_last() {
    // #339: a shell action waits for one L-44 step, not the whole rebuild. Two whole steps and
    // a short last one, so the rebuild takes three holds of its own.
    let hand = Hand::default();
    let messages = 2 * sift_store::text::REBUILD_STEP + 1;
    let (app, id) = stale_holding(&hand, messages);
    let mut lock = Between {
        app,
        seen: Vec::new(),
    };
    let mut report = TickReport::default();
    App::perform_held(&mut lock, &Due::Reindex(id), &mut report);
    assert_eq!(report.reindexed, vec!["work".to_owned()]);
    assert!(report.failures.is_empty(), "{:?}", report.failures);

    // Let go of between steps, and every search made then said the index was rebuilding —
    // until the step that swapped the rebuilt one in, after which none does.
    let between = lock.seen.iter().filter(|&&n| n == 1).count();
    assert!(between >= 3, "{:?}", lock.seen);
    assert_eq!(lock.seen.last(), Some(&0), "{:?}", lock.seen);
    assert_eq!(lock.seen.iter().filter(|&&n| n == 0).count(), 1);

    let limit = u32::try_from(messages).unwrap();
    let after = lock.app.search("cafe", None, limit).unwrap();
    assert_eq!(
        after.hits.len(),
        messages,
        "the rebuilt index lost messages"
    );
}

fn says_rebuilding(report: &crate::search::Report) -> bool {
    report.caveats.iter().any(|c| c.contains("being rebuilt"))
}

#[test]
fn a_search_says_an_index_is_being_rebuilt_until_the_wheel_rebuilds_it() {
    let hand = Hand::default();
    let (mut app, id) = stale(&hand);

    // A silently partial answer is the failure: the state is identified, and a query that
    // asks the index for text is told why it may miss.
    let before = app.search("cafe", None, 10).unwrap();
    assert_eq!(before.rebuilding_accounts, 1);
    assert!(says_rebuilding(&before), "{:?}", before.caveats);
    // A query that asks the index nothing carries the state and not the caveat.
    let flags = app.search("is:unread", None, 10).unwrap();
    assert_eq!(flags.rebuilding_accounts, 1);
    assert!(!says_rebuilding(&flags), "{:?}", flags.caveats);

    // The rebuild rides the fire that reaches the account, ahead of its sync.
    app.arm_periodic();
    hand.advance(core::time::Duration::from_secs(65));
    let due = app.begin_fire();
    assert_eq!(due.first(), Some(&Due::Reindex(id)), "{due:?}");

    let mut report = TickReport::default();
    app.perform(&Due::Reindex(id), &mut report);
    assert_eq!(report.reindexed, vec!["work".to_owned()]);
    assert!(report.failures.is_empty(), "{:?}", report.failures);

    let after = app.search("cafe", None, 10).unwrap();
    assert_eq!(after.rebuilding_accounts, 0);
    assert!(!says_rebuilding(&after), "{:?}", after.caveats);
    assert_eq!(after.hits.len(), 1, "the rebuilt index lost the message");

    // Owed once: the next fire does not rebuild again.
    hand.advance(core::time::Duration::from_secs(65));
    assert!(!app.begin_fire().contains(&Due::Reindex(id)));
}
