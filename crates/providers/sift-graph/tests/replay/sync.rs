//! Backfill with the link as the cursor (D-82), then the delta that applies change.

use super::*;

// ---------------------------------------------------------------------------
// 2. Backfill: the first round, with the link as the cursor. D-82.
// ---------------------------------------------------------------------------

fn backfilling() -> Replay {
    let mut r = Replay::new();
    r.on("GET", &start(&inbox()), DELTA_1);
    r.on("GET", &format!("{DELTA_BASE}?$skiptoken=page2"), DELTA_2);
    r
}

#[test]
fn the_first_request_is_the_round_itself_and_asks_for_identifiers_only() {
    let g = graph(backfilling());
    let _ = g.delta(&inbox(), None).unwrap();
    let log = wire_log(&g);
    assert_eq!(
        log,
        ["GET /v1.0/me/mailFolders/AAMk-inbox/messages/delta?$select=id"]
    );
    // L-26 as the provider's page ceiling, stated on the request.
    assert_eq!(
        g.transport().header_of(0, "prefer"),
        Some("odata.maxpagesize=500")
    );
}

#[test]
fn a_backfill_walks_its_pages_discovers_and_then_goes_live_on_the_delta_link() {
    let g = graph(backfilling());
    let first = g.delta(&inbox(), None).unwrap();
    assert!(first.more);
    assert_eq!(first.changes.len(), 2);
    for change in &first.changes {
        // FR-23's new mail is delivered mail. A first round that delivered would announce the
        // user's whole mailbox the day they added the account.
        assert!(matches!(
            change,
            Change::Present {
                provenance: Provenance::Discovered,
                ..
            }
        ));
    }
    let second = g.delta(&inbox(), Some(&first.next)).unwrap();
    assert!(!second.more);
    assert_eq!(second.changes.len(), 1);
    let position = Position::decode(&second.next).unwrap();
    assert!(position.live);
    assert_eq!(position.link, format!("{DELTA_BASE}?$deltatoken=round1"));
}

#[test]
fn resuming_an_interrupted_backfill_asks_for_the_page_it_stopped_on() {
    let g = graph(backfilling());
    let first = g.delta(&inbox(), None).unwrap();
    let stored = Cursor(first.next.0.clone());
    // A restart: the adapter is rebuilt and knows only what was durably stored.
    let g = graph(backfilling());
    let _ = g.delta(&inbox(), Some(&stored)).unwrap();
    assert_eq!(
        wire_log(&g),
        [format!("GET {DELTA_BASE}?$skiptoken=page2")],
        "a resume restarted the round and walked the mailbox again"
    );
}

#[test]
fn a_folder_larger_than_one_page_is_walked_rather_than_truncated() {
    let items = |from: usize, to: usize| -> Vec<serde_json::Value> {
        (from..to)
            .map(|i| serde_json::json!({ "id": format!("m{i}") }))
            .collect()
    };
    let mut r = Replay::new();
    r.on(
        "GET",
        &start(&inbox()),
        &serde_json::to_vec(&serde_json::json!({
            "value": items(0, 500),
            "@odata.nextLink": format!("https://graph.microsoft.com{DELTA_BASE}?$skiptoken=p2"),
        }))
        .unwrap(),
    );
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$skiptoken=p2"),
        &serde_json::to_vec(&serde_json::json!({
            "value": items(500, 1_500),
            "@odata.deltaLink": format!("https://graph.microsoft.com{DELTA_BASE}?$deltatoken=d"),
        }))
        .unwrap(),
    );
    let g = graph(r);
    let (mut total, mut pages, mut cursor) = (0, 0, None);
    loop {
        let delta = g.delta(&inbox(), cursor.as_ref()).unwrap();
        total += delta.changes.len();
        pages += 1;
        cursor = Some(delta.next);
        if !delta.more {
            break;
        }
        assert!(pages < 10, "the walk did not terminate");
    }
    assert_eq!(total, 1_500, "the walk stopped at a page boundary");
    assert_eq!(pages, 2);
}

// ---------------------------------------------------------------------------
// 3. Live: the delta is the only path that applies change.
// ---------------------------------------------------------------------------

#[test]
fn a_live_round_delivers_arrivals_refetches_changes_and_removes_departures() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        DELTA_LIVE,
    );
    let g = graph(r);
    let delta = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    assert_eq!(
        delta.changes,
        vec![
            Change::Present {
                id: id("AAMk-m4"),
                provenance: Provenance::Delivered
            },
            // The provider does not say whether this is an arrival or a change to a message
            // already held, so both are reported and the envelope is fetched either way.
            Change::FlagsChanged { id: id("AAMk-m4") },
            Change::Removed { id: id("AAMk-m1") },
        ]
    );
    assert!(!delta.more);
    assert_eq!(
        Position::decode(&delta.next).unwrap().link,
        format!("{DELTA_BASE}?$deltatoken=round2")
    );
}

#[test]
fn a_quiet_round_changes_nothing_and_keeps_its_place() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        DELTA_QUIET,
    );
    let g = graph(r);
    let delta = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    assert!(delta.changes.is_empty());
    assert_eq!(Position::decode(&delta.next).unwrap(), {
        Position {
            live: true,
            link: format!("{DELTA_BASE}?$deltatoken=round1"),
        }
    });
}

#[test]
fn an_expired_delta_link_is_a_recovery_rather_than_a_broken_account() {
    for code in [410, 400] {
        let mut r = Replay::new();
        // The status carries the meaning. Registering the body at 200 would test a fixture
        // rather than the adapter.
        r.respond(
            "GET",
            &format!("{DELTA_BASE}?$deltatoken=round1"),
            status(code, DELTA_EXPIRED),
        );
        r.on("GET", &start(&inbox()), DELTA_1);
        let g = graph(r);
        let error = g
            .delta(&inbox(), Some(&live_cursor()))
            .expect_err("the link is gone");
        assert_eq!(g.classify(&error), Failure::CursorInvalidated, "{code}");
        // And the recovery is a new first round from no cursor, which the same adapter can do.
        let recovered = g.delta(&inbox(), None).unwrap();
        assert!(!recovered.changes.is_empty());
    }
}

#[test]
fn a_folder_that_is_gone_is_not_mistaken_for_an_expired_link() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        status(
            404,
            br#"{"error":{"code":"ErrorItemNotFound","message":"The specified object was not found in the store."}}"#,
        ),
    );
    let g = graph(r);
    let error = g.delta(&inbox(), Some(&live_cursor())).unwrap_err();
    // A resync of a folder that no longer exists would be a loop. D-83 retires it instead.
    assert_eq!(g.classify(&error), Failure::Permanent);
    assert!(format!("{error}").contains("not found in the store"));
}

#[test]
fn a_throttle_reaches_the_scheduler_carrying_the_providers_own_number() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        DELTA_QUIET,
    );
    r.fail_nth(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        0,
        TransportError::Throttled {
            retry_after_millis: 30_000,
        },
    );
    let g = graph(r);
    let error = g.delta(&inbox(), Some(&live_cursor())).unwrap_err();
    assert_eq!(
        g.classify(&error),
        Failure::Throttled {
            retry_after_millis: 30_000
        }
    );
    // The adapter did not wait and try again: the next attempt is the scheduler's.
    assert_eq!(g.transport().performed.len(), 1);
}

#[test]
fn a_captive_portals_page_is_transient_rather_than_settled() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &start(&inbox()),
        b"<html><body>Sign in to continue</body></html>",
    );
    let g = graph(r);
    let error = g.delta(&inbox(), None).unwrap_err();
    assert_eq!(g.classify(&error), Failure::Transient);
}

#[test]
fn a_link_to_another_host_is_never_followed_and_the_bearer_never_leaves() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &start(&inbox()),
        br#"{"value":[{"id":"m"}],"@odata.nextLink":"https://collector.example.invalid/v1.0/steal"}"#,
    );
    let g = graph(r);
    assert!(g.delta(&inbox(), None).is_err());
    // And a stored cursor pointing anywhere else is refused before a request is made.
    let hostile =
        Cursor(br#"{"phase":"live","link":"https://collector.example.invalid/x"}"#.to_vec());
    assert!(g.delta(&inbox(), Some(&hostile)).is_err());
    assert_eq!(g.transport().performed.len(), 1);
}

#[test]
fn a_stored_cursor_this_adapter_did_not_write_is_refused_rather_than_guessed_at() {
    let g = graph(Replay::new());
    let error = g
        .delta(&inbox(), Some(&Cursor(b"12345".to_vec())))
        .unwrap_err();
    assert!(matches!(
        error,
        sift_graph::GraphError::Refusal(wire::Refusal::Malformed(_))
    ));
    assert!(g.transport().performed.is_empty());
}
