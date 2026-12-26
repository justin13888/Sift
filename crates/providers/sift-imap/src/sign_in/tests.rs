//! Recorded-style conversations with a server: each mechanism, and each way to be cheated.

use super::*;
use sift_foundation::limits::{L54_SIGN_IN_LINE_BYTES, L55_SIGN_IN_LINES};

const NONCE: &str = "rOprNGfwEbeRWgbNEkqO";
const CHALLENGE: &str =
    "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";
/// RFC 7677's own answer and proof, for a sign-in with nothing to bind to.
const UNBOUND: (&str, &str) = (
    "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
     p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=",
    "v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=",
);
/// The same exchange where the server offered no binding, and where it is bound to sevens.
/// Computed by another implementation, not by this one.
const NOT_OFFERED: (&str, &str) = (
    "c=eSws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
     p=FoqiHTtQEDE8lz1CdaEe3tK4mS+iMDTl77SPyDS53DY=",
    "v=dI4KpiQJwBr1+V+K6U1dA6l6I4I9DUNXWND4pcpRU3U=",
);
const BOUND: (&str, &str) = (
    "c=cD10bHMtZXhwb3J0ZXIsLAcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcHBwcH,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,\
     p=R2bHiXqaT4RLSd/UZxfg2gBdXS2SdQOUTTLyTSXHnZA=",
    "v=KxSI8XUdIxGURZaCAWDeABIWU/CJ/li73fGLRvz4Lw0=",
);

const EXPORTED: Option<[u8; 32]> = Some([7; 32]);
const OFFERS_ALL: &str = "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN AUTH=SCRAM-SHA-256 \
                          AUTH=SCRAM-SHA-256-PLUS AUTH=OAUTHBEARER AUTH=XOAUTH2] hello";
const OFFERS_SCRAM: &str =
    "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN AUTH=SCRAM-SHA-256] hello";
const OFFERS_PLAIN: &str = "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN] hello";

fn plan(user: &str, credential: Credential) -> Plan {
    Plan {
        host: "server.example.com".to_owned(),
        port: 143,
        security: Security::ImplicitTls,
        user: user.to_owned(),
        credential,
        remembered: None,
        unbound: false,
    }
}

fn password(user: &str, password: &str) -> Plan {
    plan(user, Credential::Password(Secret::new(password.to_owned())))
}

fn bearer(token: &str) -> Plan {
    plan(
        "user@example.com",
        Credential::Bearer(Secret::new(token.to_owned())),
    )
}

fn remembering(plan: Plan, strength: Strength) -> Plan {
    Plan {
        remembered: Some(Remembered {
            security: plan.security,
            strength,
        }),
        ..plan
    }
}

fn b64(text: &str) -> String {
    String::from_utf8(secret::encode(text.as_bytes()).to_vec()).unwrap()
}

/// One conversation, and everything Sift has written in it.
struct Talk {
    sign_in: SignIn,
    step: Step,
    sent: String,
}

impl Talk {
    fn start(plan: Plan) -> Self {
        let (sign_in, step) = SignIn::with_nonce(plan, NONCE.to_owned());
        Self {
            sign_in,
            step,
            sent: String::new(),
        }
    }

    /// Over implicit TLS with a good certificate, as far as the greeting.
    fn over_tls(plan: Plan, channel_binding: Option<[u8; 32]>, greeting: &str) -> Self {
        let mut talk = Self::start(plan);
        assert_eq!(talk.step, Step::Secure, "something came before TLS");
        talk.handshake(Handshake::Verified { channel_binding });
        assert_eq!(talk.step, Step::Read);
        talk.hears(greeting);
        talk
    }

    fn handshake(&mut self, handshake: Handshake) {
        self.step = self.sign_in.secured(handshake);
        self.note();
    }

    fn hears(&mut self, line: &str) {
        self.hears_raw(format!("{line}\r\n").as_bytes());
    }

    fn hears_raw(&mut self, bytes: &[u8]) {
        self.step = self.sign_in.receive(bytes);
        self.note();
    }

    fn challenged(&mut self, challenge: &str) {
        self.hears(&format!("+ {}", b64(challenge)));
    }

    fn note(&mut self) {
        if let Step::Send(bytes) = &self.step {
            self.sent
                .push_str(core::str::from_utf8(bytes.as_bytes()).unwrap());
        }
    }

    #[track_caller]
    fn said(&self, line: &str) {
        let Step::Send(bytes) = &self.step else {
            panic!("nothing was sent: {:?}", self.step);
        };
        let sent = core::str::from_utf8(bytes.as_bytes()).unwrap();
        assert_eq!(sent, format!("{line}\r\n"));
    }

    #[track_caller]
    fn signed_in(&self, mechanism: Mechanism) {
        let Step::SignedIn(done) = &self.step else {
            panic!("not signed in: {:?}", self.step);
        };
        assert_eq!(done.mechanism, mechanism);
        assert_eq!(done.remembered.strength, mechanism.strength());
    }

    #[track_caller]
    fn failed(&self, failure: Failure) {
        assert_eq!(self.step, Step::Failed(failure));
    }
}

// ── Each mechanism ──────────────────────────────────────────────────────────────────────────

#[test]
fn a_server_that_offers_everything_is_signed_in_to_with_a_bound_proof() {
    let mut talk = Talk::over_tls(password("user", "pencil"), EXPORTED, OFFERS_ALL);
    talk.said(&format!(
        "S1 AUTHENTICATE SCRAM-SHA-256-PLUS {}",
        b64("p=tls-exporter,,n=user,r=rOprNGfwEbeRWgbNEkqO")
    ));
    talk.challenged(CHALLENGE);
    talk.said(&b64(BOUND.0));
    talk.challenged(BOUND.1);
    talk.said("");
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::ScramSha256Plus);
}

#[test]
fn a_connection_with_nothing_to_bind_to_says_so() {
    // The flag is `n` even though the server offers binding: Sift has none to give, and the
    // other flag would have the server take this for an attack.
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_ALL);
    talk.said(&format!(
        "S1 AUTHENTICATE SCRAM-SHA-256 {}",
        b64("n,,n=user,r=rOprNGfwEbeRWgbNEkqO")
    ));
    talk.challenged(CHALLENGE);
    talk.said(&b64(UNBOUND.0));
    talk.challenged(UNBOUND.1);
    talk.said("");
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::ScramSha256);
}

#[test]
fn an_offer_of_binding_that_was_removed_on_the_way_is_found_out_by_the_server() {
    let mut talk = Talk::over_tls(password("user", "pencil"), EXPORTED, OFFERS_SCRAM);
    talk.said(&format!(
        "S1 AUTHENTICATE SCRAM-SHA-256 {}",
        b64("y,,n=user,r=rOprNGfwEbeRWgbNEkqO")
    ));
    talk.challenged(CHALLENGE);
    talk.said(&b64(NOT_OFFERED.0));
    talk.challenged("e=server-does-support-channel-binding");
    talk.failed(Failure::BindingRefused);
}

#[test]
fn a_server_that_really_offers_no_binding_is_signed_in_to() {
    let mut talk = Talk::over_tls(password("user", "pencil"), EXPORTED, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    talk.challenged(NOT_OFFERED.1);
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::ScramSha256);
}

#[test]
fn plain_is_used_where_there_is_no_proof_to_give() {
    // RFC 9051's own example.
    let mut talk = Talk::over_tls(password("test", "test"), EXPORTED, OFFERS_PLAIN);
    talk.said("S1 AUTHENTICATE PLAIN AHRlc3QAdGVzdA==");
    talk.hears("S1 OK [CAPABILITY IMAP4rev1 IDLE] done");
    talk.signed_in(Mechanism::Plain);
}

#[test]
fn a_server_without_initial_responses_asks_for_the_credential() {
    let mut talk = Talk::over_tls(
        password("test", "test"),
        None,
        "* OK [CAPABILITY IMAP4rev1 AUTH=PLAIN] hello",
    );
    talk.said("S1 AUTHENTICATE PLAIN");
    talk.hears("+");
    talk.said("AHRlc3QAdGVzdA==");
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::Plain);
}

#[test]
fn a_proof_waits_to_be_asked_where_there_are_no_initial_responses() {
    let mut talk = Talk::over_tls(
        password("user", "pencil"),
        None,
        "* OK [CAPABILITY IMAP4rev1 AUTH=SCRAM-SHA-256] hello",
    );
    talk.said("S1 AUTHENTICATE SCRAM-SHA-256");
    talk.hears("+ ");
    talk.said(&b64("n,,n=user,r=rOprNGfwEbeRWgbNEkqO"));
    talk.challenged(CHALLENGE);
    talk.said(&b64(UNBOUND.0));
    talk.challenged(UNBOUND.1);
    talk.said("");
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::ScramSha256);
}

#[test]
fn a_server_that_will_not_say_what_it_can_do_is_sent_no_credential() {
    for answer in [
        "S1 NO no",
        "S1 BAD what",
        "S1 OK done",
        "S1 OK [ALERT] done",
    ] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, "* OK hello");
        talk.said("S1 CAPABILITY");
        talk.hears(answer);
        talk.failed(Failure::Unintelligible);
        assert_eq!(talk.sent, "S1 CAPABILITY\r\n");
    }
    // A list the server then took back is not a list.
    for answer in ["S1 NO no", "S1 BAD what"] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, "* OK hello");
        talk.hears("* CAPABILITY IMAP4rev1 AUTH=PLAIN");
        talk.hears(answer);
        talk.failed(Failure::Unintelligible);
        assert_eq!(talk.sent, "S1 CAPABILITY\r\n");
    }
}

#[test]
fn login_is_for_a_server_that_offers_nothing_else() {
    let mut talk = Talk::over_tls(password("me", "a\"b\\c d"), None, "* OK hello");
    talk.said("S1 CAPABILITY");
    talk.hears("* CAPABILITY IMAP4rev1");
    talk.hears("S1 OK done");
    talk.said("S2 LOGIN \"me\" \"a\\\"b\\\\c d\"");
    talk.hears("S2 OK done");
    talk.signed_in(Mechanism::Login);
}

#[test]
fn a_login_that_no_quoted_string_can_carry_waits_to_be_asked() {
    // Neither argument can end the line and begin a command of its own.
    let mut talk = Talk::over_tls(
        password("josé", "a\r\nS9 LOGOUT"),
        None,
        "* OK [CAPABILITY IMAP4rev1] hello",
    );
    talk.said("S1 LOGIN {5}");
    talk.hears("+ go on");
    talk.said("josé {12}");
    talk.hears("+ go on");
    talk.said("a\r\nS9 LOGOUT");
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::Login);
}

#[test]
fn a_token_is_sent_as_the_standard_says() {
    // RFC 7628, section 4.1.
    let mut talk = Talk::over_tls(
        bearer("vF9dft4qmTc2Nvb3RlckBhbHRhdmlzdGEuY29tCg=="),
        EXPORTED,
        OFFERS_ALL,
    );
    talk.said(
        "S1 AUTHENTICATE OAUTHBEARER bixhPXVzZXJAZXhhbXBsZS5jb20sAWhv\
         c3Q9c2VydmVyLmV4YW1wbGUuY29tAXBvcnQ9MTQzAWF1dGg9QmVhcmVyI\
         HZGOWRmdDRxbVRjMk52YjNSbGNrQmhiSFJoZG1semRHRXVZMjl0Q2c9PQ\
         EB",
    );
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::OAuthBearer);
}

#[test]
fn a_token_refused_is_acknowledged_before_the_refusal() {
    for (offer, name, acknowledged) in [
        ("AUTH=OAUTHBEARER", "OAUTHBEARER", "AQ=="),
        ("AUTH=XOAUTH2", "XOAUTH2", ""),
    ] {
        let greeting = format!("* OK [CAPABILITY IMAP4rev1 {offer}] hello");
        let mut talk = Talk::over_tls(bearer("token"), None, &greeting);
        talk.said(&format!("S1 AUTHENTICATE {name}"));
        talk.hears("+ ");
        talk.challenged(r#"{"status":"invalid_token"}"#);
        talk.said(acknowledged);
        talk.hears("S1 NO refused");
        talk.failed(Failure::CredentialRefused);
    }
}

#[test]
fn the_older_token_mechanism_is_the_form_its_servers_document() {
    let greeting = "* OK [CAPABILITY IMAP4rev1 SASL-IR AUTH=XOAUTH2 LOGINDISABLED] hello";
    let mut talk = Talk::over_tls(bearer("token"), None, greeting);
    let sent = b64("user=user@example.com\x01auth=Bearer token\x01\x01");
    talk.said(&format!("S1 AUTHENTICATE XOAUTH2 {sent}"));
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::XOAuth2);
}

#[test]
fn neither_kind_of_credential_stands_in_for_the_other() {
    let tokens_only = "* OK [CAPABILITY IMAP4rev1 AUTH=XOAUTH2 LOGINDISABLED] hello";
    let talk = Talk::over_tls(password("user", "pencil"), None, tokens_only);
    talk.failed(Failure::NoMechanism);
    let talk = Talk::over_tls(bearer("token"), None, OFFERS_SCRAM);
    talk.failed(Failure::NoMechanism);
    assert_eq!(talk.sent, "");
}

// ── Before TLS ──────────────────────────────────────────────────────────────────────────────

fn starttls(plan: Plan) -> Talk {
    let talk = Talk::start(Plan {
        security: Security::StartTls,
        ..plan
    });
    assert_eq!(talk.step, Step::Read);
    talk
}

#[test]
fn starttls_reads_the_capabilities_again_and_only_then_signs_in() {
    let mut talk = starttls(password("test", "test"));
    talk.hears("* OK [CAPABILITY IMAP4rev1 STARTTLS LOGINDISABLED] hello");
    talk.said("S1 STARTTLS");
    talk.hears("S1 OK begin");
    assert_eq!(talk.step, Step::Secure);
    talk.handshake(Handshake::Verified {
        channel_binding: None,
    });
    talk.said("S2 CAPABILITY");
    talk.hears("* CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR");
    talk.hears("S2 OK done");
    talk.said("S3 AUTHENTICATE PLAIN AHRlc3QAdGVzdA==");
    talk.hears("S3 OK done");
    talk.signed_in(Mechanism::Plain);
}

#[test]
fn a_stripped_starttls_offer_ends_the_connection() {
    let mut talk = starttls(password("user", "pencil"));
    talk.hears("* OK hello");
    talk.said("S1 CAPABILITY");
    talk.hears("* CAPABILITY IMAP4rev1 AUTH=PLAIN");
    talk.hears("S1 OK done");
    talk.failed(Failure::StartTlsMissing);
    assert_eq!(talk.sent, "S1 CAPABILITY\r\n");
}

#[test]
fn a_starttls_that_is_refused_ends_the_connection() {
    for answer in ["S1 NO not now", "S1 BAD what"] {
        let mut talk = starttls(password("user", "pencil"));
        talk.hears("* OK [CAPABILITY IMAP4rev1 STARTTLS AUTH=PLAIN] hello");
        talk.hears(answer);
        talk.failed(Failure::StartTlsRefused);
        assert_eq!(talk.sent, "S1 STARTTLS\r\n");
    }
}

#[test]
fn what_was_injected_before_the_handshake_is_forgotten() {
    // Sent in one packet with the agreement: capabilities that would have the password sent
    // plainly, and answers to the commands Sift is about to send.
    let mut talk = starttls(password("user", "pencil"));
    talk.hears("* OK [CAPABILITY IMAP4rev1 STARTTLS] hello");
    let injected = "* CAPABILITY IMAP4rev1 AUTH=PLAIN SASL-IR\r\nS2 OK done\r\n";
    talk.hears_raw(format!("S1 OK begin\r\n{injected}").as_bytes());
    assert_eq!(talk.step, Step::Secure);
    talk.hears_raw(injected.as_bytes());
    assert_eq!(talk.step, Step::Secure, "read while the handshake was due");
    talk.handshake(Handshake::Verified {
        channel_binding: None,
    });
    talk.said("S2 CAPABILITY");
    talk.hears("* CAPABILITY IMAP4rev1 SASL-IR AUTH=PLAIN AUTH=SCRAM-SHA-256");
    talk.hears("S2 OK done");
    assert!(talk.sent.contains("S3 AUTHENTICATE SCRAM-SHA-256 "));
    assert!(!talk.sent.contains("PLAIN"));
}

#[test]
fn a_server_that_says_it_knows_who_this_is_is_not_believed() {
    let mut talk = starttls(password("user", "pencil"));
    talk.hears("* PREAUTH welcome back");
    talk.failed(Failure::Preauthenticated);
    let talk = Talk::over_tls(password("user", "pencil"), None, "* PREAUTH welcome back");
    talk.failed(Failure::Preauthenticated);
}

#[test]
fn nothing_is_sent_to_a_server_whose_certificate_is_not_trusted() {
    for (ended, failure) in [
        (Handshake::Untrusted, Failure::Untrusted),
        (Handshake::Failed, Failure::TlsFailed),
    ] {
        let mut talk = Talk::start(password("user", "pencil"));
        talk.handshake(ended);
        talk.failed(failure);
        talk.hears(OFFERS_PLAIN);
        talk.failed(failure);
        assert_eq!(talk.sent, "");

        let mut talk = starttls(password("user", "pencil"));
        talk.hears("* OK [CAPABILITY IMAP4rev1 STARTTLS] hello");
        talk.hears("S1 OK begin");
        talk.handshake(ended);
        talk.failed(failure);
        assert_eq!(talk.sent, "S1 STARTTLS\r\n");
    }
}

#[test]
fn a_handshake_nobody_asked_for_verifies_nothing() {
    let mut talk = starttls(password("user", "pencil"));
    talk.handshake(Handshake::Verified {
        channel_binding: None,
    });
    talk.failed(Failure::Unintelligible);
}

// ── What worked last time ───────────────────────────────────────────────────────────────────

#[test]
fn a_weaker_offer_than_last_time_is_refused_and_sends_nothing() {
    for (strength, greeting, offered) in [
        (Strength::Bound, OFFERS_SCRAM, Strength::Proven),
        (Strength::Bound, OFFERS_PLAIN, Strength::Disclosed),
        (Strength::Proven, OFFERS_PLAIN, Strength::Disclosed),
        (
            Strength::Proven,
            "* OK [CAPABILITY IMAP4rev1] x",
            Strength::Disclosed,
        ),
    ] {
        let plan = remembering(password("user", "pencil"), strength);
        let talk = Talk::over_tls(plan, EXPORTED, greeting);
        talk.failed(Failure::Weaker {
            remembered: strength,
            offered,
        });
        assert_eq!(talk.sent, "");
    }
}

#[test]
fn a_connection_that_lost_its_binding_is_a_weaker_offer() {
    let plan = remembering(password("user", "pencil"), Strength::Bound);
    let talk = Talk::over_tls(plan, None, OFFERS_ALL);
    talk.failed(Failure::Weaker {
        remembered: Strength::Bound,
        offered: Strength::Proven,
    });
}

#[test]
fn an_offer_as_strong_or_stronger_is_taken_and_remembered() {
    // LOGIN tells the server exactly what PLAIN told it, so it is not a weaker offer.
    let plan = remembering(password("user", "pencil"), Strength::Disclosed);
    let mut talk = Talk::over_tls(plan, None, "* OK [CAPABILITY IMAP4rev1] hello");
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::Login);

    let plan = remembering(password("user", "pencil"), Strength::Disclosed);
    let mut talk = Talk::over_tls(plan, EXPORTED, OFFERS_ALL);
    talk.challenged(CHALLENGE);
    talk.challenged(BOUND.1);
    talk.hears("S1 OK done");
    talk.signed_in(Mechanism::ScramSha256Plus);
}

#[test]
fn an_account_that_had_tls_from_the_first_byte_does_not_go_back_to_starttls() {
    let (mut sign_in, step) = SignIn::with_nonce(
        Plan {
            security: Security::StartTls,
            ..remembering(password("user", "pencil"), Strength::Disclosed)
        },
        NONCE.to_owned(),
    );
    assert_eq!(step, Step::Failed(Failure::WeakerSecurity));
    assert_eq!(
        sign_in.receive(b"* OK hello\r\n"),
        Step::Failed(Failure::WeakerSecurity)
    );
}

#[test]
fn a_person_can_accept_a_sign_in_that_is_not_bound() {
    let plan = Plan {
        unbound: true,
        ..password("user", "pencil")
    };
    let talk = Talk::over_tls(plan, EXPORTED, OFFERS_ALL);
    talk.said(&format!(
        "S1 AUTHENTICATE SCRAM-SHA-256 {}",
        b64("n,,n=user,r=rOprNGfwEbeRWgbNEkqO")
    ));
}

// ── What a refusal is, and is not ───────────────────────────────────────────────────────────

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

// ── A server that is not the account's ──────────────────────────────────────────────────────

#[test]
fn a_server_that_does_not_know_the_password_is_not_signed_in_to() {
    // The wrong proof, no proof, and success claimed before either.
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    talk.challenged("v=7rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4=");
    talk.failed(Failure::ServerUnproven);

    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.challenged(CHALLENGE);
    talk.hears("S1 OK welcome");
    talk.failed(Failure::ServerUnproven);

    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
    talk.hears("S1 OK welcome");
    talk.failed(Failure::ServerUnproven);
}

#[test]
fn a_count_outside_its_bounds_is_refused_with_no_proof_sent() {
    // L-56 and its floor.
    for count in ["4095", "1000001"] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_SCRAM);
        let before = talk.sent.clone();
        talk.challenged(&CHALLENGE.replace("4096", count));
        talk.failed(Failure::IterationCount);
        assert_eq!(talk.sent, before);
    }
}

#[test]
fn a_server_cannot_send_without_end() {
    let longest = usize::try_from(L54_SIGN_IN_LINE_BYTES).unwrap();
    let filler = |bytes: usize| format!("* OK {}", "x".repeat(bytes - "* OK \r\n".len()));
    // L-54, both for a line that ends and for one that never does.
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears(&filler(longest));
    assert_eq!(talk.step, Step::Read);
    talk.hears(&filler(longest + 1));
    talk.failed(Failure::Unintelligible);
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears_raw(&vec![b'x'; longest + 1]);
    talk.failed(Failure::Unintelligible);
    // L-55, the greeting being the first.
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    for _ in 1..L55_SIGN_IN_LINES {
        talk.hears("* OK still here");
        assert_eq!(talk.step, Step::Read);
    }
    talk.hears("S1 OK done");
    talk.failed(Failure::Unintelligible);
}

#[test]
fn what_is_not_the_protocol_ends_the_sign_in_and_says_nothing_about_the_password() {
    for line in [
        "HTTP/1.1 200 OK",
        "S9 OK done",
        "S1 MAYBE",
        "S1",
        "",
        "+ more",
        "* PREAUTH hello",
    ] {
        let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
        talk.hears(line);
        talk.failed(Failure::Unintelligible);
    }
    let mut talk = Talk::over_tls(password("user", "pencil"), None, OFFERS_PLAIN);
    talk.hears_raw(b"S1 OK done\n");
    talk.failed(Failure::Unintelligible);
}

#[test]
fn an_answer_arriving_a_byte_at_a_time_is_the_same_answer() {
    let mut talk = Talk::over_tls(password("test", "test"), None, OFFERS_PLAIN);
    for byte in b"* 3 EXISTS\r\nS1 OK done\r" {
        talk.hears_raw(&[*byte]);
        assert_eq!(talk.step, Step::Read);
    }
    talk.hears_raw(b"\n* 4 EXISTS\r\n");
    let Step::SignedIn(done) = &talk.step else {
        panic!("{:?}", talk.step);
    };
    assert_eq!(done.unread, b"* 4 EXISTS\r\n", "what follows was lost");
}

// ── Credentials ─────────────────────────────────────────────────────────────────────────────

#[test]
fn a_password_scram_would_have_to_prepare_is_sent_another_way_or_not_at_all() {
    let talk = Talk::over_tls(password("user", "pässword"), None, OFFERS_SCRAM);
    talk.said(&format!(
        "S1 AUTHENTICATE PLAIN {}",
        b64("\0user\0pässword")
    ));
    // Never where the account has shown it can do better, and never by guessing.
    let plan = remembering(password("user", "pässword"), Strength::Proven);
    let talk = Talk::over_tls(plan, None, OFFERS_SCRAM);
    talk.failed(Failure::Weaker {
        remembered: Strength::Proven,
        offered: Strength::Disclosed,
    });
    for offer in ["AUTH=SCRAM-SHA-256", "AUTH=SCRAM-SHA-256-PLUS"] {
        let only = format!("* OK [CAPABILITY IMAP4rev1 LOGINDISABLED {offer}] hello");
        let talk = Talk::over_tls(password("user", "pässword"), EXPORTED, &only);
        talk.failed(Failure::CredentialUnusable);
    }
}

#[test]
fn a_credential_that_would_break_out_of_its_field_is_not_sent() {
    for plan in [
        password("user\0admin", "pencil"),
        password("user", "pen\0cil"),
        password("user", ""),
        password("", "pencil"),
        bearer("token\x01auth=Bearer other"),
        bearer("to\r\nken"),
        bearer(""),
        plan(
            "user\x01host=elsewhere",
            Credential::Bearer(Secret::new("token".to_owned())),
        ),
    ] {
        let talk = Talk::over_tls(plan, None, OFFERS_ALL);
        talk.failed(Failure::CredentialUnusable);
        assert_eq!(talk.sent, "");
    }
}

#[test]
fn nothing_printed_holds_a_credential() {
    // NFR-23: whatever a log or a crash report formats.
    let mut talk = Talk::start(password("user", "hunter2"));
    let mut printed = format!("{:?}", talk.sign_in);
    talk.handshake(Handshake::Verified {
        channel_binding: EXPORTED,
    });
    talk.hears(OFFERS_PLAIN);
    printed += &format!(
        "{:?} {:?} {:?} {:?}",
        talk.step,
        talk.sign_in,
        password("user", "hunter2"),
        Handshake::Verified {
            channel_binding: EXPORTED
        }
    );
    assert!(!printed.contains("hunter2"), "{printed}");
    assert!(!printed.contains(&b64("\0user\0hunter2")), "{printed}");
    assert!(!printed.contains("[7, 7"), "{printed}");
}

#[test]
fn every_sign_in_has_a_nonce_of_its_own() {
    let nonce = || {
        let (sign_in, _) = SignIn::begin(password("user", "pencil")).unwrap();
        sign_in.nonce
    };
    let first = nonce();
    assert_eq!(first.len(), 32);
    assert_ne!(first, nonce());
}

#[test]
fn each_way_of_beginning_tls_has_its_own_port() {
    assert_eq!(Security::ImplicitTls.default_port(), 993);
    assert_eq!(Security::StartTls.default_port(), 143);
}
