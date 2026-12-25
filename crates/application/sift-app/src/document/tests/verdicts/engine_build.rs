//! #120 — the filter engine is built away from the call that opens a window: what is refused
//! until it arrives, when what arrives is discarded, and how a body drawn too early is refreshed.

use super::*;
use crate::body::{Answer, Kind, Reconsidered, Request};
use sift_block::engine::Blocker;

/// What the layer's worker hands back.
fn built() -> Option<Box<Blocker>> {
    Some(Box::new(Blocker::bundled()))
}

/// [`cached_unverified`]'s message, its sender's verdict stored and — where `allowed` — its
/// sender allowed, in a window whose engine is still being built.
fn drawn_while_building(allowed: bool) -> (App, LocalId, Document) {
    let (mut app, id, _) = cached_unverified();
    let store = &app.account("mail").expect("open").store.store;
    sift_sync::ingest::store_opened_headers(store, id, &signed()).expect("stored");
    if allowed {
        assert!(app.resources.allow_origin("mail", &signer()));
    }
    building(&mut app);
    assert!(
        !app.request_body(document_request(1, id)),
        "a read was queued for a verdict already stored"
    );
    let document = drawn(&mut app);
    (app, id, document)
}

/// Close the window and open it again, and claim the build the layer would.
fn building(app: &mut App) {
    app.set_window_present(false);
    app.set_window_present(true);
    assert!(app.start_filter_build(), "a window opened and wants none");
    assert!(!app.filter_engine_loaded());
}

fn ask(app: &mut App, ticket: u64, message: LocalId) -> bool {
    app.request_body(Request {
        ticket,
        message,
        kind: Kind::Verdict,
    })
}

fn reconsidered(app: &mut App, ticket: u64) -> Reconsidered {
    let mut answered = app.take_answered();
    assert_eq!(answered.len(), 1, "{answered:?}");
    assert_eq!(answered[0].ticket, ticket);
    match answered.remove(0).result {
        Ok(Answer::Reconsidered(r)) => r,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_window_asks_for_one_build_and_everything_is_refused_until_it_arrives() {
    let mut app = App::new();
    assert!(!app.start_filter_build(), "a build with no window open");
    app.set_window_present(true);
    assert!(!app.filter_engine_loaded(), "built inside the call");
    assert!(app.start_filter_build());
    assert!(!app.start_filter_build(), "a second build beside the first");

    let (mut app, _, document) = drawn_while_building(true);
    let address = format!(
        "{}://{}/0",
        sift_foundation::identifiers::INTERNAL_SCHEME,
        document.token
    );
    assert_eq!(
        app.resolve_resource(&address, None),
        sift_broker::broker::Answer::Blocked(Reason::Shed)
    );
    assert!(app.finish_filter_build(built()).is_none());
    assert!(app.filter_engine_loaded());
    assert!(!app.start_filter_build(), "asked for one it already holds");
}

#[test]
fn a_build_that_arrives_after_the_last_window_closed_is_discarded() {
    let mut app = App::new();
    app.set_window_present(true);
    assert!(app.start_filter_build());
    app.set_window_present(false);
    assert!(app.finish_filter_build(built()).is_some());
    assert!(!app.filter_engine_loaded());

    // One closed and opened again while the build was out is served by that build.
    app.set_window_present(true);
    assert!(app.start_filter_build());
    app.set_window_present(false);
    app.set_window_present(true);
    assert!(!app.start_filter_build());
    assert!(app.finish_filter_build(built()).is_none());
    assert!(app.filter_engine_loaded());
}

#[test]
fn a_build_that_arrives_after_pressure_shed_the_engine_is_discarded() {
    let mut app = App::new();
    app.set_window_present(true);
    assert!(app.start_filter_build());
    app.memory_pressure(sift_governor::Pressure::Warning);
    assert!(app.finish_filter_build(built()).is_some());
    assert!(
        !app.filter_engine_loaded(),
        "the shed undid itself a quarter of a second later"
    );
    assert!(
        !app.start_filter_build(),
        "reloaded on demand at a shed tier"
    );
}

#[test]
fn a_build_that_failed_leaves_the_engine_absent_and_can_be_asked_for_again() {
    let mut app = App::new();
    app.set_window_present(true);
    assert!(app.start_filter_build());
    assert!(app.finish_filter_build(None).is_none());
    assert!(!app.filter_engine_loaded());
    assert!(app.start_filter_build());
}

#[test]
fn a_body_refused_only_for_the_absent_engine_is_refreshed_when_it_arrives() {
    let (mut app, id, document) = drawn_while_building(true);
    assert_eq!(document.blocked, 1);
    assert!(document.verifying, "the reader has nothing to ask about");

    assert!(!ask(&mut app, 2, id), "a provider was to be asked");
    assert!(
        !app.bodies_answered(),
        "answered before there was an answer"
    );
    assert!(app.finish_filter_build(built()).is_none());
    assert_eq!(
        reconsidered(&mut app, 2),
        Reconsidered {
            may_always_allow: true,
            permits_more: true,
            unsubscribe: None,
        }
    );

    // The reader opens it again, and it is final.
    assert!(!app.request_body(document_request(3, id)));
    let again = drawn(&mut app);
    assert_eq!(again.blocked, 0);
    assert!(!again.verifying);
}

/// The engine may arrive between the body being drawn and the reader asking.
#[test]
fn a_reader_that_asks_after_the_engine_arrived_is_answered_at_once() {
    let (mut app, id, _) = drawn_while_building(true);
    assert!(app.finish_filter_build(built()).is_none());
    assert!(!ask(&mut app, 2, id));
    assert!(reconsidered(&mut app, 2).permits_more);
}

#[test]
fn a_body_the_engine_cannot_change_does_not_wait_for_it() {
    // Refused because the sender is not allowed: no engine would permit it.
    let (_, _, document) = drawn_while_building(false);
    assert_eq!(document.blocked, 1);
    assert!(!document.verifying);

    // And drawn after a shed, with nothing being built: final, as D-10 has it.
    let (mut app, id, _) = drawn_while_building(true);
    app.memory_pressure(sift_governor::Pressure::Warning);
    let _ = app.finish_filter_build(built());
    assert!(!app.request_body(document_request(2, id)));
    let document = drawn(&mut app);
    assert_eq!(document.blocked, 1);
    assert!(!document.verifying);
}

#[test]
fn a_discarded_build_answers_its_readers_that_nothing_changed() {
    let (mut app, id, _) = drawn_while_building(true);
    assert!(!ask(&mut app, 2, id));
    app.set_window_present(false);
    assert!(app.finish_filter_build(built()).is_some());
    assert!(!reconsidered(&mut app, 2).permits_more);
}

#[test]
fn a_reader_waiting_for_the_engine_can_be_superseded() {
    let (mut app, id, _) = drawn_while_building(true);
    assert!(!ask(&mut app, 2, id));
    assert!(app.withdraw_body(2));
    let answered = app.take_answered();
    assert_eq!(answered.len(), 1);
    assert!(answered[0].result.is_err());
    let _ = app.finish_filter_build(built());
    assert!(!app.bodies_answered(), "answered twice");
}

/// Both unknown at once: the verdict's read comes back first and permits the sender, and the
/// answer still waits for the engine, because until then nothing is permitted.
#[test]
fn a_verdict_that_arrives_before_the_engine_waits_for_it() {
    let (mut app, id, counter) = cached_unverified();
    assert!(app.resources.allow_origin("mail", &signer()));
    building(&mut app);
    assert!(app.request_body(document_request(1, id)));
    assert!(drawn(&mut app).verifying);
    assert!(ask(&mut app, 2, id));
    App::serve_bodies_held(&mut app, None);
    assert_eq!(asked(&counter), 1);
    assert!(!app.bodies_answered(), "answered while the engine was out");

    assert!(app.finish_filter_build(built()).is_none());
    assert_eq!(
        reconsidered(&mut app, 2),
        Reconsidered {
            may_always_allow: true,
            permits_more: true,
            unsubscribe: None,
        }
    );
}

/// A body allowed once and refused only for the engine's absence, whose sender's verdict is
/// still to be read — and whose read then fails, in each of the ways a request can. The engine
/// arrives all the same, so the reader is still told to open the body again: whether it comes
/// back after the failure or before it.
#[test]
fn a_verdict_read_that_fails_leaves_the_body_waiting_for_the_engine() {
    type Fail = fn(&mut App, LocalId);
    let failures: [(&str, usize, Fail); 3] = [
        ("the read panicked", 1, |app, _| {
            let account = app.account("mail").expect("open");
            let inner = account.adapter.take().expect("connected");
            account.adapter = Some(Box::new(Offering {
                capabilities: inner.capabilities().clone(),
                inner,
                report: Err(()),
                asked: std::sync::Arc::default(),
                panics: true,
            }));
        }),
        ("the message could not be asked about", 1, |app, id| {
            app.account("mail")
                .expect("open")
                .store
                .store
                .execute(
                    "UPDATE message SET remote_id = NULL WHERE id = ?1",
                    rusqlite::params![id.to_bytes().to_vec()],
                )
                .expect("cleared");
        }),
        ("the account could not be reconnected", 2, |app, _| {
            let account = app.account("mail").expect("open");
            account.adapter = None;
            account.kind = "no-such-kind".to_owned();
        }),
    ];
    for (what, answers, fail) in failures {
        for engine_first in [false, true] {
            let (mut app, id, _) = cached_unverified();
            building(&mut app);
            app.allow_remote_content_once(id);
            // Ahead of the verdict, a request no account state settles: it is what has a
            // released account reconnected, and it fails with it.
            if answers == 2 {
                assert!(app.request_body(Request {
                    ticket: 9,
                    message: id,
                    kind: Kind::Source,
                }));
            }
            assert!(app.request_body(document_request(1, id)));
            let document = drawn(&mut app);
            assert!(document.verifying && document.blocked == 1, "{what}");
            assert!(ask(&mut app, 2, id));
            fail(&mut app, id);

            if engine_first {
                assert!(app.finish_filter_build(built()).is_none());
            }
            App::serve_bodies_held(&mut app, None);
            assert!(!app.bodies_pending(), "{what}");
            let mut answered = app.take_answered();
            if !engine_first {
                assert!(
                    answered.iter().all(|a| a.ticket != 2),
                    "{what}: the reader stopped waiting: {answered:?}"
                );
                assert!(app.finish_filter_build(built()).is_none());
                answered.extend(app.take_answered());
            }
            assert_eq!(answered.len(), answers, "{what}: {answered:?}");
            let heard = answered.iter().find(|a| a.ticket == 2);
            assert!(
                matches!(
                    heard.map(|a| &a.result),
                    Some(Ok(Answer::Reconsidered(Reconsidered {
                        may_always_allow: false,
                        permits_more: true,
                        unsubscribe: None,
                    })))
                ),
                "{what}, engine first {engine_first}: {heard:?}"
            );
            // Only the verdict's failure is an answer; the source's is still a failure.
            assert!(
                answered
                    .iter()
                    .filter(|a| a.ticket != 2)
                    .all(|a| a.result.is_err())
            );
        }
    }
}
