//! Backfill with the cursor taken before the walk (D-82), then the delta that applies change.

use super::*;

// ---------------------------------------------------------------------------
// 2. The cursor is taken before the walk. D-82.
// ---------------------------------------------------------------------------

fn backfilling() -> Replay {
    let mut r = account();
    r.on("GET", &wire::list_target(&inbox(), None, 500), LIST_1);
    r.on(
        "GET",
        &wire::list_target(&inbox(), Some("page2"), 500),
        LIST_2,
    );
    r
}

#[test]
fn the_cursor_is_acquired_before_a_single_message_is_listed() {
    // Backfill-first loses every change during a walk that on a large mailbox is hours, and
    // loses it silently. This asserts the *order of the requests*, which is the only thing
    // that can catch it.
    let g = gmail(backfilling());
    let _ = g.delta(&inbox(), None).unwrap();
    let performed: Vec<String> = replay_of(&g)
        .performed
        .iter()
        .map(|e: &Exchange| e.target.clone())
        .collect();
    assert_eq!(performed[0], wire::profile_target());
    assert!(
        performed[1].starts_with("/gmail/v1/users/me/messages?"),
        "{performed:?}"
    );
}

#[test]
fn a_backfill_walks_its_pages_and_then_goes_live_on_the_cursor_it_started_with() {
    let g = gmail(backfilling());

    let first = g.delta(&inbox(), None).unwrap();
    assert!(first.more, "the first page claimed to be the last");
    assert_eq!(first.changes.len(), 2);
    assert!(matches!(
        first.changes[0],
        Change::Present {
            provenance: Provenance::Discovered,
            ..
        }
    ));

    let second = g.delta(&inbox(), Some(&first.next)).unwrap();
    assert!(!second.more);
    assert_eq!(second.changes.len(), 1);

    // The history identifier the *first* request took is the one the folder goes live on —
    // not one taken after the walk, which is the whole of D-82's rule.
    let position = sift_gmail::adapter::Position::decode(&second.next).unwrap();
    assert_eq!(position.history, "1000");
    assert!(!position.backfilling);
}

#[test]
fn a_backfill_discovers_and_never_delivers() {
    // FR-23's definition of new mail ships three phases from now and cannot be
    // reconstructed. A backfill that marked its rows delivered would announce the user's
    // entire mailbox the first time they added an account.
    let g = gmail(backfilling());
    let page = g.delta(&inbox(), None).unwrap();
    for change in &page.changes {
        assert!(matches!(
            change,
            Change::Present {
                provenance: Provenance::Discovered,
                ..
            }
        ));
    }
}

#[test]
fn resuming_an_interrupted_backfill_asks_for_the_page_it_stopped_on() {
    // L-26 is the granularity a resume rewinds to. A cursor that forgot the page token
    // would restart the walk from the top of a mailbox.
    let g = gmail(backfilling());
    let first = g.delta(&inbox(), None).unwrap();
    let stored = Cursor(first.next.0.clone());
    // A restart: the adapter is rebuilt and knows only what was durably stored.
    let g = gmail(backfilling());
    let _ = g.delta(&inbox(), Some(&stored)).unwrap();
    assert_eq!(
        replay_of(&g).count_of("GET", &wire::list_target(&inbox(), Some("page2"), 500)),
        1
    );
    assert_eq!(
        replay_of(&g).count_of("GET", &wire::profile_target()),
        0,
        "a resume took a second cursor and lost the first"
    );
}

// ---------------------------------------------------------------------------
// 3. The delta is the only path that applies change.
// ---------------------------------------------------------------------------

#[test]
fn an_arrival_is_delivered_a_move_is_a_removal_and_a_read_state_is_neither() {
    let mut r = account();
    r.on(
        "GET",
        &wire::history_target("1000", &inbox(), None, 500),
        HISTORY_ARRIVAL,
    );
    let g = gmail(r);
    let page = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    assert_eq!(
        page.changes,
        vec![
            Change::Present {
                id: RemoteMessageId("m4".into()),
                provenance: Provenance::Delivered
            },
            Change::FlagsChanged {
                id: RemoteMessageId("m1".into())
            },
            Change::Removed {
                id: RemoteMessageId("m2".into())
            },
        ]
    );
    let position = sift_gmail::adapter::Position::decode(&page.next).unwrap();
    assert_eq!(position.history, "1003");
}

#[test]
fn a_quiet_delta_advances_the_cursor_and_changes_nothing() {
    let mut r = account();
    r.on(
        "GET",
        &wire::history_target("1000", &inbox(), None, 500),
        HISTORY_QUIET,
    );
    let g = gmail(r);
    let page = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    assert!(page.changes.is_empty());
    assert!(!page.more);
}

#[test]
fn a_cursor_outside_the_retained_window_is_a_recovery_rather_than_a_broken_account() {
    // The distinction the whole transport return type exists for. NFR-18 recovers without
    // asking the user anything, and D-49 shows the account as *recovering*, which is
    // progress rather than a fault.
    let mut r = account();
    r.respond(
        "GET",
        &wire::history_target("1000", &inbox(), None, 500),
        Response {
            status: 404,
            headers: vec![],
            body: HISTORY_EXPIRED.to_vec(),
        },
    );
    let g = gmail(r);
    assert_eq!(
        g.delta(&inbox(), Some(&live_cursor())),
        Err(GmailError::Refusal(wire::Refusal::CursorInvalidated))
    );
}

#[test]
fn a_throttle_reaches_the_scheduler_carrying_the_providers_own_number() {
    // D-87: a deadline on the wheel, never a sleep. Nothing in the adapter waits.
    let mut r = account();
    r.on(
        "GET",
        &wire::history_target("1000", &inbox(), None, 500),
        HISTORY_QUIET,
    );
    r.fail_nth(
        "GET",
        &wire::history_target("1000", &inbox(), None, 500),
        0,
        TransportError::Throttled {
            retry_after_millis: 30_000,
        },
    );
    let g = gmail(r);
    assert_eq!(
        g.delta(&inbox(), Some(&live_cursor())),
        Err(GmailError::Transport(TransportError::Throttled {
            retry_after_millis: 30_000
        }))
    );
}

#[test]
fn a_stored_cursor_this_adapter_did_not_write_is_refused_rather_than_guessed_at() {
    let g = gmail(account());
    assert!(matches!(
        g.delta(&inbox(), Some(&Cursor(b"1000".to_vec()))),
        Err(GmailError::Refusal(wire::Refusal::Malformed(_)))
    ));
}
