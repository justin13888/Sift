//! Authorization, the mailbox address, and the doorbell that is not there.

use super::*;

// ---------------------------------------------------------------------------
// 7. Authorization, and the doorbell that is not there.
// ---------------------------------------------------------------------------

#[test]
fn every_request_carries_the_bearer_and_the_adapter_never_decides_to_refresh_it() {
    let g = gmail(account());
    let _ = g.enumerate_folders().unwrap();
    assert_eq!(
        replay_of(&g).header_of(0, "authorization"),
        Some("Bearer an-access-token")
    );
}

#[test]
fn a_rejected_token_is_reported_rather_than_confused_with_a_denied_grant() {
    // Only the refresh can conclude that the grant is gone. D-88's classifier lives in the
    // credential broker, and an adapter that decided this itself would prompt the user to
    // re-authenticate every time a token expired.
    let mut r = Replay::new();
    r.respond(
        "GET",
        &wire::labels_target(),
        Response {
            status: 401,
            headers: vec![],
            body: br#"{"error":{"code":401,"message":"Invalid Credentials"}}"#.to_vec(),
        },
    );
    let g = gmail(r);
    assert_eq!(g.enumerate_folders(), Err(GmailError::TokenRejected));
}

#[test]
fn a_refused_sync_carries_the_providers_machine_reason_and_not_its_words() {
    // The two refusals a freshly added account meets: the API turned off in the client's
    // project, and the mail permission left unticked at consent. Both are well-formed and
    // settled, and each names why by a neutral meaning — the prose, which names the project,
    // stays in the error the caller is handed.
    use sift_provider::adapter::{Denial, Failure, Reason};
    for (detail, denial) in [
        ("SERVICE_DISABLED", Denial::ServiceDisabled),
        ("ACCESS_TOKEN_SCOPE_INSUFFICIENT", Denial::ScopeInsufficient),
    ] {
        let mut r = Replay::new();
        r.respond(
            "GET",
            &wire::labels_target(),
            Response {
                status: 403,
                headers: vec![],
                body: format!(
                    r#"{{"error":{{"code":403,"message":"project 000000000000 refused","status":"PERMISSION_DENIED","details":[{{"@type":"type.googleapis.com/google.rpc.ErrorInfo","reason":"{detail}"}}]}}}}"#
                )
                .into_bytes(),
            },
        );
        let g = gmail(r);
        let error = g.enumerate_folders().unwrap_err();
        assert_eq!(g.classify(&error), Failure::Permanent, "{detail}");
        assert_eq!(
            g.reason(&error),
            Reason::Denied {
                status: 403,
                denial
            },
            "{detail}"
        );
    }
}

#[test]
fn the_mailbox_address_is_the_profiles_and_costs_one_request_it_already_makes() {
    // D-89: read once at sign-in, from the document D-82's cursor comes from — so the
    // endpoint list gains nothing and the answer is the provider's, not the user's label.
    let g = gmail(account());
    assert_eq!(
        g.mailbox_address(),
        Ok(Some("someone@example.test".to_owned()))
    );
    let performed: Vec<String> = replay_of(&g)
        .performed
        .iter()
        .map(|e: &Exchange| e.target.clone())
        .collect();
    assert_eq!(performed, [wire::profile_target()]);
}

#[test]
fn a_rejected_token_leaves_the_mailbox_address_a_failure_the_caller_can_read_as_unknown() {
    let mut r = Replay::new();
    r.respond(
        "GET",
        &wire::profile_target(),
        Response {
            status: 401,
            headers: vec![],
            body: br#"{"error":{"code":401,"message":"Invalid Credentials"}}"#.to_vec(),
        },
    );
    let g = gmail(r);
    assert_eq!(g.mailbox_address(), Err(GmailError::TokenRejected));
}

#[test]
fn a_replaced_token_is_the_one_the_next_request_carries() {
    let g = gmail(account());
    let _ = g.enumerate_folders().unwrap();
    g.set_access_token("a-refreshed-token");
    let _ = g.enumerate_folders().unwrap();
    assert_eq!(
        replay_of(&g).header_of(1, "authorization"),
        Some("Bearer a-refreshed-token")
    );
}

#[test]
fn asking_for_a_doorbell_refuses_rather_than_quietly_succeeding() {
    // A watch that returned Ok and watched nothing is the worst of the three answers: the
    // scheduler would stop polling and the account would silently go stale.
    let g = gmail(account());
    assert!(matches!(
        g.watch(&[inbox()]),
        Err(GmailError::Unsupported(_))
    ));
}

#[test]
fn the_replay_harness_is_not_on_anybodys_data_plan() {
    let g = gmail(account());
    let _ = g.enumerate_folders().unwrap();
    assert_eq!(g.wire_bytes(), (0, 0));
}
