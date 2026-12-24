//! D-65's recorded exchanges, replayed instead of reached.
//!
//! **Scrubbed** — there is no real address, subject or body here. NFR-22 reaches the test
//! tree: a corpus of real addresses and subjects in a public repository is the disclosure the
//! whole privacy posture exists to prevent, arriving through the door nobody was watching.
//!
//! This lives beside the register rather than in a shell because it is what a shell is handed,
//! not something a shell builds. `docs/build/verification.md` puts the fixture harness in P0
//! **before the adapters it tests**.

use sift_provider::transport::{Replay, Response};

mod bulk;
mod jmap;

pub use self::bulk::{BULK, JMAP_SET_LIMIT, JmapBulk, THROTTLE_MILLIS, gmail_bulk};
pub use self::jmap::{jmap, jmap_refusing, jmap_without_roles};

/// The Gmail corpus.
#[must_use]
pub fn gmail() -> Replay {
    gmail_over(false, false, false)
}

/// The Gmail corpus with `A receipt` (`m1`) carrying the user label `Receipts` (#312).
///
/// The label is on `m1` in the backfill's two envelope fetches and gone from the delta's,
/// which refetches `m1` for its read-state change. So a session that removes the tag, flushes
/// and syncs again sees the provider report it gone.
#[must_use]
pub fn gmail_tagged() -> Replay {
    gmail_over(true, false, false)
}

/// The Gmail corpus, whose server refuses every label change with 404 — a message deleted in
/// the web client a moment before the flush. D-38's case: a write Sift made that the provider
/// said no to in its own terms (#316).
#[must_use]
pub fn gmail_refusing() -> Replay {
    gmail_over(false, true, false)
}

/// The Gmail corpus after the archived `Last year's statement` (`m5`) was deleted in the web
/// client: its envelope is answered 404 in every batch. A store that held it from a search
/// re-checks it here and lets it go (D-129, #130).
#[must_use]
pub fn gmail_vanished() -> Replay {
    gmail_over(false, false, true)
}

fn gmail_over(tagged: bool, refusing: bool, vanished: bool) -> Replay {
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
        // A category label listed **before** the inbox, as the provider lists them: an inbox
        // tab is a place of its own, and real inbox mail almost always carries one beside
        // `INBOX`, so a message here is in more than one location.
        br#"{"labels":[
            {"id":"CATEGORY_UPDATES","name":"CATEGORY_UPDATES","type":"system"},
            {"id":"INBOX","name":"Inbox","type":"system"},
            {"id":"SENT","name":"Sent","type":"system"},
            {"id":"TRASH","name":"Trash","type":"system"},
            {"id":"SPAM","name":"Spam","type":"system"},
            {"id":"UNREAD","name":"UNREAD","type":"system"},
            {"id":"STARRED","name":"STARRED","type":"system"},
            {"id":"Label_11","name":"Receipts","type":"user"}
        ]}"#,
    );
    // Two pages, so a resumed backfill is drivable.
    r.on(
        "GET",
        &wire::list_target(&inbox, None, 500),
        br#"{"messages":[{"id":"m1","threadId":"t1"},{"id":"m2","threadId":"t1"}],"nextPageToken":"p2"}"#,
    );
    r.on(
        "GET",
        &wire::list_target(&inbox, Some("p2"), 500),
        br#"{"messages":[{"id":"m3","threadId":"t2"}]}"#,
    );
    // The delta: one arrival, one read-state change, one departure.
    r.on(
        "GET",
        &wire::history_target("1000", &inbox, None, 500),
        br#"{"history":[
            {"id":"1001","messagesAdded":[{"message":{"id":"m4","threadId":"t3","labelIds":["INBOX","UNREAD"]}}]},
            {"id":"1002","labelsRemoved":[{"message":{"id":"m1","threadId":"t1"},"labelIds":["UNREAD"]}]},
            {"id":"1003","labelsRemoved":[{"message":{"id":"m2","threadId":"t1"},"labelIds":["INBOX"]}]}
        ],"historyId":"1003"}"#,
    );
    // And then quiet, so a second sync is a no-op rather than a repeat.
    r.on(
        "GET",
        &wire::history_target("1003", &inbox, None, 500),
        br#"{"historyId":"1003"}"#,
    );

    let envelopes: &[(&str, &str, &str, u64, bool)] = &[
        ("m1", "t1", "A receipt", 1_700_000_001_000, false),
        ("m2", "t1", "Re: A receipt", 1_700_000_002_000, true),
        ("m3", "t2", "A newsletter", 1_700_000_003_000, true),
        ("m4", "t3", "Something new", 1_700_000_004_000, false),
        // Archived long ago, so no folder lists it and no backfill reaches it: only a
        // server-side search finds it, by a word in a body nobody has opened — FR-21.
        ("m5", "t5", "Last year's statement", 1_690_000_000_000, true),
    ];
    // FR-21: the provider's own search, for a word that is in m5's body and nowhere in any
    // envelope. It also names m2, which the store already holds, so the merge has a row to
    // deduplicate to.
    r.on(
        "GET",
        &wire::search_target("\"quokka\"", 50),
        br#"{"messages":[{"id":"m5","threadId":"t5"},{"id":"m2","threadId":"t1"}],"resultSizeEstimate":2}"#,
    );
    // And for a word only the newsletter, which is in its inbox tab, holds. A search is what
    // records every location a message is in, in the order the provider lists them, so a search before the
    // walk is how the newsletter comes to be held in its tab as well as the inbox (#315).
    r.on(
        "GET",
        &wire::search_target("\"pelican\"", 50),
        br#"{"messages":[{"id":"m3","threadId":"t2"}],"resultSizeEstimate":1}"#,
    );
    // And for attachment presence, which sync does not record: m1 (held, never opened) and the
    // archived m5 both carry one.
    r.on(
        "GET",
        &wire::search_target("has:attachment", 50),
        br#"{"messages":[{"id":"m1","threadId":"t1"},{"id":"m5","threadId":"t5"}],"resultSizeEstimate":2}"#,
    );
    for (id, thread, subject, received, read) in envelopes {
        r.on(
            "GET",
            &wire::structure_target(&RemoteMessageId((*id).into())),
            structure(id).as_bytes(),
        );
        // D-126's whole-message form, asked for only by FR-9's raw view.
        r.on(
            "GET",
            &wire::source_target(&RemoteMessageId((*id).into())),
            source(id).as_bytes(),
        );
        let _ = (thread, subject, received, read);
    }
    // The batch endpoint answers with a multipart document, **out of order on purpose**: the
    // provider does not promise order, and matching on position would attach one message's
    // subject to another's identifier.
    //
    // It answers with every envelope regardless of what was asked for, which is the second
    // thing this fixture is checking. An adapter that believed an answer it did not request
    // would insert messages the delta never listed, with a provenance nothing assigned them.
    if tagged {
        for _ in 0..2 {
            r.respond("POST", &wire::batch_target(), batch(envelopes, true, false));
        }
    }
    r.respond(
        "POST",
        &wire::batch_target(),
        batch(envelopes, false, vanished),
    );
    // The hostile attachment's bytes: a PE header under a name that renders as a document and
    // a type that declares one. All three of FR-10's sources disagree, which is the case the
    // requirement calls suspicious in its own right.
    r.on(
        "GET",
        &wire::attachment_target(&RemoteMessageId("m1".into()), "ATT-m1"),
        format!(
            r#"{{"size":8,"data":"{}"}}"#,
            sift_provider::oauth::base64url(b"MZ\x90\x00\x03\x00\x00\x00")
        )
        .as_bytes(),
    );
    // Mutations. A label change answers 204, whether it names several messages or one, and
    // trashing answers with the message.
    let label_change = Response {
        status: if refusing { 404 } else { 204 },
        headers: vec![],
        body: vec![],
    };
    r.respond("POST", &wire::batch_modify_target(), label_change.clone());
    for id in ["m1", "m2", "m3", "m4"] {
        r.respond(
            "POST",
            &wire::modify_target(&RemoteMessageId(id.into())),
            label_change.clone(),
        );
        r.respond(
            "POST",
            &wire::trash_target(&RemoteMessageId(id.into())),
            Response {
                status: 200,
                headers: vec![],
                body: format!("{{\"id\":\"{id}\"}}").into_bytes(),
            },
        );
    }
    r
}

/// The Graph corpus — #40's recorded exchanges, assembled into one mailbox.
///
/// The same files the adapter's own replay tests read, so there is one scrubbed corpus for this
/// provider rather than two that drift. It answers what adding an account does: the folder
/// walk and its well-known names, a two-page backfill of the inbox that then goes live on its
/// delta link, the envelopes each page names, and a body and attachment listing for each
/// message. Everything under `example.invalid`, per NFR-22.
///
/// The batch endpoint answers in the order an add performs it — well-known names, then each
/// page's envelopes — and repeats the last answer after that, so a second sync that finds
/// nothing new asks for nothing it would need a different answer to.
#[must_use]
pub fn graph() -> Replay {
    use sift_graph::wire;
    use sift_provider::adapter::{RemoteFolderId, RemoteMessageId};

    const FOLDERS_1: &[u8] = include_bytes!("../../sift-graph/fixtures/folders-page-1.json");
    const FOLDERS_2: &[u8] = include_bytes!("../../sift-graph/fixtures/folders-page-2.json");
    const CHILD_FOLDERS: &[u8] = include_bytes!("../../sift-graph/fixtures/child-folders.json");
    const WELL_KNOWN: &[u8] = include_bytes!("../../sift-graph/fixtures/well-known.json");
    const DELTA_1: &[u8] = include_bytes!("../../sift-graph/fixtures/delta-backfill-1.json");
    const DELTA_2: &[u8] = include_bytes!("../../sift-graph/fixtures/delta-backfill-2.json");
    const DELTA_QUIET: &[u8] = include_bytes!("../../sift-graph/fixtures/delta-quiet.json");
    const ENVELOPES_1: &[u8] =
        include_bytes!("../../sift-graph/fixtures/envelopes-backfill-1.json");
    const ENVELOPES_2: &[u8] =
        include_bytes!("../../sift-graph/fixtures/envelopes-backfill-2.json");
    const ATTACHMENTS: &[u8] = include_bytes!("../../sift-graph/fixtures/attachments.json");
    const BODY: &[u8] = include_bytes!("../../sift-graph/fixtures/body.json");

    let inbox = RemoteFolderId("AAMk-inbox".into());
    let delta = |query: &str| format!("/v1.0/me/mailFolders/AAMk-inbox/messages/delta?{query}");
    let mut r = Replay::new();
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
    r.on("POST", &wire::batch_target(), WELL_KNOWN);
    r.on("POST", &wire::batch_target(), ENVELOPES_1);
    r.on("POST", &wire::batch_target(), ENVELOPES_2);
    r.on("GET", &wire::rooted(&wire::delta_target(&inbox)), DELTA_1);
    r.on("GET", &delta("$skiptoken=page2"), DELTA_2);
    r.on("GET", &delta("$deltatoken=round1"), DELTA_QUIET);
    for id in ["AAMk-m1", "AAMk-m2", "AAMk-m3"] {
        let id = RemoteMessageId(id.into());
        r.on("GET", &wire::rooted(&wire::body_target(&id)), BODY);
        r.on(
            "GET",
            &wire::rooted(&wire::attachments_target(&id)),
            ATTACHMENTS,
        );
    }
    r
}

/// A message's MIME structure: a plain alternative, an HTML body, and an attachment that is
/// **not** fetched to render it.
///
/// `m1` is deliberately hostile. Every other fixture here is a well-behaved message, and a
/// corpus of only well-behaved messages tests the happy path of a product whose entire reason
/// for existing is the other one. What it carries is in [`hostile`].
///
/// The ordinary body's `#383838` on white is chosen, not incidental: the dark transform turns
/// it into a pair that clears the ordinary contrast threshold and not the increased-contrast
/// one, so a test at the boundary can see the system's preference reach the repair.
fn structure(id: &str) -> String {
    if id == "m1" {
        return hostile();
    }
    let html = if id == "m5" {
        "<p>Your quokka sanctuary statement for last year is attached.</p>"
    } else {
        "<style>p{color:#383838;background-color:#ffffff}</style>\
         <p>Hello from a fixture. <img src=\"https://tracker.test/pixel.gif\" width=\"1\" height=\"1\"> \
         <img src=\"https://tracker.test/hidden.gif\" style=\"display:none\"> \
         <img src=\"https://example.test/banner.png\" width=\"600\" height=\"120\" alt=\"Our banner\"> \
         <a href=\"https://example.test/read\">read more</a></p>"
    };
    let encoded = sift_provider::oauth::base64url(html.as_bytes());
    format!(
        r#"{{"id":"{id}","payload":{{"partId":"","mimeType":"multipart/mixed","body":{{"size":0}},
        "parts":[
          {{"partId":"0","mimeType":"text/plain","body":{{"size":5,"data":"aGVsbG8"}}}},
          {{"partId":"1","mimeType":"text/html","body":{{"size":{},"data":"{encoded}"}}}},
          {{"partId":"2","mimeType":"application/pdf","filename":"statement.pdf",
            "body":{{"size":41943040,"attachmentId":"ATT-{id}"}}}}
        ]}}}}"#,
        html.len()
    )
}

/// A message's RFC 5322 source, as the `format=raw` resource carries it — D-126.
///
/// Constructed rather than recorded, under `example.test` like every other fixture here. The
/// hostile message's source keeps its script and its tracking address verbatim: the raw view
/// is inert text, and a source with the dangerous parts taken out would not be the source.
fn source(id: &str) -> String {
    let html = if id == "m1" {
        "<p>Your statement is ready.<script>alert(1)</script>\
         <img src=\"https://tracker.test/pixel.gif\"></p>"
    } else {
        "<p>Hello from a fixture.</p>"
    };
    let raw = format!(
        "Message-ID: <{id}@example.test>\r\n\
         From: Fixture Sender <sender@example.test>\r\n\
         To: reader@example.test\r\n\
         Subject: A fixture message\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/html; charset=utf-8\r\n\
         \r\n\
         {html}\r\n"
    );
    format!(
        r#"{{"id":"{id}","raw":"{}"}}"#,
        sift_provider::oauth::base64url(raw.as_bytes())
    )
}

/// The message a marketer sends and an attacker copies, in one document — a receipt, which is
/// the shape a fake invoice arrives in more often than any other.
///
/// Four separate defences meet here, and each one is defeated by a different half of it:
///
/// - a **click wrapper**, whose destination FR-30 recovers from the wrapper's own text rather
///   than by following it, because following it *is* the tracking event;
/// - a **second wrapper carrying nothing recoverable**, which is the falsifier for the one
///   above: a Sift that resolved wrappers by fetching them would resolve this one too, and
///   the only honest answer to it is the wrapper's own address;
/// - a **homograph host**, whose punycode label renders as Latin and resolves elsewhere;
/// - a **`mailto:` unsubscribe**, which FR-42 shows and reports as needing a mail handler
///   rather than omitting, and which Sift will not send under any circumstance;
/// - an attachment named with a **right-to-left override**, which renders as `invoice.pdf` and
///   executes as `invoice.exe`, declared `application/pdf` so that no type check sees it.
///
/// The last one is the case FR-10 wrote its three-source rule for and the case NFR-53 names in
/// its own words, and it is here so that both are tested against a message rather than against
/// a string somebody remembered to write a unit test for.
fn hostile() -> String {
    let html = "<p>Your statement is ready. \
        <a href=\"https://click.tracker.test/c?u=https%3A%2F%2Fexample.test%2Foffer&amp;rcpt=7f3a91\">View it</a> \
        <a href=\"https://xn--80ak6aa92e.test/login\">Sign in</a> \
        <a href=\"https://click.tracker.test/x/9f2c41\">Track my parcel</a><br>\
        <img src=\"https://beacon.tracker.test/open.gif?rcpt=7f3a91\" width=\"1\" height=\"1\">\
        <a href=\"mailto:unsubscribe@list.test?subject=stop\">Unsubscribe</a></p>";
    let encoded = sift_provider::oauth::base64url(html.as_bytes());
    // U+202E between the stem and `fdp.exe`, so the name renders `invoice.pdf` and the
    // extension the platform acts on is `.exe`.
    let disguised = "invoice\u{202E}fdp.exe";
    format!(
        r#"{{"id":"m1","payload":{{"partId":"","mimeType":"multipart/mixed","body":{{"size":0}},
        "parts":[
          {{"partId":"1","mimeType":"text/html","body":{{"size":{},"data":"{encoded}"}}}},
          {{"partId":"2","mimeType":"application/pdf","filename":"{disguised}",
            "body":{{"size":8,"attachmentId":"ATT-m1"}}}}
        ]}}}}"#,
        html.len()
    )
}

fn batch(envelopes: &[(&str, &str, &str, u64, bool)], tagged: bool, vanished: bool) -> Response {
    let mut body = String::new();
    // Deliberately answered back to front.
    for (position, (id, thread, subject, received, read)) in envelopes.iter().enumerate().rev() {
        // An archived message carries no location label at all.
        let labels = if *id == "m5" {
            ""
        } else if *id == "m3" {
            // The newsletter is in its inbox tab as well as the inbox, and arrives starred, so
            // there is a message the server delivered flagged to unflag (#314).
            r#""CATEGORY_UPDATES","INBOX","STARRED""#
        } else if *id == "m1" && tagged {
            r#""INBOX","UNREAD","Label_11""#
        } else if *read {
            r#""INBOX""#
        } else {
            r#""INBOX","UNREAD""#
        };
        let payload = format!(
            r#"{{"id":"{id}","threadId":"{thread}","labelIds":[{labels}],
                 "snippet":"a scrubbed snippet","internalDate":"{received}","sizeEstimate":4096,
                 "payload":{{"headers":[
                   {{"name":"Subject","value":"{subject}"}},
                   {{"name":"From","value":"Someone <someone@example.test>"}},
                   {{"name":"To","value":"me@example.test"}},
                   {{"name":"Date","value":"Mon, 31 Aug 2026 12:34:56 +0000"}},
                   {{"name":"Message-ID","value":"<{id}@example.test>"}}
                 ]}}}}"#
        );
        body.push_str("--answer\r\nContent-Type: application/http\r\n");
        body.push_str(&format!("Content-ID: <response-item-{position}>\r\n\r\n"));
        if vanished && *id == "m5" {
            // Deleted on the server: the provider's own answer for an identifier it no longer has.
            body.push_str("HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n");
            body.push_str(r#"{"error":{"code":404,"message":"Requested entity was not found."}}"#);
            body.push_str("\r\n\r\n");
            continue;
        }
        body.push_str("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n");
        body.push_str(&payload);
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

#[cfg(test)]
mod tests {
    use super::*;
    use sift_provider::transport::Transport as _;

    #[test]
    fn the_fixture_corpus_carries_no_real_mail() {
        // NFR-22 reaches the test tree.
        let mut replay = gmail();
        let answer = replay
            .exchange(&sift_provider::transport::Request::new(
                "GET",
                &sift_gmail::wire::profile_target(),
            ))
            .unwrap();
        let text = String::from_utf8_lossy(&answer.body).into_owned();
        assert!(text.contains("example.test"), "{text}");
    }

    #[test]
    fn the_graph_corpus_carries_no_real_mail() {
        let mut replay = graph();
        let answer = replay
            .exchange(&sift_provider::transport::Request::new(
                "POST",
                &sift_graph::wire::batch_target(),
            ))
            .unwrap();
        // The first batch is the well-known names; the second carries addresses.
        let answer_2 = replay
            .exchange(&sift_provider::transport::Request::new(
                "POST",
                &sift_graph::wire::batch_target(),
            ))
            .unwrap();
        assert!(answer.is_success());
        let text = String::from_utf8_lossy(&answer_2.body).into_owned();
        assert!(text.contains("example.invalid"), "{text}");
    }
}
