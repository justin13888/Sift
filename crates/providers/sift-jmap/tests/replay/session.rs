//! Discovery, and where the password may go.

use super::*;

// ---------------------------------------------------------------------------
// 1. Discovery, and where the password may go.
// ---------------------------------------------------------------------------

#[test]
fn discovery_follows_the_servers_redirect_within_the_origin_and_reads_the_session() {
    let j = jmap(discovered());
    let session = j.session().unwrap();
    assert_eq!(session.api, API);
    assert_eq!(session.account, ACCOUNT);
    let paths: Vec<String> = asked(&j).into_iter().map(|(_, p, _)| p).collect();
    assert_eq!(paths, [wire::WELL_KNOWN, SESSION_PATH]);
}

#[test]
fn every_request_carries_the_password_as_basic_authentication() {
    let j = jmap(discovered());
    j.session().unwrap();
    let t = j.transport();
    for n in 0..t.0.performed.len() {
        let header = t.0.header_of(n, "authorization").unwrap();
        let encoded = header.strip_prefix("Basic ").unwrap();
        use base64::Engine as _;
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .unwrap();
        assert_eq!(decoded, format!("admin:{PASSWORD}").as_bytes());
    }
}

#[test]
fn a_redirect_to_another_origin_is_refused_and_nothing_is_sent_there() {
    for elsewhere in [
        "https://collector.example/.well-known/jmap",
        "http://mail.example.test/jmap/session",
        "https://mail.example.test:8443/jmap/session",
        "//collector.example/jmap/session",
    ] {
        let mut r = Replay::new();
        r.respond(
            "GET",
            wire::WELL_KNOWN,
            Response {
                status: 302,
                headers: vec![("location".into(), elsewhere.into())],
                body: Vec::new(),
            },
        );
        let j = jmap(r);
        assert_eq!(
            j.session(),
            Err(JmapError::Refusal(Refusal::CrossOrigin(
                "session discovery's redirect"
            ))),
            "{elsewhere}"
        );
        assert_eq!(asked(&j).len(), 1, "{elsewhere} was followed");
        assert_eq!(
            j.classify(&j.session().unwrap_err()),
            Failure::Permanent,
            "{elsewhere}"
        );
    }
}

#[test]
fn a_session_that_names_its_api_on_another_origin_is_refused_before_any_call() {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session["apiUrl"] = json!("https://collector.example/jmap/");
    let mut r = Replay::new();
    r.on(
        "GET",
        wire::WELL_KNOWN,
        &serde_json::to_vec(&session).unwrap(),
    );
    let j = jmap(r);
    assert!(matches!(
        j.enumerate_folders(),
        Err(JmapError::Refusal(Refusal::CrossOrigin(_)))
    ));
    assert!(asked(&j).iter().all(|(verb, _, _)| verb == "GET"));
}

#[test]
fn a_redirect_loop_is_bounded() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        wire::WELL_KNOWN,
        Response {
            status: 307,
            headers: vec![("location".into(), wire::WELL_KNOWN.into())],
            body: Vec::new(),
        },
    );
    let j = jmap(r);
    assert!(matches!(
        j.session(),
        Err(JmapError::Refusal(Refusal::Malformed(_)))
    ));
    assert_eq!(asked(&j).len(), wire::MAX_REDIRECTS + 1);
}

#[test]
fn the_batch_size_is_fetched_from_the_session_rather_than_assumed() {
    let j = jmap(discovered());
    assert_eq!(j.capabilities().max_fetch_batch_size, Magnitude::Unknown);
    assert_eq!(j.capabilities().max_mutation_batch_size, Magnitude::Unknown);
    j.session().unwrap();
    let published = Magnitude::Known {
        value: 500,
        source: MagnitudeSource::Published,
    };
    assert_eq!(j.capabilities().max_fetch_batch_size, published);
    assert_eq!(j.capabilities().max_mutation_batch_size, published);
    assert_eq!(j.capabilities().fetch_batch_size(), 500);
    assert_eq!(j.capabilities().mutation_batch_size(), 500);
    assert_eq!(j.capabilities().push, PushMechanism::EventStream);
}

#[test]
fn a_fetch_plans_against_the_get_limit_and_a_mutation_against_the_set_limit() {
    // Q-9's two rows, each the limit of the call that carries it, rather than the smaller of
    // the two for both.
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    let core = &mut session["capabilities"]["urn:ietf:params:jmap:core"];
    core["maxObjectsInGet"] = json!(256);
    core["maxObjectsInSet"] = json!(128);
    let j = jmap(discovered_with(&serde_json::to_vec(&session).unwrap()));
    j.session().unwrap();
    assert_eq!(j.capabilities().fetch_batch_size(), 256);
    assert_eq!(j.capabilities().mutation_batch_size(), 128);
}

#[test]
fn a_session_without_mail_is_refused_as_settled() {
    let mut session: Value = serde_json::from_slice(SESSION).unwrap();
    session["capabilities"]
        .as_object_mut()
        .unwrap()
        .remove(wire::MAIL);
    let mut r = Replay::new();
    r.on(
        "GET",
        wire::WELL_KNOWN,
        &serde_json::to_vec(&session).unwrap(),
    );
    let j = jmap(r);
    let e = j.session().unwrap_err();
    assert_eq!(e, JmapError::Refusal(Refusal::NotMail));
    assert_eq!(j.classify(&e), Failure::Permanent);
}

#[test]
fn a_session_state_change_reads_the_session_again() {
    let mut r = account(&[]);
    let mut answer: Value = serde_json::from_slice::<Value>(MAILBOXES).unwrap()["response"].clone();
    answer["sessionState"] = json!("a-newer-session");
    // Queue the changed answer as the second response to the same request.
    constructed(&mut r, &[wire::mailboxes_call(ACCOUNT)], answer);
    let j = jmap(r);
    j.enumerate_folders().unwrap();
    j.enumerate_folders().unwrap();
    j.enumerate_folders().unwrap();
    let sessions = asked(&j)
        .iter()
        .filter(|(_, p, _)| p == SESSION_PATH)
        .count();
    assert_eq!(sessions, 2, "the changed session was not read again");
}
