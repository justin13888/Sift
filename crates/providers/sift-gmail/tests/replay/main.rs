//! D-65's fixture-and-replay corpus for this adapter.
//!
//! `docs/build/verification.md` puts this harness in P0, before the adapters it tests, for a
//! reason that shows here: **every one of these behaviours is one nobody can arrange against
//! a real provider on demand.** A cursor that has fallen outside the retained history window,
//! a throttle, a message that vanishes between the delta and the fetch, a batch answered out
//! of order — each is a real failure mode, and each is a fixture.
//!
//! **The fixtures carry no real mail.** NFR-22 reaches the test tree: a corpus of real
//! addresses and subjects in a public repository is the disclosure the whole privacy posture
//! exists to prevent, arriving through the door nobody was watching.

use sift_gmail::{Gmail, GmailError, wire};
use sift_provider::adapter::{
    Adapter, Change, Cursor, Operation, Provenance, RemoteFolderId, RemoteMessageId, SearchTerm,
    SpecialUse, WireMutation,
};
use sift_provider::transport::{Exchange, Replay, Response, TransportError};
use sift_provider::unsubscribe::UnsubscribeReport;

mod account;
mod fetch;
mod folders;
mod mutation;
mod search;
mod shapes;
mod sync;

const PROFILE: &[u8] = include_bytes!("../../fixtures/profile.json");
const LABELS: &[u8] = include_bytes!("../../fixtures/labels.json");
const LIST_1: &[u8] = include_bytes!("../../fixtures/list-page-1.json");
const LIST_2: &[u8] = include_bytes!("../../fixtures/list-page-2.json");
const HISTORY_QUIET: &[u8] = include_bytes!("../../fixtures/history-quiet.json");
const HISTORY_ARRIVAL: &[u8] = include_bytes!("../../fixtures/history-arrival.json");
const HISTORY_EXPIRED: &[u8] = include_bytes!("../../fixtures/history-expired.json");
const STRUCTURE: &[u8] = include_bytes!("../../fixtures/structure.json");
const ATTACHMENT: &[u8] = include_bytes!("../../fixtures/attachment.json");

fn inbox() -> RemoteFolderId {
    RemoteFolderId("INBOX".into())
}

fn account() -> Replay {
    let mut r = Replay::new();
    r.on("GET", &wire::profile_target(), PROFILE);
    r.on("GET", &wire::labels_target(), LABELS);
    r
}

fn gmail(replay: Replay) -> Gmail<Replay> {
    Gmail::new(replay, "an-access-token")
}

fn live_cursor() -> Cursor {
    sift_gmail::adapter::Position {
        history: "1000".into(),
        backfill_page: None,
        backfilling: false,
        history_page: None,
    }
    .encode()
}

/// The transport, for assertions about what was asked rather than what came back.
fn replay_of(g: &Gmail<Replay>) -> core::cell::Ref<'_, Replay> {
    g.transport()
}

/// Every request the adapter performed, as `VERB target`.
fn wire_log(g: &Gmail<Replay>) -> Vec<String> {
    replay_of(g)
        .performed
        .iter()
        .map(|e| format!("{} {}", e.verb, e.target))
        .collect()
}
