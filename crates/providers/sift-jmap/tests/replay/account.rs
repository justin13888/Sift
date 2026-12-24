//! Failures, credentials, the hard constraints, and D-89's mailbox address.

use super::*;

// ---------------------------------------------------------------------------
// 8. Failures, credentials, and the hard constraints over the whole recorded run.
// ---------------------------------------------------------------------------

#[test]
fn a_refused_password_is_its_own_class_and_never_a_transport_failure() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        wire::WELL_KNOWN,
        Response {
            status: 401,
            headers: vec![],
            body: Vec::new(),
        },
    );
    let j = jmap(r);
    let e = j.session().unwrap_err();
    assert_eq!(e, JmapError::CredentialRejected);
    assert_eq!(j.classify(&e), Failure::CredentialRefused);
    // And the opposite: an unreachable server or an unparseable answer never asks for a
    // password.
    assert_eq!(
        j.classify(&JmapError::Transport(TransportError::Transient)),
        Failure::Transient
    );
    assert_eq!(
        j.classify(&JmapError::Refusal(Refusal::Malformed("a captive portal"))),
        Failure::Transient
    );
}

#[test]
fn a_replaced_password_is_the_one_the_next_request_carries() {
    let j = jmap(discovered());
    j.present_credential("a-new-password");
    j.session().unwrap();
    use base64::Engine as _;
    let t = j.transport();
    let header = t.0.header_of(0, "authorization").unwrap().to_owned();
    assert_eq!(
        header,
        format!(
            "Basic {}",
            base64::engine::general_purpose::STANDARD.encode("admin:a-new-password")
        )
    );
}

#[test]
fn a_throttle_reaches_the_scheduler_carrying_the_servers_own_number() {
    let mut r = discovered();
    r.fail_nth(
        "GET",
        SESSION_PATH,
        0,
        TransportError::Throttled {
            retry_after_millis: 9_000,
        },
    );
    let j = jmap(r);
    let e = j.session().unwrap_err();
    assert_eq!(
        j.classify(&e),
        Failure::Throttled {
            retry_after_millis: 9_000
        }
    );
}

#[test]
fn a_user_name_basic_authentication_cannot_carry_is_refused_before_anything_is_sent() {
    let j = Jmap::new(Keyed(discovered()), origin(), "a:b", PASSWORD);
    assert!(matches!(j.session(), Err(JmapError::Unsupported(_))));
    assert!(asked(&j).is_empty());
}

/// The recorded session's change stream, as the adapter asks for it (#176).
const STREAM: &str = "/jmap/eventsource/?types=Email&closeafter=state&ping=0";

#[test]
fn the_doorbell_holds_the_session_s_stream_and_rings_on_a_change() {
    let mut r = discovered();
    r.on(
        "GET",
        STREAM,
        b"event: state\ndata: {\"@type\":\"StateChange\",\"changed\":{}}\n\n",
    );
    let j = jmap(r);
    assert_eq!(j.watch(&[inbox()]), Ok(()));
    let t = j.transport();
    let at =
        t.0.performed
            .iter()
            .position(|e| e.target == STREAM)
            .unwrap();
    // Held for L-40 rather than the transport's short timeout, and asked for as a stream.
    assert_eq!(t.0.held[at], Some(sift_foundation::limits::L40_STREAM_HOLD));
    assert_eq!(t.0.header_of(at, "accept"), Some("text/event-stream"));
    assert!(t.0.header_of(at, "authorization").is_some());
}

#[test]
fn a_stream_that_ends_without_a_change_or_is_refused_does_not_ring() {
    // Ended with only a keep-alive: not a change, and transient — the poll carries on.
    let mut r = discovered();
    r.on("GET", STREAM, b"event: ping\ndata: {}\n\n");
    let j = jmap(r);
    let e = j.watch(&[inbox()]).unwrap_err();
    assert_eq!(j.classify(&e), Failure::Transient);

    // The hold ran out: the transport's unknown outcome.
    let mut r = discovered();
    r.fail_nth("GET", STREAM, 0, TransportError::Unknown(Stage::Answer));
    let j = jmap(r);
    let e = j.watch(&[inbox()]).unwrap_err();
    assert_eq!(j.classify(&e), Failure::Unknown);

    // A server that refuses the stream has settled it.
    let mut r = discovered();
    r.respond(
        "GET",
        STREAM,
        Response {
            status: 404,
            headers: Vec::new(),
            body: Vec::new(),
        },
    );
    let j = jmap(r);
    let e = j.watch(&[inbox()]).unwrap_err();
    assert_eq!(j.classify(&e), Failure::Permanent);
}

#[test]
fn a_session_with_no_stream_refuses_the_doorbell_rather_than_quietly_succeeding() {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session.as_object_mut().unwrap().remove("eventSourceUrl");
    let j = jmap(discovered_with(&serde_json::to_vec(&session).unwrap()));
    let e = j.watch(&[inbox()]).unwrap_err();
    assert!(matches!(e, JmapError::Unsupported(_)), "{e:?}");
    assert_eq!(j.classify(&e), Failure::Permanent);
    // Discovery only: nothing was asked of a stream the session does not name.
    assert!(asked(&j).iter().all(|(_, path, _)| path != STREAM));
}

#[test]
fn the_whole_recorded_run_never_declares_submission_or_names_a_sending_method() {
    // Add, walk, fetch, read, sync, search, mutate and destroy — the recorded session end to
    // end — and then every request it made, checked for the one capability Sift never asks for.
    let mut r = account(&[
        WALK,
        ENVELOPES,
        STRUCTURE,
        CHANGES_ARRIVAL,
        ENVELOPES_ARRIVAL,
        CHANGES_QUIET,
        SEARCH,
        SEARCH_LOCATION,
        SET,
        DESTROY,
    ]);
    let html = "ch2daedkcp9edulwckus2yz17qpww0wob0gdry0sx9gniyebwqzip333333q1aab9ibtw";
    r.on(
        "GET",
        &wire::download_target(
            "/jmap/download/{accountId}/{blobId}/{name}?accept={type}",
            ACCOUNT,
            html,
        ),
        PART_HTML,
    );
    let j = jmap(r);
    j.enumerate_folders().unwrap();
    let walk = j.delta(&inbox(), None).unwrap();
    j.fetch_envelopes(&ids_of(&["maaaaad", "eaaaaac", "eaaaaab"]))
        .unwrap();
    let m1 = RemoteMessageId("eaaaaab".into());
    j.structure(&m1).unwrap();
    assert_eq!(j.fetch_part(&m1, html).unwrap(), PART_HTML);
    let arrival = j.delta(&inbox(), Some(&walk.next)).unwrap();
    j.fetch_envelopes(&ids_of(&["uaaaaaf", "maaaaad"])).unwrap();
    let quiet = j.delta(&inbox(), Some(&arrival.next)).unwrap();
    assert!(quiet.changes.is_empty());
    j.search(&[SearchTerm::Word("numbat".into())], 50).unwrap();
    j.search(
        &[
            SearchTerm::Location("archive".into()),
            SearchTerm::Unread(false),
        ],
        50,
    )
    .unwrap();
    j.apply(&[
        mutation("eaaaaab", Operation::Archive),
        mutation("uaaaaaf", Operation::SetRead(true)),
        mutation("maaaaad", Operation::AddTag("receipts".into())),
        mutation("qaaaaae", Operation::DeleteToTrash),
        mutation("zzzzzzz", Operation::SetFlagged(true)),
    ])
    .unwrap();
    j.apply(&[
        mutation("qaaaaae", Operation::PermanentlyDelete),
        mutation("zzzzzzz", Operation::PermanentlyDelete),
    ])
    .unwrap();

    let t = j.transport();
    assert!(t.0.performed.len() > 10);
    for (exchange, body) in t.0.performed.iter().zip(&t.0.bodies) {
        let text = String::from_utf8_lossy(body);
        assert!(!text.contains(wire::SUBMISSION), "{text}");
        assert!(
            !text.contains("EmailSubmission") && !text.contains("Identity/"),
            "{text}"
        );
        // Every request went to a path on the one origin the adapter was given.
        assert!(exchange.target.starts_with('/'), "{}", exchange.target);
        if exchange.verb == "POST" {
            let value: Value = serde_json::from_slice(body).unwrap();
            assert_eq!(value["using"], json!(wire::USING));
        }
    }
}

#[test]
fn the_replay_harness_is_not_on_anybodys_data_plan() {
    assert_eq!(jmap(account(&[])).wire_bytes(), (0, 0));
}

// ---------------------------------------------------------------------------
// D-89: the address of the mailbox the session reaches.
// ---------------------------------------------------------------------------

/// The recorded session, stating `username` as the credential's user name.
fn session_for(username: &str) -> Vec<u8> {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session["username"] = json!(username);
    serde_json::to_vec(&session).unwrap()
}

#[test]
fn the_mailbox_address_is_the_sessions_user_name_and_costs_only_discovery() {
    let mut r = discovered_with(&session_for("someone@example.test"));
    wire::record(&mut r, API, MAILBOXES).unwrap();
    let j = jmap(r);
    assert_eq!(
        j.mailbox_address(),
        Ok(Some("someone@example.test".to_owned()))
    );
    let discovery: Vec<(String, String)> = asked(&j)
        .into_iter()
        .map(|(verb, path, _)| (verb, path))
        .collect();
    assert_eq!(
        discovery,
        [
            ("GET".to_owned(), wire::WELL_KNOWN.to_owned()),
            ("GET".to_owned(), SESSION_PATH.to_owned()),
        ]
    );
    // The session is held: the sync that follows sign-in does not discover it again.
    j.enumerate_folders().unwrap();
    let after = asked(&j);
    assert_eq!(after.len(), 3, "{after:?}");
    assert_eq!(after[2].1, API);
}

#[test]
fn a_user_name_that_is_not_an_address_leaves_the_address_unknown() {
    // The recorded server signs in by a bare name. Two servers' `admin` are not one mailbox,
    // so it corroborates nothing.
    assert_eq!(jmap(discovered()).mailbox_address(), Ok(None));
    for name in ["", "  ", "@example.test", "someone@", "a@b@example.test"] {
        assert_eq!(
            jmap(discovered_with(&session_for(name))).mailbox_address(),
            Ok(None),
            "{name:?}"
        );
    }
}

#[test]
fn a_session_that_omits_the_user_name_leaves_the_address_unknown() {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session.as_object_mut().unwrap().remove("username");
    let j = jmap(discovered_with(&serde_json::to_vec(&session).unwrap()));
    assert_eq!(j.mailbox_address(), Ok(None));
}

#[test]
fn a_refused_password_leaves_the_mailbox_address_a_failure_the_caller_can_read_as_unknown() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        wire::WELL_KNOWN,
        Response {
            status: 401,
            headers: vec![],
            body: Vec::new(),
        },
    );
    assert_eq!(
        jmap(r).mailbox_address(),
        Err(JmapError::CredentialRejected)
    );
}

#[test]
fn the_user_name_is_not_in_the_sessions_debug_line() {
    let session = jmap(discovered_with(&session_for("someone@example.test")))
        .session()
        .unwrap();
    assert!(!format!("{session:?}").contains("someone"));
}
