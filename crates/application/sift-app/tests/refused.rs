//! D-49's *access refused*: a sync the server answered with a settled refusal of the whole
//! account — the provider's API turned off for this application, or a refusal by policy — sets
//! a condition rather than leaving the account *healthy* while nothing syncs. A grant that does
//! not cover mail is *needs authentication* instead, because signing in again fixes it. The
//! next sync that succeeds clears either.

use sift_app::{AccessRefusal, App};
use sift_foundation::condition::AccountCondition;
use sift_provider::adapter::{
    Adapter, Cursor, Delta, Denial, Envelope, Failure, MutationOutcome, PartDescriptor, Reason,
    RemoteFolder, RemoteFolderId, RemoteMessageId, SearchTerm, WireMutation,
};
use sift_provider::capability::Capabilities;
use std::sync::{Arc, Mutex};

/// A server that answers, or refuses every exchange as the test says.
#[derive(Clone)]
struct Server {
    capabilities: Capabilities,
    failing: Arc<Mutex<Option<(Failure, Reason)>>>,
}

#[derive(Debug)]
struct Said;

impl core::fmt::Display for Said {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("refused")
    }
}

impl Server {
    fn new() -> Self {
        Self {
            capabilities: sift_app::authorize::replayed().capabilities().clone(),
            failing: Arc::new(Mutex::new(None)),
        }
    }

    fn fail_as(&self, failing: Option<(Failure, Reason)>) {
        *self.failing.lock().expect("lock") = failing;
    }

    fn failing(&self) -> (Failure, Reason) {
        self.failing
            .lock()
            .expect("lock")
            .unwrap_or((Failure::Transient, Reason::Unstated))
    }
}

impl Adapter for Server {
    type Error = Said;

    fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }
    fn enumerate_folders(&self) -> Result<Vec<RemoteFolder>, Said> {
        match *self.failing.lock().expect("lock") {
            Some(_) => Err(Said),
            None => Ok(Vec::new()),
        }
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
        self.failing().0
    }
    fn reason(&self, _: &Said) -> Reason {
        self.failing().1
    }
}

fn added(server: &Server) -> App {
    let mut app = App::new();
    let kind = sift_registry::KINDS
        .first()
        .expect("the register has a kind")
        .kind
        .as_str();
    app.add_account_of_kind("mail", Box::new(server.clone()), kind)
        .expect("added");
    app
}

fn condition(app: &mut App) -> AccountCondition {
    app.condition_of("mail").expect("a condition")
}

const fn denied(denial: Denial) -> Option<(Failure, Reason)> {
    Some((
        Failure::Permanent,
        Reason::Denied {
            status: 403,
            denial,
        },
    ))
}

#[test]
fn a_disabled_api_is_access_refused_and_a_sync_that_succeeds_clears_it() {
    let server = Server::new();
    let mut app = added(&server);
    assert_eq!(condition(&mut app), AccountCondition::Healthy);

    server.fail_as(denied(Denial::ServiceDisabled));
    app.sync("mail", 1).expect_err("refused");
    assert_eq!(condition(&mut app), AccountCondition::AccessRefused);
    assert_eq!(
        app.account("mail").expect("open").access_refused,
        Some(AccessRefusal::ServiceDisabled)
    );

    // A server error afterwards says nothing about whether the refusal was lifted.
    server.fail_as(Some((Failure::Transient, Reason::Status(503))));
    app.sync("mail", 1).expect_err("the server's own trouble");
    assert_eq!(condition(&mut app), AccountCondition::AccessRefused);

    server.fail_as(None);
    app.sync("mail", 1).expect("the API was turned on");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
    assert_eq!(app.account("mail").expect("open").access_refused, None);
}

#[test]
fn another_account_level_refusal_is_access_refused_too() {
    let server = Server::new();
    let mut app = added(&server);
    server.fail_as(denied(Denial::Other));
    app.sync("mail", 1).expect_err("refused");
    assert_eq!(condition(&mut app), AccountCondition::AccessRefused);
    assert_eq!(
        app.account("mail").expect("open").access_refused,
        Some(AccessRefusal::Other)
    );
}

#[test]
fn a_grant_that_does_not_cover_mail_needs_a_sign_in() {
    let server = Server::new();
    let mut app = added(&server);
    server.fail_as(denied(Denial::ScopeInsufficient));
    app.sync("mail", 1).expect_err("refused");
    assert_eq!(condition(&mut app), AccountCondition::NeedsAuthentication);

    server.fail_as(None);
    app.sync("mail", 1).expect("granted after signing in again");
    assert_eq!(condition(&mut app), AccountCondition::Healthy);
}

#[test]
fn a_refusal_that_is_not_of_the_account_changes_nothing() {
    for failing in [
        // A bare status says nothing about whether the account or one request was refused.
        (Failure::Permanent, Reason::Status(403)),
        // A stated rate limit passes on its own.
        (
            Failure::Transient,
            Reason::Denied {
                status: 403,
                denial: Denial::RateLimited,
            },
        ),
        // A refusal the adapter does not settle on is not a standing condition.
        (
            Failure::Transient,
            Reason::Denied {
                status: 403,
                denial: Denial::ServiceDisabled,
            },
        ),
        // A provider reason the table does not hold, on a status that is not a refusal.
        (
            Failure::Permanent,
            Reason::Denied {
                status: 404,
                denial: Denial::Other,
            },
        ),
    ] {
        let server = Server::new();
        let mut app = added(&server);
        server.fail_as(Some(failing));
        app.sync("mail", 1).expect_err("failed");
        assert_eq!(
            condition(&mut app),
            AccountCondition::Healthy,
            "{failing:?}"
        );
    }
}
