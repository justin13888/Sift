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
use sift_provider::capability::{
    ArchiveSemantics, JunkReporting, Magnitude, MagnitudeSource, PushMechanism,
};
use sift_provider::transport::{Replay, Response, Stage, TransportError};
use sift_provider::unsubscribe::UnsubscribeReport;

mod account;
mod fetch;
mod folders;
mod mutation;
mod search;
mod session;
mod sync;

const WELL_KNOWN: &[u8] = include_bytes!("../../fixtures/well-known.json");
const SESSION: &[u8] = include_bytes!("../../fixtures/session.json");
const MAILBOXES: &[u8] = include_bytes!("../../fixtures/mailboxes.json");
const WALK: &[u8] = include_bytes!("../../fixtures/walk.json");
const ENVELOPES: &[u8] = include_bytes!("../../fixtures/envelopes.json");
const STRUCTURE: &[u8] = include_bytes!("../../fixtures/structure.json");
const PART_HTML: &[u8] = include_bytes!("../../fixtures/part-html.bin");
const CHANGES_ARRIVAL: &[u8] = include_bytes!("../../fixtures/changes-arrival.json");
const ENVELOPES_ARRIVAL: &[u8] = include_bytes!("../../fixtures/envelopes-arrival.json");
const CHANGES_QUIET: &[u8] = include_bytes!("../../fixtures/changes-quiet.json");
const SEARCH: &[u8] = include_bytes!("../../fixtures/search.json");
const SEARCH_LOCATION: &[u8] = include_bytes!("../../fixtures/search-location.json");
const SET: &[u8] = include_bytes!("../../fixtures/set.json");
const DESTROY: &[u8] = include_bytes!("../../fixtures/destroy.json");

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

fn ids_of(list: &[&str]) -> Vec<RemoteMessageId> {
    list.iter().map(|i| RemoteMessageId((*i).into())).collect()
}

fn mutation(id: &str, operation: Operation) -> WireMutation {
    WireMutation {
        message: RemoteMessageId(id.into()),
        intent_id: 1,
        operation,
    }
}
