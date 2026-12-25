//! Envelopes through the batch endpoint, then structure and only the part chosen to show.

use super::*;

// ---------------------------------------------------------------------------
// 4. Envelopes, through the batch endpoint, fields named.
// ---------------------------------------------------------------------------

#[test]
fn an_envelope_fetch_is_one_batch_of_named_fields_and_never_a_whole_message() {
    let mut r = Replay::new();
    r.on("POST", BATCH, ENVELOPES_1);
    let g = graph(r);
    let envelopes = g.fetch_envelopes(&[id("AAMk-m1"), id("AAMk-m2")]).unwrap();
    assert_eq!(envelopes.len(), 2);
    let sent = batches_sent(&g);
    assert_eq!(sent.len(), 1);
    for (method, url, _) in &sent[0] {
        assert_eq!(method, "GET");
        assert!(url.contains("$select="), "{url}");
        assert!(!url.contains("$expand"), "{url}");
        assert!(!url.contains("$value"), "{url}");
        // The provider's own preview is a field of the envelope; the body is not.
        let fields = sift_graph::schema::selected(url);
        for whole in [
            "body",
            "uniqueBody",
            "internetMessageHeaders",
            "attachments",
        ] {
            assert!(
                !fields.iter().any(|f| f == whole),
                "an envelope fetch asked for `{whole}`: {url}"
            );
        }
    }
}

#[test]
fn a_batch_answered_out_of_order_still_lands_on_the_right_messages() {
    let mut r = Replay::new();
    r.on("POST", BATCH, ENVELOPES_1);
    let g = graph(r);
    let envelopes = g.fetch_envelopes(&[id("AAMk-m1"), id("AAMk-m2")]).unwrap();
    let m2 = envelopes.iter().find(|e| e.id == id("AAMk-m2")).unwrap();
    assert!(m2.flagged && !m2.read);
    assert_eq!(m2.tags, vec!["Receipts".to_owned()]);
    assert_eq!(m2.thread_id.as_deref(), Some("conv-1"));
    let m1 = envelopes.iter().find(|e| e.id == id("AAMk-m1")).unwrap();
    assert!(m1.read && !m1.flagged);
    // D-55's sort key is the server's time, never the sender's.
    assert!(m1.received_at_millis > m1.origination_date_millis.unwrap());
}

#[test]
fn attachment_presence_comes_with_the_envelope_and_only_a_yes_is_taken() {
    let mut r = Replay::new();
    r.on("POST", BATCH, ENVELOPES_1);
    let g = graph(r);
    let envelopes = g.fetch_envelopes(&[id("AAMk-m1"), id("AAMk-m2")]).unwrap();
    for (_, url, _) in &batches_sent(&g)[0] {
        let fields = sift_graph::schema::selected(url);
        assert!(
            fields.iter().any(|f| f == "hasAttachments"),
            "an envelope fetch did not ask for attachment presence: {url}"
        );
    }
    let m2 = envelopes.iter().find(|e| e.id == id("AAMk-m2")).unwrap();
    assert_eq!(m2.attachments, Some(true));
    // The published `false` leaves inline attachments out, so it would overwrite what an open
    // recorded from the whole structure. It is not taken as an answer.
    let m1 = envelopes.iter().find(|e| e.id == id("AAMk-m1")).unwrap();
    assert_eq!(m1.attachments, None);
    assert!(sift_graph::capabilities().records_attachments_at_ingest());
}

#[test]
fn an_answer_that_leaves_attachment_presence_out_has_said_nothing() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[(0, 200, serde_json::json!({"id":"AAMk-m1","subject":"s"}))]),
    );
    let g = graph(r);
    let envelopes = g.fetch_envelopes(&[id("AAMk-m1")]).unwrap();
    assert_eq!(envelopes[0].attachments, None);
}

#[test]
fn a_message_that_vanished_between_the_delta_and_the_fetch_is_skipped_not_fatal() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (
                0,
                404,
                serde_json::json!({"error":{"code":"ErrorItemNotFound","message":"x"}}),
            ),
            (1, 200, serde_json::json!({"id":"AAMk-m2","subject":"s"})),
        ]),
    );
    let g = graph(r);
    let envelopes = g.fetch_envelopes(&[id("AAMk-m1"), id("AAMk-m2")]).unwrap();
    assert_eq!(envelopes.len(), 1);
    assert_eq!(envelopes[0].id, id("AAMk-m2"));
}

#[test]
fn a_throttled_element_fails_the_page_with_its_own_delay_rather_than_leaving_a_hole() {
    let mut r = Replay::new();
    let throttled = serde_json::to_vec(&serde_json::json!({"responses":[
        {"id":"0","status":200,"body":{"id":"AAMk-m1"}},
        {"id":"1","status":429,"headers":{"Retry-After":"12"},"body":{}},
    ]}))
    .unwrap();
    r.on("POST", BATCH, &throttled);
    let g = graph(r);
    let error = g
        .fetch_envelopes(&[id("AAMk-m1"), id("AAMk-m2")])
        .unwrap_err();
    assert_eq!(
        g.classify(&error),
        Failure::Throttled {
            retry_after_millis: 12_000
        }
    );
}

#[test]
fn an_element_left_unanswered_or_failing_on_the_server_fails_the_page_as_transient() {
    let mut r = Replay::new();
    // Element 1 is not answered at all.
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[(0, 200, serde_json::json!({"id":"AAMk-m1"}))]),
    );
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[
            (0, 200, serde_json::json!({"id":"AAMk-m1"})),
            (1, 503, serde_json::json!({})),
        ]),
    );
    let g = graph(r);
    for _ in 0..2 {
        let error = g
            .fetch_envelopes(&[id("AAMk-m1"), id("AAMk-m2")])
            .unwrap_err();
        assert_eq!(g.classify(&error), Failure::Transient);
    }
}

#[test]
fn an_envelope_nobody_asked_for_is_not_believed() {
    let mut r = Replay::new();
    r.on(
        "POST",
        BATCH,
        &batch_answer(&[(0, 200, serde_json::json!({"id":"AAMk-someone-else"}))]),
    );
    let g = graph(r);
    assert!(g.fetch_envelopes(&[id("AAMk-m1")]).unwrap().is_empty());
}

#[test]
fn more_envelopes_than_one_batch_holds_are_asked_for_in_several() {
    let ids: Vec<RemoteMessageId> = (0..25).map(|i| id(&format!("m{i}"))).collect();
    let first: Vec<(usize, u16, serde_json::Value)> = (0..20)
        .map(|i| (i, 200, serde_json::json!({ "id": format!("m{i}") })))
        .collect();
    let second: Vec<(usize, u16, serde_json::Value)> = (0..5)
        .map(|i| (i, 200, serde_json::json!({ "id": format!("m{}", i + 20) })))
        .collect();
    let mut r = Replay::new();
    r.on("POST", BATCH, &batch_answer(&first));
    r.on("POST", BATCH, &batch_answer(&second));
    let g = graph(r);
    let envelopes = g.fetch_envelopes(&ids).unwrap();
    assert_eq!(envelopes.len(), 25);
    let sizes: Vec<usize> = batches_sent(&g).iter().map(Vec::len).collect();
    assert_eq!(sizes, [20, 5], "a batch exceeded the provider's cap");
}

#[test]
fn fetching_nothing_asks_for_nothing() {
    let g = graph(Replay::new());
    assert!(g.fetch_envelopes(&[]).unwrap().is_empty());
    assert!(g.transport().performed.is_empty());
}

// ---------------------------------------------------------------------------
// 5. Structure first, then only the part decided for display.
// ---------------------------------------------------------------------------

#[test]
fn a_forty_megabyte_attachment_costs_one_listing_until_it_is_asked_for() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &wire::rooted(&wire::attachments_target(&id("AAMk-m1"))),
        ATTACHMENTS,
    );
    let g = graph(r);
    let parts = g.structure(&id("AAMk-m1")).unwrap();
    let pdf = parts
        .iter()
        .find(|p| p.id == "attachment:AAMk-att-1")
        .unwrap();
    assert_eq!(pdf.size, 41_943_040);
    assert_eq!(pdf.filename.as_deref(), Some("report.pdf"));
    assert!(!pdf.is_body());
    // Both body representations are described, so stage 2 chooses between them without a
    // byte of either having been fetched.
    let bodies: Vec<(&str, &str)> = parts
        .iter()
        .filter(|p| p.is_body())
        .map(|p| (p.id.as_str(), p.media_type.as_str()))
        .collect();
    assert_eq!(
        bodies,
        [
            (wire::BODY_HTML, "text/html"),
            (wire::BODY_TEXT, "text/plain")
        ]
    );
    // An inline image is an attachment with a name, never mistaken for body content.
    assert!(
        !parts
            .iter()
            .find(|p| p.id == "attachment:AAMk-att-2")
            .unwrap()
            .is_body()
    );
    assert_eq!(wire_log(&g).len(), 1);
    assert!(!wire_log(&g)[0].contains("$value"));
}

#[test]
fn the_body_is_fetched_alone_in_the_representation_stage_2_chose() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &wire::rooted(&wire::body_target(&id("AAMk-m1"))),
        BODY,
    );
    let g = graph(r);
    let bytes = g.fetch_part(&id("AAMk-m1"), wire::BODY_HTML).unwrap();
    assert!(
        String::from_utf8(bytes)
            .unwrap()
            .contains("A scrubbed body.")
    );
    assert_eq!(
        g.transport().header_of(0, "prefer"),
        Some("outlook.body-content-type=\"html\"")
    );
    let _ = g.fetch_part(&id("AAMk-m1"), wire::BODY_TEXT).unwrap();
    assert_eq!(
        g.transport().header_of(1, "prefer"),
        Some("outlook.body-content-type=\"text\"")
    );
}

#[test]
fn a_body_past_l1_is_refused_rather_than_handed_to_the_sanitizer() {
    let limit = usize::try_from(sift_foundation::limits::L1_BODY_PART_BYTES).unwrap();
    let at = |len: usize| {
        serde_json::to_vec(&serde_json::json!({
            "body": { "contentType": "html", "content": "x".repeat(len) }
        }))
        .unwrap()
    };
    let target = wire::rooted(&wire::body_target(&id("AAMk-m1")));
    let mut r = Replay::new();
    r.on("GET", &target, &at(limit));
    r.on("GET", &target, &at(limit + 1));
    let g = graph(r);
    // Exactly at the bound is within it.
    assert_eq!(
        g.fetch_part(&id("AAMk-m1"), wire::BODY_HTML).unwrap().len(),
        limit
    );
    // One byte past it is refused whole, and refused as settled: asking again returns the
    // same body.
    let error = g.fetch_part(&id("AAMk-m1"), wire::BODY_HTML).unwrap_err();
    assert_eq!(
        error,
        sift_graph::adapter::GraphError::Transport(TransportError::TooLarge {
            limit_bytes: sift_foundation::limits::L1_BODY_PART_BYTES
        })
    );
    assert_eq!(g.classify(&error), Failure::Permanent);
}

#[test]
fn a_message_with_more_parts_than_l2_allows_is_refused_rather_than_truncated() {
    let bound = usize::try_from(sift_foundation::limits::L2_MIME_PARTS).unwrap();
    // The two body representations count toward the bound, so this many attachments fills
    // it exactly, and one more exceeds it.
    let listing = |count: usize| {
        let value: Vec<serde_json::Value> = (0..count)
            .map(|i| {
                serde_json::json!({
                    "@odata.type": "#microsoft.graph.fileAttachment",
                    "id": format!("AAMk-att-{i}"),
                    "name": format!("{i}.bin"),
                    "contentType": "application/octet-stream",
                    "size": 1,
                })
            })
            .collect();
        serde_json::to_vec(&serde_json::json!({ "value": value })).unwrap()
    };
    let mut r = Replay::new();
    r.on(
        "GET",
        &wire::rooted(&wire::attachments_target(&id("AAMk-m1"))),
        &listing(bound - 2),
    );
    r.on(
        "GET",
        &wire::rooted(&wire::attachments_target(&id("AAMk-m2"))),
        &listing(bound - 1),
    );
    let g = graph(r);
    assert_eq!(g.structure(&id("AAMk-m1")).unwrap().len(), bound);
    let error = g.structure(&id("AAMk-m2")).unwrap_err();
    assert!(
        matches!(
            error,
            sift_graph::adapter::GraphError::Refusal(wire::Refusal::Malformed(_))
        ),
        "{error:?}"
    );
}

#[test]
fn an_attachment_is_fetched_raw_and_only_when_its_part_is_asked_for() {
    let mut r = Replay::new();
    let target = wire::rooted(&wire::attachment_value_target(&id("AAMk-m1"), "AAMk-att-2"));
    r.on("GET", &target, b"\x89PNG bytes");
    let g = graph(r);
    let bytes = g
        .fetch_part(&id("AAMk-m1"), "attachment:AAMk-att-2")
        .unwrap();
    assert_eq!(bytes, b"\x89PNG bytes");
    assert_eq!(wire_log(&g), [format!("GET {target}")]);
    assert!(g.fetch_part(&id("AAMk-m1"), "no-such-part").is_err());
}

#[test]
fn the_raw_source_is_the_messages_own_mime_export_and_nothing_beside_it() {
    // D-126: one request, for the provider's whole-message form, and no body or attachment
    // listing beside it.
    let source = b"From: someone@example.invalid\r\nSubject: hi\r\n\r\nhi\r\n";
    let mut r = Replay::new();
    let target = wire::rooted(&wire::source_target(&id("AAMk-m1")));
    r.on("GET", &target, source);
    let g = graph(r);
    let fetched = g.fetch_source(&id("AAMk-m1")).unwrap();
    assert_eq!(fetched.as_deref(), Some(&source[..]));
    assert_eq!(wire_log(&g), [format!("GET {target}")]);
    assert!(target.ends_with("/$value"), "{target}");
}

#[test]
fn the_verdict_is_one_request_for_the_header_block_and_never_rides_the_envelope_fetch() {
    // FR-28: Exchange Online's own header carries no authserv-id and every earlier one was
    // renamed, so the sole `Authentication-Results` is the service's.
    let message = serde_json::json!({
        "id": "AAMk-m1",
        "from": {"emailAddress": {"address": "letters@news.example.invalid"}},
        "internetMessageHeaders": [
            {"name": "Received", "value": "from relay.example.invalid"},
            {"name": "Authentication-Results", "value":
                "spf=pass (sender IP is 192.0.2.1) smtp.mailfrom=news.example.invalid; \
                 dkim=pass (signature was verified) header.d=news.example.invalid;dmarc=pass \
                 action=none header.from=news.example.invalid;compauth=pass reason=100"},
            {"name": "Authentication-Results-Original", "value":
                "news.example.invalid; dkim=pass header.d=bank.example.invalid"},
            // FR-42, out of the same block: https is preferred, and the header that offers the
            // one-click form changes nothing.
            {"name": "List-Unsubscribe", "value":
                "<mailto:leave@news.example.invalid>, <https://news.example.invalid/u/9f2c>"},
            {"name": "List-Unsubscribe-Post", "value": "List-Unsubscribe=One-Click"},
        ],
    });
    let mut r = Replay::new();
    let target = wire::rooted(&wire::authentication_target(&id("AAMk-m1")));
    r.on("GET", &target, message.to_string().as_bytes());
    let g = graph(r);
    let headers = g.opened_headers(&id("AAMk-m1")).unwrap();
    assert_eq!(
        headers.unsubscribe.destination().map(|d| d.as_str()),
        Some("https://news.example.invalid/u/9f2c")
    );
    let verdict = headers.authentication.verdict().expect("believed");
    assert_eq!(
        verdict.signing_domain.as_deref(),
        Some("news.example.invalid")
    );
    assert_eq!(verdict.sender_policy_pass, Some(true));
    assert_eq!(verdict.alignment_pass, Some(true));
    assert_eq!(wire_log(&g), [format!("GET {target}")]);
    assert!(
        target.ends_with("$select=from,internetMessageHeaders"),
        "{target}"
    );
    // The block costs several envelopes, so the envelope fetch never asks for it.
    assert!(!wire::envelope_target(&id("AAMk-m1")).contains("internetMessageHeaders"));
}

#[test]
fn a_header_block_with_a_second_verdict_attests_nothing_and_a_refusal_is_an_error() {
    let message = serde_json::json!({
        "id": "AAMk-m1",
        "from": {"emailAddress": {"address": "a@bank.example.invalid"}},
        "internetMessageHeaders": [
            {"name": "Authentication-Results", "value": "spf=fail smtp.mailfrom=x.invalid"},
            {"name": "Authentication-Results", "value":
                "spf=pass smtp.mailfrom=bank.example.invalid; dkim=pass header.d=bank.example.invalid"},
            {"name": "List-Unsubscribe", "value": "<javascript:alert(1)>, https://no.brackets/"},
        ],
    });
    let mut r = Replay::new();
    let target = wire::rooted(&wire::authentication_target(&id("AAMk-m1")));
    r.on("GET", &target, message.to_string().as_bytes());
    // #225: a report that asked and found nothing, which is stored as asked.
    assert_eq!(
        graph(r).opened_headers(&id("AAMk-m1")).unwrap(),
        OpenedHeaders {
            authentication: AuthenticationReport::Reported(None),
            unsubscribe: UnsubscribeReport::Reported(None),
        }
    );

    let mut r = Replay::new();
    r.respond(
        "GET",
        &target,
        status(
            404,
            br#"{"error":{"code":"ErrorItemNotFound","message":"gone"}}"#,
        ),
    );
    assert!(graph(r).opened_headers(&id("AAMk-m1")).is_err());
}

#[test]
fn a_raw_source_past_l36_is_refused_whole_and_settled() {
    let limit = usize::try_from(sift_foundation::limits::L36_RAW_SOURCE_BYTES).unwrap();
    let target = wire::rooted(&wire::source_target(&id("AAMk-m1")));
    let mut r = Replay::new();
    r.on("GET", &target, &vec![b'x'; limit]);
    r.on("GET", &target, &vec![b'x'; limit + 1]);
    let g = graph(r);
    // Exactly at the bound is within it.
    assert_eq!(
        g.fetch_source(&id("AAMk-m1")).unwrap().map(|s| s.len()),
        Some(limit)
    );
    // One byte past it is refused rather than truncated.
    let error = g.fetch_source(&id("AAMk-m1")).unwrap_err();
    assert_eq!(
        error,
        sift_graph::adapter::GraphError::Transport(TransportError::TooLarge {
            limit_bytes: sift_foundation::limits::L36_RAW_SOURCE_BYTES
        })
    );
    assert_eq!(g.classify(&error), Failure::Permanent);
}
