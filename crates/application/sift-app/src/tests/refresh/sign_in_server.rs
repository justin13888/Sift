//! #413 — a sync that stops at the sign-in server counts towards L-37 by what became of that
//! exchange, whatever the mail server said before it.

use super::*;
use sift_foundation::limits::L37_UNREACHABLE_AFTER;
use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
use sift_provider::transport::{Request, Response, Stage, Transport, TransportError};

/// What the sign-in server does next, for every transport made to it.
#[derive(Clone)]
struct SignInServer(std::sync::Arc<std::sync::Mutex<Result<(u16, &'static str), TransportError>>>);

impl SignInServer {
    /// Stand in for `app`'s token endpoint, on a path that is up.
    fn of(app: &mut App) -> Self {
        let server = Self(std::sync::Arc::new(std::sync::Mutex::new(Ok((
            200, GRANTED,
        )))));
        let theirs = server.clone();
        app.token_transport =
            std::sync::Arc::new(move |_| Ok(Box::new(theirs.clone()) as Box<dyn Transport + Send>));
        app.observe_network(path(Reachability::Online));
        server
    }

    fn does(&self, next: Result<(u16, &'static str), TransportError>) {
        *self.0.lock().expect("next") = next;
    }
}

impl Transport for SignInServer {
    fn exchange(&mut self, _: &Request<'_>) -> Result<Response, TransportError> {
        self.0.lock().expect("next").clone().map(|(status, body)| {
            let mut response = Response::ok(body.as_bytes());
            response.status = status;
            response
        })
    }
}

const GRANTED: &str = r#"{"access_token":"fresh-at"}"#;

fn path(reachability: Reachability) -> Conditions {
    Conditions {
        reachability,
        link: LinkClass::Wifi,
        metered: Metered::No,
        constrained: false,
        network_identity: None,
    }
}

fn stands(app: &mut App, name: &str) -> (AccountCondition, Option<OutOfReach>, u64) {
    let condition = app.condition_of(name).expect("open");
    let account = app.account(name).expect("open");
    (
        condition,
        account.server_unreachable,
        account.transport_failures,
    )
}

/// Every way a sign-in server can be out of reach, as D-49 names it.
fn out_of_reach() -> [(TransportError, OutOfReach, &'static str); 5] {
    [
        (
            TransportError::Unresolved,
            OutOfReach::NameUnresolved,
            "name_unresolved",
        ),
        (
            TransportError::Unreachable,
            OutOfReach::NoAddressAnswered,
            "unreachable",
        ),
        (
            TransportError::Untrusted,
            OutOfReach::CertificateUntrusted,
            "certificate_untrusted",
        ),
        (
            TransportError::Unknown(Stage::Tls),
            OutOfReach::NoAnswer(Stage::Tls),
            "no_answer stage=tls",
        ),
        (
            TransportError::Unknown(Stage::FirstByte),
            OutOfReach::NoAnswer(Stage::FirstByte),
            "no_answer stage=first_byte",
        ),
    ]
}

/// Answers that grant nothing and deny nothing.
fn unhelpful() -> [Result<(u16, &'static str), TransportError>; 4] {
    [
        Err(TransportError::ServerError { status: 502 }),
        Err(TransportError::Throttled {
            retry_after_millis: 1000,
        }),
        Err(TransportError::TooLarge { limit_bytes: 1 }),
        Ok((200, "<html>Sign in to the hotel wifi</html>")),
    ]
}

#[test]
fn a_restored_account_whose_sign_in_server_is_out_of_reach_says_so_with_the_cause() {
    // #413: it read healthy for as long as that lasted, and nothing synced.
    let i = Installation::new("sign-in-unreachable");
    i.sign_in();
    for (lost, why, logged) in out_of_reach() {
        let mut app = i.launch(&i.configured(), 200, GRANTED);
        let server = SignInServer::of(&mut app);
        server.does(Err(lost));
        let before = i.log().len();
        for failures in 1..L37_UNREACHABLE_AFTER {
            app.sync("Work", 1).expect_err("unreachable");
            assert_eq!(
                stands(&mut app, "Work"),
                (AccountCondition::Healthy, None, failures),
                "{why:?}: one dropped poll is not a condition"
            );
        }
        app.sync("Work", 1).expect_err("unreachable");
        assert_eq!(
            stands(&mut app, "Work"),
            (
                AccountCondition::ServerUnreachable,
                Some(why),
                L37_UNREACHABLE_AFTER
            )
        );
        let log = i.log()[before..].to_owned();
        let line = format!(" outcome=transient reason={logged}\n");
        assert!(log.contains(&line), "expected `{line}` in {log}");

        server.does(Ok((200, GRANTED)));
        app.sync("Work", 1).expect("the sign-in server is back");
        assert_eq!(
            stands(&mut app, "Work"),
            (AccountCondition::Healthy, None, 0)
        );
    }
}

#[test]
fn a_sign_in_server_that_answers_unhelpfully_was_reached() {
    let i = Installation::new("sign-in-unhelpful");
    i.sign_in();
    for answer in unhelpful() {
        let mut app = i.launch(&i.configured(), 200, GRANTED);
        let server = SignInServer::of(&mut app);
        server.does(Err(TransportError::Unresolved));
        for _ in 0..L37_UNREACHABLE_AFTER {
            app.sync("Work", 1).expect_err("unreachable");
        }
        server.does(answer.clone());
        for _ in 0..=L37_UNREACHABLE_AFTER {
            app.sync("Work", 1).expect_err("not granted");
            assert_eq!(
                stands(&mut app, "Work"),
                (AccountCondition::Healthy, None, 0),
                "{answer:?}"
            );
        }
    }
}

#[test]
fn a_sign_in_server_never_asked_counts_for_nothing() {
    let i = Installation::new("sign-in-unasked");
    let id = i.sign_in();
    let mut app = i.launch(&i.configured(), 200, GRANTED);
    let server = SignInServer::of(&mut app);
    server.does(Err(TransportError::Unresolved));

    // No path: offline is the network's.
    app.observe_network(path(Reachability::Offline));
    app.sync("Work", 1).expect_err("no path");
    app.observe_network(path(Reachability::Online));
    assert_eq!(stands(&mut app, "Work").2, 0, "counted with no path");

    app.sync("Work", 1).expect_err("unreachable");
    assert_eq!(stands(&mut app, "Work").2, 1);

    // A refresh already out: nothing was sent, and the account is busy rather than failing.
    assert!(app.broker.claim_refresh(id));
    let before = i.log().len();
    app.sync("Work", 1).expect_err("busy");
    app.broker.release_refresh(id);
    assert_eq!(stands(&mut app, "Work").2, 1, "counted a refresh not sent");
    let lines = i.sync_lines(id, before);
    assert!(
        lines
            .iter()
            .any(|l| l.contains(" outcome=skipped reason=busy ")),
        "{lines:?}"
    );

    // No trust store to dial with, and an address policy that would not dial.
    app.token_transport = std::sync::Arc::new(|_| Err("no trust store".to_owned()));
    app.sync("Work", 1).expect_err("no transport");
    assert_eq!(
        stands(&mut app, "Work").2,
        1,
        "counted a transport not made"
    );
    let server = SignInServer::of(&mut app);
    server.does(Err(TransportError::Inadmissible(
        "a private address".into(),
    )));
    app.sync("Work", 1).expect_err("not dialled");
    assert_eq!(
        stands(&mut app, "Work").2,
        1,
        "counted with no cause to name"
    );
}

#[test]
fn an_expired_token_the_sign_in_server_cannot_renew_counts_though_the_mail_server_answered() {
    // The mail server's refusal of the old token used to start the count again on every poll.
    for (lost, why, _) in out_of_reach() {
        let mut e = an_hour_after_sign_in(200, GRANTED);
        let server = SignInServer::of(&mut e.app);
        server.does(Err(lost));
        for failures in 1..=L37_UNREACHABLE_AFTER {
            e.app.sync("work", 1).expect_err("not renewed");
            assert_eq!(stands(&mut e.app, "work").2, failures);
        }
        assert_eq!(
            stands(&mut e.app, "work"),
            (
                AccountCondition::ServerUnreachable,
                Some(why),
                L37_UNREACHABLE_AFTER
            )
        );

        // Not asked at all: neither counted nor cleared.
        assert!(e.app.broker.claim_refresh(e.id));
        e.app.sync("work", 1).expect_err("a refresh is out");
        e.app.broker.release_refresh(e.id);
        e.app.token_transport = std::sync::Arc::new(|_| Err("no trust store".to_owned()));
        e.app.sync("work", 1).expect_err("no transport");
        assert_eq!(
            stands(&mut e.app, "work"),
            (
                AccountCondition::ServerUnreachable,
                Some(why),
                L37_UNREACHABLE_AFTER
            )
        );

        // The slot was given back, so the next poll renews the token and syncs.
        SignInServer::of(&mut e.app);
        e.app.sync("work", 1).expect("renewed");
        assert_eq!(
            stands(&mut e.app, "work"),
            (AccountCondition::Healthy, None, 0)
        );
    }
}

#[test]
fn an_expired_token_the_sign_in_server_answers_unhelpfully_about_is_not_unreachable() {
    for answer in unhelpful() {
        let mut e = an_hour_after_sign_in(200, GRANTED);
        let server = SignInServer::of(&mut e.app);
        server.does(Err(TransportError::Untrusted));
        for _ in 0..L37_UNREACHABLE_AFTER {
            e.app.sync("work", 1).expect_err("not renewed");
        }
        server.does(answer.clone());
        for _ in 0..=L37_UNREACHABLE_AFTER {
            e.app.sync("work", 1).expect_err("not renewed");
            assert_eq!(
                stands(&mut e.app, "work"),
                (AccountCondition::Healthy, None, 0),
                "{answer:?}"
            );
        }
    }
}

/// D-137: a poll that stopped at the sign-in server was not answered, whatever the mail server
/// said of the old token.
#[test]
fn an_expired_token_nothing_renews_puts_the_wheels_poll_off() {
    for answer in [
        Err(TransportError::Unreachable),
        Err(TransportError::ServerError { status: 502 }),
    ] {
        let mut e = an_hour_after_sign_in(200, GRANTED);
        let server = SignInServer::of(&mut e.app);
        server.does(answer.clone());
        let mut report = TickReport::default();
        for _ in 0..3 {
            App::perform_held(&mut e.app, &Due::Sync(e.id), &mut report);
        }
        assert!(
            e.app.account("work").expect("open").poll_wait.holds(),
            "{answer:?} did not put the poll off"
        );
        server.does(Ok((200, GRANTED)));
        App::perform_held(&mut e.app, &Due::Sync(e.id), &mut report);
        assert!(!e.app.account("work").expect("open").poll_wait.holds());
    }
}

/// A credential store that reads and will not write, over the one `app` had.
struct WontHold(Credentials);

impl sift_credentials::store::CredentialStore for WontHold {
    fn write(
        &self,
        _: AccountId,
        _: sift_credentials::store::Item,
        _: &str,
    ) -> Result<(), sift_credentials::store::StoreError> {
        Err(sift_credentials::store::StoreError::Unavailable(
            "interaction is not allowed".into(),
        ))
    }

    fn read(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<String, sift_credentials::store::StoreError> {
        self.0.read(account, item)
    }

    fn delete(
        &self,
        account: AccountId,
        item: sift_credentials::store::Item,
    ) -> Result<(), sift_credentials::store::StoreError> {
        self.0.delete(account, item)
    }
}

fn hold_no_new_pair(app: &mut App) {
    let held = app.broker.store().clone();
    app.broker =
        sift_credentials::oauth::Broker::new(Credentials(std::sync::Arc::new(WontHold(held))));
}

/// Put `name` in *server unreachable* with its poll put off, then have the sign-in server grant
/// a pair the caller has arranged for nothing to use. The grant is an answer, and not a sync.
fn a_grant_nothing_uses_clears(app: &mut App, name: &str, spoil: fn(&mut App)) {
    let id = app.account(name).expect("open").id;
    let server = SignInServer::of(app);
    server.does(Err(TransportError::Unresolved));
    let mut report = TickReport::default();
    for _ in 0..3 {
        App::perform_held(app, &Due::Sync(id), &mut report);
    }
    let account = app.account(name).expect("open");
    assert_eq!(
        account.server_unreachable,
        Some(OutOfReach::NameUnresolved),
        "{name}"
    );
    assert!(
        account.poll_wait.holds(),
        "{name}: the poll was not put off"
    );

    spoil(app);
    server.does(Ok((200, GRANTED)));
    App::perform_held(app, &Due::Sync(id), &mut report);
    assert!(report.synced.is_empty(), "{name}: synced");
    let account = app.account(name).expect("open");
    assert_eq!(
        (account.server_unreachable, account.transport_failures),
        (None, 0),
        "{name}: the sign-in server answered"
    );
    assert!(!account.poll_wait.holds(), "{name}: still put off");
    assert_eq!(account.last_synced, None, "{name}: a grant is not a sync");
}

#[test]
fn a_grant_the_credential_store_will_not_hold_is_an_answer() {
    let mut e = an_hour_after_sign_in(200, GRANTED);
    a_grant_nothing_uses_clears(&mut e.app, "work", hold_no_new_pair);

    let i = Installation::new("sign-in-not-stored");
    i.sign_in();
    let mut app = i.launch(&i.configured(), 200, GRANTED);
    a_grant_nothing_uses_clears(&mut app, "Work", hold_no_new_pair);
    assert_eq!(
        app.condition_of("Work").expect("open"),
        AccountCondition::StorageUnavailable
    );
}

#[test]
fn a_grant_no_adapter_can_be_built_with_is_an_answer() {
    let i = Installation::new("sign-in-not-connected");
    i.sign_in();
    let mut app = i.launch(&i.configured(), 200, GRANTED);
    a_grant_nothing_uses_clears(&mut app, "Work", |app| {
        app.bearer = std::sync::Arc::new(|_, _| Err("no trust store".to_owned()));
    });
}

/// D-49: a mail server that says why it refuses the whole account has said what stands, and a
/// sign-in server out of reach a moment later does not take it back.
#[test]
fn a_stated_account_refusal_stands_though_the_sign_in_server_is_out_of_reach() {
    let denied = sift_provider::adapter::Reason::Denied {
        status: 401,
        denial: sift_provider::adapter::Denial::Other,
    };
    let mut e = refused_an_hour_after_sign_in(denied, 200, GRANTED);
    let server = SignInServer::of(&mut e.app);
    server.does(Err(TransportError::Unresolved));
    for _ in 0..=L37_UNREACHABLE_AFTER {
        e.app.sync("work", 1).expect_err("refused");
        assert_eq!(
            stands(&mut e.app, "work"),
            (AccountCondition::AccessRefused, None, 0)
        );
    }
}
