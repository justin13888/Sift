//! D-49's *server unreachable* (#250): set after L-37 consecutive transport failures while the
//! network path is up, cleared by any exchange the server answers, and never set by a network
//! that is down — offline is the network's, not an account's.

use sift_app::{App, OutOfReach};
use sift_foundation::condition::AccountCondition;
use sift_foundation::limits::L37_UNREACHABLE_AFTER;
use sift_net::condition::{Conditions, LinkClass, Metered, Reachability};
use sift_provider::adapter::{
    Adapter, Cursor, Delta, Envelope, Failure, MutationOutcome, PartDescriptor, Reason,
    RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use sift_provider::transport::Stage;
use std::sync::{Arc, Mutex};

/// A server that answers, or fails every exchange as the test says.
#[derive(Clone)]
struct Server {
    capabilities: Capabilities,
    failing: Arc<Mutex<Option<Reason>>>,
}

#[derive(Debug)]
struct Said;

impl core::fmt::Display for Said {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("failed")
    }
}

impl Server {
    fn new() -> Self {
        Self {
            capabilities: sift_app::authorize::password_kinds()
                .next()
                .expect("a password kind")
                .replayed()
                .capabilities()
                .clone(),
            failing: Arc::new(Mutex::new(None)),
        }
    }

    fn fail_as(&self, reason: Option<Reason>) {
        *self.failing.lock().expect("lock") = reason;
    }

    fn answer<T>(&self, ok: T) -> Result<T, Said> {
        match *self.failing.lock().expect("lock") {
            Some(_) => Err(Said),
            None => Ok(ok),
        }
    }
}

impl Adapter for Server {
    type Error = Said;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Said> {
        self.answer(Vec::new())
    }
    fn delta(&self, _: &RemoteFolderId, _: Option<&Cursor>) -> Result<Delta, Said> {
        Err(Said)
    }
    fn fetch_envelopes(&self, _: &[RemoteMessageId]) -> Result<Vec<Envelope>, Said> {
        Err(Said)
    }
    fn structure(&self, _: &RemoteMessageId) -> Result<Vec<PartDescriptor>, Said> {
        Err(Said)
    }
    fn fetch_part(&self, _: &RemoteMessageId, _: &str) -> Result<Vec<u8>, Said> {
        Err(Said)
    }
    fn apply(&self, _: &[WireMutation]) -> Result<Vec<MutationOutcome>, Said> {
        Err(Said)
    }
    fn watch(&self, _: &[RemoteFolderId]) -> Result<(), Said> {
        Ok(())
    }
    fn search(&self, _: &[SearchTerm], _: usize) -> Result<Vec<RemoteMessageId>, Said> {
        Err(Said)
    }
    fn classify(&self, _: &Said) -> Failure {
        match *self.failing.lock().expect("lock") {
            Some(Reason::CredentialRejected) => Failure::CredentialRefused,
            _ => Failure::Transient,
        }
    }
    fn reason(&self, _: &Said) -> Reason {
        self.failing
            .lock()
            .expect("lock")
            .unwrap_or(Reason::Unstated)
    }
}

fn path(reachability: Reachability) -> Conditions {
    Conditions {
        reachability,
        link: LinkClass::Wifi,
        metered: Metered::No,
        constrained: false,
        network_identity: None,
    }
}

fn added(server: &Server) -> App {
    let mut app = App::new();
    app.add_account_of_kind(
        "home",
        Box::new(server.clone()),
        sift_app::authorize::password_kinds()
            .next()
            .expect("a password kind")
            .kind
            .as_str(),
    )
    .expect("added");
    app
}

fn condition(app: &mut App) -> AccountCondition {
    app.condition_of("home").expect("a condition")
}

#[test]
fn consecutive_transport_failures_while_the_path_is_up_set_it_with_their_reason() {
    for (reason, why) in [
        (Reason::NameUnresolved, OutOfReach::NameUnresolved),
        (Reason::Unreachable, OutOfReach::NoAddressAnswered),
        (
            Reason::CertificateUntrusted,
            OutOfReach::CertificateUntrusted,
        ),
        (
            Reason::NoAnswer(Stage::Reset),
            OutOfReach::NoAnswer(Stage::Reset),
        ),
        (
            Reason::NoAnswer(Stage::Tls),
            OutOfReach::NoAnswer(Stage::Tls),
        ),
    ] {
        let server = Server::new();
        let mut app = added(&server);
        app.observe_network(path(Reachability::Online));
        server.fail_as(Some(reason));

        for _ in 1..L37_UNREACHABLE_AFTER {
            app.sync("home", 1).expect_err("unreachable");
        }
        assert_eq!(
            condition(&mut app),
            AccountCondition::Healthy,
            "{reason:?}: one dropped poll is not a condition"
        );
        app.sync("home", 1).expect_err("unreachable");
        assert_eq!(
            condition(&mut app),
            AccountCondition::ServerUnreachable,
            "{reason:?}"
        );
        assert_eq!(
            app.account("home").expect("open").server_unreachable,
            Some(why)
        );
    }
}

#[test]
fn an_exchange_the_server_answers_clears_it_a_refusal_included() {
    let server = Server::new();
    let mut app = added(&server);
    app.observe_network(path(Reachability::Online));
    server.fail_as(Some(Reason::NameUnresolved));
    for _ in 0..L37_UNREACHABLE_AFTER {
        app.sync("home", 1).expect_err("unreachable");
    }
    assert_eq!(condition(&mut app), AccountCondition::ServerUnreachable);
    assert!(app.account("home").expect("open").last_synced.is_none());

    server.fail_as(None);
    app.sync("home", 1).expect("the server answered");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    let account = app.account("home").expect("open");
    assert_eq!(account.server_unreachable, None);
    assert_eq!(account.transport_failures, 0);
    assert!(
        account.last_synced.is_some(),
        "a sync that succeeded is when it last synced"
    );

    // A server that refuses has been reached: the refusal is an answer, and the count starts
    // again from nothing.
    server.fail_as(Some(Reason::Unreachable));
    for _ in 0..L37_UNREACHABLE_AFTER {
        app.sync("home", 1).expect_err("unreachable");
    }
    assert_eq!(condition(&mut app), AccountCondition::ServerUnreachable);
    server.fail_as(Some(Reason::Status(503)));
    app.sync("home", 1).expect_err("the server's own trouble");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    assert_eq!(app.account("home").expect("open").transport_failures, 0);
}

/// #405: a certificate that stops being trusted after the account was added used to count as an
/// answer, which cleared a condition already set and started the count again.
#[test]
fn an_untrusted_certificate_keeps_the_condition_and_renames_its_cause() {
    let server = Server::new();
    let mut app = added(&server);
    app.observe_network(path(Reachability::Online));
    server.fail_as(Some(Reason::Unreachable));
    for _ in 0..L37_UNREACHABLE_AFTER {
        app.sync("home", 1).expect_err("unreachable");
    }
    server.fail_as(Some(Reason::CertificateUntrusted));
    app.sync("home", 1).expect_err("not trusted");
    assert_eq!(condition(&mut app), AccountCondition::ServerUnreachable);
    assert_eq!(
        app.account("home").expect("open").server_unreachable,
        Some(OutOfReach::CertificateUntrusted),
        "the cause is the last failure's"
    );

    server.fail_as(None);
    app.sync("home", 1).expect("trusted again");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    assert_eq!(app.account("home").expect("open").server_unreachable, None);
}

#[test]
fn a_network_that_is_down_does_not_make_a_server_unreachable() {
    for reachability in [
        Reachability::Offline,
        Reachability::CaptivePortal,
        Reachability::Limited,
    ] {
        let server = Server::new();
        let mut app = added(&server);
        app.observe_network(path(reachability));
        server.fail_as(Some(Reason::NameUnresolved));
        for _ in 0..(L37_UNREACHABLE_AFTER * 3) {
            app.sync("home", 1).expect_err("no path");
        }
        assert_eq!(
            condition(&mut app),
            AccountCondition::Healthy,
            "{reachability:?}: offline is the network's, not an account's"
        );
        assert_eq!(app.account("home").expect("open").transport_failures, 0);

        // And a path that has not been described says nothing about a server either.
        let mut unreported = added(&server);
        for _ in 0..(L37_UNREACHABLE_AFTER * 3) {
            unreported.sync("home", 1).expect_err("no path");
        }
        assert_eq!(condition(&mut unreported), AccountCondition::Healthy);
    }
}

#[test]
fn a_failure_while_the_path_is_down_neither_counts_nor_clears() {
    let server = Server::new();
    let mut app = added(&server);
    app.observe_network(path(Reachability::Online));
    server.fail_as(Some(Reason::Unreachable));
    for _ in 0..L37_UNREACHABLE_AFTER {
        app.sync("home", 1).expect_err("unreachable");
    }
    assert_eq!(condition(&mut app), AccountCondition::ServerUnreachable);
    app.observe_network(path(Reachability::Offline));
    app.sync("home", 1).expect_err("no path");
    assert_eq!(
        condition(&mut app),
        AccountCondition::ServerUnreachable,
        "a failure with no path says nothing about the server"
    );
}
