//! Inboxes of [`BULK`] messages, for FR-17's bulk triage at a size that takes several batches
//! (#317).
//!
//! Constructed rather than recorded, under `example.test` like every other fixture here. The
//! recorded corpora hold three messages, and no selection of three reaches a second batch.
//!
//! Each provider's write is answered for **any** message the corpus holds, so a session can
//! select all of them and archive, mark, flag, move, tag or report them. The throttled form
//! answers the second write with a throttle carrying [`THROTTLE_MILLIS`], once.

use serde_json::{Value, json};
use sift_provider::transport::{Exchange, Replay, Request, Response, Transport, TransportError};

/// How many messages the bulk inboxes hold: more than two batches at either provider's
/// mutation size here, and not a multiple of it, so the last batch is a short one.
pub const BULK: usize = 120;

/// The delay the throttled form states — long enough that no session outlives it.
pub const THROTTLE_MILLIS: u64 = 3_600_000;

/// The JMAP server's per-call set limit in the bulk session, which is the mutation batch size
/// the adapter declares from it.
pub const JMAP_SET_LIMIT: usize = 50;

fn gmail_id(n: usize) -> String {
    format!("b{n:03}")
}

/// The Gmail bulk inbox. With `throttled`, the second label-change call is throttled.
#[must_use]
pub fn gmail_bulk(throttled: bool) -> Replay {
    use sift_gmail::wire;
    use sift_provider::adapter::{RemoteFolderId, RemoteMessageId};

    let inbox = RemoteFolderId("INBOX".into());
    let mut r = Replay::new();
    r.on(
        "GET",
        &wire::profile_target(),
        br#"{"emailAddress":"someone@example.test","historyId":"1000"}"#,
    );
    r.on(
        "GET",
        &wire::labels_target(),
        br#"{"labels":[
            {"id":"INBOX","name":"Inbox","type":"system"},
            {"id":"SENT","name":"Sent","type":"system"},
            {"id":"TRASH","name":"Trash","type":"system"},
            {"id":"SPAM","name":"Spam","type":"system"},
            {"id":"UNREAD","name":"UNREAD","type":"system"},
            {"id":"STARRED","name":"STARRED","type":"system"},
            {"id":"Label_11","name":"Receipts","type":"user"}
        ]}"#,
    );
    let listed: Vec<Value> = (1..=BULK)
        .rev()
        .map(|n| json!({ "id": gmail_id(n), "threadId": format!("t{n:03}") }))
        .collect();
    r.on(
        "GET",
        &wire::list_target(&inbox, None, 500),
        json!({ "messages": listed }).to_string().as_bytes(),
    );
    r.on(
        "GET",
        &wire::history_target("1000", &inbox, None, 500),
        br#"{"historyId":"1000"}"#,
    );
    // Every envelope in every answer: the adapter believes only what it asked for.
    r.respond("POST", &wire::batch_target(), gmail_envelopes());
    let answered = |status| Response {
        status,
        headers: vec![],
        body: vec![],
    };
    r.respond("POST", &wire::batch_modify_target(), answered(204));
    if throttled {
        r.fail_nth(
            "POST",
            &wire::batch_modify_target(),
            1,
            TransportError::Throttled {
                retry_after_millis: THROTTLE_MILLIS,
            },
        );
    }
    for n in 1..=BULK {
        let id = gmail_id(n);
        // A label change that names one message is the single-message call (#346).
        r.respond(
            "POST",
            &wire::modify_target(&RemoteMessageId(id.clone())),
            answered(204),
        );
        r.respond(
            "POST",
            &wire::trash_target(&RemoteMessageId(id.clone())),
            Response::ok(format!("{{\"id\":\"{id}\"}}").as_bytes()),
        );
    }
    r
}

fn gmail_envelopes() -> Response {
    let mut body = String::new();
    for n in 1..=BULK {
        let id = gmail_id(n);
        let received = 1_700_000_000_000_u64 + u64::try_from(n).unwrap_or(0) * 1_000;
        let payload = json!({
            "id": id, "threadId": format!("t{n:03}"), "labelIds": ["INBOX", "UNREAD"],
            "snippet": "a scrubbed snippet", "internalDate": received.to_string(),
            "sizeEstimate": 4096,
            "payload": { "headers": [
                { "name": "Subject", "value": format!("Bulk {n:03}") },
                { "name": "From", "value": "Someone <someone@example.test>" },
                { "name": "To", "value": "me@example.test" },
                { "name": "Date", "value": "Mon, 31 Aug 2026 12:34:56 +0000" },
                { "name": "Message-ID", "value": format!("<{id}@example.test>") },
            ]},
        });
        body.push_str("--answer\r\nContent-Type: application/http\r\n");
        body.push_str(&format!("Content-ID: <response-item-{n}>\r\n\r\n"));
        body.push_str("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n");
        body.push_str(&payload.to_string());
        body.push_str("\r\n\r\n");
    }
    body.push_str("--answer--\r\n");
    Response {
        status: 200,
        headers: vec![(
            "Content-Type".into(),
            "multipart/mixed; boundary=answer".into(),
        )],
        body: body.into_bytes(),
    }
}

/// A JMAP server holding the bulk inbox, answering each method call from what it asks rather
/// than from a recording: no recording names a hundred and twenty messages, and a set's
/// identifiers come in whatever order the queue batched them.
#[derive(Debug)]
pub struct JmapBulk {
    throttled: bool,
    sets: usize,
}

impl JmapBulk {
    /// With `throttled`, the second `Email/set` is answered with a throttle.
    #[must_use]
    pub const fn new(throttled: bool) -> Self {
        Self { throttled, sets: 0 }
    }

    fn calls(&mut self, body: &[u8]) -> Result<Response, TransportError> {
        let unanswered = |what: &str| TransportError::NoFixture(Exchange::new("POST", what));
        let request: Value =
            serde_json::from_slice(body).map_err(|_| unanswered("a body that is not JSON"))?;
        let mut responses = Vec::new();
        for call in request["methodCalls"].as_array().into_iter().flatten() {
            let (name, arguments, tag) = (&call[0], &call[1], &call[2]);
            let answer = match name.as_str().unwrap_or_default() {
                "Mailbox/get" => mailboxes(),
                // Every message is in the inbox, `a`, and nowhere else.
                "Email/query" => {
                    let ids: Vec<String> = if arguments["filter"]["inMailbox"] == "a" {
                        (1..=BULK).rev().map(jmap_id).collect()
                    } else {
                        Vec::new()
                    };
                    json!({ "accountId": ACCOUNT, "canCalculateChanges": true, "ids": ids,
                            "position": 0, "queryState": STATE })
                }
                "Email/get" => {
                    let list: Vec<Value> = arguments["ids"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter_map(|id| id.as_str().and_then(envelope))
                        .collect();
                    json!({ "accountId": ACCOUNT, "list": list, "notFound": [], "state": STATE })
                }
                "Email/changes" => {
                    let since = arguments["sinceState"].clone();
                    json!({ "accountId": ACCOUNT, "created": [], "destroyed": [],
                            "hasMoreChanges": false, "newState": since, "oldState": since,
                            "updated": [], "updatedProperties": null })
                }
                "Email/set" => {
                    self.sets += 1;
                    if self.throttled && self.sets == 2 {
                        return Err(TransportError::Throttled {
                            retry_after_millis: THROTTLE_MILLIS,
                        });
                    }
                    let updated: serde_json::Map<String, Value> = arguments["update"]
                        .as_object()
                        .into_iter()
                        .flatten()
                        .map(|(id, _)| (id.clone(), Value::Null))
                        .collect();
                    json!({ "accountId": ACCOUNT, "oldState": STATE, "newState": STATE,
                            "updated": updated,
                            "destroyed": arguments["destroy"].as_array().cloned().unwrap_or_default() })
                }
                other => return Err(unanswered(other)),
            };
            responses.push(json!([name, answer, tag]));
        }
        let document = json!({ "methodResponses": responses, "sessionState": SESSION_STATE });
        Ok(Response::ok(document.to_string().as_bytes()))
    }
}

impl Transport for JmapBulk {
    fn exchange(&mut self, request: &Request<'_>) -> Result<Response, TransportError> {
        let exchange = &request.exchange;
        match (exchange.verb.as_str(), exchange.target.as_str()) {
            ("GET", sift_jmap::wire::WELL_KNOWN) => Ok(Response {
                status: 307,
                headers: vec![("location".into(), "/jmap/session".into())],
                body: Vec::new(),
            }),
            ("GET", "/jmap/session") => Ok(Response::ok(session().as_bytes())),
            ("POST", API) => self.calls(request.body),
            _ => Err(TransportError::NoFixture(exchange.clone())),
        }
    }
}

const SESSION: &[u8] = include_bytes!("../../../sift-jmap/fixtures/session.json");
const MAILBOXES: &[u8] = include_bytes!("../../../sift-jmap/fixtures/mailboxes.json");
const ACCOUNT: &str = "d333333";
const API: &str = "/jmap/";
const STATE: &str = "say";
const SESSION_STATE: &str = "12a06551";

fn jmap_id(n: usize) -> String {
    format!("x{n:03}")
}

/// The recorded session, with the per-call set limit lowered to [`JMAP_SET_LIMIT`].
fn session() -> String {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap_or_default();
    if let Some(core) = session["capabilities"]["urn:ietf:params:jmap:core"].as_object_mut() {
        core.insert("maxObjectsInSet".into(), json!(JMAP_SET_LIMIT));
    }
    session.to_string()
}

/// The recorded mailbox list's answer: `a` is the inbox.
fn mailboxes() -> Value {
    let recorded: Value = serde_json::from_slice(MAILBOXES).unwrap_or_default();
    recorded["response"]["methodResponses"][0][1].clone()
}

/// One bulk message's envelope, unread in the inbox, or `None` for an identifier the inbox does
/// not hold.
fn envelope(id: &str) -> Option<Value> {
    let n: usize = id.strip_prefix('x')?.parse().ok()?;
    if !(1..=BULK).contains(&n) {
        return None;
    }
    let received = format!(
        "2023-11-{:02}T{:02}:{:02}:00Z",
        1 + n / 60,
        (n / 60) % 24,
        n % 60
    );
    Some(json!({
        "from": [{ "email": "someone@example.test", "name": "Someone" }],
        "header:Authentication-Results:asText:all": [],
        "header:List-Unsubscribe:asRaw:all": [],
        "id": id, "inReplyTo": null, "keywords": {}, "mailboxIds": { "a": true },
        "messageId": [format!("{id}@example.test")],
        "preview": "a scrubbed preview", "receivedAt": received, "references": null,
        "sentAt": received, "size": 276, "subject": format!("Bulk {n:03}"),
        "threadId": format!("t{id}"),
        "to": [{ "email": "someone@example.test", "name": null }],
    }))
}
