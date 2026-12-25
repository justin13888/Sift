//! D-65's fixture-and-replay corpus for this adapter.
//!
//! Every behaviour here is one nobody can arrange against a real provider on demand: a delta
//! link that has expired, a throttle on one element of a batch, a batch answered out of order,
//! a message that vanishes between the delta and the fetch — and the one this adapter exists
//! to get right, **a move whose rejoin is ambiguous**.
//!
//! **The fixtures carry no real mail.** NFR-22 reaches the test tree: every address is under
//! `example.invalid`, every subject and preview is invented, and every identifier is shaped
//! like the provider's without being one.

use sift_graph::adapter::Position;
use sift_graph::{Departed, Graph, MoveOutcome, rejoin, wire};
use sift_provider::adapter::{
    Adapter, AuthenticationReport, Change, Cursor, Envelope, Failure, MutationOutcome,
    OpenedHeaders, Operation, Provenance, RemoteFolderId, RemoteMessageId, SearchTerm, SpecialUse,
    WireMutation,
};
use sift_provider::transport::{Replay, Response, Stage, TransportError};
use sift_provider::unsubscribe::UnsubscribeReport;

mod account;
mod fetch;
mod folders;
mod invitation;
mod mutation;
mod search;
mod sync;

const FOLDERS_1: &[u8] = include_bytes!("../../fixtures/folders-page-1.json");
const FOLDERS_2: &[u8] = include_bytes!("../../fixtures/folders-page-2.json");
const CHILD_FOLDERS: &[u8] = include_bytes!("../../fixtures/child-folders.json");
const WELL_KNOWN: &[u8] = include_bytes!("../../fixtures/well-known.json");
const DELTA_1: &[u8] = include_bytes!("../../fixtures/delta-backfill-1.json");
const DELTA_2: &[u8] = include_bytes!("../../fixtures/delta-backfill-2.json");
const DELTA_QUIET: &[u8] = include_bytes!("../../fixtures/delta-quiet.json");
const DELTA_LIVE: &[u8] = include_bytes!("../../fixtures/delta-live.json");
const DELTA_EXPIRED: &[u8] = include_bytes!("../../fixtures/delta-expired.json");
const ENVELOPES_1: &[u8] = include_bytes!("../../fixtures/envelopes-backfill-1.json");
const ENVELOPES_2: &[u8] = include_bytes!("../../fixtures/envelopes-backfill-2.json");
const ENVELOPES_LIVE: &[u8] = include_bytes!("../../fixtures/envelopes-live.json");
const ENVELOPES_BEFORE_MOVE: &[u8] = include_bytes!("../../fixtures/envelopes-before-move.json");
const ENVELOPES_AFTER_MOVE: &[u8] = include_bytes!("../../fixtures/envelopes-after-move.json");
const INBOX_MOVED_OUT: &[u8] = include_bytes!("../../fixtures/delta-inbox-moved-out.json");
const ARCHIVE_MOVED_IN: &[u8] = include_bytes!("../../fixtures/delta-archive-moved-in.json");
const ATTACHMENTS: &[u8] = include_bytes!("../../fixtures/attachments.json");
const BODY: &[u8] = include_bytes!("../../fixtures/body.json");
const INVITATION: &[u8] = include_bytes!("../../fixtures/invitation.json");

const BATCH: &str = "/v1.0/$batch";
const DELTA_BASE: &str = "/v1.0/me/mailFolders/AAMk-inbox/messages/delta";

fn inbox() -> RemoteFolderId {
    RemoteFolderId("AAMk-inbox".into())
}

fn archive() -> RemoteFolderId {
    RemoteFolderId("AAMk-archive".into())
}

fn id(s: &str) -> RemoteMessageId {
    RemoteMessageId(s.into())
}

fn graph(replay: Replay) -> Graph<Replay> {
    Graph::new(replay, "an-access-token")
}

fn start(folder: &RemoteFolderId) -> String {
    wire::rooted(&wire::delta_target(folder))
}

fn status(code: u16, body: &[u8]) -> Response {
    Response {
        status: code,
        headers: vec![],
        body: body.to_vec(),
    }
}

/// A batch answer built inline, for the shapes too small to be worth a file.
fn batch_answer(items: &[(usize, u16, serde_json::Value)]) -> Vec<u8> {
    let responses: Vec<serde_json::Value> = items
        .iter()
        .map(|(index, code, body)| {
            serde_json::json!({ "id": index.to_string(), "status": code, "body": body })
        })
        .collect();
    serde_json::to_vec(&serde_json::json!({ "responses": responses })).unwrap()
}

/// The requests inside every batch the adapter sent, as `(method, url, body)`.
fn batches_sent(g: &Graph<Replay>) -> Vec<Vec<(String, String, serde_json::Value)>> {
    let r = g.transport();
    r.performed
        .iter()
        .zip(r.bodies.iter())
        .filter(|(e, _)| e.verb == "POST" && e.target == BATCH)
        .map(|(_, body)| {
            let value: serde_json::Value = serde_json::from_slice(body).unwrap();
            value["requests"]
                .as_array()
                .unwrap()
                .iter()
                .map(|q| {
                    (
                        q["method"].as_str().unwrap().to_owned(),
                        q["url"].as_str().unwrap().to_owned(),
                        q.get("body").cloned().unwrap_or_default(),
                    )
                })
                .collect()
        })
        .collect()
}

/// Every request the adapter performed, as `VERB target`.
fn wire_log(g: &Graph<Replay>) -> Vec<String> {
    g.transport()
        .performed
        .iter()
        .map(|e| format!("{} {}", e.verb, e.target))
        .collect()
}

fn with_folders(r: &mut Replay) {
    r.on("GET", &wire::rooted(&wire::folders_target()), FOLDERS_1);
    r.on(
        "GET",
        "/v1.0/me/mailFolders?$select=id,displayName,parentFolderId,childFolderCount&$top=100&$skip=4",
        FOLDERS_2,
    );
    r.on(
        "GET",
        &wire::rooted(&wire::child_folders_target("AAMk-projects")),
        CHILD_FOLDERS,
    );
}

fn live_cursor() -> Cursor {
    Position {
        live: true,
        link: format!("{DELTA_BASE}?$deltatoken=round1"),
    }
    .encode()
}
