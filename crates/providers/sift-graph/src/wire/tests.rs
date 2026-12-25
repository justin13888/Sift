//! The wire's tests.

use super::*;

#[test]
fn an_envelope_fetch_names_its_fields_and_never_expands() {
    let target = envelope_target(&RemoteMessageId("AAMk=".into()));
    assert!(target.contains("$select=id,conversationId,internetMessageId"));
    assert!(!target.contains("$expand"), "{target}");
    assert!(
        !target.contains("body,") && !target.ends_with(",body"),
        "an envelope asked for the body: {target}"
    );
}

#[test]
fn no_target_expands() {
    let id = RemoteMessageId("m".into());
    for target in [
        folders_target(),
        child_folders_target("f"),
        well_known_target("inbox"),
        delta_target(&RemoteFolderId("f".into())),
        envelope_target(&id),
        categories_target(&id),
        attachments_target(&id),
        body_target(&id),
    ] {
        assert!(!target.contains("$expand"), "{target}");
    }
}

#[test]
fn an_identifier_cannot_carry_a_second_path_segment_or_query() {
    let target = envelope_target(&RemoteMessageId("a/b?x=1".into()));
    assert!(
        target.starts_with("/me/messages/a%2Fb%3Fx%3D1?"),
        "{target}"
    );
}

#[test]
fn the_attachment_listing_does_not_ask_for_the_bytes() {
    let target = attachments_target(&RemoteMessageId("m".into()));
    assert!(!target.contains("contentBytes"));
}

#[test]
fn a_link_is_followed_only_to_the_provider() {
    assert_eq!(
        link_target("https://graph.microsoft.com/v1.0/me/mailFolders?$skip=10"),
        Ok("/v1.0/me/mailFolders?$skip=10".to_owned())
    );
    for hostile in [
        "https://evil.example/v1.0/me/mailFolders",
        "https://graph.microsoft.com.evil.example/v1.0/me",
        "http://graph.microsoft.com/v1.0/me",
        "https://graph.microsoft.com/beta/me/mailFolders",
        "/v1.0/me/mailFolders",
    ] {
        assert!(link_target(hostile).is_err(), "{hostile} was followed");
    }
}

#[test]
fn a_captive_portals_page_is_malformed_rather_than_authoritative() {
    assert!(matches!(
        parse_delta(b"<html>Sign in</html>", true),
        Err(Refusal::Malformed(_))
    ));
}

#[test]
fn a_well_formed_denial_carries_the_providers_own_words() {
    let r = refusal(
        403,
        br#"{"error":{"code":"ErrorAccessDenied","message":"Access is denied."}}"#,
    );
    assert_eq!(
        r,
        Refusal::Denied {
            status: 403,
            message: "Access is denied.".into()
        }
    );
}

#[test]
fn an_expired_link_is_recognised_by_status_or_by_its_code_and_a_missing_folder_is_not() {
    assert!(delta_link_expired(410, b"{}"));
    assert!(delta_link_expired(
        400,
        br#"{"error":{"code":"SyncStateNotFound","message":"x"}}"#
    ));
    assert!(delta_link_expired(
        400,
        br#"{"error":{"code":"resyncRequired","message":"x"}}"#
    ));
    assert!(!delta_link_expired(
        404,
        br#"{"error":{"code":"ErrorItemNotFound","message":"x"}}"#
    ));
    assert!(!delta_link_expired(400, b"not json"));
}

#[test]
fn the_first_round_discovers_and_a_later_round_delivers_and_refetches() {
    let body = br#"{"value":[{"id":"a"},{"id":"b","@removed":{"reason":"deleted"}}],
            "@odata.deltaLink":"https://graph.microsoft.com/v1.0/me/mailFolders/f/messages/delta?$deltatoken=t"}"#;
    let first = parse_delta(body, false).unwrap();
    assert_eq!(
        first.changes,
        vec![
            Change::Present {
                id: RemoteMessageId("a".into()),
                provenance: Provenance::Discovered
            },
            Change::Removed {
                id: RemoteMessageId("b".into())
            },
        ]
    );
    let later = parse_delta(body, true).unwrap();
    assert_eq!(
        later.changes,
        vec![
            Change::Present {
                id: RemoteMessageId("a".into()),
                provenance: Provenance::Delivered
            },
            Change::FlagsChanged {
                id: RemoteMessageId("a".into())
            },
            Change::Removed {
                id: RemoteMessageId("b".into())
            },
        ]
    );
    assert_eq!(
        later.delta.as_deref(),
        Some("/v1.0/me/mailFolders/f/messages/delta?$deltatoken=t")
    );
    assert_eq!(later.next, None);
}

#[test]
fn a_delta_page_with_no_way_forward_is_malformed() {
    assert!(parse_delta(br#"{"value":[]}"#, true).is_err());
}

#[test]
fn a_delta_link_to_another_host_is_refused() {
    let body = br#"{"value":[],"@odata.deltaLink":"https://evil.example/v1.0/x"}"#;
    assert!(parse_delta(body, true).is_err());
}

#[test]
fn a_message_resource_becomes_an_envelope() {
    let value: serde_json::Value = serde_json::from_str(
            r#"{"id":"m1","conversationId":"c1","internetMessageId":"<a@example.invalid>",
                "subject":"Hello","from":{"emailAddress":{"name":"A","address":"a@example.invalid"}},
                "toRecipients":[{"emailAddress":{"address":"b@example.invalid"}}],
                "ccRecipients":[{"emailAddress":{"address":"c@example.invalid"}}],
                "receivedDateTime":"2026-09-01T10:00:00Z","sentDateTime":"2026-09-01T09:59:58Z",
                "bodyPreview":"Hi","parentFolderId":"inbox-id","categories":["Receipts"],
                "isRead":true,"flag":{"flagStatus":"flagged"}}"#,
        )
        .unwrap();
    let e = parse_envelope(&value).unwrap();
    assert_eq!(e.cc, vec!["c@example.invalid".to_owned()]);
    assert!(ENVELOPE_SELECT.contains(&"ccRecipients"));
    assert_eq!(e.thread_id.as_deref(), Some("c1"));
    assert_eq!(
        e.internet_message_id.as_deref(),
        Some("<a@example.invalid>")
    );
    assert_eq!(e.from.as_deref(), Some("a@example.invalid"));
    assert_eq!(e.to, vec!["b@example.invalid".to_owned()]);
    assert_eq!(e.received_at_millis, 1_788_256_800_000);
    assert_eq!(e.origination_date_millis, Some(1_788_256_798_000));
    assert_eq!(e.folders, vec![RemoteFolderId("inbox-id".into())]);
    assert_eq!(e.tags, vec!["Receipts".to_owned()]);
    assert!(e.read && e.flagged);
    // The envelope fetch leaves the header block behind, so it did not ask.
    assert_eq!(e.authentication, AuthenticationReport::Unasked);
    assert_eq!(e.unsubscribe, UnsubscribeReport::Unasked);
}

/// A header block in the shape Exchange Online delivers: its own verdict with no
/// identifier, above the one the message arrived with, which it renamed.
fn delivered(own: &str, extra: &str) -> serde_json::Value {
    serde_json::json!({
        "id": "m1",
        "from": {"emailAddress": {"address": "letters@news.example"}},
        "internetMessageHeaders": [
            {"name": "Received", "value": "from relay.example by mx.example"},
            {"name": "Authentication-Results", "value": own},
            {"name": "Authentication-Results-Original",
             "value": "relay.example; dkim=pass header.d=bank.example"},
            {"name": extra, "value": "spf=pass smtp.mailfrom=bank.example; \
                dkim=pass header.d=bank.example"},
        ],
    })
}

const OWN: &str = "spf=pass (sender IP is 192.0.2.1) smtp.mailfrom=news.example; \
        dkim=pass (signature was verified) header.d=news.example;dmarc=pass action=none \
        header.from=news.example;compauth=pass reason=100";

#[test]
fn the_services_sole_header_is_the_verdict_and_a_renamed_one_is_not() {
    let value = delivered(OWN, "X-Unrelated");
    let v = parse_authentication(&value).expect("believed");
    assert_eq!(v.signing_domain.as_deref(), Some("news.example"));
    assert_eq!(v.sender_policy_pass, Some(true));
    assert_eq!(v.alignment_pass, Some(true));
    // And a resource read as an envelope carries it too.
    assert_eq!(
        parse_envelope(&value).unwrap().authentication,
        AuthenticationReport::Reported(Some(v))
    );
}

#[test]
fn a_second_header_bearing_the_name_means_nothing_is_believed() {
    // Whatever case it is written in, a second `Authentication-Results` is one the rename
    // did not reach, so neither can be told from a sender's.
    let value = delivered(OWN, "authentication-results");
    assert_eq!(parse_authentication(&value), None);
}

#[test]
fn a_header_naming_a_server_or_no_header_block_is_no_verdict() {
    let named = delivered("mx.example; dkim=pass header.d=news.example", "X-Unrelated");
    assert_eq!(parse_authentication(&named), None);
    let bare = serde_json::json!({"id": "m1"});
    assert_eq!(parse_authentication(&bare), None);
}

#[test]
fn a_completed_flag_is_not_flagged() {
    let value: serde_json::Value =
        serde_json::from_str(r#"{"id":"m1","flag":{"flagStatus":"complete"}}"#).unwrap();
    assert!(!parse_envelope(&value).unwrap().flagged);
}

#[test]
fn a_message_with_no_identifier_is_refused() {
    assert!(parse_envelope(&serde_json::json!({"subject":"x"})).is_err());
}

#[test]
fn timestamps_read_with_and_without_a_fraction_or_an_offset() {
    assert_eq!(iso_millis("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(iso_millis("1970-01-01T00:00:01.5Z"), Some(1_500));
    assert_eq!(iso_millis("2000-03-01T00:00:00Z"), Some(951_868_800_000));
    assert_eq!(
        iso_millis("2026-09-01T12:00:00+02:00"),
        iso_millis("2026-09-01T10:00:00Z")
    );
    assert_eq!(iso_millis("yesterday"), None);
    assert_eq!(iso_millis("2026-13-01T00:00:00Z"), None);
}

#[test]
fn a_batch_body_is_one_indexed_element_per_request() {
    let body = batch_body(&[
        BatchRequest::get("/me/messages/a".into()),
        BatchRequest::with_body(
            "PATCH",
            "/me/messages/b".into(),
            serde_json::json!({"isRead":true}),
        ),
    ]);
    let value: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let requests = value["requests"].as_array().unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0]["id"], "0");
    assert!(requests[0].get("headers").is_none());
    assert_eq!(requests[1]["id"], "1");
    assert_eq!(requests[1]["headers"]["Content-Type"], "application/json");
    assert_eq!(requests[1]["body"]["isRead"], true);
}

#[test]
fn a_batch_answer_is_read_per_element_and_an_unasked_index_is_dropped() {
    let answer = br#"{"responses":[
            {"id":"1","status":429,"headers":{"Retry-After":"7"},"body":{}},
            {"id":"0","status":200,"body":{"id":"a"}},
            {"id":"9","status":200,"body":{"id":"z"}}
        ]}"#;
    let items = parse_batch(answer, 2).unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].index, 1);
    assert_eq!(items[0].retry_after_millis, Some(7_000));
    assert_eq!(items[1].index, 0);
    assert_eq!(items[1].status, 200);
}

#[test]
fn a_reference_attachment_is_not_described_as_bytes_to_fetch() {
    let page = parse_attachments(
            br##"{"value":[
                {"@odata.type":"#microsoft.graph.fileAttachment","id":"a1","name":"r.pdf","contentType":"Application/PDF","size":41943040,"isInline":false},
                {"@odata.type":"#microsoft.graph.referenceAttachment","id":"a2","name":"link","size":10},
                {"@odata.type":"#microsoft.graph.itemAttachment","id":"a3","name":"fwd","size":900}
            ]}"##,
        )
        .unwrap();
    let ids: Vec<&str> = page.attachments.iter().map(|a| a.id.as_str()).collect();
    assert_eq!(ids, ["a1", "a3"]);
    assert_eq!(page.attachments[0].media_type, "application/pdf");
    assert_eq!(page.attachments[1].media_type, "message/rfc822");
}
