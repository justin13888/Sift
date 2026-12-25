//! Envelopes by metadata only, bodies by structure, and D-126's raw source.

use super::*;

// ---------------------------------------------------------------------------
// 4. Envelopes: metadata only, batched, matched by identifier.
// ---------------------------------------------------------------------------

fn batch_answer(parts: &[(usize, u16, &str)]) -> Response {
    let mut body = String::new();
    for (index, status, payload) in parts {
        body.push_str("--answer\r\n");
        body.push_str("Content-Type: application/http\r\n");
        body.push_str(&format!("Content-ID: <response-item-{index}>\r\n\r\n"));
        body.push_str(&format!("HTTP/1.1 {status} \r\n"));
        body.push_str("Content-Type: application/json\r\n\r\n");
        body.push_str(payload);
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

#[test]
fn an_envelope_fetch_asks_for_metadata_and_never_for_a_whole_message() {
    // "Sift MUST NOT fetch whole messages" is a claim about *requests*. This is the only
    // kind of test that can check it, and this provider is where it is easiest to break by
    // accident.
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_target(),
        batch_answer(&[(0, 200, r#"{"id":"m1","internalDate":"5"}"#)]),
    );
    let g = gmail(r);
    let _ = g.fetch_envelopes(&[RemoteMessageId("m1".into())]).unwrap();

    let replay = replay_of(&g);
    let at = replay
        .performed
        .iter()
        .position(|e| e.target == wire::batch_target())
        .expect("no batch request was made");
    let sent = String::from_utf8(replay.bodies[at].clone()).unwrap();
    assert!(sent.contains("format=metadata"), "{sent}");
    assert!(!sent.contains("format=full"), "{sent}");
    assert!(!sent.contains("format=raw"), "{sent}");
    // #289: Cc beside To, so `to:` finds a message one was copied on locally.
    assert!(sent.contains("metadataHeaders=To"), "{sent}");
    assert!(sent.contains("metadataHeaders=Cc"), "{sent}");
}

/// FR-42, D-138: the header rides the envelope fetch, one that is malformed or hostile declares
/// nothing, and reading either makes no request but the batch.
#[test]
fn the_unsubscribe_header_comes_with_the_envelope_and_nothing_is_asked_of_it() {
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_target(),
        batch_answer(&[
            (0, 200, r#"{"id":"m1","payload":{"headers":[
                {"name":"list-unsubscribe","value":"<mailto:leave@list.example>,\r\n <https://list.example/u/9f2c>"},
                {"name":"List-Unsubscribe-Post","value":"List-Unsubscribe=One-Click"}]}}"#),
            (1, 200, r#"{"id":"m2","payload":{"headers":[
                {"name":"List-Unsubscribe","value":"<https://bank.example@evil.example/u>, <file:///etc>"}]}}"#),
            (2, 200, r#"{"id":"m3"}"#),
        ]),
    );
    let g = gmail(r);
    let ids = ["m1", "m2", "m3"].map(|id| RemoteMessageId(id.into()));
    let envelopes = g.fetch_envelopes(&ids).unwrap();
    let read: Vec<_> = envelopes.iter().map(|e| e.unsubscribe.clone()).collect();
    assert_eq!(
        read[0].destination().map(|d| d.as_str()),
        Some("https://list.example/u/9f2c")
    );
    assert_eq!(read[1..], [const { UnsubscribeReport::Reported(None) }; 2]);

    let replay = replay_of(&g);
    let batch = format!("POST {}", wire::batch_target());
    assert!(
        wire_log(&g).iter().all(|r| *r == batch),
        "{:?}",
        wire_log(&g)
    );
    let sent = String::from_utf8(replay.bodies[0].clone()).unwrap();
    assert!(sent.contains("metadataHeaders=List-Unsubscribe"), "{sent}");
    assert!(!sent.contains("List-Unsubscribe-Post"), "{sent}");
}

#[test]
fn a_batch_answered_out_of_order_still_lands_on_the_right_messages() {
    // The provider does not promise order. Matching on position would attach one message's
    // subject to another's identifier, which is a display defect that looks like a bug in
    // the mail rather than in Sift.
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_target(),
        batch_answer(&[
            (1, 200, r#"{"id":"m2","internalDate":"2","payload":{"headers":[{"name":"Subject","value":"second"}]}}"#),
            (0, 200, r#"{"id":"m1","internalDate":"1","payload":{"headers":[{"name":"Subject","value":"first"}]}}"#),
        ]),
    );
    let g = gmail(r);
    let envelopes = g
        .fetch_envelopes(&[RemoteMessageId("m1".into()), RemoteMessageId("m2".into())])
        .unwrap();
    for envelope in &envelopes {
        let expected = if envelope.id.0 == "m1" {
            "first"
        } else {
            "second"
        };
        assert_eq!(envelope.subject.as_deref(), Some(expected));
    }
    assert_eq!(envelopes.len(), 2);
}

#[test]
fn a_message_that_vanished_between_the_delta_and_the_fetch_is_skipped_not_fatal() {
    // The delta that removes it is already on its way. Failing the whole batch would stall
    // a folder behind one message the user already deleted elsewhere.
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_target(),
        batch_answer(&[
            (0, 404, r#"{"error":{"code":404,"message":"Not Found"}}"#),
            (1, 200, r#"{"id":"m2","internalDate":"2"}"#),
        ]),
    );
    let g = gmail(r);
    let envelopes = g
        .fetch_envelopes(&[RemoteMessageId("m1".into()), RemoteMessageId("m2".into())])
        .unwrap();
    assert_eq!(envelopes.len(), 1);
    assert_eq!(envelopes[0].id.0, "m2");
}

#[test]
fn fetching_nothing_asks_for_nothing() {
    let g = gmail(account());
    assert!(g.fetch_envelopes(&[]).unwrap().is_empty());
    assert!(replay_of(&g).performed.is_empty());
}

// ---------------------------------------------------------------------------
// 5. Bodies: structure first, attachments by reference.
// ---------------------------------------------------------------------------

#[test]
fn a_forty_megabyte_attachment_costs_nothing_until_it_is_asked_for() {
    let mut r = account();
    r.on(
        "GET",
        &wire::structure_target(&RemoteMessageId("m1".into())),
        STRUCTURE,
    );
    let g = gmail(r);
    let html = g.fetch_part(&RemoteMessageId("m1".into()), "1").unwrap();
    assert_eq!(html, b"<html><b>hi</b></html>");
    assert_eq!(
        replay_of(&g).count_of(
            "GET",
            &wire::attachment_target(&RemoteMessageId("m1".into()), "ATT-1")
        ),
        0,
        "the attachment was fetched to render the body"
    );
}

#[test]
fn an_attachment_is_fetched_only_when_its_part_is_asked_for() {
    let mut r = account();
    r.on(
        "GET",
        &wire::structure_target(&RemoteMessageId("m1".into())),
        STRUCTURE,
    );
    r.on(
        "GET",
        &wire::attachment_target(&RemoteMessageId("m1".into()), "ATT-1"),
        ATTACHMENT,
    );
    let g = gmail(r);
    assert_eq!(
        g.fetch_part(&RemoteMessageId("m1".into()), "2").unwrap(),
        b"pdf..."
    );
}

#[test]
fn an_attachment_can_be_asked_for_by_reference_without_refetching_the_structure() {
    let mut r = account();
    r.on(
        "GET",
        &wire::attachment_target(&RemoteMessageId("m1".into()), "ATT-1"),
        ATTACHMENT,
    );
    let g = gmail(r);
    assert_eq!(
        g.fetch_part(&RemoteMessageId("m1".into()), "attachment:ATT-1")
            .unwrap(),
        b"pdf..."
    );
    assert_eq!(
        replay_of(&g).count_of(
            "GET",
            &wire::structure_target(&RemoteMessageId("m1".into()))
        ),
        0
    );
}

// ---------------------------------------------------------------------------
// 5b. The raw source: D-126's one whole-message fetch.
// ---------------------------------------------------------------------------

/// A `format=raw` message resource carrying `source`, encoded the way the provider encodes it.
fn raw_resource(source: &[u8]) -> Vec<u8> {
    use base64::Engine as _;
    serde_json::to_vec(&serde_json::json!({
        "id": "m1",
        "raw": base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(source),
    }))
    .unwrap()
}

#[test]
fn the_raw_source_is_the_providers_own_whole_message_and_nothing_beside_it() {
    let source = b"From: someone@example.invalid\r\nSubject: hi\r\n\r\n<b>hi</b>\r\n";
    let mut r = account();
    r.on(
        "GET",
        &wire::source_target(&RemoteMessageId("m1".into())),
        &raw_resource(source),
    );
    let g = gmail(r);
    let fetched = g.fetch_source(&RemoteMessageId("m1".into())).unwrap();
    assert_eq!(fetched.as_deref(), Some(&source[..]));
    // One request, for the whole message: no structure walk, no part, no attachment.
    assert_eq!(
        wire_log(&g),
        [format!(
            "GET {}",
            wire::source_target(&RemoteMessageId("m1".into()))
        )]
    );
    assert!(wire_log(&g)[0].contains("format=raw"));
}

#[test]
fn a_raw_source_past_l36_is_refused_whole_and_settled() {
    let limit = usize::try_from(sift_foundation::limits::L36_RAW_SOURCE_BYTES).unwrap();
    let target = wire::source_target(&RemoteMessageId("m1".into()));
    let mut r = account();
    r.on("GET", &target, &raw_resource(&vec![b'x'; limit]));
    r.on("GET", &target, &raw_resource(&vec![b'x'; limit + 1]));
    let g = gmail(r);
    // Exactly at the bound is within it.
    assert_eq!(
        g.fetch_source(&RemoteMessageId("m1".into()))
            .unwrap()
            .map(|s| s.len()),
        Some(limit)
    );
    // One byte past it is refused rather than truncated, and asking again would not help.
    let error = g.fetch_source(&RemoteMessageId("m1".into())).unwrap_err();
    assert_eq!(
        error,
        GmailError::Transport(TransportError::TooLarge {
            limit_bytes: sift_foundation::limits::L36_RAW_SOURCE_BYTES
        })
    );
    assert_eq!(
        g.classify(&error),
        sift_provider::adapter::Failure::Permanent
    );
}

#[test]
fn an_envelopes_tags_are_label_names_and_never_identifiers() {
    // #312: a shell offers the selection's tags to remove, and a removal resolves a name. An
    // identifier stored as a tag would be offered and then removed as a name no label has.
    // `IMPORTANT` is D-12's residual case, on the tag axis by its own name; `UNREAD` and
    // `INBOX` are other axes; `Label_404` is a label deleted between the two reads.
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_target(),
        batch_answer(&[(
            0,
            200,
            r#"{"id":"m1","internalDate":"5",
                "labelIds":["INBOX","UNREAD","IMPORTANT","Label_11","Label_404"]}"#,
        )]),
    );
    let g = gmail(r);
    let envelopes = g.fetch_envelopes(&[RemoteMessageId("m1".into())]).unwrap();
    assert_eq!(envelopes[0].tags, ["IMPORTANT", "Receipts"]);
    // The label set is read once, for the identifiers it did not yet know.
    assert_eq!(replay_of(&g).count_of("GET", &wire::labels_target()), 1);
}

#[test]
fn an_envelope_with_no_tags_reads_no_label_set() {
    let mut r = account();
    r.respond(
        "POST",
        &wire::batch_target(),
        batch_answer(&[(
            0,
            200,
            r#"{"id":"m1","internalDate":"5","labelIds":["INBOX"]}"#,
        )]),
    );
    let g = gmail(r);
    let envelopes = g.fetch_envelopes(&[RemoteMessageId("m1".into())]).unwrap();
    assert!(envelopes[0].tags.is_empty());
    assert_eq!(replay_of(&g).count_of("GET", &wire::labels_target()), 0);
}
