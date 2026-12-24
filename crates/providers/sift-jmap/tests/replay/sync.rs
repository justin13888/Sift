//! The walk with the cursor taken first (D-82), then the delta.

use super::*;

// ---------------------------------------------------------------------------
// 3. The walk, cursor first. D-82.
// ---------------------------------------------------------------------------

#[test]
fn the_state_is_taken_in_the_same_request_as_the_first_page_and_before_it() {
    let j = jmap(account(&[WALK]));
    let first = j.delta(&inbox(), None).unwrap();
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .collect();
    assert_eq!(posts.len(), 1, "the state cost a round trip of its own");
    assert_eq!(methods(&posts[0].2), ["Email/get", "Email/query"]);
    assert_eq!(posts[0].2["methodCalls"][0][1]["ids"], json!([]));
    assert_eq!(
        ids(&first.changes),
        [
            ("discovered", "maaaaad"),
            ("discovered", "eaaaaac"),
            ("discovered", "eaaaaab")
        ]
    );
    assert!(!first.more);
    assert_eq!(
        serde_json::from_slice::<Value>(&first.next.0).unwrap(),
        json!({ "phase": "live", "state": "say" })
    );
}

#[test]
fn a_full_page_is_followed_by_the_next_position_on_the_state_the_walk_began_with() {
    let mut r = account(&[]);
    let page: Vec<String> = (0..500).map(|n| format!("m{n}")).collect();
    constructed(
        &mut r,
        &[
            wire::state_call(ACCOUNT),
            wire::page_call(ACCOUNT, &inbox(), None, 500),
        ],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [], "state": "s0" }, "s"],
            ["Email/query", { "accountId": ACCOUNT, "ids": page, "position": 0 }, "q"],
        ], "sessionState": "12a06551" }),
    );
    constructed(
        &mut r,
        &[wire::page_call(ACCOUNT, &inbox(), Some("m499"), 500)],
        json!({ "methodResponses": [
            ["Email/query", { "accountId": ACCOUNT, "ids": ["m500"], "position": 500 }, "q"],
        ], "sessionState": "12a06551" }),
    );
    let j = jmap(r);
    let first = j.delta(&inbox(), None).unwrap();
    assert!(first.more);
    assert_eq!(first.changes.len(), 500);
    let second = j.delta(&inbox(), Some(&first.next)).unwrap();
    assert!(!second.more);
    assert_eq!(ids(&second.changes), [("discovered", "m500")]);
    // Live on the state taken before the first page, not one taken afterwards.
    assert_eq!(
        serde_json::from_slice::<Value>(&second.next.0).unwrap(),
        json!({ "phase": "live", "state": "s0" })
    );
}

#[test]
fn a_page_the_server_shortened_is_still_followed() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[
            wire::state_call(ACCOUNT),
            wire::page_call(ACCOUNT, &inbox(), None, 500),
        ],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [], "state": "s0" }, "s"],
            ["Email/query", { "accountId": ACCOUNT, "ids": ["m1", "m2"], "position": 0, "limit": 2 }, "q"],
        ] }),
    );
    let j = jmap(r);
    let first = j.delta(&inbox(), None).unwrap();
    assert!(
        first.more,
        "a page the server cut short was taken as the end"
    );
}

/// Message identifiers `m{n}` for every `n` in `range`, newest first.
fn folder_of(range: core::ops::Range<u32>) -> Vec<String> {
    range.map(|n| format!("m{n}")).collect()
}

#[test]
fn a_message_leaving_the_folder_between_pages_does_not_hide_the_one_at_the_boundary() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[
            wire::state_call(ACCOUNT),
            wire::page_call(ACCOUNT, &inbox(), None, 500),
        ],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [], "state": "s0" }, "s"],
            ["Email/query", { "accountId": ACCOUNT, "ids": folder_of(0..500), "position": 0 }, "q"],
        ] }),
    );
    // Between the pages `m10` is archived, so every later message moves up a place: `m500`
    // is now at position 499, and a walk that asked for position 500 would step over it.
    // `m500` itself is unchanged, so the delta from `s0` would never report it either.
    // Anchored on the last message listed, the next page starts with it.
    constructed(
        &mut r,
        &[wire::page_call(ACCOUNT, &inbox(), Some("m499"), 500)],
        json!({ "methodResponses": [
            ["Email/query", { "accountId": ACCOUNT, "ids": ["m500", "m501"], "position": 499 }, "q"],
        ] }),
    );
    let j = jmap(r);
    let first = j.delta(&inbox(), None).unwrap();
    let second = j.delta(&inbox(), Some(&first.next)).unwrap();
    assert_eq!(
        ids(&second.changes),
        [("discovered", "m500"), ("discovered", "m501")],
        "the message at the page boundary was stepped over"
    );
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .collect();
    let query = &posts[1].2["methodCalls"][0][1];
    assert_eq!(query["anchor"], "m499");
    assert_eq!(query["anchorOffset"], 1);
    assert!(
        query.get("position").is_none(),
        "the page was asked for by position"
    );
}

#[test]
fn an_anchor_that_left_the_folder_starts_the_walk_again_on_the_same_state() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[
            wire::state_call(ACCOUNT),
            wire::page_call(ACCOUNT, &inbox(), None, 500),
        ],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [], "state": "s0" }, "s"],
            ["Email/query", { "accountId": ACCOUNT, "ids": folder_of(0..500), "position": 0 }, "q"],
        ] }),
    );
    // `m499`, the anchor, is archived between the pages.
    constructed(
        &mut r,
        &[wire::page_call(ACCOUNT, &inbox(), Some("m499"), 500)],
        json!({ "methodResponses": [
            ["error", { "type": "anchorNotFound" }, "q"],
        ] }),
    );
    // The top again, which no longer holds `m499`: `m500` is the last of the page.
    let mut again = folder_of(0..499);
    again.push("m500".into());
    constructed(
        &mut r,
        &[wire::page_call(ACCOUNT, &inbox(), None, 500)],
        json!({ "methodResponses": [
            ["Email/query", { "accountId": ACCOUNT, "ids": again, "position": 0 }, "q"],
        ] }),
    );
    let j = jmap(r);
    let first = j.delta(&inbox(), None).unwrap();
    let second = j.delta(&inbox(), Some(&first.next)).unwrap();
    assert_eq!(second.changes.len(), 500);
    assert!(second.more);
    assert_eq!(
        serde_json::from_slice::<Value>(&second.next.0).unwrap(),
        json!({ "phase": "backfill", "state": "s0", "after": "m500" }),
        "the restarted walk lost the state it began with, or its place"
    );
}

#[test]
fn a_server_allowing_one_call_per_request_is_sent_one_call_per_request() {
    let mut r = discovered_with(&session_allowing(1));
    constructed(
        &mut r,
        &[wire::state_call(ACCOUNT)],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [], "state": "s0" }, "s"],
        ] }),
    );
    constructed(
        &mut r,
        &[wire::page_call(ACCOUNT, &inbox(), None, 500)],
        json!({ "methodResponses": [
            ["Email/query", { "accountId": ACCOUNT, "ids": ["m1"], "position": 0 }, "q"],
        ] }),
    );
    constructed(
        &mut r,
        &[wire::changes_call(ACCOUNT, "s0", 500)],
        json!({ "methodResponses": [
            ["Email/changes", { "accountId": ACCOUNT, "oldState": "s0", "newState": "s1",
                "hasMoreChanges": false, "created": ["m2"], "updated": ["m1"], "destroyed": [] }, "c"],
        ] }),
    );
    constructed(
        &mut r,
        &[wire::membership_call(ACCOUNT, &["m2".into()], "cm")],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [{ "id": "m2", "mailboxIds": { "a": true } }],
                "notFound": [] }, "cm"],
        ] }),
    );
    constructed(
        &mut r,
        &[wire::membership_call(ACCOUNT, &["m1".into()], "um")],
        json!({ "methodResponses": [
            ["Email/get", { "accountId": ACCOUNT, "list": [{ "id": "m1", "mailboxIds": { "b": true } }],
                "notFound": [] }, "um"],
        ] }),
    );
    let j = jmap(r);
    let first = j.delta(&inbox(), None).unwrap();
    assert_eq!(ids(&first.changes), [("discovered", "m1")]);
    let delta = j.delta(&inbox(), Some(&first.next)).unwrap();
    assert_eq!(
        ids(&delta.changes),
        [("delivered", "m2"), ("removed", "m1")]
    );
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .collect();
    assert!(
        posts.iter().all(|(_, _, body)| methods(body).len() == 1),
        "a request carried more calls than the server allows"
    );
    // In order: the state before the listing, and the changes before their membership.
    assert_eq!(
        posts.iter().map(|(_, _, b)| methods(b)).collect::<Vec<_>>(),
        [
            ["Email/get"],
            ["Email/query"],
            ["Email/changes"],
            ["Email/get"],
            ["Email/get"]
        ]
    );
}

// ---------------------------------------------------------------------------
// 4. The delta.
// ---------------------------------------------------------------------------

#[test]
fn an_arrival_is_delivered_an_update_here_is_discovered_and_a_move_out_is_a_removal() {
    let j = jmap(account(&[CHANGES_ARRIVAL]));
    let delta = j.delta(&inbox(), Some(&live("say"))).unwrap();
    assert_eq!(
        ids(&delta.changes),
        [
            ("delivered", "uaaaaaf"),
            // An update cannot say whether it moved the message here or changed its keywords,
            // so it is both (#331).
            ("discovered", "maaaaad"),
            ("flags", "maaaaad"),
            ("removed", "eaaaaac"),
        ]
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&delta.next.0).unwrap(),
        json!({ "phase": "live", "state": "sba" })
    );
}

#[test]
fn the_changes_and_the_membership_they_need_are_one_request_joined_by_back_reference() {
    let j = jmap(account(&[CHANGES_ARRIVAL]));
    j.delta(&inbox(), Some(&live("say"))).unwrap();
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .collect();
    assert_eq!(posts.len(), 1);
    let body = &posts[0].2;
    assert_eq!(methods(body), ["Email/changes", "Email/get", "Email/get"]);
    assert_eq!(body["methodCalls"][1][1]["#ids"]["path"], "/created");
    assert_eq!(body["methodCalls"][2][1]["#ids"]["path"], "/updated");
    assert_eq!(body["methodCalls"][1][1]["#ids"]["resultOf"], "c");
}

#[test]
fn a_quiet_delta_changes_nothing_and_keeps_the_state() {
    let j = jmap(account(&[CHANGES_QUIET]));
    let delta = j.delta(&inbox(), Some(&live("sba"))).unwrap();
    assert!(delta.changes.is_empty());
    assert!(!delta.more);
    assert_eq!(delta.next, live("sba"));
}

#[test]
fn a_state_too_old_to_calculate_from_is_a_recovery_rather_than_a_broken_account() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &wire::changes_calls(ACCOUNT, "ancient", 500),
        json!({ "methodResponses": [
            ["error", { "type": "cannotCalculateChanges" }, "c"],
            ["error", { "type": "invalidResultReference" }, "cm"],
            ["error", { "type": "invalidResultReference" }, "um"],
        ] }),
    );
    let j = jmap(r);
    let e = j.delta(&inbox(), Some(&live("ancient"))).unwrap_err();
    assert_eq!(e, JmapError::Refusal(Refusal::CursorInvalidated));
    assert_eq!(j.classify(&e), Failure::CursorInvalidated);
}

#[test]
fn a_method_error_is_named_from_the_table_and_never_copied() {
    // #237: the log records why a delta failed by the method error's type, from a closed
    // table — a type the server made up is `other`, so its text never reaches the log.
    for (sent, named) in [
        ("invalidArguments", MethodError::InvalidArguments),
        ("forbidden", MethodError::Forbidden),
        ("tooManyChanges", MethodError::TooManyChanges),
        ("anything a server chose", MethodError::Other),
    ] {
        let mut r = account(&[]);
        constructed(
            &mut r,
            &wire::changes_calls(ACCOUNT, "s1", 500),
            json!({ "methodResponses": [
                ["error", { "type": sent }, "c"],
                ["error", { "type": "invalidResultReference" }, "cm"],
                ["error", { "type": "invalidResultReference" }, "um"],
            ] }),
        );
        let j = jmap(r);
        let e = j.delta(&inbox(), Some(&live("s1"))).unwrap_err();
        assert_eq!(j.classify(&e), Failure::Permanent, "{sent}");
        assert_eq!(j.reason(&e), Reason::Method(named), "{sent}");
    }
}

#[test]
fn every_failure_names_its_reason() {
    let j = jmap(Replay::new());
    for (error, reason) in [
        (JmapError::CredentialRejected, Reason::CredentialRejected),
        (
            JmapError::Refusal(Refusal::CursorInvalidated),
            Reason::CursorInvalidated,
        ),
        (
            JmapError::Refusal(Refusal::Malformed("a captive portal")),
            Reason::Malformed,
        ),
        (
            JmapError::Refusal(Refusal::Denied {
                status: 408,
                message: "whatever the server said".into(),
            }),
            Reason::Status(408),
        ),
        (
            JmapError::Refusal(Refusal::CrossOrigin("the API")),
            Reason::CrossOrigin,
        ),
        (JmapError::Refusal(Refusal::NotMail), Reason::NotMail),
        (JmapError::Unsupported("a colon"), Reason::Unsupported),
        (
            JmapError::Transport(TransportError::Unresolved),
            Reason::NameUnresolved,
        ),
        (
            JmapError::Transport(TransportError::Inadmissible("a private address".into())),
            Reason::AddressRefused,
        ),
        (
            JmapError::Transport(TransportError::Unknown(Stage::Reset)),
            Reason::NoAnswer(Stage::Reset),
        ),
        (
            JmapError::Transport(TransportError::ServerError { status: 502 }),
            Reason::Status(502),
        ),
    ] {
        assert_eq!(j.reason(&error), reason, "{error:?}");
    }
    // The new transport kinds keep the classes the old ones had.
    for transient in [
        TransportError::Unresolved,
        TransportError::Unreachable,
        TransportError::ServerError { status: 500 },
    ] {
        assert_eq!(
            j.classify(&JmapError::Transport(transient)),
            Failure::Transient
        );
    }
    assert_eq!(
        j.classify(&JmapError::Transport(TransportError::Inadmissible(
            "a private address".into()
        ))),
        Failure::Permanent
    );
}

#[test]
fn more_changes_than_one_page_are_followed_from_the_new_state() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &wire::changes_calls(ACCOUNT, "s1", 500),
        json!({ "methodResponses": [
            ["Email/changes", { "accountId": ACCOUNT, "oldState": "s1", "newState": "s2",
                "hasMoreChanges": true, "created": [], "updated": [], "destroyed": ["gone"] }, "c"],
            ["Email/get", { "accountId": ACCOUNT, "list": [], "notFound": [] }, "cm"],
            ["Email/get", { "accountId": ACCOUNT, "list": [], "notFound": [] }, "um"],
        ] }),
    );
    let j = jmap(r);
    let delta = j.delta(&inbox(), Some(&live("s1"))).unwrap();
    assert!(delta.more);
    assert_eq!(ids(&delta.changes), [("removed", "gone")]);
    assert_eq!(delta.next, live("s2"));
}

#[test]
fn a_stored_cursor_this_adapter_did_not_write_is_refused_rather_than_guessed_at() {
    let j = jmap(account(&[]));
    for cursor in [b"not json".to_vec(), br#"{"state":"s"}"#.to_vec()] {
        assert!(matches!(
            j.delta(&inbox(), Some(&Cursor(cursor))),
            Err(JmapError::Refusal(Refusal::Malformed(_)))
        ));
    }
}
