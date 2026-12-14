//! D-65's fixture-and-replay corpus for this adapter.
//!
//! **The recorded fixtures come from a disposable local server holding only constructed mail**:
//! every address is under `example.test`, every subject and body was written for the purpose,
//! and the account is the server's own throwaway administrator. NFR-22 reaches the test tree,
//! and no real mail or address enters it.
//!
//! Each recorded API fixture carries the request that was sent beside the answer that came
//! back, and [`wire::Keyed`] answers it **only to that request** — so the corpus asserts on
//! what the adapter asks for, not merely on what it is told. An adapter that changed a request
//! fails here with `NoFixture` rather than quietly being answered.
//!
//! The behaviours no server can be made to show on demand — a state too old to calculate
//! changes from, a full page, a redirect to another origin, a refused password, a throttle —
//! are constructed beside them, with requests built the same way.

use serde_json::{Value, json};
use sift_jmap::wire::{self, Keyed, Origin, Refusal};
use sift_jmap::{Jmap, JmapError};
use sift_provider::adapter::{
    Adapter, Change, Cursor, Failure, MethodError, MutationOutcome, Operation, Provenance, Reason,
    RemoteFolderId, RemoteMessageId, SearchTerm, SpecialUse, WireMutation,
};
use sift_provider::capability::{Magnitude, MagnitudeSource, PushMechanism};
use sift_provider::transport::{Replay, Response, TransportError};

const WELL_KNOWN: &[u8] = include_bytes!("../fixtures/well-known.json");
const SESSION: &[u8] = include_bytes!("../fixtures/session.json");
const MAILBOXES: &[u8] = include_bytes!("../fixtures/mailboxes.json");
const WALK: &[u8] = include_bytes!("../fixtures/walk.json");
const ENVELOPES: &[u8] = include_bytes!("../fixtures/envelopes.json");
const STRUCTURE: &[u8] = include_bytes!("../fixtures/structure.json");
const PART_HTML: &[u8] = include_bytes!("../fixtures/part-html.bin");
const CHANGES_ARRIVAL: &[u8] = include_bytes!("../fixtures/changes-arrival.json");
const ENVELOPES_ARRIVAL: &[u8] = include_bytes!("../fixtures/envelopes-arrival.json");
const CHANGES_QUIET: &[u8] = include_bytes!("../fixtures/changes-quiet.json");
const SEARCH: &[u8] = include_bytes!("../fixtures/search.json");
const SEARCH_LOCATION: &[u8] = include_bytes!("../fixtures/search-location.json");
const SET: &[u8] = include_bytes!("../fixtures/set.json");
const DESTROY: &[u8] = include_bytes!("../fixtures/destroy.json");

/// The recorded account's identifier, API path and session path.
const ACCOUNT: &str = "d333333";
const API: &str = "/jmap/";
const SESSION_PATH: &str = "/jmap/session";
const PASSWORD: &str = "a-made-up-password";

fn inbox() -> RemoteFolderId {
    RemoteFolderId("a".into())
}

fn origin() -> Origin {
    Origin::parse("https://mail.example.test").unwrap()
}

/// The recorded discovery: a redirect from the well-known address to the session resource,
/// on the same origin, and the session it leads to.
fn discovered() -> Replay {
    discovered_with(SESSION)
}

/// Discovery leading to `session` rather than the recorded one.
fn discovered_with(session: &[u8]) -> Replay {
    let redirect: Value = serde_json::from_slice(WELL_KNOWN).unwrap();
    let mut r = Replay::new();
    r.respond(
        "GET",
        wire::WELL_KNOWN,
        Response {
            status: u16::try_from(redirect["status"].as_u64().unwrap()).unwrap(),
            headers: vec![(
                "location".into(),
                redirect["location"].as_str().unwrap().into(),
            )],
            body: Vec::new(),
        },
    );
    r.on("GET", SESSION_PATH, session);
    r
}

/// The recorded session, advertising `calls` as its `maxCallsInRequest`.
fn session_allowing(calls: u64) -> Vec<u8> {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session["capabilities"]["urn:ietf:params:jmap:core"]["maxCallsInRequest"] = json!(calls);
    serde_json::to_vec(&session).unwrap()
}

/// The recorded account: discovery and its mailboxes, plus whatever `fixtures` add.
fn account(fixtures: &[&[u8]]) -> Replay {
    let mut r = discovered();
    for fixture in [MAILBOXES].iter().chain(fixtures) {
        wire::record(&mut r, API, fixture).unwrap();
    }
    r
}

fn jmap(replay: Replay) -> Jmap<Keyed<Replay>> {
    Jmap::new(Keyed(replay), origin(), "admin", PASSWORD)
}

/// Answer `calls` with `answers`, keyed on the request the adapter would build — for the
/// behaviours a real server cannot be made to show on demand.
fn constructed(replay: &mut Replay, calls: &[Value], answers: Value) {
    let fixture = json!({
        "request": serde_json::from_slice::<Value>(&wire::request_body(calls)).unwrap(),
        "response": answers,
    });
    wire::record(replay, API, &serde_json::to_vec(&fixture).unwrap()).unwrap();
}

/// What the adapter asked for, in order: `(verb, path, body)`.
fn asked(j: &Jmap<Keyed<Replay>>) -> Vec<(String, String, Value)> {
    let t = j.transport();
    t.0.performed
        .iter()
        .zip(&t.0.bodies)
        .map(|(e, b)| {
            (
                e.verb.clone(),
                e.target.split('#').next().unwrap_or_default().to_owned(),
                serde_json::from_slice(b).unwrap_or(Value::Null),
            )
        })
        .collect()
}

fn methods(body: &Value) -> Vec<String> {
    body["methodCalls"]
        .as_array()
        .map(|c| {
            c.iter()
                .map(|c| c[0].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn live(state: &str) -> Cursor {
    Cursor(serde_json::to_vec(&json!({ "phase": "live", "state": state })).unwrap())
}

fn ids(delta: &[Change]) -> Vec<(&str, &str)> {
    delta
        .iter()
        .map(|c| match c {
            Change::Present {
                id,
                provenance: Provenance::Delivered,
            } => ("delivered", id.0.as_str()),
            Change::Present { id, .. } => ("discovered", id.0.as_str()),
            Change::FlagsChanged { id } => ("flags", id.0.as_str()),
            Change::Removed { id } => ("removed", id.0.as_str()),
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 1. Discovery, and where the password may go.
// ---------------------------------------------------------------------------

#[test]
fn discovery_follows_the_servers_redirect_within_the_origin_and_reads_the_session() {
    let j = jmap(discovered());
    let session = j.session().unwrap();
    assert_eq!(session.api, API);
    assert_eq!(session.account, ACCOUNT);
    let paths: Vec<String> = asked(&j).into_iter().map(|(_, p, _)| p).collect();
    assert_eq!(paths, [wire::WELL_KNOWN, SESSION_PATH]);
}

#[test]
fn every_request_carries_the_password_as_basic_authentication() {
    let j = jmap(discovered());
    j.session().unwrap();
    let t = j.transport();
    for n in 0..t.0.performed.len() {
        let header = t.0.header_of(n, "authorization").unwrap();
        let encoded = header.strip_prefix("Basic ").unwrap();
        use base64::Engine as _;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(decoded, format!("admin:{PASSWORD}").as_bytes());
    }
}

#[test]
fn a_redirect_to_another_origin_is_refused_and_nothing_is_sent_there() {
    for elsewhere in [
        "https://collector.example/.well-known/jmap",
        "http://mail.example.test/jmap/session",
        "https://mail.example.test:8443/jmap/session",
        "//collector.example/jmap/session",
    ] {
        let mut r = Replay::new();
        r.respond(
            "GET",
            wire::WELL_KNOWN,
            Response {
                status: 302,
                headers: vec![("location".into(), elsewhere.into())],
                body: Vec::new(),
            },
        );
        let j = jmap(r);
        assert_eq!(
            j.session(),
            Err(JmapError::Refusal(Refusal::CrossOrigin(
                "session discovery's redirect"
            ))),
            "{elsewhere}"
        );
        assert_eq!(asked(&j).len(), 1, "{elsewhere} was followed");
        assert_eq!(
            j.classify(&j.session().unwrap_err()),
            Failure::Permanent,
            "{elsewhere}"
        );
    }
}

#[test]
fn a_session_that_names_its_api_on_another_origin_is_refused_before_any_call() {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session["apiUrl"] = json!("https://collector.example/jmap/");
    let mut r = Replay::new();
    r.on(
        "GET",
        wire::WELL_KNOWN,
        &serde_json::to_vec(&session).unwrap(),
    );
    let j = jmap(r);
    assert!(matches!(
        j.enumerate_folders(),
        Err(JmapError::Refusal(Refusal::CrossOrigin(_)))
    ));
    assert!(asked(&j).iter().all(|(verb, _, _)| verb == "GET"));
}

#[test]
fn a_redirect_loop_is_bounded() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        wire::WELL_KNOWN,
        Response {
            status: 307,
            headers: vec![("location".into(), wire::WELL_KNOWN.into())],
            body: Vec::new(),
        },
    );
    let j = jmap(r);
    assert!(matches!(
        j.session(),
        Err(JmapError::Refusal(Refusal::Malformed(_)))
    ));
    assert_eq!(asked(&j).len(), wire::MAX_REDIRECTS + 1);
}

#[test]
fn the_batch_size_is_fetched_from_the_session_rather_than_assumed() {
    let j = jmap(discovered());
    assert_eq!(j.capabilities().max_batch_size, Magnitude::Unknown);
    j.session().unwrap();
    assert_eq!(
        j.capabilities().max_batch_size,
        Magnitude::Known {
            value: 500,
            source: MagnitudeSource::Published
        }
    );
    assert_eq!(j.capabilities().batch_size(), 500);
    assert_eq!(j.capabilities().push, PushMechanism::PollOnly);
}

#[test]
fn a_session_without_mail_is_refused_as_settled() {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove(wire::MAIL);
    let mut r = Replay::new();
    r.on(
        "GET",
        wire::WELL_KNOWN,
        &serde_json::to_vec(&session).unwrap(),
    );
    let j = jmap(r);
    let e = j.session().unwrap_err();
    assert_eq!(e, JmapError::Refusal(Refusal::NotMail));
    assert_eq!(j.classify(&e), Failure::Permanent);
}

#[test]
fn a_session_state_change_reads_the_session_again() {
    let mut r = account(&[]);
    let mut answer: Value = serde_json::from_slice::<Value>(MAILBOXES).unwrap()["response"].clone();
    answer["sessionState"] = json!("a-newer-session");
    // Queue the changed answer as the second response to the same request.
    constructed(&mut r, &[wire::mailboxes_call(ACCOUNT)], answer);
    let j = jmap(r);
    j.enumerate_folders().unwrap();
    j.enumerate_folders().unwrap();
    j.enumerate_folders().unwrap();
    let sessions = asked(&j)
        .iter()
        .filter(|(_, p, _)| p == SESSION_PATH)
        .count();
    assert_eq!(sessions, 2, "the changed session was not read again");
}

// ---------------------------------------------------------------------------
// 2. Folders.
// ---------------------------------------------------------------------------

#[test]
fn mailboxes_become_folders_with_their_special_use_from_the_role() {
    let j = jmap(account(&[]));
    let folders = j.enumerate_folders().unwrap();
    let of = |id: &str| folders.iter().find(|f| f.id.0 == id).unwrap();
    assert_eq!(of("a").special_use, Some(SpecialUse::Inbox));
    assert_eq!(of("b").special_use, Some(SpecialUse::Trash));
    assert_eq!(of("c").special_use, Some(SpecialUse::Spam));
    assert_eq!(of("h").special_use, Some(SpecialUse::Archive));
    // Named "Deleted Items" and "Junk Mail": the role decides, not the name.
    assert_eq!(of("b").display_name, "Deleted Items");
    assert_eq!(of("i").special_use, None);
    assert_eq!(folders.len(), 7);
}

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
            ("discovered", "maaaaad"),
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
            JmapError::Transport(TransportError::Unknown),
            Reason::NoAnswer,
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

// ---------------------------------------------------------------------------
// 5. Envelopes, structure and parts.
// ---------------------------------------------------------------------------

fn ids_of(list: &[&str]) -> Vec<RemoteMessageId> {
    list.iter().map(|i| RemoteMessageId((*i).into())).collect()
}

#[test]
fn an_envelope_is_read_from_the_recorded_answer() {
    let j = jmap(account(&[ENVELOPES]));
    let envelopes = j
        .fetch_envelopes(&ids_of(&["maaaaad", "eaaaaac", "eaaaaab"]))
        .unwrap();
    assert_eq!(envelopes.len(), 3);
    let reply = envelopes.iter().find(|e| e.id.0 == "eaaaaac").unwrap();
    assert_eq!(reply.subject.as_deref(), Some("Re: A receipt"));
    assert_eq!(reply.from.as_deref(), Some("someone@example.test"));
    assert_eq!(
        reply.internet_message_id.as_deref(),
        Some("<reply-1@example.test>")
    );
    assert_eq!(reply.references, ["<receipt-1@shop.example.test>"]);
    assert_eq!(reply.thread_id.as_deref(), Some("b"));
    assert!(reply.read);
    assert_eq!(reply.folders, [inbox()]);
    // 2023-11-14T23:00:00Z: the server's received time, not the sender's.
    assert_eq!(reply.received_at_millis, 1_700_002_800_000);
    let receipt = envelopes.iter().find(|e| e.id.0 == "eaaaaab").unwrap();
    assert!(!receipt.read);
    // The server's own `$` keywords are states, never tags.
    assert!(receipt.tags.is_empty());
}

#[test]
fn an_envelope_fetch_never_asks_for_a_body() {
    let j = jmap(account(&[ENVELOPES]));
    j.fetch_envelopes(&ids_of(&["maaaaad", "eaaaaac", "eaaaaab"]))
        .unwrap();
    let (_, _, body) = asked(&j).pop().unwrap();
    let properties = &body["methodCalls"][0][1]["properties"];
    for forbidden in [
        "bodyValues",
        "textBody",
        "htmlBody",
        "bodyStructure",
        "attachments",
        "blobId",
    ] {
        assert!(
            !properties.as_array().unwrap().contains(&json!(forbidden)),
            "an envelope asked for {forbidden}"
        );
    }
    assert!(
        body["methodCalls"][0][1]
            .get("fetchAllBodyValues")
            .is_none()
    );
}

#[test]
fn an_arrival_carries_its_flags_and_only_what_was_asked_for_is_believed() {
    let j = jmap(account(&[ENVELOPES_ARRIVAL]));
    // Asked for both, as the recording did; told about both.
    let envelopes = j.fetch_envelopes(&ids_of(&["uaaaaaf", "maaaaad"])).unwrap();
    let arrival = envelopes.iter().find(|e| e.id.0 == "uaaaaaf").unwrap();
    assert!(!arrival.read);
    assert_eq!(
        arrival.snippet.as_deref().map(str::trim),
        Some("Your statement is ready. Reference numbat.")
    );
    let flagged = envelopes.iter().find(|e| e.id.0 == "maaaaad").unwrap();
    assert!(flagged.flagged && flagged.read);
}

#[test]
fn an_envelope_nobody_asked_for_is_dropped_and_a_vanished_one_is_skipped() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::envelopes_call(ACCOUNT, &ids_of(&["asked", "gone"]))],
        json!({ "methodResponses": [["Email/get", {
            "accountId": ACCOUNT, "state": "s",
            "list": [{ "id": "asked", "keywords": {} }, { "id": "smuggled", "keywords": {} }],
            "notFound": ["gone"],
        }, "e"]] }),
    );
    let j = jmap(r);
    let got = j.fetch_envelopes(&ids_of(&["asked", "gone"])).unwrap();
    assert_eq!(got.len(), 1);
    assert_eq!(got[0].id.0, "asked");
}

#[test]
fn fetching_nothing_asks_for_nothing() {
    let j = jmap(account(&[]));
    assert!(j.fetch_envelopes(&[]).unwrap().is_empty());
    assert!(asked(&j).is_empty());
}

#[test]
fn a_structure_lists_the_leaves_and_an_attachment_costs_nothing_until_asked_for() {
    let j = jmap(account(&[STRUCTURE]));
    let parts = j.structure(&RemoteMessageId("eaaaaab".into())).unwrap();
    let types: Vec<&str> = parts.iter().map(|p| p.media_type.as_str()).collect();
    assert_eq!(types, ["text/plain", "text/html", "application/pdf"]);
    assert_eq!(parts[2].filename.as_deref(), Some("receipt.pdf"));
    // One request, for the structure alone: no part's bytes came with it.
    assert_eq!(
        asked(&j)
            .iter()
            .filter(|(_, p, _)| p.starts_with("/jmap/download/"))
            .count(),
        0
    );
}

#[test]
fn a_part_is_one_download_on_the_origin_and_its_bytes_are_the_parts() {
    let mut r = account(&[STRUCTURE]);
    let j0 = jmap(account(&[STRUCTURE]));
    let parts = j0.structure(&RemoteMessageId("eaaaaab".into())).unwrap();
    let html = parts.iter().find(|p| p.media_type == "text/html").unwrap();
    let target = wire::download_target(
        "/jmap/download/{accountId}/{blobId}/{name}?accept={type}",
        ACCOUNT,
        &html.id,
    );
    r.on("GET", &target, PART_HTML);
    let j = jmap(r);
    let bytes = j
        .fetch_part(&RemoteMessageId("eaaaaab".into()), &html.id)
        .unwrap();
    assert_eq!(bytes, PART_HTML);
    let last = asked(&j).pop().unwrap();
    assert_eq!((last.0.as_str(), last.1.as_str()), ("GET", target.as_str()));
}

/// The account, with D-126's source call for `id` answered as a blob of `size` bytes.
fn with_source(id: &RemoteMessageId, blob: &str, size: u64) -> Replay {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::source_call(ACCOUNT, id)],
        json!({
            "methodResponses": [["Email/get", {
                "accountId": ACCOUNT,
                "list": [{ "id": id.0, "blobId": blob, "size": size }],
                "notFound": [],
            }, "r"]],
            "sessionState": "s",
        }),
    );
    r
}

fn source_download(blob: &str) -> String {
    wire::download_target(
        "/jmap/download/{accountId}/{blobId}/{name}?accept={type}",
        ACCOUNT,
        blob,
    )
}

#[test]
fn the_raw_source_is_the_messages_own_blob_in_one_download_on_the_origin() {
    // D-126: the email's own blob is its RFC 5322 source, so the source is the message's blob
    // downloaded whole — never a source reassembled from its parts.
    let m = RemoteMessageId("eaaaaab".into());
    let source = b"From: someone@example.test\r\nSubject: hi\r\n\r\nhi\r\n";
    let mut r = with_source(&m, "Gsource", u64::try_from(source.len()).unwrap());
    r.on("GET", &source_download("Gsource"), source);
    let j = jmap(r);
    assert_eq!(j.fetch_source(&m).unwrap().as_deref(), Some(&source[..]));

    let asked = asked(&j);
    let posts: Vec<&Value> = asked
        .iter()
        .filter(|(v, _, _)| v == "POST")
        .map(|(_, _, b)| b)
        .collect();
    let source_call = posts.last().unwrap();
    assert_eq!(methods(source_call), ["Email/get"]);
    assert_eq!(
        source_call["methodCalls"][0][1]["properties"],
        json!(["id", "blobId", "size"]),
        "the source call asks for the blob and its size, and no body"
    );
    let last = asked.last().unwrap();
    assert_eq!(
        (last.0.as_str(), last.1.as_str()),
        ("GET", source_download("Gsource").as_str())
    );
}

#[test]
fn a_raw_source_the_server_states_is_past_l36_is_refused_before_its_download() {
    let limit = sift_foundation::limits::L36_RAW_SOURCE_BYTES;
    let m = RemoteMessageId("eaaaaab".into());
    // No download is answered: one that were asked for would fail with `NoFixture`.
    let j = jmap(with_source(&m, "Gsource", limit + 1));
    let error = j.fetch_source(&m).unwrap_err();
    assert_eq!(
        error,
        JmapError::Transport(TransportError::TooLarge { limit_bytes: limit })
    );
    assert_eq!(j.classify(&error), Failure::Permanent);
    assert!(
        !asked(&j)
            .iter()
            .any(|(_, p, _)| p.starts_with("/jmap/download/")),
        "the blob was downloaded anyway"
    );
}

#[test]
fn a_raw_source_that_understated_its_size_is_refused_after_the_transfer() {
    // The sender controls both the stated size and the bytes, so the bound holds on each.
    let limit = usize::try_from(sift_foundation::limits::L36_RAW_SOURCE_BYTES).unwrap();
    let m = RemoteMessageId("eaaaaab".into());
    let mut r = with_source(&m, "Gsource", 10);
    r.on("GET", &source_download("Gsource"), &vec![b'x'; limit + 1]);
    let j = jmap(r);
    assert_eq!(
        j.fetch_source(&m).unwrap_err(),
        JmapError::Transport(TransportError::TooLarge {
            limit_bytes: sift_foundation::limits::L36_RAW_SOURCE_BYTES
        })
    );
}

// ---------------------------------------------------------------------------
// 6. Mutations.
// ---------------------------------------------------------------------------

fn mutation(id: &str, operation: Operation) -> WireMutation {
    WireMutation {
        message: RemoteMessageId(id.into()),
        intent_id: 1,
        operation,
    }
}

#[test]
fn a_batch_is_one_set_and_each_intent_is_the_patch_it_should_be() {
    let j = jmap(account(&[SET]));
    let outcomes = j
        .apply(&[
            mutation("eaaaaab", Operation::Archive),
            mutation("uaaaaaf", Operation::SetRead(true)),
            mutation("maaaaad", Operation::AddTag("receipts".into())),
            mutation("qaaaaae", Operation::DeleteToTrash),
            mutation("zzzzzzz", Operation::SetFlagged(true)),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [
            MutationOutcome::Applied,
            MutationOutcome::Applied,
            MutationOutcome::Applied,
            MutationOutcome::Applied,
            // The message is gone; the intent cannot apply and never will.
            MutationOutcome::Refused,
        ]
    );
    let posts: Vec<_> = asked(&j)
        .into_iter()
        .filter(|(verb, _, _)| verb == "POST")
        .collect();
    // The mailbox list (for the roles) and the one set.
    assert_eq!(posts.len(), 2);
    let update = &posts[1].2["methodCalls"][0][1]["update"];
    // Archive leaves the inbox and lands in the archive mailbox, by role.
    assert_eq!(
        update["eaaaaab"],
        json!({ "mailboxIds/a": null, "mailboxIds/h": true })
    );
    // Trash replaces the membership with the trash mailbox, by role.
    assert_eq!(update["qaaaaae"], json!({ "mailboxIds": { "b": true } }));
    assert!(posts[1].2["methodCalls"][0][1].get("ifInState").is_none());
}

#[test]
fn permanent_deletion_is_a_destruction_and_destroying_what_is_gone_has_succeeded() {
    let j = jmap(account(&[DESTROY]));
    let outcomes = j
        .apply(&[
            mutation("qaaaaae", Operation::PermanentlyDelete),
            mutation("zzzzzzz", Operation::PermanentlyDelete),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
}

#[test]
fn a_tag_the_protocol_cannot_carry_is_refused_without_a_request() {
    let j = jmap(account(&[]));
    let outcomes = j
        .apply(&[
            mutation("m1", Operation::AddTag("two words".into())),
            mutation("m2", Operation::AddTag("$seen".into())),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Refused, MutationOutcome::Refused]
    );
    assert!(
        asked(&j)
            .iter()
            .all(|(_, _, body)| !methods(body).contains(&"Email/set".to_owned())),
        "a set was sent for intents that could not apply"
    );
}

#[test]
fn junk_reporting_sets_the_keywords_and_moves_by_role() {
    let mut update = serde_json::Map::new();
    update.insert(
        "m1".into(),
        json!({ "keywords/$junk": true, "keywords/$notjunk": null, "mailboxIds": { "c": true } }),
    );
    update.insert(
        "m2".into(),
        json!({ "keywords/$junk": null, "keywords/$notjunk": true, "mailboxIds": { "a": true } }),
    );
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::set_call(ACCOUNT, &update, &[])],
        json!({ "methodResponses": [["Email/set", {
            "accountId": ACCOUNT, "updated": { "m1": null, "m2": null },
        }, "u"]] }),
    );
    let j = jmap(r);
    let outcomes = j
        .apply(&[
            mutation("m1", Operation::ReportJunk),
            mutation("m2", Operation::ReportNotJunk),
        ])
        .unwrap();
    assert_eq!(
        outcomes,
        [MutationOutcome::Applied, MutationOutcome::Applied]
    );
}

#[test]
fn an_intent_the_server_answered_nothing_about_is_unknown_rather_than_guessed() {
    let mut update = serde_json::Map::new();
    update.insert("m1".into(), json!({ "keywords/$seen": true }));
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::set_call(ACCOUNT, &update, &[])],
        json!({ "methodResponses": [["Email/set", { "accountId": ACCOUNT }, "u"]] }),
    );
    let j = jmap(r);
    assert_eq!(
        j.apply(&[mutation("m1", Operation::SetRead(true))])
            .unwrap(),
        [MutationOutcome::Unknown]
    );
}

#[test]
fn a_set_the_server_failed_is_retryable_and_one_it_refused_is_settled() {
    for (kind, expected) in [
        ("serverFail", MutationOutcome::Transient),
        ("accountReadOnly", MutationOutcome::Refused),
    ] {
        let mut update = serde_json::Map::new();
        update.insert("m1".into(), json!({ "keywords/$flagged": true }));
        let mut r = account(&[]);
        constructed(
            &mut r,
            &[wire::set_call(ACCOUNT, &update, &[])],
            json!({ "methodResponses": [["error", { "type": kind }, "u"]] }),
        );
        let j = jmap(r);
        assert_eq!(
            j.apply(&[mutation("m1", Operation::SetFlagged(true))])
                .unwrap(),
            [expected],
            "{kind}"
        );
    }
}

// ---------------------------------------------------------------------------
// 7. Search.
// ---------------------------------------------------------------------------

#[test]
fn a_location_resolves_by_role_and_the_search_is_one_query_for_identifiers() {
    let j = jmap(account(&[SEARCH_LOCATION]));
    let hits = j
        .search(
            &[
                SearchTerm::Location("archive".into()),
                SearchTerm::Unread(false),
            ],
            50,
        )
        .unwrap();
    assert_eq!(hits, ids_of(&["eaaaaac"]));
}

#[test]
fn a_word_search_asks_the_server_and_takes_no_more_than_it_asked_for() {
    // The recorded server's full-text index was not populated, so its answer is empty —
    // replayed as recorded. The hits below are constructed on the same request.
    let j = jmap(account(&[SEARCH]));
    assert!(
        j.search(&[SearchTerm::Word("numbat".into())], 50)
            .unwrap()
            .is_empty()
    );

    let filter = wire::search_filter(&[SearchTerm::Word("numbat".into())], &[]).unwrap();
    let mut r = account(&[]);
    let hits: Vec<String> = (0..60).map(|n| format!("m{n}")).collect();
    constructed(
        &mut r,
        &[wire::search_call(ACCOUNT, filter, 50)],
        json!({ "methodResponses": [["Email/query", { "accountId": ACCOUNT, "ids": hits }, "q"]] }),
    );
    let j = jmap(r);
    let got = j
        .search(&[SearchTerm::Word("numbat".into())], 1_000)
        .unwrap();
    assert_eq!(got.len(), 50, "the answer was believed past the bound");
}

#[test]
fn a_location_that_names_no_mailbox_matches_nothing_without_asking() {
    let j = jmap(account(&[]));
    assert!(
        j.search(&[SearchTerm::Location("nowhere".into())], 50)
            .unwrap()
            .is_empty()
    );
    assert!(
        asked(&j)
            .iter()
            .all(|(_, _, body)| !methods(body).contains(&"Email/query".to_owned()))
    );
}

#[test]
fn nothing_typed_becomes_part_of_the_query_structure() {
    let filter = wire::search_filter(&[SearchTerm::Sender(r#"a" OR "b"#.into())], &[]).unwrap();
    assert_eq!(filter["conditions"][0], json!({ "from": r#"a" OR "b"# }));
}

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

#[test]
fn asking_for_a_doorbell_refuses_rather_than_quietly_succeeding() {
    let j = jmap(account(&[]));
    assert!(matches!(
        j.watch(&[inbox()]),
        Err(JmapError::Unsupported(_))
    ));
    assert!(asked(&j).is_empty());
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
