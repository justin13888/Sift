//! Credentials, the doorbell, and D-89's mailbox address.

use super::*;

// ---------------------------------------------------------------------------
// 7. Credentials and the doorbell.
// ---------------------------------------------------------------------------

#[test]
fn every_request_carries_the_bearer_and_a_replaced_token_is_the_one_sent_next() {
    let mut r = Replay::new();
    r.on(
        "GET",
        &format!("{DELTA_BASE}?$deltatoken=round1"),
        DELTA_QUIET,
    );
    let g = graph(r);
    let _ = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    g.present_credential("a-refreshed-token");
    let _ = g.delta(&inbox(), Some(&live_cursor())).unwrap();
    assert_eq!(
        g.transport().header_of(0, "authorization"),
        Some("Bearer an-access-token")
    );
    assert_eq!(
        g.transport().header_of(1, "authorization"),
        Some("Bearer a-refreshed-token")
    );
}

#[test]
fn a_refused_token_is_its_own_class_and_not_a_permanent_failure() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        &start(&inbox()),
        status(
            401,
            br#"{"error":{"code":"InvalidAuthenticationToken","message":"x"}}"#,
        ),
    );
    let g = graph(r);
    let error = g.delta(&inbox(), None).unwrap_err();
    assert_eq!(g.classify(&error), Failure::CredentialRefused);
}

#[test]
fn asking_for_a_doorbell_refuses_rather_than_quietly_succeeding() {
    let g = graph(Replay::new());
    assert!(g.watch(&[inbox()]).is_err());
    assert!(g.transport().performed.is_empty());
}

// ---------------------------------------------------------------------------
// D-89: the address of the mailbox the token reaches.
// ---------------------------------------------------------------------------

fn me(body: &[u8]) -> Graph<Replay> {
    let mut r = Replay::new();
    r.respond("GET", &wire::rooted(&wire::me_target()), status(200, body));
    graph(r)
}

#[test]
fn the_mailbox_address_is_the_profiles_mail_and_costs_one_request_for_two_fields() {
    // A work or school account: `mail` is the mailbox's primary address, and the sign-in
    // name — which may be another alias — is not what is reported.
    let g = me(
        br#"{"mail":"Someone@contoso.example.invalid","userPrincipalName":"s.one@contoso.example.invalid"}"#,
    );
    assert_eq!(
        g.mailbox_address(),
        Ok(Some("Someone@contoso.example.invalid".to_owned()))
    );
    assert_eq!(
        wire_log(&g),
        ["GET /v1.0/me?$select=mail,userPrincipalName"]
    );
}

#[test]
fn a_personal_account_with_no_mail_field_reports_its_sign_in_name() {
    let g = me(br#"{"mail":null,"userPrincipalName":"someone@outlook.example.invalid"}"#);
    assert_eq!(
        g.mailbox_address(),
        Ok(Some("someone@outlook.example.invalid".to_owned()))
    );
}

#[test]
fn a_sign_in_name_that_is_not_an_address_leaves_the_address_unknown() {
    // A guest's name in a directory it was invited to, and a profile carrying neither field.
    for body in [
        &br#"{"mail":null,"userPrincipalName":"someone_example.invalid#EXT#@contoso.example.invalid"}"#[..],
        br#"{"mail":"","userPrincipalName":"not-an-address"}"#,
        br#"{}"#,
    ] {
        assert_eq!(me(body).mailbox_address(), Ok(None));
    }
}

#[test]
fn a_grant_without_the_profile_scope_is_refused_and_the_caller_reads_it_as_unknown() {
    // A grant made before D-88's amendment refreshes unchanged and cannot read the profile.
    // The refusal is the adapter's to report and the sign-in's to ignore; it is not a refused
    // token, so nothing reads it as one.
    let mut r = Replay::new();
    r.respond(
        "GET",
        &wire::rooted(&wire::me_target()),
        status(
            403,
            br#"{"error":{"code":"Authorization_RequestDenied","message":"Insufficient privileges to complete the operation."}}"#,
        ),
    );
    let g = graph(r);
    let refused = g.mailbox_address().unwrap_err();
    assert!(
        matches!(refused, sift_graph::GraphError::Refusal(_)),
        "{refused:?}"
    );
    assert_ne!(g.classify(&refused), Failure::CredentialRefused);
}

#[test]
fn a_rejected_token_leaves_the_mailbox_address_a_failure_the_caller_can_read_as_unknown() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        &wire::rooted(&wire::me_target()),
        status(401, br#"{"error":{"code":"InvalidAuthenticationToken"}}"#),
    );
    let g = graph(r);
    assert_eq!(
        g.mailbox_address(),
        Err(sift_graph::GraphError::TokenRejected)
    );
}

#[test]
fn a_captive_portals_page_is_not_read_as_an_address() {
    let g = me(b"<html>sign in to the hotel network</html>");
    let refused = g.mailbox_address().unwrap_err();
    assert_eq!(g.classify(&refused), Failure::Transient);
}

#[test]
fn every_failure_names_its_reason_and_keeps_its_class() {
    use sift_graph::GraphError;
    use sift_graph::wire::Refusal;
    use sift_provider::adapter::Reason;
    let g = graph(Replay::new());
    for (error, failure, reason) in [
        (
            GraphError::Transport(TransportError::Unresolved),
            Failure::Transient,
            Reason::NameUnresolved,
        ),
        (
            GraphError::Transport(TransportError::ServerError { status: 503 }),
            Failure::Transient,
            Reason::Status(503),
        ),
        (
            GraphError::Transport(TransportError::Inadmissible("a private address".into())),
            Failure::Permanent,
            Reason::AddressRefused,
        ),
        (
            GraphError::Refusal(Refusal::Malformed("a captive portal")),
            Failure::Transient,
            Reason::Malformed,
        ),
        (
            GraphError::TokenRejected,
            Failure::CredentialRefused,
            Reason::CredentialRejected,
        ),
    ] {
        assert_eq!(g.classify(&error), failure, "{error:?}");
        assert_eq!(g.reason(&error), reason, "{error:?}");
    }
}
