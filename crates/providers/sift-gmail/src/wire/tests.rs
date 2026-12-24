//! The wire's tests.

use super::*;

#[test]
fn an_envelope_fetch_cannot_ask_for_a_whole_message() {
    // The rule this module exists to keep, checked against the string that carries it.
    let target = envelope_target(&RemoteMessageId("abc".into()));
    assert!(target.contains("format=metadata"), "{target}");
    assert!(!target.contains("format=full"), "{target}");
    assert!(!target.contains("format=raw"), "{target}");
    for header in ENVELOPE_HEADERS {
        assert!(
            target.contains(&format!("metadataHeaders={header}")),
            "{header}"
        );
    }
}

#[test]
fn the_structure_fetch_leaves_attachments_behind() {
    // format=full returns small parts inline and attachments by identifier, which is
    // what "structure first" means on this provider.
    let target = structure_target(&RemoteMessageId("abc".into()));
    assert!(target.ends_with("?format=full"));
    assert!(
        !target.contains("format=raw"),
        "a whole message was requested"
    );
}

#[test]
fn an_identifier_cannot_carry_a_second_query_parameter() {
    let target = list_target(&RemoteFolderId("INBOX&maxResults=99999".into()), None, 500);
    assert!(
        target.contains("labelIds=INBOX%26maxResults%3D99999"),
        "{target}"
    );
    assert_eq!(target.matches("maxResults=").count(), 1, "{target}");
}

#[test]
fn the_two_folders_that_are_otherwise_hidden_ask_to_see_themselves() {
    assert!(
        list_target(&RemoteFolderId(crate::label::TRASH.into()), None, 500)
            .contains("includeSpamTrash=true")
    );
    assert!(
        list_target(&RemoteFolderId(crate::label::SPAM.into()), None, 500)
            .contains("includeSpamTrash=true")
    );
    assert!(!list_target(&RemoteFolderId("INBOX".into()), None, 500).contains("includeSpamTrash"));
}

#[test]
fn a_page_token_continues_the_same_walk() {
    let target = list_target(&RemoteFolderId("INBOX".into()), Some("tok+en/="), 500);
    assert!(target.contains("pageToken=tok%2Ben%2F%3D"), "{target}");
}

#[test]
fn a_history_identifier_is_read_whether_it_is_written_as_a_string_or_a_number() {
    assert_eq!(
        parse_history_id(br#"{"historyId":"12345"}"#).unwrap(),
        "12345"
    );
    assert_eq!(
        parse_history_id(br#"{"historyId":12345}"#).unwrap(),
        "12345"
    );
}

#[test]
fn the_profiles_address_is_read_and_its_absence_is_unknown_rather_than_an_error() {
    assert_eq!(
        parse_email_address(br#"{"emailAddress":" someone@example.test ","historyId":"1"}"#),
        Ok(Some("someone@example.test".to_owned()))
    );
    assert_eq!(parse_email_address(br#"{"historyId":"1"}"#), Ok(None));
    assert_eq!(parse_email_address(br#"{"emailAddress":""}"#), Ok(None));
    assert_eq!(parse_email_address(br#"{"emailAddress":7}"#), Ok(None));
    assert_eq!(
        parse_email_address(b"<html>Sign in to continue</html>"),
        Err(Refusal::Malformed("the answer was not JSON"))
    );
}

#[test]
fn a_captive_portals_sign_in_page_is_malformed_rather_than_authoritative() {
    // D-88's classifier turns on exactly this: anything that does not parse as the
    // provider's own document is evidence about the network, not about the account.
    assert_eq!(
        parse_history_id(b"<html>Sign in to continue</html>"),
        Err(Refusal::Malformed("the answer was not JSON"))
    );
}

#[test]
fn a_well_formed_denial_carries_the_providers_own_words() {
    let body = br#"{"error":{"code":403,"message":"Insufficient Permission"}}"#;
    assert_eq!(
        refusal(403, body),
        Refusal::Denied {
            status: 403,
            message: "Insufficient Permission".into(),
            denial: None,
        }
    );
}

fn denial(body: &[u8]) -> Option<Denial> {
    match refusal(403, body) {
        Refusal::Denied { denial, .. } => denial,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_disabled_api_is_read_from_the_error_info_detail() {
    let body = br#"{"error":{"code":403,
            "message":"Gmail API has not been used in project 000000000000 before or it is disabled.",
            "errors":[{"message":"...","domain":"usageLimits","reason":"accessNotConfigured"}],
            "status":"PERMISSION_DENIED",
            "details":[
              {"@type":"type.googleapis.com/google.rpc.Help","links":[]},
              {"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"SERVICE_DISABLED",
               "domain":"googleapis.com","metadata":{"consumer":"projects/000000000000"}}]}}"#;
    assert_eq!(denial(body), Some(Denial::ServiceDisabled));
}

#[test]
fn an_unticked_scope_is_read_from_the_error_info_detail() {
    let body = br#"{"error":{"code":403,
            "message":"Request had insufficient authentication scopes.",
            "errors":[{"message":"Insufficient Permission","domain":"global","reason":"insufficientPermissions"}],
            "status":"PERMISSION_DENIED",
            "details":[{"@type":"type.googleapis.com/google.rpc.ErrorInfo",
              "reason":"ACCESS_TOKEN_SCOPE_INSUFFICIENT","domain":"googleapis.com"}]}}"#;
    assert_eq!(denial(body), Some(Denial::ScopeInsufficient));
}

#[test]
fn without_the_detail_the_first_listed_reason_is_read() {
    for (reason, expected) in [
        ("accessNotConfigured", Denial::ServiceDisabled),
        ("insufficientPermissions", Denial::ScopeInsufficient),
        ("userRateLimitExceeded", Denial::RateLimited),
        ("domainPolicy", Denial::Other),
    ] {
        let body = format!(
            r#"{{"error":{{"code":403,"message":"m","errors":[{{"reason":"{reason}"}},{{"reason":"insufficientPermissions"}}]}}}}"#
        );
        assert_eq!(denial(body.as_bytes()), Some(expected), "{reason}");
    }
}

#[test]
fn a_reason_outside_the_table_is_other_and_a_missing_one_is_none() {
    let body = br#"{"error":{"code":403,"message":"m","details":[
            {"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"SOMETHING_NEW"}]}}"#;
    assert_eq!(denial(body), Some(Denial::Other));
    // An ErrorInfo-shaped record of another type is not read as one.
    let body = br#"{"error":{"code":403,"message":"m","details":[
            {"@type":"type.googleapis.com/google.rpc.Help","reason":"SERVICE_DISABLED"}]}}"#;
    assert_eq!(denial(body), None);
    assert_eq!(
        denial(br#"{"error":{"code":403,"errors":[{"reason":""}]}}"#),
        None
    );
    assert_eq!(denial(b"<html>Forbidden</html>"), None);
}

#[test]
fn labels_split_into_the_axes_they_belong_to() {
    let body = br#"{"labels":[
            {"id":"INBOX","name":"INBOX","type":"system"},
            {"id":"UNREAD","name":"UNREAD","type":"system"},
            {"id":"Label_9","name":"Receipts","type":"user"}
        ]}"#;
    let labels = parse_labels(body).unwrap();
    assert_eq!(labels.len(), 3);
    let folders: Vec<_> = labels.iter().filter_map(Label::as_folder).collect();
    assert_eq!(folders.len(), 1, "the read state or a tag became a folder");
    assert_eq!(folders[0].id.0, "INBOX");
}

#[test]
fn an_empty_folder_is_a_page_of_nothing_rather_than_a_malformed_answer() {
    let page = parse_list(br#"{"resultSizeEstimate":0}"#).unwrap();
    assert!(page.ids.is_empty());
    assert_eq!(page.next_page, None);
}

#[test]
fn a_list_page_carries_its_continuation() {
    let page =
        parse_list(br#"{"messages":[{"id":"a"},{"id":"b"}],"nextPageToken":"next"}"#).unwrap();
    assert_eq!(page.ids.len(), 2);
    assert_eq!(page.next_page.as_deref(), Some("next"));
}

fn inbox() -> RemoteFolderId {
    RemoteFolderId("INBOX".into())
}

#[test]
fn an_arrival_is_delivered_and_a_label_move_is_only_discovered() {
    // The distinction FR-23 needs three phases from now and cannot reconstruct.
    let body = br#"{"history":[
            {"id":"1","messagesAdded":[{"message":{"id":"new"}}]},
            {"id":"2","labelsAdded":[{"message":{"id":"moved"},"labelIds":["INBOX"]}]}
        ],"historyId":"2"}"#;
    let page = parse_history(body, &inbox()).unwrap();
    assert_eq!(
        page.changes,
        vec![
            Change::Present {
                id: RemoteMessageId("new".into()),
                provenance: Provenance::Delivered
            },
            Change::Present {
                id: RemoteMessageId("moved".into()),
                provenance: Provenance::Discovered
            },
        ]
    );
    assert_eq!(page.history_id.as_deref(), Some("2"));
}

#[test]
fn a_read_state_change_is_not_mistaken_for_a_move() {
    let body = br#"{"history":[
            {"id":"1","labelsRemoved":[{"message":{"id":"m"},"labelIds":["UNREAD"]}]}
        ]}"#;
    let page = parse_history(body, &inbox()).unwrap();
    assert_eq!(
        page.changes,
        vec![Change::FlagsChanged {
            id: RemoteMessageId("m".into())
        }]
    );
}

#[test]
fn leaving_this_folder_is_a_removal() {
    let body = br#"{"history":[
            {"id":"1","labelsRemoved":[{"message":{"id":"m"},"labelIds":["INBOX"]}]}
        ]}"#;
    assert_eq!(
        parse_history(body, &inbox()).unwrap().changes,
        vec![Change::Removed {
            id: RemoteMessageId("m".into())
        }]
    );
}

#[test]
fn two_changes_to_one_message_stay_two_changes_in_order() {
    // Collapsing them would leave the store holding whichever the collapse kept.
    let body = br#"{"history":[
            {"id":"1","messagesAdded":[{"message":{"id":"m"}}]},
            {"id":"2","labelsRemoved":[{"message":{"id":"m"},"labelIds":["INBOX"]}]}
        ]}"#;
    let changes = parse_history(body, &inbox()).unwrap().changes;
    assert_eq!(changes.len(), 2);
    assert!(matches!(changes[0], Change::Present { .. }));
    assert!(matches!(changes[1], Change::Removed { .. }));
}

#[test]
fn a_history_page_with_no_change_at_all_is_ordinary() {
    let page = parse_history(br#"{"historyId":"77"}"#, &inbox()).unwrap();
    assert!(page.changes.is_empty());
    assert_eq!(page.history_id.as_deref(), Some("77"));
}

const MESSAGE: &[u8] = br#"{
        "id":"18f",
        "threadId":"18e",
        "labelIds":["INBOX","UNREAD","STARRED","Label_9","CATEGORY_UPDATES"],
        "snippet":"a snippet",
        "internalDate":"1788179696000",
        "sizeEstimate":4096,
        "payload":{"headers":[
            {"name":"Subject","value":"A subject"},
            {"name":"From","value":"Someone <SOMEONE@Example.TEST>"},
            {"name":"To","value":"a@x.test, b@y.test"},
            {"name":"Cc","value":"Copied <C@Z.test>"},
            {"name":"Date","value":"Mon, 31 Aug 2026 12:34:56 +0000"},
            {"name":"Message-ID","value":"<abc@example.test>"},
            {"name":"References","value":"<one@x.test> <two@x.test>"},
            {"name":"In-Reply-To","value":"<two@x.test>"}
        ]}
    }"#;

#[test]
fn a_message_resource_becomes_an_envelope() {
    let e = parse_envelope(MESSAGE).unwrap();
    assert_eq!(e.id.0, "18f");
    assert_eq!(e.thread_id.as_deref(), Some("18e"));
    assert_eq!(e.subject.as_deref(), Some("A subject"));
    assert_eq!(e.from.as_deref(), Some("someone@example.test"));
    assert_eq!(e.to, vec!["a@x.test".to_owned(), "b@y.test".to_owned()]);
    assert_eq!(e.cc, vec!["c@z.test".to_owned()]);
    assert!(ENVELOPE_HEADERS.contains(&"Cc"));
    assert_eq!(e.internet_message_id.as_deref(), Some("<abc@example.test>"));
    assert_eq!(e.snippet.as_deref(), Some("a snippet"));
    assert_eq!(e.size_estimate, 4096);
}

#[test]
fn the_sort_key_is_the_servers_time_and_the_header_is_only_displayed() {
    // D-55. They agree in this fixture, and the point is that they are read from
    // different places so that a lying header cannot reorder the list.
    let e = parse_envelope(MESSAGE).unwrap();
    assert_eq!(e.received_at_millis, 1_788_179_696_000);
    assert_eq!(e.origination_date_millis, Some(1_788_179_696_000));
}

#[test]
fn a_lying_date_header_does_not_move_the_message_in_the_list() {
    let body = br#"{"id":"x","internalDate":"1000","payload":{"headers":[
            {"name":"Date","value":"Fri, 1 Jan 2100 00:00:00 +0000"}]}}"#;
    let e = parse_envelope(body).unwrap();
    assert_eq!(e.received_at_millis, 1000, "the sender chose the sort key");
    assert!(e.origination_date_millis.unwrap() > 4_000_000_000_000);
}

#[test]
fn the_reference_chain_keeps_its_order_and_does_not_repeat_the_parent() {
    let e = parse_envelope(MESSAGE).unwrap();
    assert_eq!(
        e.references,
        vec!["<one@x.test>".to_owned(), "<two@x.test>".to_owned()]
    );
}

#[test]
fn a_parent_absent_from_the_chain_is_appended_to_it() {
    let body = br#"{"id":"x","payload":{"headers":[
            {"name":"References","value":"<one@x.test>"},
            {"name":"In-Reply-To","value":"<other@x.test>"}]}}"#;
    assert_eq!(
        parse_envelope(body).unwrap().references,
        vec!["<one@x.test>".to_owned(), "<other@x.test>".to_owned()]
    );
}

#[test]
fn the_read_and_flagged_axes_come_off_the_labels_that_own_them() {
    let e = parse_envelope(MESSAGE).unwrap();
    assert!(!e.read, "the unread label was present");
    assert!(e.flagged);
}

#[test]
fn only_the_location_labels_become_folders() {
    // A message is in several places at once, and neither its read state nor a user tag
    // is one of them.
    let e = parse_envelope(MESSAGE).unwrap();
    assert_eq!(
        e.folders,
        vec![
            RemoteFolderId("INBOX".into()),
            RemoteFolderId("CATEGORY_UPDATES".into())
        ]
    );
    assert_eq!(
        e.tags,
        vec!["Label_9".to_owned()],
        "a user label became a place, or an axis became a tag"
    );
}

#[test]
fn a_message_with_no_headers_at_all_still_parses() {
    // Every field but the identifier is optional, because a provider that omits one
    // must not make the message unreadable.
    let e = parse_envelope(br#"{"id":"x"}"#).unwrap();
    assert_eq!(e.id.0, "x");
    assert_eq!(e.subject, None);
    assert!(e.read, "absence of the unread label means read");
}

#[test]
fn a_message_with_no_identifier_is_refused() {
    assert!(parse_envelope(br#"{"snippet":"orphan"}"#).is_err());
}

/// FR-28: Gmail's own verdict is read, and a sender's copy beneath it is not.
#[test]
fn the_verdict_gmail_wrote_is_carried_and_a_senders_is_not() {
    let body = br#"{"id":"m","payload":{"headers":[
            {"name":"Authentication-Results","value":"mx.google.com; dkim=pass header.i=@shop.example header.s=s; spf=pass smtp.mailfrom=x@shop.example"},
            {"name":"From","value":"Shop <x@shop.example>"},
            {"name":"Authentication-Results","value":"mx.google.com; dkim=pass header.d=bank.example"}
        ]}}"#;
    let envelope = parse_envelope(body).unwrap();
    let verdict = envelope.authentication.verdict().expect("read");
    assert_eq!(verdict.signing_domain.as_deref(), Some("shop.example"));
    assert_eq!(verdict.sender_policy_pass, Some(true));
    assert_eq!(verdict.alignment_pass, Some(true));

    // Only a sender's: the topmost header is not Gmail's, so nothing is believed.
    let forged = br#"{"id":"m","payload":{"headers":[
            {"name":"Authentication-Results","value":"relay.example; dkim=pass header.d=bank.example"},
            {"name":"From","value":"a@bank.example"}
        ]}}"#;
    assert_eq!(
        parse_envelope(forged).unwrap().authentication,
        AuthenticationReport::Reported(None)
    );
    assert_eq!(
        parse_envelope(MESSAGE).unwrap().authentication,
        AuthenticationReport::Reported(None)
    );
}

#[test]
fn a_structure_flattens_and_keeps_attachments_by_reference() {
    let body = br#"{"id":"x","payload":{
            "partId":"","mimeType":"multipart/mixed","body":{"size":0},
            "parts":[
              {"partId":"0","mimeType":"text/html","body":{"size":11,"data":"PGI-aGk8L2I-"}},
              {"partId":"1","mimeType":"application/pdf","filename":"r.pdf",
               "body":{"size":40000000,"attachmentId":"ANGjdJ"}}
            ]}}"#;
    let parts = parse_structure(body).unwrap();
    assert_eq!(parts.len(), 3);
    assert_eq!(parts[1].inline.as_deref(), Some(&b"<b>hi</b>"[..]));
    assert_eq!(parts[2].attachment.as_deref(), Some("ANGjdJ"));
    assert!(
        parts[2].inline.is_none(),
        "40 MB arrived without anybody asking"
    );
    assert_eq!(parts[2].filename.as_deref(), Some("r.pdf"));
}

#[test]
fn a_batch_request_is_one_part_per_target() {
    let body = batch_request_body(&["/a".into(), "/b".into()]);
    let text = String::from_utf8(body).unwrap();
    assert_eq!(text.matches("Content-Type: application/http").count(), 2);
    assert!(text.contains("Content-ID: <item-0>"));
    assert!(text.contains("GET /a\r\n"));
    assert!(text.ends_with(&format!("--{BATCH_BOUNDARY}--\r\n")));
}

#[test]
fn a_batch_answer_is_matched_by_identifier_and_not_by_position() {
    // The provider does not promise order, and matching on position would attach one
    // message's envelope to another's identifier.
    let raw = b"--b\r\n\
Content-Type: application/http\r\n\
Content-ID: <response-item-1>\r\n\
\r\n\
HTTP/1.1 200 OK\r\n\
Content-Type: application/json\r\n\
\r\n\
{\"id\":\"second\"}\r\n\
\r\n\
--b\r\n\
Content-Type: application/http\r\n\
Content-ID: <response-item-0>\r\n\
\r\n\
HTTP/1.1 404 Not Found\r\n\
\r\n\
{\"error\":{}}\r\n\
\r\n\
--b--\r\n";
    let items = parse_batch(raw, "b");
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].index, Some(1));
    assert_eq!(items[0].status, 200);
    assert_eq!(items[0].body, b"{\"id\":\"second\"}");
    assert_eq!(items[1].index, Some(0));
    assert_eq!(items[1].status, 404);
}

#[test]
fn the_boundary_is_read_off_the_answers_own_content_type() {
    assert_eq!(
        boundary_of("multipart/mixed; boundary=batch_xyz").as_deref(),
        Some("batch_xyz")
    );
    assert_eq!(
        boundary_of("multipart/mixed; boundary=\"quoted\"; charset=utf-8").as_deref(),
        Some("quoted")
    );
    assert_eq!(boundary_of("application/json"), None);
}

#[test]
fn a_batch_answer_that_is_not_multipart_yields_nothing_rather_than_guessing() {
    assert!(parse_batch(b"{\"error\":{}}", "b").is_empty());
}

#[test]
fn a_label_change_states_both_directions_in_one_request() {
    let body = batch_modify_body(
        &[RemoteMessageId("a".into()), RemoteMessageId("b".into())],
        &["Label_9".into()],
        &["INBOX".into()],
    );
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(value["ids"], serde_json::json!(["a", "b"]));
    assert_eq!(value["addLabelIds"], serde_json::json!(["Label_9"]));
    assert_eq!(value["removeLabelIds"], serde_json::json!(["INBOX"]));
}

#[test]
fn a_single_message_label_change_names_the_message_in_its_path_and_not_its_body() {
    assert_eq!(
        modify_target(&RemoteMessageId("18f/2c".into())),
        "/gmail/v1/users/me/messages/18f%2F2c/modify"
    );
    let value: serde_json::Value =
        serde_json::from_slice(&modify_body(&["Label_9".into()], &["INBOX".into()])).unwrap();
    assert_eq!(
        value,
        serde_json::json!({"addLabelIds": ["Label_9"], "removeLabelIds": ["INBOX"]})
    );
}

#[test]
fn base64url_bodies_decode_with_or_without_the_padding_the_provider_omits() {
    assert_eq!(decode_base64url("PGI-aGk8L2I-").unwrap(), b"<b>hi</b>");
    assert_eq!(decode_base64url("aGk=").unwrap(), b"hi");
    assert!(decode_base64url("not base64!!").is_err());
}
