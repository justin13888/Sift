//! The protocol's tests.

use super::*;

fn origin() -> Origin {
    Origin::parse("https://mail.example.test").unwrap()
}

#[test]
fn an_origin_is_https_and_nothing_but_a_host_and_port() {
    assert_eq!(
        Origin::parse("mail.example.test:8443"),
        Ok(Origin {
            host: "mail.example.test".into(),
            port: 8443
        })
    );
    assert_eq!(Origin::parse("HTTPS://Mail.Example.Test/"), Ok(origin()));
    assert_eq!(
        Origin::parse("https://[fd00::1]:8443").map(|o| (o.host, o.port)),
        Ok(("fd00::1".into(), 8443))
    );
    for refused in [
        "http://mail.example.test",
        "ftp://mail.example.test",
        "https://user@mail.example.test",
        "https://mail.example.test/jmap",
        "https://mail.example.test?x",
        "https://mail.example.test:port",
        "fd00::1",
        "https://fd00::1:8443",
        "https://",
        "",
    ] {
        assert!(Origin::parse(refused).is_err(), "{refused} was accepted");
    }
}

/// FR-28: the verdict the account's own server wrote is carried, and is believed only
/// under the name the account was added at.
#[test]
fn an_envelope_carries_the_verdict_its_own_server_wrote() {
    let email = json!({
        "id": "m",
        "from": [{ "email": "x@shop.example.test" }],
        AUTHENTICATION_RESULTS: [
            "mail.example.test; dkim=pass header.d=shop.example.test; spf=pass smtp.mailfrom=x@shop.example.test",
            "mail.example.test; dkim=pass header.d=bank.example.test",
        ],
    });
    let envelope = parse_envelope(&email, "mail.example.test").unwrap();
    let verdict = envelope.authentication.verdict().expect("read");
    assert_eq!(verdict.signing_domain.as_deref(), Some("shop.example.test"));
    assert_eq!(verdict.alignment_pass, Some(true));
    // Another name is not this account's server.
    assert_eq!(
        parse_envelope(&email, "other.example.test")
            .unwrap()
            .authentication,
        AuthenticationReport::Reported(None)
    );
    assert!(ENVELOPE_PROPERTIES.contains(&AUTHENTICATION_RESULTS));
}

#[test]
fn an_origin_written_out_reads_back_as_itself() {
    // What an account records is the written form, so it must parse to the same origin.
    for (typed, written) in [
        ("Mail.Example.Test", "https://mail.example.test"),
        (
            "https://mail.example.test:443/",
            "https://mail.example.test",
        ),
        ("mail.example.test:8443", "https://mail.example.test:8443"),
        ("https://[fd00::1]:8443", "https://[fd00::1]:8443"),
        ("[fd00::1]", "https://[fd00::1]"),
    ] {
        let origin = Origin::parse(typed).expect(typed);
        assert_eq!(origin.to_string(), written);
        assert_eq!(Origin::parse(&origin.to_string()), Ok(origin));
    }
}

#[test]
fn only_this_origin_yields_a_path() {
    let o = origin();
    assert_eq!(o.path_of("/jmap/"), Some("/jmap/".into()));
    assert_eq!(
        o.path_of("https://mail.example.test/jmap/session"),
        Some("/jmap/session".into())
    );
    assert_eq!(
        o.path_of("https://MAIL.example.test:443/jmap/"),
        Some("/jmap/".into())
    );
    for elsewhere in [
        "https://elsewhere.example/jmap/",
        "https://mail.example.test:8443/jmap/",
        "http://mail.example.test/jmap/",
        "//elsewhere.example/jmap/",
        "https://mail.example.test@elsewhere.example/",
        "https://fd00::1/jmap/",
        "jmap/session",
        "javascript:alert(1)",
    ] {
        assert_eq!(o.path_of(elsewhere), None, "{elsewhere} was followed");
    }
}

#[test]
fn a_request_declares_core_and_mail_and_never_submission() {
    let body: Value = serde_json::from_slice(&request_body(&[state_call("a")])).unwrap();
    assert_eq!(body["using"], json!([CORE, MAIL]));
    assert!(!String::from_utf8_lossy(&request_body(&[state_call("a")])).contains(SUBMISSION));
}

#[test]
fn a_method_error_is_read_and_a_stale_state_is_progress() {
    let answers = parse_answers(
        br#"{"methodResponses":[["error",{"type":"cannotCalculateChanges"},"c"],
                ["error",{"type":"accountNotFound"},"m"]],"sessionState":"s1"}"#,
    )
    .unwrap();
    assert_eq!(
        answers.of("c", "Email/changes"),
        Err(Refusal::CursorInvalidated)
    );
    assert_eq!(
        answers.of("m", "Mailbox/get"),
        Err(Refusal::Method {
            kind: "accountNotFound".into()
        })
    );
    assert!(matches!(
        answers.of("x", "Mailbox/get"),
        Err(Refusal::Malformed(_))
    ));
    assert_eq!(answers.session_state.as_deref(), Some("s1"));
}

#[test]
fn a_session_pointing_elsewhere_is_refused() {
    let body = br#"{"capabilities":{"urn:ietf:params:jmap:core":{},"urn:ietf:params:jmap:mail":{}},
            "primaryAccounts":{"urn:ietf:params:jmap:mail":"a"},
            "apiUrl":"https://collector.example/jmap/","downloadUrl":"/d/{blobId}","state":"s"}"#;
    assert_eq!(
        parse_session(&origin(), body),
        Err(Refusal::CrossOrigin("the session's API address"))
    );
}

#[test]
fn a_session_without_mail_is_not_a_mail_account() {
    let body = br#"{"capabilities":{"urn:ietf:params:jmap:core":{}},"primaryAccounts":{},
            "apiUrl":"/jmap/","downloadUrl":"/d","state":"s"}"#;
    assert_eq!(parse_session(&origin(), body), Err(Refusal::NotMail));
}

#[test]
fn a_pointer_segment_cannot_reach_another_property() {
    assert_eq!(pointer("a/b~c"), "a~1b~0c");
    assert_eq!(keyword_patch("x/y", true).0, "keywords/x~1y");
}

#[test]
fn a_keyword_is_an_imap_atom_and_never_a_system_state() {
    for ok in ["receipts", "Work-2026", "a.b_c"] {
        assert!(is_keyword(ok), "{ok}");
    }
    for refused in ["", "two words", "$seen", "a(b", "quo\"te", "naïve", "a]b"] {
        assert!(!is_keyword(refused), "{refused}");
    }
}

#[test]
fn a_blob_identifier_cannot_escape_its_path_segment() {
    let target = download_target(
        "/jmap/download/{accountId}/{blobId}/{name}?accept={type}",
        "a1",
        "../x?y#z",
    );
    assert_eq!(
        target,
        "/jmap/download/a1/..%2Fx%3Fy%23z/part?accept=application%2Foctet-stream"
    );
}

#[test]
fn dates_round_trip_at_millisecond_precision() {
    for millis in [0, 1_700_000_000_000, 1_700_000_000_123, 951_782_400_000] {
        assert_eq!(utc_millis(&utc_date(millis)), Some(millis), "{millis}");
    }
    assert_eq!(utc_date(951_782_400_000), "2000-02-29T00:00:00Z");
    assert_eq!(
        utc_millis("2026-12-12T01:00:00+01:00"),
        utc_millis("2026-12-12T00:00:00Z")
    );
    assert_eq!(utc_millis("not a date"), None);
}

#[test]
fn a_fixture_key_ignores_key_order_and_whitespace_but_not_content() {
    let a = fixture_target("/jmap/", br#"{"a":1,"b":[1,2]}"#);
    let b = fixture_target("/jmap/", b"{ \"b\": [1, 2], \"a\": 1 }");
    let c = fixture_target("/jmap/", br#"{"a":2,"b":[1,2]}"#);
    assert_eq!(a, b);
    assert_ne!(a, c);
    assert_eq!(fixture_target("/jmap/", b""), "/jmap/");
}

#[test]
fn a_mailbox_carries_its_parent_and_whether_the_server_names_a_role() {
    // #285: nested by the server's own `parentId`, and standard by any role it names — one
    // FR-5 has a special use for, or one it does not.
    let parsed = parse_mailboxes(&json!({"list": [
        {"id": "a", "name": "Inbox", "parentId": null, "role": "inbox"},
        {"id": "b", "name": "Receipts", "parentId": "a", "role": null},
        {"id": "c", "name": "Starred", "role": "flagged"},
    ]}));
    assert_eq!(parsed[0].parent, None);
    assert_eq!(parsed[1].parent.as_deref(), Some("a"));
    assert!(parsed[0].is_system() && !parsed[1].is_system() && parsed[2].is_system());
    assert_eq!(parsed[2].special_use(), None);
}

#[test]
fn a_location_that_names_no_mailbox_matches_nothing() {
    let mailboxes = vec![Mailbox {
        id: "c".into(),
        name: "Junk Mail".into(),
        role: Some("junk".into()),
        parent: None,
    }];
    assert_eq!(
        search_filter(&[SearchTerm::Location("spam".into())], &mailboxes),
        Some(json!({"operator":"AND","conditions":[{"inMailbox":"c"}]}))
    );
    assert_eq!(
        search_filter(&[SearchTerm::Location("nowhere".into())], &mailboxes),
        None
    );
}

#[test]
fn the_change_stream_is_asked_for_mail_closing_after_one_change_and_without_pings() {
    // #176: a ping is a socket wake NFR-11 counts, and the transport reads an answer whole.
    assert_eq!(
        event_target("/jmap/eventsource/?types={types}&closeafter={closeafter}&ping={ping}"),
        "/jmap/eventsource/?types=Email&closeafter=state&ping=0"
    );
}

#[test]
fn only_a_state_event_with_data_is_a_change() {
    let change = b"event: state\ndata: {\"@type\":\"StateChange\",\"changed\":{}}\n\n";
    assert!(rang(change));
    // Every line ending the format allows.
    assert!(rang(b"event: state\r\ndata: {}\r\n\r\n"));
    assert!(rang(b"event: state\rdata: {}\r\r"));
    // A keep-alive, another type, an event with no data, nothing at all.
    assert!(!rang(b"event: ping\ndata: {\"interval\":0}\n\n"));
    assert!(!rang(b"event: other\ndata: {}\n\n"));
    assert!(!rang(b"event: state\n\n"));
    assert!(!rang(b""));
    // The type belongs to one event: a state type before a blank line does not carry over.
    assert!(!rang(b"event: state\n\ndata: {}\n\n"));
    // A ping first, then the change.
    assert!(rang(b"event: ping\ndata: {}\n\nevent: state\ndata: {}\n\n"));
    // A server that closed straight after the change, before its blank line.
    assert!(rang(b"event: state\ndata: {}"));
}

#[test]
fn a_session_names_its_change_stream_only_on_its_own_origin() {
    let session = |source: &str| {
        let body = serde_json::json!({
            "capabilities": { CORE: {}, MAIL: {} },
            "primaryAccounts": { MAIL: "a" },
            "apiUrl": "/jmap/",
            "downloadUrl": "/jmap/download/{accountId}/{blobId}/{name}?accept={type}",
            "eventSourceUrl": source,
        });
        parse_session(&origin(), &serde_json::to_vec(&body).unwrap()).unwrap()
    };
    assert_eq!(
        session("https://mail.example.test/events?types={types}").event_source,
        Some("/events?types={types}".into())
    );
    // Another origin is not followed — and is not a reason to refuse the session either.
    assert_eq!(
        session("https://elsewhere.example.test/events").event_source,
        None
    );
}
