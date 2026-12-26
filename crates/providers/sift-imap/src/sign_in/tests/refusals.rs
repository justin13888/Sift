//! What a refusal is, what it is not, and what happens next.

use super::*;

#[test]
fn a_refused_password_asks_for_a_new_one() {
    for answer in [
        "S1 NO [AUTHENTICATIONFAILED] no",
        "S1 NO [authenticationfailed] no",
        "S1 NO [EXPIRED] no",
        "S1 NO no",
        "S1 NO [ALERT] no",
    ] {
        let mut talk = Talk::over_tls(password("user", "wrong"), None, OFFERS_PLAIN);
        talk.hears(answer);
        talk.failed(Failure::CredentialRefused);
        // It stays the reason once the connection is closed for it, and nothing more is sent.
        assert_eq!(talk.sign_in.closed(), Failure::CredentialRefused);
    }
}

#[test]
fn a_password_the_proof_shows_to_be_wrong_is_refused_by_either_answer() {
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    talk.challenged("e=invalid-proof");
    talk.failed(Failure::CredentialRefused);

    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    talk.hears("S1 NO no");
    talk.failed(Failure::CredentialRefused);
}

#[test]
fn a_server_that_cannot_answer_now_has_refused_no_password() {
    for code in ["UNAVAILABLE", "SERVERBUG", "INUSE", "LIMIT", "THROTTLED"] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
        talk.hears(&format!("S1 NO [{code}] later"));
        talk.failed(Failure::Unavailable);
    }
}

#[test]
fn a_connection_that_drops_has_refused_no_password() {
    // At every point the exchange can be cut, the password having been sent or not.
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    assert_eq!(talk.sign_in.closed(), Failure::Dropped);
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears_raw(b"S1 NO [AUTHENTICATIONFAILED] cut sho");
    assert_eq!(talk.step, Step::Read, "half a line was read as an answer");
    assert_eq!(talk.sign_in.closed(), Failure::Dropped);
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears("* BYE too many failures");
    talk.failed(Failure::Dropped);
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    assert_eq!(talk.sign_in.closed(), Failure::Dropped);
}

#[test]
fn a_right_password_and_a_refusal_is_not_a_wrong_password() {
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears("S1 NO [AUTHORIZATIONFAILED] not you");
    talk.failed(Failure::AccessRefused);

    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    talk.challenged(UNBOUND.1);
    talk.hears("S1 NO mailbox disabled");
    talk.failed(Failure::AccessRefused);
}

#[test]
fn a_command_refused_before_the_password_was_sent_is_not_a_wrong_password() {
    let mut talk = Talk::over_tls(
        password("user", "pencil"),
        None,
        "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] hello",
    );
    talk.hears("S1 NO not that one");
    talk.failed(Failure::Declined);
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears("S1 BAD what");
    talk.failed(Failure::Declined);
    assert!(
        !talk.sent.contains("LOGIN"),
        "fell back to a second mechanism"
    );
}

#[test]
fn a_scram_error_about_something_else_blames_nothing() {
    for reason in [
        "other-error",
        "invalid-encoding",
        "extensions-not-supported",
    ] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
        talk.challenged(CHALLENGE);
        talk.challenged(&format!("e={reason}"));
        talk.failed(Failure::Declined);
    }
}

/// Every point at which a server can answer before a password, a token or a proof was sent.
fn before_anything_was_presented() -> Vec<Talk> {
    let bare = |offer: &str| format!("* OK [CAPABILITY IMAP4rev1 {offer}] hello");
    let user = || password("user", "pencil");
    let talks = vec![
        Talk::over_tls(user(), EXPORTED, OFFERS_ALL),
        Talk::over_tls(user(), None, OFFERS_SCRAM),
        Talk::over_tls(user(), None, &bare("AUTH=SCRAM-SHA-256")),
        Talk::over_tls(user(), None, &bare("AUTH=PLAIN")),
        Talk::over_tls(password("user", "pässword"), None, &bare("")),
        Talk::over_tls(bearer("token"), None, &bare("AUTH=OAUTHBEARER")),
        Talk::over_tls(bearer("token"), None, &bare("AUTH=XOAUTH2")),
    ];
    let begun = [
        "AUTHENTICATE SCRAM-SHA-256-PLUS ",
        "AUTHENTICATE SCRAM-SHA-256 ",
        "AUTHENTICATE SCRAM-SHA-256\r\n",
        "AUTHENTICATE PLAIN\r\n",
        "LOGIN \"user\" {9}\r\n",
        "AUTHENTICATE OAUTHBEARER\r\n",
        "AUTHENTICATE XOAUTH2\r\n",
    ];
    assert_eq!(talks.len(), begun.len());
    for (talk, begun) in talks.iter().zip(begun) {
        assert!(talk.sent.starts_with(&format!("S1 {begun}")), "{begun}");
    }
    talks
}

#[test]
fn a_code_decides_even_before_anything_was_presented() {
    for (code, failure) in [
        // A mistyped user name, on a bound sign-in like on any other.
        ("AUTHENTICATIONFAILED", Failure::CredentialRefused),
        ("EXPIRED", Failure::CredentialRefused),
        ("AUTHORIZATIONFAILED", Failure::AccessRefused),
        ("CONTACTADMIN", Failure::AccessRefused),
        ("PRIVACYREQUIRED", Failure::AccessRefused),
        ("UNAVAILABLE", Failure::Unavailable),
    ] {
        for mut talk in before_anything_was_presented() {
            talk.hears(&format!("S1 NO [{code}] no"));
            talk.failed(failure);
        }
    }
}

#[test]
fn a_refusal_that_names_no_reason_before_anything_was_presented_blames_nothing() {
    // Neither the password nor the binding: the server may not have known the user name.
    for answer in ["S1 NO no", "S1 NO [ALERT] no", "S1 BAD no"] {
        for mut talk in before_anything_was_presented() {
            let sent = talk.sent.clone();
            talk.hears(answer);
            talk.failed(Failure::Declined);
            assert_eq!(talk.sent, sent, "tried something else");
        }
    }
}

#[test]
fn a_code_decides_even_after_the_password_was_proved() {
    for (code, failure) in [
        ("EXPIRED", Failure::CredentialRefused),
        ("AUTHENTICATIONFAILED", Failure::CredentialRefused),
        ("CONTACTADMIN", Failure::AccessRefused),
        ("INUSE", Failure::Unavailable),
    ] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
        talk.challenged(CHALLENGE);
        talk.challenged(UNBOUND.1);
        talk.hears(&format!("S1 NO [{code}] no"));
        talk.failed(failure);
    }
}

#[test]
fn a_command_called_bad_is_decided_by_its_code_and_blames_nothing_without_one() {
    for (answer, failure) in [
        ("S1 BAD [UNAVAILABLE] later", Failure::Unavailable),
        (
            "S1 BAD [AUTHENTICATIONFAILED] no",
            Failure::CredentialRefused,
        ),
        ("S1 BAD [CONTACTADMIN] no", Failure::AccessRefused),
        ("S1 BAD what", Failure::Declined),
        ("S1 BAD [CLIENTBUG] what", Failure::Declined),
    ] {
        // Before anything was presented, once the password was, and once it was proved.
        let mut talks = before_anything_was_presented();
        talks.push(Talk::over_tls(
            password("user", "pencil"),
            None,
            OFFERS_PLAIN,
        ));
        let mut proved = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
        proved.challenged(CHALLENGE);
        proved.challenged(UNBOUND.1);
        talks.push(proved);
        for mut talk in talks {
            let sent = talk.sent.clone();
            talk.hears(answer);
            talk.failed(failure);
            assert_eq!(talk.sent, sent, "tried something else");
        }
    }
}

#[test]
fn a_refusal_to_bind_is_one_the_server_names() {
    for reason in [
        "channel-binding-not-supported",
        "unsupported-channel-binding-type",
    ] {
        let mut talk = Talk::over_tls(password("user", "pencil"), EXPORTED, OFFERS_ALL);
        talk.challenged(&format!("e={reason}"));
        talk.failed(Failure::BindingRefused);
    }
    let mut talk = Talk::over_tls(password("user", "pencil"), EXPORTED, OFFERS_ALL);
    talk.challenged("e=unknown-user");
    talk.failed(Failure::CredentialRefused);
    let mut talk = Talk::over_tls(password("user", "pencil"), EXPORTED, OFFERS_ALL);
    talk.challenged(CHALLENGE);
    talk.challenged("e=channel-bindings-dont-match");
    talk.failed(Failure::BindingRefused);
}

#[test]
fn what_happens_next_is_the_table_in_the_document() {
    // D-148, row by row.
    let weaker = Failure::Weaker {
        remembered: Strength::Bound,
        offered: Strength::Proven,
    };
    for (failure, next) in [
        (Failure::Dropped, Next::Later),
        (Failure::Unavailable, Next::Later),
        (Failure::Untrusted, Next::Later),
        (Failure::TlsFailed, Next::Later),
        (Failure::StartTlsMissing, Next::Later),
        (Failure::StartTlsRefused, Next::Later),
        (Failure::Unintelligible, Next::Later),
        (Failure::Preauthenticated, Next::Later),
        (Failure::AccessRefused, Next::Later),
        (Failure::NoMechanism, Next::Later),
        (Failure::IterationCount, Next::Later),
        (Failure::CredentialRefused, Next::NewCredential),
        (Failure::CredentialUnusable, Next::NewCredential),
        (Failure::Declined, Next::Person),
        (weaker, Next::Person),
        (Failure::WeakerSecurity, Next::Person),
        (Failure::BindingRefused, Next::Person),
        (Failure::ServerUnproven, Next::Person),
    ] {
        assert_eq!(failure.next(), next, "{failure:?}");
    }
}
