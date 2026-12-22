//! The JMAP corpus — the adapter's own recorded exchanges, assembled into one mailbox.
//!
//! The same files `sift-jmap`'s replay tests read, so there is one scrubbed corpus for this
//! provider rather than two that drift. Every `POST` is answered **only to the request it was
//! recorded for**: the replay is handed to the adapter behind [`sift_jmap::wire::Keyed`], so an
//! adapter that changed what it asks fails loudly here as well as in its own suite.

use serde_json::{Value, json};
use sift_jmap::wire;
use sift_provider::transport::{Replay, Response};

const SESSION: &[u8] = include_bytes!("../../../sift-jmap/fixtures/session.json");
const MAILBOXES: &[u8] = include_bytes!("../../../sift-jmap/fixtures/mailboxes.json");
const WALK: &[u8] = include_bytes!("../../../sift-jmap/fixtures/walk.json");
const ENVELOPES: &[u8] = include_bytes!("../../../sift-jmap/fixtures/envelopes.json");
const CHANGES_ARRIVAL: &[u8] = include_bytes!("../../../sift-jmap/fixtures/changes-arrival.json");
const ENVELOPES_ARRIVAL: &[u8] =
    include_bytes!("../../../sift-jmap/fixtures/envelopes-arrival.json");
const CHANGES_QUIET: &[u8] = include_bytes!("../../../sift-jmap/fixtures/changes-quiet.json");
const STRUCTURE: &[u8] = include_bytes!("../../../sift-jmap/fixtures/structure.json");

/// The recorded account's identifier and API path.
const ACCOUNT: &str = "d333333";
const API: &str = "/jmap/";

/// The message the corpus's writes are about: the delta's one arrival, newest in the inbox.
const ARRIVAL: &str = "uaaaaaf";

/// The reply the delta finds moved to the archive mailbox.
const ARCHIVED: &str = "eaaaaac";

/// The newsletter the delta reports updated and still in the inbox: flagged, and untagged.
const UPDATED: &str = "maaaaad";

/// The tag the walk finds on [`UPDATED`] and the delta finds removed.
const NEWSLETTERS: &str = "Newsletters";

/// The recorded account, with `inbox`, `archive`, `trash` and `junk` role mailboxes.
///
/// It answers what adding and keeping an account asks, in the order it asks it: session
/// discovery, the mailbox list, the inbox's walk and its envelopes, a delta with one arrival
/// and two changes, and then quiet. The writes it answers are `Email/set`s on [`ARRIVAL`],
/// constructed beside the recordings: archived by role, put back in the inbox, which is what
/// undoing the archive asks for, marked read and unread, moved to the trash, destroyed,
/// moved to `Projects`, reported as junk and as not junk, and unflagged — and the archive of
/// the reply the delta reports archived.
#[must_use]
pub fn jmap() -> Replay {
    let mut r = discovery();
    recorded(&mut r, MAILBOXES);
    mail(&mut r);
    set(
        &mut r,
        json!({ "mailboxIds/a": null, "mailboxIds/h": true }),
        "sbj",
    );
    set(&mut r, json!({ "mailboxIds": { "a": true } }), "sbk");
    // FR-13's read state in both directions, which a dwell and the manual actions send (#309).
    set(&mut r, json!({ "keywords/$seen": true }), "sbl");
    set(&mut r, json!({ "keywords/$seen": null }), "sbm");
    // FR-13's two deletions (#311): to the trash role mailbox, and the destruction that
    // permanent delete is.
    set(&mut r, json!({ "mailboxIds": { "b": true } }), "sbn");
    destroy(&mut r, "sbo");
    // FR-13's move to a folder with no role (#312). Its undo is the move back to the inbox
    // above.
    set(&mut r, json!({ "mailboxIds": { "i": true } }), "sbp");
    // FR-39's report pair (#313): the junk keywords and the move to the junk role mailbox,
    // and their reverse back to the inbox, which is also what undoing the report sends.
    set(
        &mut r,
        json!({ "keywords/$junk": true, "keywords/$notjunk": null, "mailboxIds": { "c": true } }),
        "sbq",
    );
    set(
        &mut r,
        json!({ "keywords/$junk": null, "keywords/$notjunk": true, "mailboxIds": { "a": true } }),
        "sbr",
    );
    // FR-13's unflag of the arrival, which arrives flagged (#314).
    set(&mut r, json!({ "keywords/$flagged": null }), "sbs");
    // The archive of the reply the recorded delta reports in the archive mailbox (#330): a
    // session that archives it after the walk and syncs again meets a delta that agrees.
    set_on(
        &mut r,
        ARCHIVED,
        json!({ "mailboxIds/a": null, "mailboxIds/h": true }),
        "sbt",
    );
    r
}

/// The same account and mail as [`jmap`], over a mailbox list whose `Archive` and `Junk Mail`
/// carry **no role** — the shape a server that assigns only the roles it must presents.
///
/// Archive and junk reporting both branch on those roles, and no recording has the other
/// branch. It answers no write, because such an account sends none for either: archive
/// (#310) and a junk report (#313) are both refused there before any request.
#[must_use]
pub fn jmap_without_roles() -> Replay {
    let mut r = discovery();
    let mut mailboxes = parsed(MAILBOXES);
    if let Some(list) = mailboxes["response"]["methodResponses"][0][1]["list"].as_array_mut() {
        for mailbox in list {
            if matches!(mailbox["role"].as_str(), Some("archive" | "junk")) {
                mailbox["role"] = Value::Null;
            }
        }
    }
    recorded(&mut r, &bytes(&mailboxes));
    mail(&mut r);
    r
}

/// The same account and mail as [`jmap`], whose server refuses the archive: its `Email/set`
/// answers `notUpdated` with `forbidden` for [`ARRIVAL`] — D-38's case, a write Sift made that
/// the provider said no to in its own terms (#316).
#[must_use]
pub fn jmap_refusing() -> Replay {
    let mut r = discovery();
    recorded(&mut r, MAILBOXES);
    mail(&mut r);
    let mut update = serde_json::Map::new();
    update.insert(
        ARRIVAL.to_owned(),
        json!({ "mailboxIds/a": null, "mailboxIds/h": true }),
    );
    let request: Value = serde_json::from_slice(&wire::request_body(&[wire::set_call(
        ACCOUNT,
        &update,
        &[],
    )]))
    .unwrap_or_default();
    let fixture = json!({
        "request": request,
        "response": { "methodResponses": [["Email/set", {
            "accountId": ACCOUNT, "oldState": "sba", "newState": "sba",
            "notUpdated": { ARRIVAL: { "type": "forbidden" } },
        }, "u"]], "sessionState": "12a06551" },
    });
    recorded(&mut r, &bytes(&fixture));
    r
}

/// Session discovery: the well-known address redirects to the recorded session resource on the
/// same origin, as the server the fixtures were recorded from does. It is what FR-1's add flow
/// asks before an account is saved.
fn discovery() -> Replay {
    let mut r = Replay::new();
    r.respond(
        "GET",
        wire::WELL_KNOWN,
        Response {
            status: 307,
            headers: vec![("location".into(), "/jmap/session".into())],
            body: Vec::new(),
        },
    );
    r.on("GET", "/jmap/session", SESSION);
    r
}

/// The inbox's mail: the walk, its envelopes, a delta, then quiet, and the one message's
/// structure.
///
/// The envelope fetches are re-keyed on the request the application makes, which is not the
/// one the recordings were made with: it asks for what it does not hold **in identifier
/// order**, then for what it holds and the delta changed (#331). Each answer is cut to what was
/// asked.
fn mail(r: &mut Replay) {
    for fixture in [WALK, CHANGES_ARRIVAL, CHANGES_QUIET, STRUCTURE] {
        recorded(r, fixture);
    }
    // The walk finds the newsletter tagged, and the delta's refetch finds it flagged and the
    // tag gone: a keyword set and one removed in another client, which the delta has to bring
    // in (#331). The tag is constructed; the flag is the recording's own.
    let mut walked = parsed(ENVELOPES);
    if let Some(list) = walked["response"]["methodResponses"][0][1]["list"].as_array_mut() {
        for envelope in list.iter_mut().filter(|e| e["id"] == UPDATED) {
            envelope["keywords"][NEWSLETTERS] = json!(true);
        }
    }
    // The third is the mail held once the delta has settled, asked for again by an account
    // that begins recording attachment presence with it already held (#288): the walk's
    // envelopes, each the arrival's answer replaces where it has one.
    let arrival = parsed(ENVELOPES_ARRIVAL);
    let mut held = parsed(ENVELOPES);
    if let (Some(list), Some(arrived)) = (
        held["response"]["methodResponses"][0][1]["list"].as_array_mut(),
        arrival["response"]["methodResponses"][0][1]["list"].as_array(),
    ) {
        list.retain(|e| !arrived.iter().any(|a| a["id"] == e["id"]));
        list.extend(arrived.iter().cloned());
    }
    for (mut fixture, ids) in [
        (walked, &["eaaaaab", "eaaaaac", UPDATED][..]),
        (arrival, &[ARRIVAL, UPDATED][..]),
        (held, &["eaaaaab", UPDATED, ARRIVAL][..]),
    ] {
        fixture["request"]["methodCalls"][0][1]["ids"] = json!(ids);
        if let Some(list) = fixture["response"]["methodResponses"][0][1]["list"].as_array_mut() {
            list.retain(|envelope| envelope["id"].as_str().is_some_and(|id| ids.contains(&id)));
            // The arrival is delivered flagged, so there is a message the server flagged to
            // unflag (#314).
            for envelope in list.iter_mut().filter(|e| e["id"] == ARRIVAL) {
                envelope["keywords"]["$flagged"] = json!(true);
            }
        }
        recorded(r, &bytes(&fixture));
    }
}

/// An `Email/set` patching [`ARRIVAL`] with exactly `patch`, applied in full, moving the state
/// to `state`.
fn set(r: &mut Replay, patch: Value, state: &str) {
    set_on(r, ARRIVAL, patch, state);
}

/// An `Email/set` patching `message` with exactly `patch`, applied in full, moving the state
/// to `state`.
fn set_on(r: &mut Replay, message: &str, patch: Value, state: &str) {
    let mut update = serde_json::Map::new();
    update.insert(message.to_owned(), patch);
    let request: Value = serde_json::from_slice(&wire::request_body(&[wire::set_call(
        ACCOUNT,
        &update,
        &[],
    )]))
    .unwrap_or_default();
    let fixture = json!({
        "request": request,
        "response": { "methodResponses": [["Email/set", {
            "accountId": ACCOUNT, "oldState": "sba", "newState": state,
            "updated": { message: null },
        }, "u"]], "sessionState": "12a06551" },
    });
    recorded(r, &bytes(&fixture));
}

/// An `Email/set` destroying [`ARRIVAL`], answered as destroyed, moving the state to `state`.
fn destroy(r: &mut Replay, state: &str) {
    let request: Value = serde_json::from_slice(&wire::request_body(&[wire::set_call(
        ACCOUNT,
        &serde_json::Map::new(),
        &[ARRIVAL],
    )]))
    .unwrap_or_default();
    let fixture = json!({
        "request": request,
        "response": { "methodResponses": [["Email/set", {
            "accountId": ACCOUNT, "oldState": "sba", "newState": state,
            "destroyed": [ARRIVAL],
        }, "u"]], "sessionState": "12a06551" },
    });
    recorded(r, &bytes(&fixture));
}

/// Queue one exchange, answered only to its own request.
fn recorded(r: &mut Replay, fixture: &[u8]) {
    wire::record(r, API, fixture)
        .unwrap_or_else(|e| unreachable!("a committed fixture is not one: {e}"));
}

fn parsed(fixture: &[u8]) -> Value {
    serde_json::from_slice(fixture)
        .unwrap_or_else(|e| unreachable!("a committed fixture is not JSON: {e}"))
}

fn bytes(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap_or_default()
}
