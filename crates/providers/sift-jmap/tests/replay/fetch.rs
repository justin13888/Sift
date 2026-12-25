//! Envelopes, structure and parts, and the raw source.

use super::*;

// ---------------------------------------------------------------------------
// 5. Envelopes, structure and parts.
// ---------------------------------------------------------------------------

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
    // #289: Cc is asked for and read, so `to:` finds a message one was copied on locally.
    assert_eq!(reply.to, ["receipts@shop.example.test"]);
    assert_eq!(reply.cc, ["friend@example.test"]);
    let receipt = envelopes.iter().find(|e| e.id.0 == "eaaaaab").unwrap();
    assert!(receipt.cc.is_empty());
    let (_, _, body) = asked(&j).pop().unwrap();
    assert!(
        body["methodCalls"][0][1]["properties"]
            .as_array()
            .unwrap()
            .contains(&json!("cc"))
    );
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
fn attachment_presence_comes_with_the_envelope() {
    // FR-20's `has:attachment`, answered at ingest: the receipt carries a PDF, the reply and
    // the newsletter carry nothing, and the envelope says so without a structure fetch.
    let j = jmap(account(&[ENVELOPES]));
    assert!(j.capabilities().records_attachments_at_ingest());
    let envelopes = j
        .fetch_envelopes(&ids_of(&["maaaaad", "eaaaaac", "eaaaaab"]))
        .unwrap();
    let presence = |id: &str| envelopes.iter().find(|e| e.id.0 == id).unwrap().attachments;
    assert_eq!(presence("eaaaaab"), Some(true));
    assert_eq!(presence("eaaaaac"), Some(false));
    assert_eq!(presence("maaaaad"), Some(false));
    let (_, _, body) = asked(&j).pop().unwrap();
    assert!(
        body["methodCalls"][0][1]["properties"]
            .as_array()
            .unwrap()
            .contains(&json!("hasAttachment"))
    );
}

#[test]
fn a_server_that_leaves_attachment_presence_out_has_said_nothing() {
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::envelopes_call(ACCOUNT, &ids_of(&["quiet"]))],
        json!({ "methodResponses": [["Email/get", {
            "accountId": ACCOUNT, "state": "s",
            "list": [{ "id": "quiet", "keywords": {} }],
            "notFound": [],
        }, "e"]] }),
    );
    let got = jmap(r).fetch_envelopes(&ids_of(&["quiet"])).unwrap();
    assert_eq!(got[0].attachments, None);
    // FR-42's header likewise: it leaves what is held rather than clearing it.
    assert_eq!(got[0].unsubscribe, UnsubscribeReport::Unasked);
}

/// FR-42, D-138: the header rides the envelope fetch as raw text, one that is malformed or
/// hostile declares nothing, and reading either makes no request but the envelopes'.
#[test]
fn the_unsubscribe_header_comes_with_the_envelope_and_nothing_is_asked_of_it() {
    let asked_for = ids_of(&["list", "hostile", "none"]);
    let mut r = account(&[]);
    constructed(
        &mut r,
        &[wire::envelopes_call(ACCOUNT, &asked_for)],
        json!({ "methodResponses": [["Email/get", {
            "accountId": ACCOUNT, "state": "s",
            "list": [
                { "id": "list", wire::LIST_UNSUBSCRIBE: [
                    " <mailto:leave@list.example.test>,\r\n <https://list.example.test/u/9f2c>",
                ] },
                { "id": "hostile", wire::LIST_UNSUBSCRIBE: [
                    " <https://bank.example.test@evil.example.test/u>, <file:///etc>",
                ] },
                { "id": "none", wire::LIST_UNSUBSCRIBE: [] },
            ],
            "notFound": [],
        }, "e"]] }),
    );
    let j = jmap(r);
    let envelopes = j.fetch_envelopes(&asked_for).unwrap();
    let read: Vec<_> = envelopes.iter().map(|e| e.unsubscribe.clone()).collect();
    assert_eq!(
        read[0].destination().map(|d| d.as_str()),
        Some("https://list.example.test/u/9f2c")
    );
    assert_eq!(read[1..], [const { UnsubscribeReport::Reported(None) }; 2]);

    // Discovery and the one call: nothing went to the address, or anywhere for it.
    let asked = asked(&j);
    let calls: Vec<_> = asked.iter().flat_map(|(_, _, b)| methods(b)).collect();
    assert_eq!(calls, ["Email/get"]);
    assert_eq!(asked.iter().filter(|(verb, _, _)| verb != "GET").count(), 1);
    assert!(wire::LIST_UNSUBSCRIBE.ends_with(":asRaw:all"));
    let body = asked.last().unwrap().2.to_string();
    assert!(!body.contains("List-Unsubscribe-Post"), "{body}");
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
